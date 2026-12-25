//! Finding Develop server on the home network, and finding the one a device is paired with again
//! when its address changed: a router may give a computer another one any day. When to look, whom to
//! believe and which address to keep is decided here, for every device; an app only does the talking
//! (`ServerNetwork`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// The question every Develop server answers, sent to the whole network, and the port for it.
pub const ASK: &[u8] = b"DEVELOP-SERVER?";
pub const ASK_PORT: u16 = 8741;
/// The usual port of a server's page, when an answer doesn't say.
pub const PORT: u16 = 8740;

/// How long an answer (or none) counts, so that working without the server doesn't wait each time.
const KEEP: Duration = Duration::from_secs(8);
/// How long our server is taken to be where it answered. Then it is asked once more before the
/// phone's key goes there: an app can stay open for days, and the address go to another device.
const TRUST: Duration = Duration::from_secs(60);
/// How long to wait before asking the network again: longer each time it didn't help.
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long to listen for answers. One packet on Wi-Fi is easily lost, so ask a few times meanwhile.
const LISTEN_MS: u32 = 2000;

/// A moment to count from. A phone's own count of time stands still while it sleeps, so the clock
/// counts too, and one that was put back makes the moment long ago.
#[derive(Clone, Copy)]
struct Moment(Instant, SystemTime);

impl Moment {
    fn now() -> Moment {
        Moment(Instant::now(), SystemTime::now())
    }
    fn within(&self, time: Duration) -> bool {
        self.0.elapsed() < time && self.1.elapsed().is_ok_and(|e| e < time)
    }
}

/// A server that answered on the network.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct FoundServer {
    /// Such as `http://192.0.2.5:8740`.
    pub address: String,
    /// Which library it looks after: its name, the same wherever the server is.
    pub library_id: String,
}

/// An answer from the network as it came.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct NetworkAnswer {
    /// The address it came from, without a port.
    pub from: String,
    pub bytes: Vec<u8>,
}

/// What the app does on the network for `ServerPlace` and `find_servers`. Both calls wait for their
/// answer, so call from the background; neither may throw.
#[cfg_attr(feature = "phones", uniffi::export(with_foreign))]
pub trait ServerNetwork: Send + Sync {
    /// The body of `GET <address>/v1/hello`, or nothing without an answer 200 within about 2.5
    /// seconds. Nothing secret is sent.
    fn hello(&self, address: String) -> Option<Vec<u8>>;
    /// Send `question` to everyone on the home network at `port`, every half second or so for
    /// `listen_ms`, and give what was answered. Nothing when there is no home network just now
    /// (only mobile data, for example).
    fn ask(&self, question: Vec<u8>, port: u16, listen_ms: u32) -> Option<Vec<NetworkAnswer>>;
}

/// Read an answer to the question; none when it isn't from a Develop server.
pub fn read_answer(answer: &NetworkAnswer) -> Option<FoundServer> {
    let v = ours(&answer.bytes)?;
    // (An IPv6 address may name the phone's own network card after a %.)
    let ip: std::net::IpAddr = answer.from.split('%').next()?.trim_matches(['[', ']']).parse().ok()?;
    let port = match &v["port"] {
        serde_json::Value::Null => PORT,
        p => u16::try_from(p.as_u64()?).ok().filter(|p| *p > 0)?,
    };
    Some(FoundServer { address: format!("http://{}", std::net::SocketAddr::new(ip, port)), library_id: v["library_id"].as_str().unwrap_or("").to_owned() })
}

fn ours(bytes: &[u8]) -> Option<serde_json::Value> {
    serde_json::from_slice::<serde_json::Value>(bytes).ok().filter(|v| v["app"] == "develop-server")
}

/// The servers on the home network, for the person to pick one to pair with. Nothing at all when
/// there is no home network just now.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn find_servers(network: Arc<dyn ServerNetwork>) -> Option<Vec<FoundServer>> {
    let mut found = Vec::new();
    for s in network.ask(ASK.to_vec(), ASK_PORT, LISTEN_MS)?.iter().filter_map(read_answer) {
        if !found.contains(&s) {
            found.push(s);
        }
    }
    Some(found)
}

/// Where the paired server is. Make one when the app starts and after pairing.
///
/// The address it was paired at is never given up: it may be the one that works away from home.
/// One found on the network is kept beside it.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct ServerPlace {
    paired: String,
    library_id: String,
    /// Held during a search, by one at a time. `state` is only ever held for a moment, so that the
    /// app's screen never waits for the network.
    searching: Mutex<()>,
    state: Mutex<State>,
}

#[derive(Clone)]
struct State {
    /// The one that worked last: tried first.
    last: String,
    checked: Option<(Moment, bool)>,
    /// When our server answered at `last`, while nothing has happened since that puts it in doubt.
    confirmed: Option<Moment>,
    /// How many times `look_again` was called: a search begun before that is out of date.
    looks: u32,
    /// When the network may be asked again, and how long to wait after that.
    ask_from: Option<Instant>,
    wait: Duration,
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl ServerPlace {
    /// `paired`: the address the phone was paired at. `library_id`: what pairing gave. `last`: what
    /// `address` gave when the app last kept it, if it did.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new(paired: String, library_id: String, last: Option<String>) -> Arc<Self> {
        let last = last.filter(|l| !l.is_empty()).unwrap_or_else(|| paired.clone());
        Arc::new(Self { paired, library_id, searching: Mutex::new(()), state: Mutex::new(State { last, checked: None, confirmed: None, looks: 0, ask_from: None, wait: FIRST_WAIT }) })
    }

    /// The address that worked last. Keep it for the next start of the app (as `last`), and the paired
    /// one apart from it. For showing; to call the server, use `confirmed`. Never waits.
    pub fn address(&self) -> String {
        self.lock().last.clone()
    }

    /// The address to call the server at with the phone's key, when it is known to be ours. None after
    /// the app starts, after `look_again` and `no_answer`, and a minute after `answers` last asked it:
    /// ask `answers` first then, as another device may have the address by now. Never waits.
    pub fn confirmed(&self) -> Option<String> {
        let st = self.lock();
        st.confirmed.filter(|c| c.within(TRUST)).map(|_| st.last.clone())
    }

    /// Whether the server answers now, wherever it is: at the address that worked last, at the one it
    /// was paired at, or, when it answers at neither, where the network says it is. Afterwards
    /// `confirmed` gives where. Asked again within a few seconds it gives the same answer at once.
    /// It can take several seconds: not on the screen's own thread.
    pub fn answers(&self, network: Arc<dyn ServerNetwork>) -> bool {
        // (Others who ask meanwhile wait for this answer.)
        let _one = self.searching.lock().unwrap_or_else(|e| e.into_inner());
        let mut left = 3;
        loop {
            let mut st = self.lock().clone();
            if let Some((at, was)) = st.checked {
                if at.within(KEEP) {
                    return was;
                }
            }
            let place = self.find(&mut st, &*network);
            let mut now = self.lock();
            if now.looks != st.looks {
                // The phone joined another network meanwhile: what was found is about the old one.
                left -= 1;
                if left > 0 {
                    continue;
                }
                return false;
            }
            (now.ask_from, now.wait) = (st.ask_from, st.wait);
            if let Some(place) = &place {
                (now.last, now.ask_from, now.wait) = (place.clone(), None, FIRST_WAIT);
            }
            now.confirmed = place.is_some().then(Moment::now);
            now.checked = Some((Moment::now(), place.is_some()));
            return place.is_some();
        }
    }

    /// A call to the server at `address` couldn't connect. Ask `answers` whether it moved, and make
    /// the call once more if `confirmed` then gives another address. Never waits.
    pub fn no_answer(&self, address: String) {
        let mut st = self.lock();
        // (A call begun before the server was found elsewhere says nothing about that place.)
        if st.confirmed.is_some() && st.last == address {
            (st.confirmed, st.checked) = (None, None);
        }
    }

    /// The phone joined another network (a VPN going on or off is one too), or the person asked to
    /// try again: look anew at once. Never waits.
    pub fn look_again(&self) {
        let mut st = self.lock();
        (st.checked, st.confirmed, st.ask_from, st.wait) = (None, None, None, FIRST_WAIT);
        st.looks = st.looks.wrapping_add(1);
    }
}

impl ServerPlace {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn find(&self, st: &mut State, network: &dyn ServerNetwork) -> Option<String> {
        // Whether our own server is there: another device may have its old address by now, and the
        // phone's key must not go to that one. (Paired with a server that gave no name: any.)
        let is_ours = |address: &str| network.hello(address.to_owned()).and_then(|b| ours(&b)).is_some_and(|v| self.library_id.is_empty() || v["library_id"] == self.library_id.as_str());
        if is_ours(&st.last) {
            return Some(st.last.clone());
        }
        if st.last != self.paired && is_ours(&self.paired) {
            return Some(self.paired.clone());
        }
        // Without a name there is no telling which is ours; and one reached over https is not
        // swapped for an open connection.
        if self.library_id.is_empty() || !self.paired.starts_with("http://") || st.ask_from.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        let answers = network.ask(ASK.to_vec(), ASK_PORT, LISTEN_MS)?;
        st.ask_from = Some(Instant::now() + st.wait);
        st.wait = (st.wait * 2).min(LONGEST_WAIT);
        let mut tried = vec![st.last.clone(), self.paired.clone()];
        for s in answers.iter().filter_map(read_answer).filter(|s| s.library_id == self.library_id) {
            if !tried.contains(&s.address) {
                if is_ours(&s.address) {
                    return Some(s.address);
                }
                tried.push(s.address);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "http://192.0.2.5:8740";
    const NEW: &str = "http://192.0.2.9:8743";

    /// A made-up network: who is where, and what was done on it.
    #[derive(Default)]
    struct Net {
        servers: Mutex<Vec<(String, String)>>,
        home: bool,
        asked: Mutex<u32>,
        hellos: Mutex<Vec<String>>,
    }

    impl Net {
        fn with(servers: &[(&str, &str)]) -> Arc<Net> {
            let n = Net { home: true, ..Default::default() };
            n.are(servers);
            Arc::new(n)
        }
        fn are(&self, servers: &[(&str, &str)]) {
            *self.servers.lock().unwrap() = servers.iter().map(|(a, l)| (a.to_string(), l.to_string())).collect();
        }
    }

    impl ServerNetwork for Net {
        fn hello(&self, address: String) -> Option<Vec<u8>> {
            self.hellos.lock().unwrap().push(address.clone());
            self.servers.lock().unwrap().iter().find(|s| s.0 == address).map(|s| format!(r#"{{"app":"develop-server","library_id":"{}"}}"#, s.1).into_bytes())
        }
        fn ask(&self, question: Vec<u8>, port: u16, _: u32) -> Option<Vec<NetworkAnswer>> {
            assert_eq!((question.as_slice(), port), (ASK, ASK_PORT));
            *self.asked.lock().unwrap() += 1;
            let of = |s: &(String, String)| {
                let (ip, port) = s.0.strip_prefix("http://")?.rsplit_once(':')?;
                Some(NetworkAnswer { from: ip.into(), bytes: format!(r#"{{"app":"develop-server","library_id":"{}","port":{port}}}"#, s.1).into_bytes() })
            };
            self.home.then(|| self.servers.lock().unwrap().iter().filter_map(of).collect())
        }
    }

    #[test]
    fn a_server_that_moved_is_found_again() {
        let net = Net::with(&[(OLD, "mine")]);
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert!(p.answers(net.clone()) && p.address() == OLD);
        assert_eq!(*net.asked.lock().unwrap(), 0, "no need to ask while it is where it was");
        // It moved, and another device with a library of its own got its old address.
        net.are(&[(OLD, "another"), (NEW, "mine")]);
        p.look_again();
        assert!(p.answers(net.clone()));
        assert_eq!(p.address(), NEW);
        // The next start of the app begins there; the paired one still works when it is right again.
        let p = ServerPlace::new(OLD.into(), "mine".into(), Some(p.address()));
        net.are(&[(OLD, "mine")]);
        assert!(p.answers(net.clone()) && p.address() == OLD);
        assert_eq!(*net.asked.lock().unwrap(), 1);
    }

    #[test]
    fn only_the_paired_library_will_do() {
        let net = Net::with(&[(NEW, "another")]);
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert!(!p.answers(net.clone()));
        assert_eq!((p.address().as_str(), *net.asked.lock().unwrap()), (OLD, 1));
        // Not known by name, or reached safely: the network isn't asked.
        let net = Net::with(&[(NEW, "")]);
        assert!(!ServerPlace::new(OLD.into(), "".into(), None).answers(net.clone()));
        net.are(&[(NEW, "mine")]);
        assert!(!ServerPlace::new("https://photos.example".into(), "mine".into(), None).answers(net.clone()));
        assert_eq!(*net.asked.lock().unwrap(), 0);
    }

    #[test]
    fn it_does_not_keep_asking() {
        let net = Net::with(&[]);
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert!(!p.answers(net.clone()) && !p.answers(net.clone()));
        assert_eq!(net.hellos.lock().unwrap().len(), 1, "the answer counts for a few seconds");
        p.lock().checked = None;
        assert!(!p.answers(net.clone()));
        assert_eq!(*net.asked.lock().unwrap(), 1, "not asked again so soon");
        p.look_again();
        assert!(!p.answers(net.clone()));
        assert_eq!(*net.asked.lock().unwrap(), 2);
        // On mobile data only, nothing is asked, and coming home asks at once.
        let away = Arc::new(Net::default());
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert!(!p.answers(away) && p.lock().ask_from.is_none());
    }

    #[test]
    fn the_key_goes_only_to_a_confirmed_server() {
        let net = Net::with(&[(OLD, "mine")]);
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert_eq!(p.confirmed(), None, "not before it has answered");
        assert!(p.answers(net.clone()));
        assert_eq!(p.confirmed().as_deref(), Some(OLD));
        // It moves while someone is using it: found at once, though it answered just now.
        net.are(&[(NEW, "mine")]);
        p.no_answer(OLD.into());
        assert_eq!(p.confirmed(), None);
        assert!(p.answers(net.clone()));
        assert_eq!(p.confirmed().as_deref(), Some(NEW));
        // A slower call to the old place fails only now.
        p.no_answer(OLD.into());
        assert_eq!(p.confirmed().as_deref(), Some(NEW));
        p.look_again();
        assert_eq!((p.confirmed(), p.address().as_str()), (None, NEW));
    }

    #[test]
    fn another_device_at_the_address_gets_no_key() {
        let net = Net::with(&[(OLD, "mine")]);
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert!(p.answers(net.clone()) && p.confirmed().is_some());
        // Hours in the background, with the phone asleep: only the clock went on.
        net.are(&[(OLD, "another")]);
        let long_ago = Moment(Instant::now(), SystemTime::now() - Duration::from_secs(3 * 3600));
        {
            let mut st = p.lock();
            (st.confirmed, st.checked) = (Some(long_ago), Some((long_ago, true)));
        }
        assert_eq!(p.confirmed(), None);
        assert!(!p.answers(net.clone()));
        assert_eq!(p.confirmed(), None);
        // A clock that was put back proves nothing either.
        p.lock().confirmed = Some(Moment(Instant::now(), SystemTime::now() + Duration::from_secs(3600)));
        assert_eq!(p.confirmed(), None);
    }

    /// A network that changes while it is being searched.
    struct Changing(Arc<ServerPlace>, Mutex<bool>);

    impl ServerNetwork for Changing {
        fn hello(&self, address: String) -> Option<Vec<u8>> {
            // Neither may wait for the search this is part of.
            assert_eq!(self.0.address(), OLD);
            assert!(self.0.confirmed().is_none());
            if !std::mem::replace(&mut *self.1.lock().unwrap(), true) {
                self.0.look_again();
                return None;
            }
            (address == OLD).then(|| br#"{"app":"develop-server","library_id":"mine"}"#.to_vec())
        }
        fn ask(&self, _: Vec<u8>, _: u16, _: u32) -> Option<Vec<NetworkAnswer>> {
            Some(Vec::new())
        }
    }

    #[test]
    fn a_search_on_the_old_network_does_not_count() {
        let p = ServerPlace::new(OLD.into(), "mine".into(), None);
        assert!(p.answers(Arc::new(Changing(p.clone(), Mutex::new(false)))));
        assert_eq!(p.confirmed().as_deref(), Some(OLD));
    }

    #[test]
    fn answers_are_read_with_care() {
        let read = |from: &str, text: &str| read_answer(&NetworkAnswer { from: from.into(), bytes: text.into() }).map(|s| s.address);
        assert_eq!(read("192.0.2.9", r#"{"app":"develop-server","port":8743}"#).as_deref(), Some(NEW));
        assert_eq!(read("192.0.2.5", r#"{"app":"develop-server"}"#).as_deref(), Some(OLD));
        assert_eq!(read("fe80::1%wlan0", r#"{"app":"develop-server","port":8740}"#).as_deref(), Some("http://[fe80::1]:8740"));
        for bad in [r#"{"app":"printer","port":8740}"#, r#"{"app":"develop-server","port":99999}"#, r#"{"app":"develop-server","port":0}"#, "hello"] {
            assert_eq!(read("192.0.2.9", bad), None, "{bad}");
        }
        assert_eq!(find_servers(Net::with(&[(OLD, "a"), (NEW, "b")])).unwrap().len(), 2);
        assert!(find_servers(Arc::new(Net::default())).is_none());
    }
}
