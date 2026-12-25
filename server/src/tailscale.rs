//! Remote access through Tailscale, when the container has it: the server runs its own
//! Tailscale (userspace networking on a free port, so it needs no special permissions and
//! sits beside any Tailscale the file server already runs). The user's phone, with the
//! Tailscale app signed in to the same account, then reaches the server from anywhere.
//!
//! It is off until the user turns it on, in the question the page asks once or later under
//! Setup: nothing of Tailscale runs before that, nor after it is turned off. A server set up
//! before the question existed keeps its Tailscale only if it was signed in.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    /// Tailscale is in the container.
    pub available: bool,
    /// The user's choice; none until they answered the page's question.
    pub chosen: Option<bool>,
    /// Finding out whether an earlier version's Tailscale was signed in.
    pub looking: bool,
    /// Turned on, waiting for the sign-in page's address.
    pub starting: bool,
    /// The sign-in page to open, while signing in.
    pub login_url: Option<String>,
    /// Signed in and running: the server's name and address on the user's Tailscale network.
    pub running: bool,
    pub name: Option<String>,
    pub address: Option<String>,
    pub problem: Option<String>,
}

#[derive(Clone)]
pub struct Tailscale {
    dir: PathBuf,
    /// Tailscale's service, while it runs.
    service: Arc<Mutex<Option<Child>>>,
    pub state: Arc<Mutex<State>>,
}

fn found(program: &str) -> bool {
    Command::new(program).arg("version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

impl Tailscale {
    /// Tailscale with its state in `data` (kept between restarts), started only if the user
    /// chose it. Does nothing when Tailscale is not installed.
    pub fn new(data: &Path, chosen: Option<bool>) -> Self {
        let dir = data.join("tailscale");
        let me = Self { dir, service: Default::default(), state: Default::default() };
        if !found("tailscaled") || !found("tailscale") {
            return me;
        }
        let earlier = chosen.is_none() && me.dir.join("tailscaled.state").exists();
        {
            let mut st = me.state.lock().unwrap();
            st.available = true;
            st.chosen = chosen;
            st.looking = earlier;
        }
        if chosen == Some(true) {
            me.start();
        } else if earlier {
            let me = me.clone();
            std::thread::spawn(move || me.look());
        }
        me
    }

    /// None here, whatever is installed: on someone's computer, Tailscale's own app does this.
    pub fn none(data: &Path) -> Self {
        Self { dir: data.join("tailscale"), service: Default::default(), state: Default::default() }
    }

    /// Start Tailscale's service, unless it runs already.
    fn start(&self) -> bool {
        let mut service = self.service.lock().unwrap();
        if service.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
            return true;
        }
        let _ = std::fs::create_dir_all(&self.dir);
        let spawned = Command::new("tailscaled")
            .arg("--tun=userspace-networking")
            // Any free port: many file servers already run Tailscale of their own on its usual
            // port, and the server shares the file server's network.
            .arg("--port=0")
            .arg(format!("--statedir={}", self.dir.display()))
            .arg(format!("--socket={}", self.socket().display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => {
                *service = Some(child);
                true
            }
            Err(e) => {
                self.state.lock().unwrap().problem = Some(format!("Tailscale did not start: {e}"));
                false
            }
        }
    }

    fn stop(&self) {
        if let Some(mut child) = self.service.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("tailscaled.sock")
    }

    fn cli(&self) -> Command {
        let mut c = Command::new("tailscale");
        c.arg(format!("--socket={}", self.socket().display()));
        c
    }

    fn status(&self) -> Option<serde_json::Value> {
        let out = self.cli().args(["status", "--json"]).output().ok()?;
        serde_json::from_slice(&out.stdout).ok()
    }

    /// Wait until the service answers with a state it stays in, for at most `limit`.
    fn settled(&self, limit: Duration) -> Option<String> {
        let begun = Instant::now();
        while begun.elapsed() < limit {
            if let Some(b) = self.status().and_then(|v| v["BackendState"].as_str().map(str::to_owned)).filter(|b| b != "NoState") {
                return Some(b);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        None
    }

    /// Versions before the question ran Tailscale for everyone. Keep it for those who signed
    /// in; stop it for the others, and ask them.
    fn look(&self) {
        let signed_in = self.start() && self.settled(Duration::from_secs(30)).is_none_or(|b| b != "NeedsLogin");
        let mut st = self.state.lock().unwrap();
        if !st.looking {
            return; // the user chose in the meantime
        }
        st.looking = false;
        if signed_in {
            st.chosen = Some(true);
        } else {
            drop(st);
            self.stop();
        }
    }

    /// Ask Tailscale how it is doing (called when the setup page asks).
    pub fn refresh(&self) {
        if self.state.lock().unwrap().chosen != Some(true) {
            return;
        }
        let Some(v) = self.status() else { return };
        let mut st = self.state.lock().unwrap();
        if st.chosen != Some(true) {
            return; // turned off while it answered
        }
        st.running = v["BackendState"].as_str() == Some("Running");
        if st.running {
            st.starting = false;
            st.login_url = None;
            st.problem = None;
            st.name = v["Self"]["DNSName"].as_str().map(|s| s.trim_end_matches('.').to_string()).filter(|s| !s.is_empty());
            st.address = v["Self"]["TailscaleIPs"].get(0).and_then(|a| a.as_str()).map(str::to_string);
        } else if let Some(url) = v["AuthURL"].as_str().filter(|u| !u.is_empty()) {
            st.starting = false;
            st.login_url = Some(url.to_string());
        }
    }

    /// The "Turn on Tailscale" button: start it, then signing in. The sign-in page's address
    /// appears in `state.login_url` a moment later.
    pub fn connect(&self) {
        {
            let mut st = self.state.lock().unwrap();
            if !st.available || st.starting || st.running {
                return;
            }
            st.chosen = Some(true);
            st.looking = false;
            st.starting = true;
            st.problem = None;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let problem = me.sign_in().err();
            let mut st = me.state.lock().unwrap();
            if st.chosen == Some(true) {
                st.starting = false;
                st.problem = problem.or(st.problem.take());
            }
        });
    }

    fn sign_in(&self) -> Result<(), String> {
        if !self.start() {
            return Ok(()); // start said why
        }
        self.settled(Duration::from_secs(30)).ok_or("Tailscale did not start. Try again in a moment.")?;
        let mut child = self.cli().args(["up", "--hostname=develop-server", "--accept-dns=false"]).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Could not start signing in: {e}"))?;
        if let Some(err) = child.stderr.take() {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if let Some(url) = line.split_whitespace().find(|w| w.starts_with("https://")) {
                    let mut st = self.state.lock().unwrap();
                    if st.chosen == Some(true) {
                        st.starting = false;
                        st.login_url = Some(url.to_string());
                    }
                }
            }
        }
        match child.wait() {
            Ok(s) if s.success() => Ok(()),
            _ => Err("Signing in to Tailscale didn't finish. Try again.".into()),
        }
    }

    /// Turn it off, or keep it off: sign out and stop Tailscale.
    pub fn off(&self) {
        let was = {
            let mut st = self.state.lock().unwrap();
            let was = st.running;
            *st = State { available: st.available, chosen: Some(false), ..Default::default() };
            was
        };
        if was {
            let _ = self.cli().arg("logout").status();
        }
        self.stop();
    }
}
