//! Develop server: looks after a photo library on a file server and makes working copies of its
//! raws for the phone. Computers that share the library help: they take jobs from the queue,
//! decode the raws and send the pictures back. The server makes copies itself only while its
//! host has nothing else to do.
//!
//! `develop-server --library DIR --cache DIR [--port 8740] [--idle-below 25] [--no-self]`

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use develop_engine::helper::{self, LEASE};
use develop_engine::workcopy;
use tiny_http::{Header, Method, Request, Response};

const RAW_EXTENSIONS: &[&str] = &["arw", "srf", "sr2", "dng", "cr2", "cr3", "nef", "nrw", "raf", "orf", "rw2", "pef", "srw", "3fr", "iiq", "erf", "kdc", "mos", "mrw", "x3f"];
/// After this many helpers dropped a job, the server stops handing it out and reports it.
const MAX_TRIES: u32 = 3;
/// Name the server uses for itself in the queue.
const SELF: &str = "server";

struct Job {
    id: u64,
    rel: String,
    key: String,
    bytes: u64,
    /// The phone is waiting for it.
    urgent: bool,
    /// Who has it and when they last said so.
    held: Option<(String, Instant)>,
    tries: u32,
    queued: Instant,
}

#[derive(Default)]
struct HelperInfo {
    speed: f32,
    made: u32,
    seconds: f32,
    last_seen: Option<Instant>,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    next_id: u64,
    helpers: HashMap<String, HelperInfo>,
    failed: HashMap<String, String>,
    made: u32,
}

struct Server {
    library: PathBuf,
    cache: PathBuf,
    id: String,
    key: String,
    queue: Mutex<Queue>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let Some(library) = value("--library").map(PathBuf::from) else {
        eprintln!("usage: develop-server --library DIR --cache DIR [--port 8740] [--idle-below 25] [--no-self]");
        std::process::exit(2);
    };
    let cache = value("--cache").map(PathBuf::from).unwrap_or_else(|| library.join(".develop-cache"));
    let port: u16 = value("--port").and_then(|p| p.parse().ok()).unwrap_or(8740);
    let idle_below: f32 = value("--idle-below").and_then(|p| p.parse().ok()).unwrap_or(25.0);
    std::fs::create_dir_all(&cache).unwrap_or_else(|e| die(&format!("cache folder: {e}")));
    let key = library_key(&library);
    let server = Arc::new(Server { library, cache, id: key.id, key: key.key, queue: Mutex::new(Queue { next_id: 1, ..Default::default() }) });

    let http = Arc::new(tiny_http::Server::http(("0.0.0.0", port)).unwrap_or_else(|e| die(&format!("port {port}: {e}"))));
    println!("develop-server {} (working copies {}) on port {port}, library {}", env!("CARGO_PKG_VERSION"), workcopy::version(), server.library.display());
    {
        let id = server.id.clone();
        std::thread::spawn(move || answer_discovery(&id, port));
    }
    if !has("--no-self") {
        let server = server.clone();
        std::thread::spawn(move || self_worker(&server, idle_below));
    }
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (http, server) = (http.clone(), server.clone());
            std::thread::spawn(move || {
                for request in http.incoming_requests() {
                    handle(&server, request);
                }
            })
        })
        .collect();
    for t in threads {
        let _ = t.join();
    }
}

fn die(msg: &str) -> ! {
    eprintln!("develop-server: {msg}");
    std::process::exit(1);
}

/// The library's server identity and helper key, made on first start. Computers that share the
/// library can read it, which is what lets them help.
fn library_key(library: &Path) -> helper::LibraryKey {
    if let Some(k) = helper::library_key(library) {
        return k;
    }
    use rand::Rng;
    let hex = |n: usize| (0..n).map(|_| format!("{:02x}", rand::thread_rng().gen::<u8>())).collect::<String>();
    let k = helper::LibraryKey { id: hex(8), key: hex(24) };
    let text = serde_json::to_string_pretty(&serde_json::json!({ "id": k.id, "helper_key": k.key, "note": "Kept by Develop server. Computers that share this library use it to help make working copies." })).unwrap_or_default();
    std::fs::write(library.join(helper::LIBRARY_FILE), text).unwrap_or_else(|e| die(&format!("could not write the library key: {e}")));
    k
}

fn answer_discovery(library_id: &str, port: u16) {
    let Ok(socket) = std::net::UdpSocket::bind(("0.0.0.0", helper::DISCOVERY_PORT)) else {
        eprintln!("develop-server: discovery port {} is taken; helpers need the address", helper::DISCOVERY_PORT);
        return;
    };
    let reply = serde_json::to_vec(&serde_json::json!({ "app": "develop-server", "library_id": library_id, "port": port, "workcopy": workcopy::version() })).unwrap_or_default();
    let mut buf = [0u8; 64];
    loop {
        if let Ok((n, from)) = socket.recv_from(&mut buf) {
            if &buf[..n] == helper::DISCOVERY_ASK {
                let _ = socket.send_to(&reply, from);
            }
        }
    }
}

// ---- requests ---------------------------------------------------------------------------

fn json(code: u16, v: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(serde_json::to_vec(&v).unwrap_or_default()).with_status_code(code).with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
}

fn header(r: &Request, name: &str) -> Option<String> {
    r.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string())
}

fn query(url: &str, name: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn handle(s: &Server, mut r: Request) {
    let url = r.url().to_string();
    let path = url.split('?').next().unwrap_or("").to_string();
    let method = r.method().clone();
    if path == "/v1/hello" {
        let _ = r.respond(json(200, serde_json::json!({ "app": "develop-server", "version": env!("CARGO_PKG_VERSION"), "workcopy": workcopy::version(), "library_id": s.id })));
        return;
    }
    if header(&r, "X-Develop-Key").as_deref() != Some(s.key.as_str()) {
        let _ = r.respond(json(401, serde_json::json!({ "error": "wrong or missing key" })));
        return;
    }
    let mut body = Vec::new();
    if method == Method::Post && r.as_reader().take(512 << 20).read_to_end(&mut body).is_err() {
        let _ = r.respond(json(400, serde_json::json!({ "error": "could not read the request" })));
        return;
    }
    let helper_name = header(&r, "X-Develop-Helper").unwrap_or_default();
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let response = match (&method, parts.as_slice()) {
        (Method::Get, ["v1", "status"]) => status(s),
        (Method::Get, ["v1", "list"]) => list(s, &query(&url, "dir").unwrap_or_default()),
        (Method::Get, ["v1", "copy"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            match copy(s, &rel) {
                Ok(Some(file)) => {
                    let _ = r.respond(Response::from_file(file).with_header(Header::from_bytes("Content-Type", "application/x-develop-working-copy").unwrap()));
                    return;
                }
                Ok(None) => json(202, serde_json::json!({ "state": "queued" })),
                Err((code, e)) => json(code, serde_json::json!({ "error": e })),
            }
        }
        (Method::Post, ["v1", "want"]) => want(s, &body),
        (Method::Post, ["v1", "jobs", "claim"]) => claim_request(s, &body),
        (Method::Get, ["v1", "jobs", id, "source"]) => {
            match source(s, id.parse().unwrap_or(0), &helper_name) {
                Ok(file) => {
                    let _ = r.respond(Response::from_file(file));
                    return;
                }
                Err((code, e)) => json(code, serde_json::json!({ "error": e })),
            }
        }
        (Method::Post, ["v1", "jobs", id, "renew"]) => renew(s, id.parse().unwrap_or(0), &helper_name),
        (Method::Post, ["v1", "jobs", id, "done"]) => done(s, id.parse().unwrap_or(0), &helper_name, &body),
        (Method::Post, ["v1", "jobs", id, "fail"]) => fail(s, id.parse().unwrap_or(0), &helper_name, &String::from_utf8_lossy(&body)),
        _ => json(404, serde_json::json!({ "error": "no such page" })),
    };
    let _ = r.respond(response);
}

/// A path inside the library, refusing anything that would step outside it.
fn resolve(s: &Server, rel: &str) -> Result<PathBuf, (u16, String)> {
    let rel = rel.trim_start_matches(['/', '\\']);
    if rel.split(['/', '\\']).any(|p| p == ".." || p.contains(':')) {
        return Err((400, "bad path".into()));
    }
    Ok(s.library.join(rel))
}

fn is_raw(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Where the working copy of a raw is kept: named after the file's path, size and date, so an
/// edited or replaced raw gets a new copy.
fn cache_key(rel: &str, meta: &std::fs::Metadata) -> String {
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{}|{}|{}|{}", workcopy::version(), rel.replace('\\', "/"), meta.len(), modified).bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn cache_path(s: &Server, key: &str) -> PathBuf {
    s.cache.join(&key[..2]).join(format!("{key}.dvwc"))
}

fn list(s: &Server, dir: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let folder = match resolve(s, dir) {
        Ok(f) => f,
        Err((c, e)) => return json(c, serde_json::json!({ "error": e })),
    };
    let Ok(entries) = std::fs::read_dir(&folder) else { return json(404, serde_json::json!({ "error": "no such folder" })) };
    let (mut dirs, mut raws) = (Vec::new(), Vec::new());
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('@') || name.starts_with('#') {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            dirs.push(serde_json::json!(name));
        } else if is_raw(&e.path()) {
            let rel = format!("{}/{}", dir.trim_matches(['/', '\\']), name).trim_start_matches('/').to_string();
            let ready = cache_path(s, &cache_key(&rel, &meta)).exists();
            raws.push(serde_json::json!({ "name": name, "bytes": meta.len(), "ready": ready }));
        }
    }
    dirs.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    raws.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    json(200, serde_json::json!({ "dir": dir, "dirs": dirs, "raws": raws }))
}

/// The working copy if it is made, else queued for the phone (ahead of everything else).
fn copy(s: &Server, rel: &str) -> Result<Option<std::fs::File>, (u16, String)> {
    let path = resolve(s, rel)?;
    let meta = std::fs::metadata(&path).map_err(|_| (404, "no such photo".to_string()))?;
    if !is_raw(&path) {
        return Err((400, "not a raw".into()));
    }
    let key = cache_key(rel, &meta);
    if let Ok(f) = std::fs::File::open(cache_path(s, &key)) {
        return Ok(Some(f));
    }
    let mut q = s.queue.lock().unwrap();
    if let Some(e) = q.failed.get(&key) {
        return Err((500, format!("could not make it: {e}")));
    }
    enqueue(&mut q, rel, key, meta.len(), true);
    Ok(None)
}

fn enqueue(q: &mut Queue, rel: &str, key: String, bytes: u64, urgent: bool) {
    if let Some(j) = q.jobs.iter_mut().find(|j| j.key == key) {
        j.urgent |= urgent;
        return;
    }
    let id = q.next_id;
    q.next_id += 1;
    q.jobs.push(Job { id, rel: rel.trim_start_matches(['/', '\\']).to_string(), key, bytes, urgent, held: None, tries: 0, queued: Instant::now() });
}

/// The phone asks for working copies ahead of time (for example, a whole folder).
fn want(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return json(400, serde_json::json!({ "error": "expected {\"paths\": [...]}" })) };
    let (mut queued, mut ready, mut bad) = (0, 0, 0);
    for rel in v["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
        let Ok(path) = resolve(s, rel) else {
            bad += 1;
            continue;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            bad += 1;
            continue;
        };
        if !is_raw(&path) {
            bad += 1;
            continue;
        }
        let key = cache_key(rel, &meta);
        if cache_path(s, &key).exists() {
            ready += 1;
            continue;
        }
        let mut q = s.queue.lock().unwrap();
        if !q.failed.contains_key(&key) {
            enqueue(&mut q, rel, key, meta.len(), false);
            queued += 1;
        }
    }
    json(200, serde_json::json!({ "queued": queued, "ready": ready, "not_found": bad }))
}

/// Give the next job to `who`: the phone's first, then the oldest. Jobs whose holder has been
/// quiet for two minutes go back on the queue.
fn claim(s: &Server, who: &str) -> Option<(u64, String, u64)> {
    let mut q = s.queue.lock().unwrap();
    let mut dropped = Vec::new();
    for j in q.jobs.iter_mut() {
        if let Some((holder, at)) = &j.held {
            if at.elapsed() > LEASE {
                eprintln!("{} went quiet on {}; back on the queue", holder, j.rel);
                j.held = None;
                j.tries += 1;
                if j.tries >= MAX_TRIES {
                    dropped.push(j.key.clone());
                }
            }
        }
    }
    for key in dropped {
        q.jobs.retain(|j| j.key != key);
        q.failed.insert(key, "every computer that tried it stopped answering".into());
    }
    let pick = q.jobs.iter().enumerate().filter(|(_, j)| j.held.is_none()).min_by_key(|(_, j)| (!j.urgent, j.queued)).map(|(i, _)| i)?;
    let j = &mut q.jobs[pick];
    j.held = Some((who.to_string(), Instant::now()));
    Some((j.id, j.rel.clone(), j.bytes))
}

fn claim_request(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let who = v["helper"].as_str().unwrap_or("").to_string();
    if who.is_empty() || who == SELF {
        return json(400, serde_json::json!({ "error": "helper needs a name" }));
    }
    if v["version"].as_str() != Some(workcopy::version().as_str()) {
        return json(409, serde_json::json!({ "error": format!("this server makes working copies {}; update Develop to help", workcopy::version()) }));
    }
    {
        let mut q = s.queue.lock().unwrap();
        let h = q.helpers.entry(who.clone()).or_default();
        h.speed = v["speed"].as_f64().unwrap_or(0.0) as f32;
        h.last_seen = Some(Instant::now());
    }
    match claim(s, &who) {
        Some((id, rel, bytes)) => json(200, serde_json::json!({ "id": id, "path": rel, "bytes": bytes, "lease_seconds": LEASE.as_secs() })),
        None => Response::from_data(Vec::new()).with_status_code(204),
    }
}

fn held_by(q: &Queue, id: u64, who: &str) -> Option<usize> {
    q.jobs.iter().position(|j| j.id == id && j.held.as_ref().is_some_and(|(h, _)| h == who))
}

fn source(s: &Server, id: u64, who: &str) -> Result<std::fs::File, (u16, String)> {
    let rel = {
        let q = s.queue.lock().unwrap();
        let i = held_by(&q, id, who).ok_or((404, "not your job".to_string()))?;
        q.jobs[i].rel.clone()
    };
    std::fs::File::open(resolve(s, &rel)?).map_err(|e| (404, e.to_string()))
}

fn renew(s: &Server, id: u64, who: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut q = s.queue.lock().unwrap();
    if let Some(h) = q.helpers.get_mut(who) {
        h.last_seen = Some(Instant::now());
    }
    match held_by(&q, id, who) {
        Some(i) => {
            q.jobs[i].held = Some((who.to_string(), Instant::now()));
            json(200, serde_json::json!({ "ok": true }))
        }
        None => json(404, serde_json::json!({ "error": "not your job any more" })),
    }
}

/// A helper sent its picture back: compress it and keep it.
fn done(s: &Server, id: u64, who: &str, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let (key, rel, queued) = {
        let q = s.queue.lock().unwrap();
        let Some(j) = q.jobs.iter().find(|j| j.id == id) else { return json(404, serde_json::json!({ "error": "no such job (made already?)" })) };
        (j.key.clone(), j.rel.clone(), j.queued)
    };
    let prepared = match workcopy::from_upload(body) {
        Ok(p) => p,
        Err(e) => return json(400, serde_json::json!({ "error": e })),
    };
    match store(s, &key, &prepared) {
        Ok(size) => {
            let mut q = s.queue.lock().unwrap();
            q.jobs.retain(|j| j.id != id);
            q.made += 1;
            let h = q.helpers.entry(who.to_string()).or_default();
            h.made += 1;
            h.seconds += queued.elapsed().as_secs_f32();
            h.last_seen = Some(Instant::now());
            println!("{who} made {rel} ({:.2} MB)", size as f64 / 1e6);
            json(200, serde_json::json!({ "ok": true, "bytes": size }))
        }
        Err(e) => json(500, serde_json::json!({ "error": e })),
    }
}

fn store(s: &Server, key: &str, prepared: &workcopy::Prepared) -> Result<u64, String> {
    let bytes = workcopy::encode(prepared)?;
    let path = cache_path(s, key);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let temp = path.with_extension("part");
    std::fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &path).map_err(|e| e.to_string())?;
    Ok(bytes.len() as u64)
}

fn fail(s: &Server, id: u64, who: &str, why: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut q = s.queue.lock().unwrap();
    let Some(i) = held_by(&q, id, who) else { return json(404, serde_json::json!({ "error": "not your job" })) };
    eprintln!("{who} could not make {}: {why}", q.jobs[i].rel);
    q.jobs[i].held = None;
    q.jobs[i].tries += 1;
    if q.jobs[i].tries >= MAX_TRIES {
        let j = q.jobs.remove(i);
        q.failed.insert(j.key, why.to_string());
    }
    json(200, serde_json::json!({ "ok": true }))
}

fn status(s: &Server) -> Response<std::io::Cursor<Vec<u8>>> {
    let q = s.queue.lock().unwrap();
    let helpers: Vec<_> = q
        .helpers
        .iter()
        .map(|(name, h)| serde_json::json!({ "name": name, "speed_test_seconds": h.speed, "made": h.made, "average_wait_seconds": if h.made > 0 { h.seconds / h.made as f32 } else { 0.0 }, "last_seen_seconds_ago": h.last_seen.map(|t| t.elapsed().as_secs()) }))
        .collect();
    let working: Vec<_> = q.jobs.iter().filter_map(|j| j.held.as_ref().map(|(h, _)| serde_json::json!({ "path": j.rel, "by": h }))).collect();
    json(200, serde_json::json!({
        "waiting": q.jobs.iter().filter(|j| j.held.is_none()).count(),
        "waiting_for_phone": q.jobs.iter().filter(|j| j.held.is_none() && j.urgent).count(),
        "working": working,
        "made": q.made,
        "failed": q.failed.len(),
        "helpers": helpers,
    }))
}

// ---- the server's own work ---------------------------------------------------------------

/// Make working copies on this machine, but only while its processor is otherwise idle: other
/// programs on a home file server (backups, media, cameras) come first.
fn self_worker(s: &Server, idle_below: f32) {
    loop {
        let busy = others_busy();
        if busy.is_some_and(|b| b >= idle_below) {
            std::thread::sleep(Duration::from_secs(5));
            continue;
        }
        let Some((id, rel, _)) = claim(s, SELF) else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let started = Instant::now();
        let result = resolve(s, &rel).map_err(|e| e.1).and_then(|p| workcopy::prepare(&p, None));
        let key = s.queue.lock().unwrap().jobs.iter().find(|j| j.id == id).map(|j| j.key.clone());
        match (result, key) {
            (Ok(p), Some(key)) => match store(s, &key, &p) {
                Ok(size) => {
                    let mut q = s.queue.lock().unwrap();
                    q.jobs.retain(|j| j.id != id);
                    q.made += 1;
                    let h = q.helpers.entry(SELF.into()).or_default();
                    h.made += 1;
                    h.seconds += started.elapsed().as_secs_f32();
                    h.last_seen = Some(Instant::now());
                    println!("server made {rel} ({:.2} MB) in {:.1} s", size as f64 / 1e6, started.elapsed().as_secs_f32());
                }
                Err(e) => {
                    fail(s, id, SELF, &e);
                }
            },
            (Err(e), Some(_)) => {
                fail(s, id, SELF, &e);
            }
            // A helper finished it first.
            (_, None) => {}
        }
    }
}

/// How busy the processor is, in percent over the last second. None where this can't be told
/// (only Linux is measured; elsewhere the server always helps).
fn others_busy() -> Option<f32> {
    fn sample() -> Option<(u64, u64)> {
        let text = std::fs::read_to_string("/proc/stat").ok()?;
        let line = text.lines().next()?;
        let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        let idle = v.get(3)? + v.get(4).unwrap_or(&0);
        Some((v.iter().sum(), idle))
    }
    let (t0, i0) = sample()?;
    std::thread::sleep(Duration::from_secs(1));
    let (t1, i1) = sample()?;
    let total = (t1 - t0).max(1) as f32;
    Some(100.0 * (1.0 - (i1 - i0) as f32 / total))
}
