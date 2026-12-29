//! A phone finds its server again when the address changed, tried with the real server program
//! (on this computer only: nothing is sent to the network).

use develop_engine::find_server::{find_servers, NetworkAnswer, ServerNetwork, ServerPlace, ASK_PORT};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One request; the answer's status and body.
fn request(address: &str, method: &str, path: &str, head: &str, body: impl AsRef<[u8]>) -> Option<(u16, Vec<u8>)> {
    let body = body.as_ref();
    let mut s = TcpStream::connect_timeout(&address.strip_prefix("http://")?.parse().ok()?, Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    write!(s, "{method} {path} HTTP/1.0\r\nHost: {}\r\nConnection: close\r\n{head}Content-Length: {}\r\n\r\n", &address[7..], body.len()).ok()?;
    s.write_all(body).ok()?;
    let mut all = Vec::new();
    s.read_to_end(&mut all).ok()?;
    let end = all.windows(4).position(|w| w == b"\r\n\r\n")?;
    let status = std::str::from_utf8(&all[..end]).ok()?.split(' ').nth(1)?.parse().ok()?;
    Some((status, all[end + 4..].to_vec()))
}

/// This computer as the home network, with the servers listening at a port of the test's own.
struct Here(u16);

impl ServerNetwork for Here {
    fn hello(&self, address: String) -> Option<Vec<u8>> {
        request(&address, "GET", "/v1/hello", "", "").filter(|r| r.0 == 200).map(|r| r.1)
    }

    fn ask(&self, question: Vec<u8>, port: u16, _listen_ms: u32) -> Option<Vec<NetworkAnswer>> {
        assert_eq!(port, ASK_PORT);
        let s = UdpSocket::bind("127.0.0.1:0").ok()?;
        s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        s.send_to(&question, ("127.0.0.1", self.0)).ok()?;
        let mut buf = [0u8; 1024];
        Some(s.recv_from(&mut buf).ok().map(|(n, from)| NetworkAnswer { from: from.ip().to_string(), bytes: buf[..n].to_vec() }).into_iter().collect())
    }
}

/// A port nothing uses, below those the system hands out by itself: one of those can go to any
/// connection between looking for it here and the server's start. (Each run of the tests has eight.)
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let port = 12000 + ((std::process::id().wrapping_mul(8) + NEXT.fetch_add(1, Ordering::Relaxed)) % 18000) as u16;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() && UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_phone_finds_its_server_again() {
    let dir = std::env::temp_dir().join(format!("develop-moved-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("library/Trip")).unwrap();
    let (ports, discovery) = ([free_port(), free_port()], free_port());
    let start = |port: u16| {
        let child = Command::new(env!("CARGO_BIN_EXE_develop-server"))
            .arg("--library")
            .arg(dir.join("library"))
            .arg("--data")
            .arg(dir.join("data"))
            .args(["--address", "127.0.0.1", "--no-self", "--port", &port.to_string(), "--discovery-port", &discovery.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let running = Running(child);
        let since = Instant::now();
        // (It answers calls a moment before it answers who is there.)
        let there = || find_servers(Arc::new(Here(discovery))).is_some_and(|f| f.iter().any(|f| f.address.ends_with(&format!(":{port}"))));
        while Here(discovery).hello(format!("http://127.0.0.1:{port}")).is_none() || !there() {
            assert!(since.elapsed() < Duration::from_secs(20), "the server didn't start");
            std::thread::sleep(Duration::from_millis(100));
        }
        running
    };
    let (old, new) = (format!("http://127.0.0.1:{}", ports[0]), format!("http://127.0.0.1:{}", ports[1]));

    let server = start(ports[0]);
    let read = |r: Option<(u16, Vec<u8>)>| serde_json::from_slice::<serde_json::Value>(&r.unwrap().1).unwrap();
    let code = read(request(&old, "POST", "/admin/pair-code", "", "{}"))["code"].as_str().unwrap().to_owned();
    let paired = read(request(&old, "POST", "/v1/pair", "", serde_json::json!({ "code": code, "name": "Phone" }).to_string()));
    let place = ServerPlace::new(old.clone(), paired["library_id"].as_str().unwrap().into(), None);
    assert!(place.answers(Arc::new(Here(discovery))) && place.address() == old);

    drop(server);
    let server = start(ports[1]);
    place.no_answer(old);
    assert!(place.answers(Arc::new(Here(discovery))));
    assert_eq!(place.confirmed(), Some(new.clone()));
    // The phone needn't be paired again.
    let key = format!("X-Develop-Device: {}\r\n", paired["device_key"].as_str().unwrap());
    assert_eq!(request(&new, "GET", "/v1/list?dir=", &key, "").unwrap().0, 200);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What fills a removed place: from a phone through the server to a computer, and from the library's
/// hidden folder to a phone.
#[test]
fn fills_go_between_a_phone_a_server_and_a_computer() {
    use develop_engine::remove::{file, keep, Fill, FOLDER};
    use develop_engine::{dvlp, helper};
    let dir = std::env::temp_dir().join(format!("develop-fills-server-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let library = dir.join("library");
    std::fs::create_dir_all(library.join("Trip/Day 1")).unwrap();
    std::fs::create_dir_all(library.join("Private")).unwrap();
    let photo = library.join("Trip/Day 1/a b.ARW");
    std::fs::write(&photo, vec![7u8; helper::PROOF_BYTES as usize * 3]).unwrap();
    std::fs::write(library.join("Private/c.ARW"), vec![8u8; helper::PROOF_BYTES as usize * 3]).unwrap();
    let (port, discovery) = (free_port(), free_port());
    let at = format!("http://127.0.0.1:{port}");
    let child = Command::new(env!("CARGO_BIN_EXE_develop-server"))
        .arg("--library")
        .arg(&library)
        .arg("--data")
        .arg(dir.join("data"))
        .args(["--address", "127.0.0.1", "--no-self", "--port", &port.to_string(), "--discovery-port", &discovery.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = Running(child);
    let since = Instant::now();
    while request(&at, "GET", "/v1/hello", "", "").is_none() {
        assert!(since.elapsed() < Duration::from_secs(20), "the server didn't start");
        std::thread::sleep(Duration::from_millis(100));
    }
    let read = |r: Option<(u16, Vec<u8>)>| serde_json::from_slice::<serde_json::Value>(&r.unwrap().1).unwrap();
    assert!(read(request(&at, "GET", "/v1/hello", "", ""))["features"].as_array().unwrap().iter().any(|f| f == "fills"));
    let code = read(request(&at, "POST", "/admin/pair-code", "", "{}"))["code"].as_str().unwrap().to_owned();
    let paired = read(request(&at, "POST", "/v1/pair", "", serde_json::json!({ "code": code, "name": "Phone" }).to_string()));
    let phone = format!("X-Develop-Device: {}\r\n", paired["device_key"].as_str().unwrap());
    let computer = helper::join(&at, &[library.join("Trip")], "Computer").unwrap();

    let fill = |v: u16| Fill { place: [0.1, 0.2, 0.3, 0.45], soft: 0.0, width: 2, height: 2, rgb: vec![v; 12] }.to_bytes().unwrap();
    let edit = |name: &str| format!("{}removed\t\t0,{name},|0,0.05,0.5,0.5\n", dvlp::starting_file(5200.0, false));
    let (theirs, ours) = (Fill::name(&fill(1)), Fill::name(&fill(2)));
    let of = |photo: &str, name: &str| format!("/v1/fill?path={}&name={name}", helper::percent_encode(photo));
    let there = "Trip/Day 1/a b.ARW";

    // From the phone: the fill, then the edit that names it.
    assert_eq!(request(&at, "PUT", &of(there, &theirs), "", fill(1)).unwrap().0, 401);
    assert_eq!(request(&at, "PUT", &of(there, &theirs), &phone, "no fill").unwrap().0, 400);
    assert_eq!(request(&at, "PUT", &of(there, "..%2Fx"), &phone, fill(1)).unwrap().0, 400);
    assert_eq!(request(&at, "PUT", &of("Trip/none.ARW", &theirs), &phone, fill(1)).unwrap().0, 404);
    assert_eq!(request(&at, "PUT", &of(there, &theirs), &phone, fill(1)).unwrap().0, 200);
    assert_eq!(helper::fill(&computer, &photo, &theirs), None, "no edit names it yet");
    assert_eq!(request(&at, "PUT", &format!("/v1/edits?path={}", helper::percent_encode(there)), &phone, edit(&theirs)).unwrap().0, 200);
    assert_eq!(helper::fill(&computer, &photo, &theirs), Some(fill(1)));
    let send = |name: &str| read(request(&at, "PUT", &format!("/v1/edits?path={}", helper::percent_encode(there)), &phone, edit(name)))["missing_fills"].clone();
    assert_eq!(send(&ours), serde_json::json!([ours]), "the phone is told what to send again");
    assert_eq!(send(&theirs), serde_json::Value::Null);
    assert!(!library.join(FOLDER).exists(), "the server writes nothing in the library");

    // From the library's hidden folder, as a computer keeps it.
    std::fs::write(dvlp::sidecar_path(&photo), edit(&ours)).unwrap();
    assert_eq!(request(&at, "GET", &of(there, &ours), &phone, "").unwrap().0, 404);
    keep(&library.join("Trip").join(FOLDER), &ours, &fill(2)).unwrap();
    assert_eq!(request(&at, "GET", &of(there, &ours), &phone, ""), Some((200, fill(2))));
    assert!(file(&library.join("Trip").join(FOLDER), &ours).is_file());
    let listed = request(&at, "GET", "/v1/list?dir=Trip", &phone, "").unwrap().1;
    assert!(!String::from_utf8_lossy(&listed).contains(FOLDER), "the hidden folder isn't shown");

    // Not for a photo that doesn't name it, nor in a folder phones don't see.
    assert_eq!(request(&at, "GET", &of("Private/c.ARW", &ours), &phone, "").unwrap().0, 404);
    assert_eq!(request(&at, "POST", "/admin/folders", "", r#"{"show":["Private"],"hide":[]}"#).unwrap().0, 200);
    assert_eq!(request(&at, "PUT", &of(there, &ours), &phone.replace("Device: ", "Device: x"), fill(2)).unwrap().0, 401);
    std::fs::write(dvlp::sidecar_path(&library.join("Private/c.ARW")), edit(&ours)).unwrap();
    assert_eq!(request(&at, "GET", &of("Private/c.ARW", &ours), &phone, "").unwrap().0, 404, "another folder's fills aren't its own");
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

// (Also: which folders phones see is not changed by a computer that joins.)
#[test]
fn a_computer_makes_the_pictures_a_server_cannot() {
    use develop_engine::helper;
    let dir = std::env::temp_dir().join(format!("develop-pictures-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library/Phone")).unwrap();
    std::fs::create_dir_all(dir.join("library/Scans")).unwrap();
    // One no system can open, so it is asked for wherever this runs.
    std::fs::write(dir.join("library/Phone/a.HEIC"), vec![7u8; helper::PROOF_BYTES as usize * 3]).unwrap();
    let (port, discovery) = (free_port(), free_port());
    let at = format!("http://127.0.0.1:{port}");
    let child = Command::new(env!("CARGO_BIN_EXE_develop-server"))
        .arg("--library")
        .arg(dir.join("library"))
        .arg("--data")
        .arg(dir.join("data"))
        .args(["--address", "127.0.0.1", "--no-self", "--port", &port.to_string(), "--discovery-port", &discovery.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = Running(child);
    let since = Instant::now();
    let soon = |what: &str| {
        assert!(since.elapsed() < Duration::from_secs(40), "{what}");
        std::thread::sleep(Duration::from_millis(100));
    };
    while request(&at, "GET", "/v1/hello", "", "").is_none() {
        soon("the server didn't start");
    }
    let read = |r: Option<(u16, Vec<u8>)>| serde_json::from_slice::<serde_json::Value>(&r.unwrap().1).unwrap();
    let code = read(request(&at, "POST", "/admin/pair-code", "", "{}"))["code"].as_str().unwrap().to_owned();
    let paired = read(request(&at, "POST", "/v1/pair", "", serde_json::json!({ "code": code, "name": "Phone" }).to_string()));
    let phone = format!("X-Develop-Device: {}\r\n", paired["device_key"].as_str().unwrap());
    let picture = "/v1/thumb?size=300&path=library/Phone/a.HEIC".replace("library/", "");

    let computer = helper::join(&at, &[dir.join("library/Phone")], "Computer").unwrap();
    let asked = || helper::pictures_asked(&computer, "Computer", "").unwrap().unwrap()["photos"].as_array().unwrap().clone();
    let shown = || read(request(&at, "GET", "/v1/list?dir=", &phone, ""))["dirs"].clone();
    assert_eq!(shown(), serde_json::json!(["Phone", "Scans"]), "nothing ticked: a computer that joined hides nothing");
    // The phone is refused, and nothing comes of its asking and telling.
    while request(&at, "GET", "/v1/library?since=&look=1", &phone, "").is_none_or(|r| !String::from_utf8_lossy(&r.1).contains("a.HEIC")) {
        soon("the photo isn't listed");
    }
    assert_eq!(request(&at, "GET", "/v1/pictures", &phone, "").unwrap().0, 403);
    let photo = asked().first().cloned().expect("still asked of the computer");
    let (path, size, changed) = (photo["path"].as_str().unwrap(), photo["size"].as_u64().unwrap(), photo["changed"].as_u64().unwrap());
    assert_eq!(request(&at, "POST", &format!("/v1/pictures?path={path}&size={size}&changed={changed}"), &phone, "").unwrap().0, 403);
    assert_eq!(asked().len(), 1);
    assert_eq!(request(&at, "GET", &picture, &phone, "").unwrap().0, 404);

    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&image::RgbImage::from_pixel(1024, 768, image::Rgb([200, 20, 20]))).unwrap();
    helper::picture_tell(&computer, path, size, changed, &jpeg).unwrap();
    assert!(asked().is_empty());
    let (status, small) = request(&at, "GET", &picture, &phone, "").unwrap();
    assert_eq!((status, image::load_from_memory(&small).unwrap().width()), (200, 300));

    // A folder that was unticked stays off phones when a computer that has it joins again.
    assert_eq!(request(&at, "POST", "/admin/folders", "", r#"{"show":["Scans"],"hide":[]}"#).unwrap().0, 200);
    helper::join(&at, &[dir.join("library/Phone")], "Computer").unwrap();
    assert_eq!(shown(), serde_json::json!(["Scans"]));
    assert_eq!(request(&at, "GET", &picture, &phone, "").unwrap().0, 404);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

// A phone may send the edit of a photo it has just sent, also when phones don't see that folder.
#[test]
fn an_uploaded_photos_edit_comes_along() {
    let dir = std::env::temp_dir().join(format!("develop-sent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library/Shown")).unwrap();
    std::fs::create_dir_all(dir.join("library/Inbox")).unwrap();
    std::fs::write(dir.join("library/Inbox/other.jpg"), b"not theirs").unwrap();
    let (port, discovery) = (free_port(), free_port());
    let at = format!("http://127.0.0.1:{port}");
    let start = || {
        let child = Command::new(env!("CARGO_BIN_EXE_develop-server"))
            .arg("--library")
            .arg(dir.join("library"))
            .arg("--data")
            .arg(dir.join("data"))
            .args(["--address", "127.0.0.1", "--no-self", "--port", &port.to_string(), "--discovery-port", &discovery.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let server = Running(child);
        let since = Instant::now();
        while request(&at, "GET", "/v1/hello", "", "").is_none() {
            assert!(since.elapsed() < Duration::from_secs(40), "the server didn't start");
            std::thread::sleep(Duration::from_millis(100));
        }
        server
    };
    let server = start();
    let read = |r: Option<(u16, Vec<u8>)>| serde_json::from_slice::<serde_json::Value>(&r.unwrap().1).unwrap();
    let pair = |name: &str| {
        let code = read(request(&at, "POST", "/admin/pair-code", "", "{}"))["code"].as_str().unwrap().to_owned();
        let paired = read(request(&at, "POST", "/v1/pair", "", &serde_json::json!({ "code": code, "name": name }).to_string()));
        format!("X-Develop-Device: {}\r\n", paired["device_key"].as_str().unwrap())
    };
    let (phone, another) = (pair("Phone"), pair("Phone"));
    assert_eq!(request(&at, "POST", "/admin/folders", "", r#"{"show":["Shown"],"hide":[]}"#).unwrap().0, 200);
    assert_eq!(request(&at, "POST", "/admin/uploads/folder", "", r#"{"folder":"Inbox"}"#).unwrap().0, 200);

    let sent = read(request(&at, "PUT", "/v1/uploads/file?file=a.jpg&taken=2026:05:01%2010:00:00", &phone, "a photo"));
    let path = sent["saved"].as_str().expect("saved").to_owned();
    let v = read(request(&at, "POST", "/v1/uploads/check", &phone, r#"{"files":[{"file":"a.jpg","bytes":7,"taken":"2026:05:01 10:00:00"}]}"#));
    assert_eq!((&v["sent"][0], v["paths"][0].as_str()), (&0.into(), Some(path.as_str())), "an upload folder of its own");
    let edit = format!("{}\nrating\t3\n", develop_engine::dvlp::SIDECAR_HEADER);
    let put = |key: &str, path: &str| request(&at, "PUT", &format!("/v1/edits?path={path}"), key, &edit).unwrap().0;
    let get = |key: &str, path: &str| request(&at, "GET", &format!("/v1/edits?path={path}"), key, "").unwrap();
    assert_eq!(get(&phone, &path).0, 200, "no edit yet: the starting one");
    assert_eq!(put(&phone, &path), 200);
    assert_eq!((put(&another, &path), put(&phone, "Inbox/other.jpg"), put(&phone, "Inbox/gone.jpg")), (404, 404, 404));
    // It gets back what it sent, and nothing others wrote beside the photo; the others get nothing.
    std::fs::write(dir.join("library").join(format!("{}.dvlp", path.trim_start_matches("library/"))), edit.replace("rating\t3", "rating\t5")).unwrap();
    assert_eq!(get(&phone, &path), (200, edit.clone().into_bytes()));
    assert_eq!((get(&another, &path).0, get(&phone, "Inbox/other.jpg").0), (404, 404));
    assert_eq!(request(&at, "GET", &format!("/v1/thumb?size=300&path={path}"), &phone, "").unwrap().0, 404);
    // Asked about a photo that is there, the server says where, so nothing is sent again to find out:
    // by name, size and time, and in a hidden folder only to the phone it came from.
    let check = |key: &str, file: &str, bytes: u64, taken: &str| {
        let v = read(request(&at, "POST", "/v1/uploads/check", key, &serde_json::json!({ "files": [{ "file": file, "bytes": bytes, "taken": taken }] }).to_string()));
        (v["sent"].as_array().unwrap().len(), v["paths"].as_array().unwrap().first().and_then(|p| p.as_str()).map(str::to_owned))
    };
    assert_eq!(request(&at, "POST", "/admin/uploads/folder", "", r#"{"folder":"Shown","library":true}"#).unwrap().0, 200);
    let shown = read(request(&at, "PUT", "/v1/uploads/file?file=b.jpg&taken=2026:05:02%2010:00:00", &phone, "one shown"))["saved"].as_str().unwrap().to_owned();
    for key in [&phone, &another] {
        assert_eq!(check(key, "B.JPG", 9, "2026-05-02T10:00:00"), (1, Some(shown.clone())));
        assert_eq!(check(key, "b.jpg", 9, "2026:05:02 10:00:01").1, None, "another time");
        assert_eq!(check(key, "b.jpg", 8, "2026:05:02 10:00:00"), (0, None));
    }
    // Removed on the server: said of the place the phone noted, so it can offer to send it again.
    let gone = |key: &str, file: &str, path: &str| {
        let v = read(request(&at, "POST", "/v1/uploads/check", key, &serde_json::json!({ "files": [{ "file": file, "bytes": 9, "taken": "2026:05:02 10:00:00", "path": path }] }).to_string()));
        (v["sent"].as_array().unwrap().len(), v["gone"].as_array().unwrap().len())
    };
    let on_disk = dir.join("library").join(shown.trim_start_matches("library/"));
    std::fs::write(dir.join("library/Shown/stays.jpg"), b"another photo").unwrap();
    assert_eq!((gone(&phone, "b.jpg", &shown), gone(&phone, "other.jpg", &shown)), ((1, 0), (0, 0)), "there");
    std::fs::remove_file(&on_disk).unwrap();
    assert_eq!(gone(&phone, "b.jpg", &shown), (0, 1));
    assert_eq!(gone(&phone, "b.jpg", "Inbox/b.jpg"), (0, 0), "a place it can't see");
    assert_eq!((gone(&phone, "b.jpg", "Shown/../b.jpg"), gone(&phone, "b.jpg", "Elsewhere/b.jpg"), gone(&phone, "b.jpg", "")), ((0, 0), (0, 0), (0, 0)));
    let away = dir.join("library/Shown-away");
    std::fs::rename(dir.join("library/Shown"), &away).unwrap();
    std::fs::create_dir(dir.join("library/Shown")).unwrap();
    assert_eq!(gone(&phone, "b.jpg", &shown), (0, 0), "the folder is there but empty: a disk that is away");
    std::fs::remove_dir(dir.join("library/Shown")).unwrap();
    assert_eq!(gone(&phone, "b.jpg", &shown), (0, 0), "no folder");
    std::fs::rename(&away, dir.join("library/Shown")).unwrap();
    // Sent again on purpose, it is saved, and an edit left from before isn't taken for the new photo's.
    assert_eq!(get(&phone, &shown).0, 404);
    std::fs::write(&on_disk, b"for a moment").unwrap();
    assert_eq!((put(&phone, &shown), get(&another, &shown).1), (200, edit.clone().into_bytes()));
    std::fs::remove_file(&on_disk).unwrap();
    assert_eq!(read(request(&at, "PUT", "/v1/uploads/file?file=b.jpg&taken=2026:05:02%2010:00:00", &phone, "one shown"))["saved"].as_str(), Some(shown.as_str()));
    assert_ne!(get(&another, &shown).1, edit.clone().into_bytes());
    let kept = std::fs::read_dir(dir.join("data/phone-edits/Shown")).unwrap().flatten().filter(|e| std::fs::read(e.path()).is_ok_and(|b| b == edit.as_bytes())).count();
    assert_eq!(kept, 1, "set aside, not lost");
    assert_eq!(gone(&phone, "b.jpg", &shown), (1, 0));
    assert_eq!(request(&at, "POST", "/admin/uploads/folder", "", r#"{"folder":"Inbox","library":true}"#).unwrap().0, 200);
    let hidden = read(request(&at, "PUT", "/v1/uploads/file?file=c.jpg&taken=2026:05:03%2010:00:00", &phone, "one hidden"))["saved"].as_str().unwrap().to_owned();
    assert_eq!(check(&phone, "c.jpg", 10, "2026:05:03 10:00:00"), (1, Some(hidden)));
    assert_eq!(check(&another, "c.jpg", 10, "2026:05:03 10:00:00"), (1, None));
    // Also when the server was started again.
    drop(server);
    let server = start();
    assert_eq!((get(&phone, &path).0, put(&phone, &path), put(&another, &path)), (200, 200, 404));
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
