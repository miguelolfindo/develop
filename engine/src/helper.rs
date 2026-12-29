//! Desktop helper: a computer that shares the photo library makes working copies for the file
//! server, so the phone gets them sooner than the server alone could make them.
//!
//! The helper finds the server on the home network by itself and tells it which folders are in
//! Develop's library on this computer, with a few of their photos; the server finds the same
//! folders in its own library and checks this computer can read them (a fingerprint of part of
//! one photo), then gives a key. The helper takes one job at a time, renews its hold on
//! the job every 30 seconds (the server gives the job to someone else after 2 minutes without
//! word), decodes the raw on this computer, compresses the picture and sends the working copy
//! back. (A server from 0.6.7 or before compresses it itself: it gets the picture losslessly.)

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::workcopy;

/// Where servers answer "is there a Develop server here?" on the home network.
pub const DISCOVERY_PORT: u16 = crate::find_server::ASK_PORT;
/// What a server run by Develop on a computer says about itself, in its data folder: its port and
/// its library's name.
pub const RUNNING: &str = "running.json";
pub const DISCOVERY_ASK: &[u8] = crate::find_server::ASK;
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

/// What the server is told about one of this computer's library folders: its last few folder
/// names (for example "Photos/2025"; on Windows a network share's name counts) and a few of its
/// photos (path inside the folder and size), by which the server finds the same folder: raws, or
/// finished pictures where there are none.
pub fn describe_folder(folder: &Path) -> Option<serde_json::Value> {
    let text = folder.to_string_lossy();
    let names: Vec<&str> = text.split(['/', '\\']).filter(|n| !n.is_empty() && !n.contains(':') && *n != "?" && *n != "." && *n != "UNC").collect();
    let tail = names[names.len().saturating_sub(4)..].join("/");
    let mut samples = Vec::new();
    find_samples(folder, folder, 0, &crate::files::is_raw, &mut samples);
    if samples.is_empty() {
        find_samples(folder, folder, 0, &crate::files::is_supported, &mut samples);
    }
    if samples.is_empty() {
        return None;
    }
    Some(serde_json::json!({ "tail": tail, "samples": samples }))
}

fn find_samples(root: &Path, dir: &Path, depth: u32, fits: &dyn Fn(&Path) -> bool, out: &mut Vec<serde_json::Value>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        if out.len() >= 3 {
            return;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(['.', '@', '#']) {
            continue;
        }
        let Ok(m) = e.metadata() else { continue };
        let path = e.path();
        if m.is_dir() {
            subdirs.push(path);
        } else if m.len() > PROOF_BYTES * 2 && fits(&path) {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.push(serde_json::json!({ "path": rel.join("/"), "size": m.len() }));
            }
        }
    }
    if depth < 3 {
        for d in subdirs {
            if out.len() >= 3 {
                return;
            }
            find_samples(root, &d, depth + 1, fits, out);
        }
    }
}

/// Ask the home network for Develop servers. Returns their addresses.
pub fn discover(wait: Duration) -> Vec<String> {
    // DEVELOP_DISCOVERY_PORT: for a server started with another --discovery-port.
    let port = std::env::var("DEVELOP_DISCOVERY_PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(DISCOVERY_PORT);
    let mut found = Vec::new();
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return found };
    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
    let started = Instant::now();
    let mut buf = [0u8; 1024];
    while started.elapsed() < wait && found.is_empty() {
        let _ = socket.send_to(DISCOVERY_ASK, ("255.255.255.255", port));
        let _ = socket.send_to(DISCOVERY_ASK, ("127.0.0.1", port));
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
            let answer = crate::find_server::NetworkAnswer { from: from.ip().to_string(), bytes: buf[..n].to_vec() };
            if let Some(s) = crate::find_server::read_answer(&answer) {
                if !found.contains(&s.address) {
                    found.push(s.address);
                }
            }
        }
    }
    found
}

/// A server this computer may help: its address, the key it gave, and which of its library
/// folders are which folders on this computer.
#[derive(Clone, Debug)]
pub struct Joined {
    pub server: String,
    pub key: String,
    /// (folder in the server's library, the same folder on this computer)
    pub folders: Vec<(String, PathBuf)>,
    pub library_id: String,
}

/// Offer to help `server`. It finds this computer's library `folders` in its own library and
/// checks this computer can read them (a fingerprint of part of one photo), then gives a key.
pub fn join(server: &str, folders: &[PathBuf], name: &str) -> Result<Joined, String> {
    let agent = agent();
    let described: Vec<(usize, serde_json::Value)> = folders.iter().enumerate().filter_map(|(i, f)| describe_folder(f).map(|d| (i, d))).collect();
    if described.is_empty() {
        return Err("no photos in this computer's library folders".into());
    }
    let ask = serde_json::json!({ "helper": name, "version": workcopy::version(), "folders": described.iter().map(|d| &d.1).collect::<Vec<_>>() });
    let mut r = agent.post(format!("{server}/v1/helpers/join")).send(serde_json::to_vec(&ask).unwrap_or_default()).map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(v["error"].as_str().unwrap_or("refused").to_string());
    }
    // The server asks about one photo in one of the folders it found.
    let which = v["folder"].as_u64().unwrap_or(0) as usize;
    let local_folder = described.get(which).map(|d| &folders[d.0]).ok_or("server named an unknown folder")?;
    let rel = v["sample"].as_str().ok_or("no photo named")?;
    if rel.split('/').any(|p| p == ".." || p.is_empty()) {
        return Err("bad photo path".into());
    }
    let (offset, len) = (v["offset"].as_u64().unwrap_or(0), v["len"].as_u64().unwrap_or(PROOF_BYTES).min(PROOF_BYTES * 4));
    let mut bytes = vec![0u8; len as usize];
    {
        use std::io::{Read, Seek};
        let mut f = std::fs::File::open(local_folder.join(rel)).map_err(|e| e.to_string())?;
        f.seek(std::io::SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        f.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    }
    let answer = serde_json::json!({ "id": v["id"], "answer": proof(v["nonce"].as_str().unwrap_or(""), &bytes) });
    let mut r = agent.post(format!("{server}/v1/helpers/prove")).send(serde_json::to_vec(&answer).unwrap_or_default()).map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(v["error"].as_str().unwrap_or("refused").to_string());
    }
    let mut matched = Vec::new();
    for m in v["folders"].as_array().into_iter().flatten() {
        if let (Some(i), Some(there)) = (m["folder"].as_u64(), m["server"].as_str()) {
            if let Some(d) = described.get(i as usize) {
                matched.push((there.to_string(), folders[d.0].clone()));
            }
        }
    }
    Ok(Joined { server: server.to_string(), key: v["helper_key"].as_str().ok_or("no key")?.to_string(), folders: matched, library_id: v["library_id"].as_str().unwrap_or("").to_string() })
}

/// Find a Develop server on the home network that looks after the library these folders are
/// in, and join it.
pub fn find_and_join(folders: &[PathBuf], name: &str) -> Result<Joined, String> {
    find_and_join_but(folders, name, &|| None)
}

/// The library a server looks after, by its name (`library_id`).
pub fn library_of(server: &str) -> Option<String> {
    let mut r = agent().get(format!("{server}/v1/hello")).call().ok()?;
    let v: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().ok()?).ok()?;
    v["library_id"].as_str().map(str::to_owned)
}

/// The same, leaving out the server of the library `not` names (the one on this computer itself;
/// asked when a server has answered, as one that has only just been turned on gets its name then).
pub fn find_and_join_but(folders: &[PathBuf], name: &str, not: &dyn Fn() -> Option<String>) -> Result<Joined, String> {
    // DEVELOP_SERVER (an address such as http://192.168.1.20:8740) uses that server only: for
    // networks where it can't be found by itself, and for tests that must not reach another.
    let servers = match std::env::var("DEVELOP_SERVER").ok().filter(|s| !s.trim().is_empty()) {
        Some(one) => vec![one.trim().trim_end_matches('/').to_string()],
        None => discover(Duration::from_secs(5)),
    };
    if servers.is_empty() {
        return Err("no Develop server on the network".into());
    }
    let mut last = String::from("no Develop server on the network");
    for server in servers {
        let not = not();
        if not.is_some() && library_of(&server) == not {
            continue;
        }
        match join(&server, folders, name) {
            Ok(j) => return Ok(j),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The edits made on the phone since `since` (seconds since 1970), each with its photo's path
/// in the library and the server's time now (the next `since`).
/// The picture that fills a removed place of `photo` (on this computer), when the server has it: one
/// a phone sent, for one.
pub fn fill(j: &Joined, photo: &Path, name: &str) -> Option<Vec<u8>> {
    let url = format!("{}/v1/fill?path={}&name={}", j.server, percent_encode(&server_path(j, photo)?), percent_encode(name));
    let mut r = agent().get(url).header("X-Develop-Key", &j.key).config().timeout_global(Some(Duration::from_secs(30))).build().call().ok()?;
    (r.status().as_u16() == 200).then(|| r.body_mut().with_config().limit(crate::remove::MOST_BYTES as u64).read_to_vec().ok()).flatten()
}

/// An edit made on a phone, as the server keeps it: the photo (its path on the server), the edit
/// file (`.dvlp`), which phone, and when it was saved there.
pub struct PhoneEdit {
    pub photo: String,
    pub text: String,
    pub by: String,
    pub saved: u64,
}

pub fn phone_edits_since(j: &Joined, since: u64) -> Result<(u64, Vec<PhoneEdit>), String> {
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
            if let Ok(text) = r.body_mut().read_to_string() {
                // Edits from phone builds before the shared format (JSON) are not edit files.
                if crate::dvlp::is_edit_file(&text) {
                    out.push(PhoneEdit { photo: rel.to_string(), text, by: e["by"].as_str().unwrap_or("a phone").to_owned(), saved: e["saved"].as_u64().unwrap_or(0) });
                }
            }
        }
    }
    Ok((now, out))
}

/// A page of the server's list of the library (see develop-core's list_file.rs): what changed
/// since `since`. None when the server is too old to have it.
pub fn library_page(j: &Joined, since: &str) -> Result<Option<crate::list_file::Page>, String> {
    let mut r = agent().get(format!("{}/v1/library?words=1&since={}", j.server, percent_encode(since))).header("X-Develop-Key", &j.key).call().map_err(|e| e.to_string())?;
    match r.status().as_u16() {
        200 => {}
        404 => return Ok(None),
        code => return Err(format!("server said {code}")),
    }
    let text = r.body_mut().with_config().limit(256 * 1024 * 1024).read_to_string().map_err(|e| e.to_string())?;
    crate::list_file::Page::read(&text).map(Some).ok_or("the server's list was cut off".into())
}

/// Tell the server what changed in the library, and what was read here (see the server's
/// search.rs).
pub fn library_tell(j: &Joined, news: &serde_json::Value) -> Result<(), String> {
    let r = agent().post(format!("{}/v1/library", j.server)).header("X-Develop-Key", &j.key).send(news.to_string().as_bytes()).map_err(|e| e.to_string())?;
    if r.status().as_u16() == 200 { Ok(()) } else { Err(format!("server said {}", r.status())) }
}

/// The photos the server has no automatic keywords of yet, from this path on (see the server's
/// auto_words.rs). None when it is too old to have them.
pub fn words_asked(j: &Joined, after: &str) -> Result<Option<serde_json::Value>, String> {
    let mut r = agent().get(format!("{}/v1/words?after={}", j.server, percent_encode(after))).header("X-Develop-Key", &j.key).call().map_err(|e| e.to_string())?;
    match r.status().as_u16() {
        200 => serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map(Some).map_err(|e| e.to_string()),
        404 => Ok(None),
        code => Err(format!("server said {code}")),
    }
}

/// The photos the server can't open itself and asks a picture of (`photos`, at most `side` across),
/// after a path. None: an older server.
pub fn pictures_asked(j: &Joined, computer: &str, after: &str) -> Result<Option<serde_json::Value>, String> {
    let mut r = agent().get(format!("{}/v1/pictures?after={}", j.server, percent_encode(after))).header("X-Develop-Key", &j.key).header("X-Develop-Helper", percent_encode(computer)).call().map_err(|e| e.to_string())?;
    match r.status().as_u16() {
        200 => serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map(Some).map_err(|e| e.to_string()),
        404 => Ok(None),
        code => Err(format!("server said {code}")),
    }
}

/// Send the server a picture (JPEG) of one of them, or none when it can't be made. An answer other
/// than yes (the photo has changed, say) is no error: it is asked for again.
pub fn picture_tell(j: &Joined, path: &str, size: u64, changed: u64, picture: &[u8]) -> Result<(), String> {
    agent().post(format!("{}/v1/pictures?path={}&size={size}&changed={changed}", j.server, percent_encode(path))).header("X-Develop-Key", &j.key).send(picture).map(|_| ()).map_err(|e| e.to_string())
}

/// Tell the server what was found, or with `refuse` which automatic keywords someone took off.
pub fn words_tell(j: &Joined, refuse: bool, news: &str) -> Result<(), String> {
    let r = agent().post(format!("{}/v1/words{}", j.server, if refuse { "/refuse" } else { "" })).header("X-Develop-Key", &j.key).send(news.as_bytes()).map_err(|e| e.to_string())?;
    if r.status().as_u16() == 200 { Ok(()) } else { Err(format!("server said {}", r.status())) }
}

pub fn percent_encode(s: &str) -> String {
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
    /// The server's library folders as this computer sees them (folder in the server's library,
    /// folder here), to read raws directly when it can.
    pub folders: Vec<(String, PathBuf)>,
    pub server: String,
    pub key: String,
    /// This computer's name, shown on the server's status page.
    pub name: String,
    /// From `rate`.
    pub speed: f32,
    /// Where downloaded raws are kept while they are worked on.
    pub temp: PathBuf,
    /// Makes the pictures (on the GPU where that is faster).
    pub maker: Arc<workcopy::Maker>,
}

/// Where a photo on this computer is in the server's library: through the longest matching
/// folder of those matched when joining. None when it is in none of them.
pub fn server_path(j: &Joined, local: &Path) -> Option<String> {
    j.folders
        .iter()
        .filter_map(|(server, folder)| {
            let rest = local.strip_prefix(folder).ok()?;
            let rest: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let server = server.trim_matches('/');
            let rel = if server.is_empty() { rest.join("/") } else { format!("{server}/{}", rest.join("/")) };
            Some((folder.components().count(), rel))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, rel)| rel)
}

/// The server's working copy of a photo on this computer, if it has one ready (it starts making
/// one when it hasn't). For opening the photo at once in the editor while the raw is decoded.
pub fn working_copy(j: &Joined, local: &Path, name: &str, wait: Duration) -> Option<Vec<u8>> {
    let rel = server_path(j, local)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(wait)).http_status_as_error(false).build().into();
    let mut r = agent.get(format!("{}/v1/copy?path={}", j.server, percent_encode(&rel))).header("X-Develop-Key", &j.key).header("X-Develop-Helper", name).call().ok()?;
    if r.status() != 200 {
        return None;
    }
    let bytes = r.body_mut().with_config().limit(256 * 1024 * 1024).read_to_vec().ok()?;
    bytes.starts_with(b"DVWC").then_some(bytes)
}

/// The server's small thumbnails of photos on this computer, many in one answer, waiting at most
/// `wait` for those it hasn't made yet (they come back as `Later`). Photos outside its library
/// are `Unavailable`. An error when the server can't be reached or is too old to have them.
pub fn small_thumbnails(j: &Joined, photos: &[PathBuf], wait: Duration) -> Result<Vec<(crate::thumbs::ThumbnailState, Vec<u8>)>, String> {
    use crate::thumbs::ThumbnailState;
    let mut out = vec![(ThumbnailState::Unavailable, Vec::new()); photos.len()];
    let there: Vec<(usize, String)> = photos.iter().enumerate().filter_map(|(i, p)| Some((i, server_path(j, p)?))).collect();
    if there.is_empty() {
        return Ok(out);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(wait + Duration::from_secs(20))).http_status_as_error(false).build().into();
    let ask = serde_json::json!({ "paths": there.iter().map(|t| &t.1).collect::<Vec<_>>(), "wait_ms": wait.as_millis() as u64 });
    let mut r = agent.post(format!("{}/v1/thumbs", j.server)).header("X-Develop-Key", &j.key).send(ask.to_string().as_bytes()).map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(format!("server said {}", r.status()));
    }
    let bytes = r.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    let (records, _) = crate::thumbs::read(&bytes).ok_or("not thumbnails")?;
    let mut by_name: std::collections::HashMap<&str, (ThumbnailState, &[u8])> = records.iter().map(|r| (r.name, (r.state, r.picture))).collect();
    for (i, rel) in &there {
        // One missing from the answer was cut off on the way: asked for again.
        let (state, picture) = by_name.remove(rel.as_str()).unwrap_or((ThumbnailState::Later, &[]));
        out[*i] = (state, picture.to_vec());
    }
    Ok(out)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Take and make jobs until `controls.stop` is set. `log` hears about each job.
/// Take jobs until stopped, for at most `for_at_most` (then the caller joins again, which
/// tells the server about any change in this computer's library folders), or until the server
/// stops answering or no longer knows this computer's key (it restarted without its data):
/// the caller then looks for it and joins again.
///
/// While there is more to do, two photos are worked on at once, so that the next is read while
/// one is compressed and sent: only for a server that takes finished copies, and only on a
/// computer with threads to spare.
pub fn run(settings: &Settings, controls: &Controls, log: &(dyn Fn(String) + Sync), for_at_most: Duration) {
    let (more, ended) = (AtomicBool::new(false), AtomicBool::new(false));
    let started = Instant::now();
    let over = || ended.load(Ordering::Relaxed) || controls.stop.load(Ordering::Relaxed) || started.elapsed() >= for_at_most;
    std::thread::scope(|threads| {
        if crate::threads::background() >= 4 {
            threads.spawn(|| {
                let agent = agent();
                while !over() {
                    if !more.load(Ordering::Relaxed) || controls.busy.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    match work_one(&agent, settings) {
                        Ok(Some(done)) => log(done.said),
                        Ok(None) => more.store(false, Ordering::Relaxed),
                        // The first one looks after what goes wrong with the server.
                        Err(e) => {
                            more.store(false, Ordering::Relaxed);
                            log(format!("helper: {e}"));
                        }
                    }
                }
            });
        }
        // (However this ends, the other must end too.)
        struct Ended<'a>(&'a AtomicBool);
        impl Drop for Ended<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _ended = Ended(&ended);
        take_jobs(settings, controls, log, &more, &over);
    });
}

fn take_jobs(settings: &Settings, controls: &Controls, log: &(dyn Fn(String) + Sync), more: &AtomicBool, over: &dyn Fn() -> bool) {
    let agent = agent();
    let mut quiet = Duration::from_secs(2);
    let mut failures = 0;
    while !over() {
        if controls.busy.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        match work_one(&agent, settings) {
            Ok(Some(done)) => {
                more.store(done.finished, Ordering::Relaxed);
                log(done.said);
                quiet = Duration::from_secs(2);
                failures = 0;
            }
            Ok(None) => {
                more.store(false, Ordering::Relaxed);
                std::thread::sleep(quiet);
                quiet = (quiet * 2).min(Duration::from_secs(15));
                failures = 0;
            }
            Err(e) => {
                more.store(false, Ordering::Relaxed);
                if e.starts_with("server said 401") || e.starts_with("server said 403") {
                    return;
                }
                failures += 1;
                if failures >= 4 {
                    return;
                }
                log(format!("helper: {e}"));
                std::thread::sleep(Duration::from_secs(15));
            }
        }
    }
}

/// A job done.
pub struct Done {
    /// For the log.
    pub said: String,
    /// The server takes finished copies.
    pub finished: bool,
}

/// Take one job and make it. Ok(None) when there is no work.
pub fn work_one(agent: &ureq::Agent, s: &Settings) -> Result<Option<Done>, String> {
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
    let finish = cfg!(feature = "encode") && job["finished"] == true;
    let started = Instant::now();

    // Tell the server every 30 seconds that the job is still being worked on. That ends at once
    // when `working` goes, however this ends, so the server can always give the photo to another.
    let (working, ended) = std::sync::mpsc::channel::<()>();
    let renewer = {
        let (agent, url, key, name) = (agent.clone(), format!("{}/v1/jobs/{id}/renew", s.server), s.key.clone(), s.name.clone());
        std::thread::spawn(move || {
            while ended.recv_timeout(RENEW) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let _ = agent.post(&url).header("X-Develop-Key", &key).header("X-Develop-Helper", &name).send(&[][..]);
            }
        })
    };
    let result = workcopy::guarded(|| {
        let (prepared, read_local) = make(agent, s, id, &rel, size)?;
        Ok((if finish { finished_copy(&prepared)? } else { workcopy::to_upload(&prepared)? }, read_local))
    });
    drop(working);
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
            let said = format!("made {rel} in {:.1} s ({})", started.elapsed().as_secs_f32(), if read_local { "read from the library" } else { "downloaded" });
            Ok(Some(Done { said, finished: finish }))
        }
        Err(e) => {
            let _ = agent.post(format!("{}/v1/jobs/{id}/fail", s.server)).header("X-Develop-Key", &s.key).header("X-Develop-Helper", &s.name).send(e.as_bytes());
            // That photo's own trouble, not the server's: on to the next one at once.
            if e == workcopy::CRASHED {
                return Ok(Some(Done { said: format!("{rel}: {e}"), finished: finish }));
            }
            Err(format!("{rel}: {e}"))
        }
    }
}

#[cfg(feature = "encode")]
fn finished_copy(p: &workcopy::Prepared) -> Result<Vec<u8>, String> {
    workcopy::encode(p)
}

/// (Never asked for: see `finish` in `work_one`.)
#[cfg(not(feature = "encode"))]
fn finished_copy(_: &workcopy::Prepared) -> Result<Vec<u8>, String> {
    Err("this build can't compress working copies".into())
}

/// Decode the job's raw: from the library folder when this computer sees the same file, else
/// downloaded from the server.
fn make(agent: &ureq::Agent, s: &Settings, id: u64, rel: &str, size: Option<u64>) -> Result<(workcopy::Prepared, bool), String> {
    let local = s.folders.iter().filter_map(|(there, here)| {
        let rest = rel.strip_prefix(there.as_str())?;
        (there.is_empty() || rest.starts_with('/')).then(|| (there.len(), here.join(rest.trim_start_matches('/'))))
    }).max_by_key(|l| l.0).map(|l| l.1);
    let local = local.filter(|l| !rel.split(['/', '\\']).any(|p| p == "..") && size.is_some() && std::fs::metadata(l).ok().map(|m| m.len()) == size);
    if let Some(local) = local {
        let prepared = s.maker.prepare(&local)?;
        return Ok((prepared, true));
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
    let prepared = workcopy::guarded(|| s.maker.prepare(&temp));
    let _ = std::fs::remove_file(&temp);
    Ok((prepared?, false))
}

/// Quick rating asked for from a phone: wait up to `wait` for the next request the server holds
/// (None when there is none). Asking also tells the server this computer can do Quick rating.
/// `checks`: the Quick rating checks this computer can run (comma list), for the phone to know.
pub fn cull_next(j: &Joined, name: &str, checks: &str, wait: Duration) -> Result<Option<serde_json::Value>, String> {
    let mut r = agent()
        .get(format!("{}/v1/cull/next?wait={}", j.server, wait.as_secs()))
        .header("X-Develop-Key", &j.key)
        .header("X-Develop-Helper", name)
        .header("X-Develop-Checks", checks)
        .call()
        .map_err(|e| e.to_string())?;
    match r.status().as_u16() {
        200 => {
            let v: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            Ok(v.get("job").is_some().then_some(v))
        }
        404 => Err("this server can't do Quick rating".into()),
        code => Err(format!("server said {code}")),
    }
}

/// Tell the server how a Quick rating request stands (`done` when finished).
pub fn cull_report(j: &Joined, job: &str, result: serde_json::Value, done: bool) -> Result<(), String> {
    let body = serde_json::json!({ "job": job, "result": result, "done": done });
    let r = agent().post(format!("{}/v1/cull/report", j.server)).header("X-Develop-Key", &j.key).send(body.to_string().as_bytes()).map_err(|e| e.to_string())?;
    match r.status().as_u16() {
        200 => Ok(()),
        code => Err(format!("server said {code}")),
    }
}

#[cfg(test)]
mod server_path_tests {
    use super::*;

    #[test]
    fn a_photo_is_found_through_the_deepest_matching_folder() {
        let j = Joined {
            server: String::new(),
            key: String::new(),
            folders: vec![("Photos".into(), PathBuf::from("/mnt/nas/Photos")), ("Photos/2024".into(), PathBuf::from("/data/2024"))],
            library_id: String::new(),
        };
        assert_eq!(server_path(&j, Path::new("/mnt/nas/Photos/trip/a.ARW")).as_deref(), Some("Photos/trip/a.ARW"));
        assert_eq!(server_path(&j, Path::new("/data/2024/b.ARW")).as_deref(), Some("Photos/2024/b.ARW"));
        assert_eq!(server_path(&j, Path::new("/elsewhere/c.ARW")), None);
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn a_folder_is_told_by_its_raws_or_else_its_pictures() {
        let d = std::env::temp_dir().join(format!("develop-describe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Trip")).unwrap();
        let photo = |name: &str| std::fs::write(d.join(name), vec![1u8; PROOF_BYTES as usize * 3]).unwrap();
        let told = || describe_folder(&d).map(|v| v["samples"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap().to_owned()).collect::<Vec<_>>());
        photo("notes.txt");
        assert_eq!(told(), None);
        photo("a.HEIC");
        assert_eq!(told().unwrap(), ["a.HEIC"]);
        photo("Trip/b.ARW");
        assert_eq!(told().unwrap(), ["Trip/b.ARW"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
