//! Desktop helper: a computer that shares the photo library makes working copies for the file
//! server, so the phone gets them sooner than the server alone could make them.
//!
//! The helper finds the server on the home network by itself, proves it shares the library with
//! the key the server keeps in the library folder, takes one job at a time, renews its hold on
//! the job every 30 seconds (the server gives the job to someone else after 2 minutes without
//! word), decodes the raw on this computer and sends the picture back losslessly. The server
//! compresses it, so every working copy goes through the same encoder.

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::workcopy;

/// Where servers answer "is there a Develop server here?" on the home network.
pub const DISCOVERY_PORT: u16 = 8741;
pub const DISCOVERY_ASK: &[u8] = b"DEVELOP-SERVER?";
/// How long the server keeps a job for a helper that has gone quiet.
pub const LEASE: Duration = Duration::from_secs(120);
/// How often a helper tells the server it is still on the job.
pub const RENEW: Duration = Duration::from_secs(30);
/// Bytes of a photo read to show the server this computer can read the library.
pub const PROOF_BYTES: u64 = 65536;

/// The answer to the server's check: a fingerprint of `len` bytes at `offset` of one of the
/// library's photos, mixed with the server's one-time `nonce`.
pub fn proof(nonce: &str, bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(nonce.as_bytes());
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The last few folder names of each library folder (for example "2025/June"): the server
/// looks for these in its library, to pick a photo for its check.
pub fn folder_tails(folders: &[PathBuf]) -> Vec<String> {
    folders
        .iter()
        .map(|f| {
            let names: Vec<String> = f.components().filter_map(|c| match c {
                std::path::Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                _ => None,
            }).collect();
            names[names.len().saturating_sub(4)..].join("/")
        })
        .filter(|t| !t.is_empty())
        .collect()
}

/// Ask the home network for Develop servers. Returns their addresses.
pub fn discover(wait: Duration) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return found };
    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
    let started = Instant::now();
    let mut buf = [0u8; 1024];
    while started.elapsed() < wait && found.is_empty() {
        let _ = socket.send_to(DISCOVERY_ASK, ("255.255.255.255", DISCOVERY_PORT));
        let _ = socket.send_to(DISCOVERY_ASK, ("127.0.0.1", DISCOVERY_PORT));
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else { continue };
            if v["app"].as_str() == Some("develop-server") {
                let url = format!("http://{}:{}", from.ip(), v["port"].as_u64().unwrap_or(8740));
                if !found.contains(&url) {
                    found.push(url);
                }
            }
        }
    }
    found
}

/// A server this computer may help: its address, the key it gave, and where its library is
/// on this computer.
#[derive(Clone, Debug)]
pub struct Joined {
    pub server: String,
    pub key: String,
    pub library: PathBuf,
    pub library_id: String,
}

/// Offer to help `server`. It checks that this computer can read its library (by asking for a
/// fingerprint of part of one photo in one of `folders`) and gives a key.
pub fn join(server: &str, folders: &[PathBuf], name: &str) -> Result<Joined, String> {
    let agent = agent();
    let ask = serde_json::json!({ "helper": name, "version": workcopy::version(), "folders": folder_tails(folders) });
    let mut r = agent.post(format!("{server}/v1/helpers/join")).send(serde_json::to_vec(&ask).unwrap_or_default()).map_err(|e| e.to_string())?;
    let body = r.body_mut().read_to_vec().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(v["error"].as_str().unwrap_or("refused").to_string());
    }
    let rel = v["path"].as_str().ok_or("no photo named")?;
    let (size, offset, len) = (v["size"].as_u64().unwrap_or(0), v["offset"].as_u64().unwrap_or(0), v["len"].as_u64().unwrap_or(PROOF_BYTES));
    // The library's top folder on this computer: the folder above one of ours that holds the photo.
    let mut library = None;
    'find: for f in folders {
        let mut dir: Option<&Path> = Some(f);
        for _ in 0..6 {
            let Some(d) = dir else { break };
            let candidate = d.join(rel);
            if std::fs::metadata(&candidate).is_ok_and(|m| m.len() == size) {
                library = Some((d.to_path_buf(), candidate));
                break 'find;
            }
            dir = d.parent();
        }
    }
    let (library, file) = library.ok_or("this computer's library folders are not in the server's library")?;
    let mut bytes = vec![0u8; len as usize];
    {
        use std::io::{Read, Seek};
        let mut f = std::fs::File::open(&file).map_err(|e| e.to_string())?;
        f.seek(std::io::SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        f.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    }
    let answer = serde_json::json!({ "id": v["id"], "answer": proof(v["nonce"].as_str().unwrap_or(""), &bytes) });
    let mut r = agent.post(format!("{server}/v1/helpers/prove")).send(serde_json::to_vec(&answer).unwrap_or_default()).map_err(|e| e.to_string())?;
    let body = r.body_mut().read_to_vec().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(v["error"].as_str().unwrap_or("refused").to_string());
    }
    Ok(Joined { server: server.to_string(), key: v["helper_key"].as_str().ok_or("no key")?.to_string(), library, library_id: v["library_id"].as_str().unwrap_or("").to_string() })
}

/// Find a Develop server on the home network that looks after the library these folders are
/// in, and join it.
pub fn find_and_join(folders: &[PathBuf], name: &str) -> Result<Joined, String> {
    let servers = discover(Duration::from_secs(5));
    if servers.is_empty() {
        return Err("no Develop server on the network".into());
    }
    let mut last = String::new();
    for server in servers {
        match join(&server, folders, name) {
            Ok(j) => return Ok(j),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The edits made on the phone since `since` (seconds since 1970), each with its photo's path
/// in the library and the server's time now (the next `since`).
pub fn phone_edits_since(j: &Joined, since: u64) -> Result<(u64, Vec<(String, Vec<u8>)>), String> {
    let agent = agent();
    let mut r = agent.get(format!("{}/v1/edits/changed?since={since}", j.server)).header("X-Develop-Key", &j.key).call().map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(format!("server said {}", r.status()));
    }
    let v: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let now = v["now"].as_u64().unwrap_or(since);
    let mut out = Vec::new();
    for e in v["edits"].as_array().into_iter().flatten() {
        let Some(rel) = e["photo"].as_str() else { continue };
        let url = format!("{}/v1/edits?path={}", j.server, percent_encode(rel));
        let Ok(mut r) = agent.get(url).header("X-Develop-Key", &j.key).call() else { continue };
        if r.status().as_u16() == 200 {
            if let Ok(bytes) = r.body_mut().read_to_vec() {
                out.push((rel.to_string(), bytes));
            }
        }
    }
    Ok((now, out))
}

fn percent_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// How fast this computer makes a working copy, in seconds: a short test of the heaviest step
/// (resizing a 24-megapixel picture), run once and kept by the caller. Lower is faster.
pub fn rate() -> f32 {
    let (w, h) = (6000u32, 4000u32);
    let data: Vec<f32> = (0..w * h * 3).map(|i| (i.wrapping_mul(2654435761u32) >> 16) as f32 / 65536.0).collect();
    let buf = image::ImageBuffer::<image::Rgb<f32>, _>::from_raw(w, h, data).expect("size");
    let started = Instant::now();
    let small = image::imageops::resize(&buf, 2048, 1365, image::imageops::FilterType::Lanczos3);
    std::hint::black_box(small);
    started.elapsed().as_secs_f32()
}

/// What the app tells the helper while it runs.
#[derive(Clone, Default)]
pub struct Controls {
    /// Set while the user is working (dragging a slider, exporting): the helper finishes the job
    /// it has and takes no new one until this clears.
    pub busy: Arc<AtomicBool>,
    /// Set to end the helper.
    pub stop: Arc<AtomicBool>,
}

pub struct Settings {
    /// The library folder as this computer sees it (to read raws directly when it can).
    pub library: PathBuf,
    pub server: String,
    pub key: String,
    /// This computer's name, shown on the server's status page.
    pub name: String,
    /// From `rate`.
    pub speed: f32,
    /// Where downloaded raws are kept while they are worked on.
    pub temp: PathBuf,
    /// Makes the pictures (on the GPU where that is faster).
    pub maker: workcopy::Maker,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Take and make jobs until `controls.stop` is set. `log` hears about each job.
pub fn run(settings: &Settings, controls: &Controls, log: &dyn Fn(String)) {
    let agent = agent();
    let mut quiet = Duration::from_secs(2);
    while !controls.stop.load(Ordering::Relaxed) {
        if controls.busy.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        match work_one(&agent, settings) {
            Ok(Some(msg)) => {
                log(msg);
                quiet = Duration::from_secs(2);
            }
            Ok(None) => {
                std::thread::sleep(quiet);
                quiet = (quiet * 2).min(Duration::from_secs(15));
            }
            Err(e) => {
                log(format!("helper: {e}"));
                std::thread::sleep(Duration::from_secs(15));
            }
        }
    }
}

/// Take one job and make it. Ok(None) when there is no work.
pub fn work_one(agent: &ureq::Agent, s: &Settings) -> Result<Option<String>, String> {
    let ask = serde_json::json!({ "helper": s.name, "version": workcopy::version(), "speed": s.speed });
    let mut r = agent
        .post(format!("{}/v1/jobs/claim", s.server))
        .header("X-Develop-Key", &s.key)
        .send(serde_json::to_vec(&ask).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    match r.status().as_u16() {
        200 => {}
        204 => return Ok(None),
        code => return Err(format!("server said {code}: {}", r.body_mut().read_to_string().unwrap_or_default())),
    }
    let job: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let id = job["id"].as_u64().ok_or("job without id")?;
    let rel = job["path"].as_str().ok_or("job without path")?.to_string();
    let size = job["bytes"].as_u64();
    let started = Instant::now();

    // Tell the server every 30 seconds that the job is still being worked on.
    let done = Arc::new(AtomicBool::new(false));
    let renewer = {
        let (agent, done, url, key, name) = (agent.clone(), done.clone(), format!("{}/v1/jobs/{id}/renew", s.server), s.key.clone(), s.name.clone());
        std::thread::spawn(move || {
            let mut last = Instant::now();
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                if last.elapsed() >= RENEW {
                    let _ = agent.post(&url).header("X-Develop-Key", &key).header("X-Develop-Helper", &name).send(&[][..]);
                    last = Instant::now();
                }
            }
        })
    };
    let result = make(agent, s, id, &rel, size);
    done.store(true, Ordering::Relaxed);
    let _ = renewer.join();

    match result {
        Ok((upload, read_local)) => {
            let mut r = agent
                .post(format!("{}/v1/jobs/{id}/done", s.server))
                .header("X-Develop-Key", &s.key)
                .header("X-Develop-Helper", &s.name)
                .send(&upload[..])
                .map_err(|e| e.to_string())?;
            if r.status().as_u16() != 200 {
                return Err(format!("server refused {rel}: {}", r.body_mut().read_to_string().unwrap_or_default()));
            }
            Ok(Some(format!("made {rel} in {:.1} s ({})", started.elapsed().as_secs_f32(), if read_local { "read from the library" } else { "downloaded" })))
        }
        Err(e) => {
            let _ = agent.post(format!("{}/v1/jobs/{id}/fail", s.server)).header("X-Develop-Key", &s.key).header("X-Develop-Helper", &s.name).send(e.as_bytes());
            Err(format!("{rel}: {e}"))
        }
    }
}

/// Decode the job's raw: from the library folder when this computer sees the same file, else
/// downloaded from the server.
fn make(agent: &ureq::Agent, s: &Settings, id: u64, rel: &str, size: Option<u64>) -> Result<(Vec<u8>, bool), String> {
    let local = s.library.join(rel);
    let same = !rel.split(['/', '\\']).any(|p| p == "..") && std::fs::metadata(&local).ok().map(|m| m.len()) == size && size.is_some();
    if same {
        let prepared = s.maker.prepare(&local)?;
        return Ok((workcopy::to_upload(&prepared)?, true));
    }
    let mut r = agent
        .get(format!("{}/v1/jobs/{id}/source", s.server))
        .header("X-Develop-Key", &s.key)
        .header("X-Develop-Helper", &s.name)
        .call()
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(format!("could not download the raw ({})", r.status()));
    }
    let bytes = r.body_mut().with_config().limit(1 << 30).read_to_vec().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&s.temp).map_err(|e| e.to_string())?;
    let ext = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("raw");
    let temp = s.temp.join(format!("job-{id}.{ext}"));
    std::fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
    let prepared = s.maker.prepare(&temp);
    let _ = std::fs::remove_file(&temp);
    Ok((workcopy::to_upload(&prepared?)?, false))
}
