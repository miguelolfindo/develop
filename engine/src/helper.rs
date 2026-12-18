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
/// The file in the library folder that says which server it belongs to, and its helper key.
pub const LIBRARY_FILE: &str = ".develop/server.json";
/// How long the server keeps a job for a helper that has gone quiet.
pub const LEASE: Duration = Duration::from_secs(120);
/// How often a helper tells the server it is still on the job.
pub const RENEW: Duration = Duration::from_secs(30);

/// The server identity and helper key kept in the library folder.
#[derive(Clone, Debug)]
pub struct LibraryKey {
    pub id: String,
    pub key: String,
}

/// Read the key from the library folder; None when no server looks after this library.
pub fn library_key(library: &Path) -> Option<LibraryKey> {
    library_key_file(&library.join(LIBRARY_FILE))
}

/// Read a key file.
pub fn library_key_file(file: &Path) -> Option<LibraryKey> {
    let text = std::fs::read_to_string(file).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(LibraryKey { id: v["id"].as_str()?.to_string(), key: v["helper_key"].as_str()?.to_string() })
}

/// Ask the home network for the server that looks after `library_id`. Returns its address.
pub fn discover(library_id: &str, wait: Duration) -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_broadcast(true).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(300))).ok()?;
    let started = Instant::now();
    let mut buf = [0u8; 1024];
    while started.elapsed() < wait {
        let _ = socket.send_to(DISCOVERY_ASK, ("255.255.255.255", DISCOVERY_PORT));
        let _ = socket.send_to(DISCOVERY_ASK, ("127.0.0.1", DISCOVERY_PORT));
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else { continue };
            if v["library_id"].as_str() == Some(library_id) {
                let port = v["port"].as_u64().unwrap_or(8740);
                return Some(format!("http://{}:{}", from.ip(), port));
            }
        }
    }
    None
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
