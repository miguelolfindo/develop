//! An MCP (Model Context Protocol) server, so an AI assistant can help with Develop work:
//! browse photos, read and change their edits, apply presets, rate, keep versions, look at
//! a rendered preview, export and convert to DNG.
//!
//! - `develop --mcp` speaks MCP over standard input and output (one JSON-RPC message per
//!   line), for local AI apps that start the server themselves (Claude Desktop, Claude Code,
//!   LM Studio and others).
//! - `develop --mcp-http <port> [--mcp-token <token>]` serves the same over HTTP on this
//!   computer only (POST JSON-RPC to `http://127.0.0.1:<port>/mcp`), for AI services that
//!   connect over the network through a tunnel the user sets up. Every request needs the
//!   token (`Authorization: Bearer <token>`); one is made up and printed if none is given.
//!
//! Edits are read from and written to the photos' `.dvlp` sidecars, exactly as the app keeps
//! them. Previews and exports are rendered by running Develop itself with the photo's saved
//! settings (`--with-settings 1`), so they look as they do in the app.

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::settings::{self, Saved};

const PROTOCOL: &str = "2025-06-18";

/// `develop --mcp`: serve MCP over stdin / stdout until stdin closes.
pub fn serve_stdio() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut server = Server::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = server.handle_text(&line) {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}

/// `develop --mcp-http <port>`: serve MCP over HTTP on 127.0.0.1.
pub fn serve_http(port: u16, token: Option<String>) {
    let token = token.unwrap_or_else(make_token);
    let listener = match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Develop MCP: cannot listen on 127.0.0.1:{port}: {e}");
            return;
        }
    };
    println!("Develop MCP server on http://127.0.0.1:{port}/mcp");
    println!("Access token: {token}");
    println!("(send it as the header  Authorization: Bearer <token>)");
    // Also kept in the settings folder, for when the console is not visible.
    if let Some(dir) = settings::settings_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("mcp-http.txt"), format!("http://127.0.0.1:{port}/mcp
Authorization: Bearer {token}
"));
    }
    let mut server = Server::new();
    for stream in listener.incoming().flatten() {
        let _ = handle_http(stream, &mut server, &token);
    }
}

fn make_token() -> String {
    // Not cryptographic quality, but unguessable enough for a token on this computer: the
    // time, the process and an address, hashed.
    use std::hash::{BuildHasher, Hasher};
    let mut text = String::new();
    for i in 0..2u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.write_u32(std::process::id());
        h.write_u8(i);
        text.push_str(&format!("{:016x}", h.finish()));
    }
    text
}

fn handle_http(mut stream: std::net::TcpStream, server: &mut Server, token: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut reader = std::io::BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut length = 0usize;
    let mut authorised = false;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
            if name == "content-length" {
                length = value.parse().unwrap_or(0);
            } else if name == "authorization" {
                authorised = value.strip_prefix("Bearer ").is_some_and(|t| t.trim() == token);
            }
        }
    }
    let mut body = vec![0u8; length.min(16 << 20)];
    reader.read_exact(&mut body)?;
    let respond = |stream: &mut std::net::TcpStream, status: &str, body: &str| {
        let text = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(text.as_bytes())
    };
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if path.split('?').next() != Some("/mcp") {
        return respond(&mut stream, "404 Not Found", r#"{"error":"not found"}"#);
    }
    if !authorised {
        return respond(&mut stream, "401 Unauthorized", r#"{"error":"missing or wrong access token"}"#);
    }
    if method != "POST" {
        return respond(&mut stream, "405 Method Not Allowed", r#"{"error":"POST JSON-RPC messages"}"#);
    }
    match server.handle_text(&String::from_utf8_lossy(&body)) {
        Some(reply) => respond(&mut stream, "200 OK", &reply),
        None => respond(&mut stream, "202 Accepted", ""),
    }
}

struct Server {
    store: settings::Store,
    presets: settings::Presets,
    /// The connected app's name (from `initialize`), for labelling the AI's versions.
    client: String,
    /// The AI version each photo's edits in the current request go into (see `ai_edit`), and
    /// when the assistant last called a tool (a pause longer than `REQUEST_GAP` means the user's
    /// next request).
    rounds: std::collections::HashMap<PathBuf, Round>,
    last_call: Option<std::time::Instant>,
}

/// The AI edits on a photo in one request: the version they go into (found by its time stamp,
/// set when it was made or last updated) and what has been changed so far.
struct Round {
    time: u64,
    started: u64,
    changed: Vec<String>,
}

/// An assistant works through a request with tool calls in quick succession; this long without
/// any call means it has answered and the user's next message is a new request.
const REQUEST_GAP: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Versions the AI makes are named with this prefix, so they are clearly told apart from the
/// user's own.
pub const AI_PREFIX: &str = "AI · ";

impl Server {
    fn new() -> Self {
        Self { store: settings::Store::load(), presets: settings::Presets::load(), client: "assistant".into(), rounds: Default::default(), last_call: None }
    }

    /// THE RULE FOR AI EDITS, enforced here whatever the assistant is told:
    /// 1. At the start of a request's edits on a photo, if its current edit is not already kept
    ///    as a version, it is saved as "Before AI · <time>", so the user's own work can always
    ///    be brought back.
    /// 2. The change is made to the current edit.
    /// 3. The result goes into ONE AI version per photo per request, "AI · <app>: <what
    ///    changed> · <time>": made by the request's first edit to the photo, then updated by each
    ///    further edit in the same request (its name gathers everything changed). A new request
    ///    starts after `REQUEST_GAP` without any tool call, when the assistant reconnects, or for
    ///    one edit when it asks for `new_version` (an alternative look).
    /// Only the version this request made is ever updated; every other version (the user's, and
    /// earlier requests') is never changed or removed. The server has no tool that could.
    fn ai_edit(&mut self, path: &Path, summary: &str, new_version: bool, change: impl Fn(&Saved) -> Saved) {
        let current = self.store.get(path).cloned();
        let before = current.clone().unwrap_or_else(blank);
        let after = change(&before);
        let now = settings::now_seconds();
        let mut versions = self.store.versions(path).to_vec();
        // The version this round is filling, if the round is still going and the version is
        // still there (the user may have deleted it).
        let ongoing = self
            .rounds
            .get(path)
            .filter(|_| !new_version)
            .and_then(|r| versions.iter().position(|v| v.time == r.time && v.name.starts_with(AI_PREFIX)).map(|i| (i, r.started, r.changed.clone())));
        if ongoing.is_none() && current.is_some() && !versions.iter().any(|v| v.saved == before) {
            versions.push(settings::Version { name: format!("Before AI · {}", stamp(now)), time: now, saved: before });
        }
        if after == blank() {
            self.store.update(path, &after, &blank());
        } else {
            self.store.put(path, after.clone());
        }
        let (started, mut changed) = match &ongoing {
            Some((_, started, changed)) => (*started, changed.clone()),
            None => (now, Vec::new()),
        };
        for part in summary.split(", ").filter(|p| !p.is_empty()) {
            if !changed.iter().any(|c| c == part) {
                changed.push(part.to_owned());
            }
        }
        // A new time each update, so the app draws the version's thumbnail again.
        let time = match &ongoing {
            Some((i, _, _)) => now.max(versions[*i].time + 1),
            None => now,
        };
        let version = settings::Version { name: ai_label(&self.client, &changed.join(", "), &stamp(started)), time, saved: after };
        match ongoing {
            Some((i, _, _)) => versions[i] = version,
            None => versions.push(version),
        }
        self.store.set_versions(path, versions);
        self.rounds.insert(path.to_path_buf(), Round { time, started, changed });
        forget_thumbnail(path);
    }

    /// One JSON-RPC message (or a batch) in, the reply out (`None` for notifications).
    fn handle_text(&mut self, text: &str) -> Option<String> {
        let message: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => return Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}}).to_string()),
        };
        if let Value::Array(batch) = message {
            let replies: Vec<Value> = batch.into_iter().filter_map(|m| self.handle(m)).collect();
            return (!replies.is_empty()).then(|| Value::Array(replies).to_string());
        }
        self.handle(message).map(|v| v.to_string())
    }

    fn handle(&mut self, message: Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        // Notifications (no id) get no reply.
        let id = id?;
        let result = match method.as_str() {
            "initialize" => Ok({
                self.rounds.clear();
                if let Some(name) = params["clientInfo"]["title"].as_str().or(params["clientInfo"]["name"].as_str()) {
                    let name = settings::clean_name(name);
                    if !name.is_empty() {
                        self.client = name;
                    }
                }
                json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "develop", "title": "Develop raw photo editor", "version": crate::update::CURRENT},
                "instructions": INSTRUCTIONS,
            })
            }),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                // A long pause since the last call: this is the user's next request.
                // (DEVELOP_MCP_REQUEST_GAP, in seconds, shortens it for testing.)
                let gap = std::env::var("DEVELOP_MCP_REQUEST_GAP").ok().and_then(|v| v.parse().ok()).map_or(REQUEST_GAP, std::time::Duration::from_secs);
                if self.last_call.is_some_and(|t| t.elapsed() > gap) {
                    self.rounds.clear();
                }
                self.last_call = Some(std::time::Instant::now());
                let name = params["name"].as_str().unwrap_or_default().to_owned();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                Ok(match self.call(&name, &args) {
                    Ok(content) => json!({"content": content, "isError": false}),
                    Err(message) => json!({"content": [{"type": "text", "text": message}], "isError": true}),
                })
            }
            _ => Err((-32601, format!("Unknown method {method}"))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        })
    }

    fn call(&mut self, name: &str, args: &Value) -> Result<Vec<Value>, String> {
        let text = |v: Value| Ok(vec![json!({"type": "text", "text": serde_json::to_string(&v).unwrap_or_default()})]);
        match name {
            "list_photos" => {
                let folder = PathBuf::from(args["folder"].as_str().ok_or("folder is required")?);
                if !folder.is_dir() {
                    return Err(format!("{} is not a folder", folder.display()));
                }
                self.store.load_folder_fresh(&folder);
                let min_rating = args["min_rating"].as_u64().unwrap_or(0) as u8;
                let mut photos: Vec<PathBuf> = std::fs::read_dir(&folder)
                    .map_err(|e| e.to_string())?
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| crate::filmstrip::is_raw(p) || is_picture(p))
                    .collect();
                photos.sort();
                let list: Vec<Value> = photos
                    .iter()
                    .filter(|p| self.store.rating(p) >= min_rating)
                    .map(|p| json!({
                        "path": p.display().to_string(),
                        "rating": self.store.rating(p),
                        "edited": self.store.contains(p),
                        "versions": self.store.versions(p).len(),
                        "keywords": self.store.keywords(p),
                        "people": self.store.people(p),
                    }))
                    .collect();
                text(json!({"folder": folder.display().to_string(), "count": list.len(), "photos": list}))
            }
            "get_settings" => {
                let path = self.photo(args)?;
                let saved = self.store.get(&path).cloned();
                text(json!({
                    "path": path.display().to_string(),
                    "keywords": self.store.keywords(&path),
                    "people": self.store.people(&path),
                    "edited": saved.is_some(),
                    "rating": self.store.rating(&path),
                    "settings": to_json(saved.as_ref().unwrap_or(&blank())),
                }))
            }
            "set_settings" => {
                let paths = self.photos(args)?;
                let changes = args.get("settings").ok_or("settings is required")?.clone();
                // Check every name and value first, so a mistake changes no photo at all.
                apply_json(&mut blank(), &changes)?;
                let summary = changes.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
                let new_version = args["new_version"].as_bool().unwrap_or(false);
                for path in &paths {
                    self.ai_edit(path, &summary, new_version, |base| {
                        let mut saved = base.clone();
                        let _ = apply_json(&mut saved, &changes);
                        saved
                    });
                }
                self.store.flush(true);
                text(json!({"updated": paths.len(), "versions": if new_version { "each photo's result was saved as a new AI version" } else { "each photo's result is in this request's AI version (one per photo per request)" }}))
            }
            "reset_settings" => {
                let paths = self.photos(args)?;
                for path in &paths {
                    self.ai_edit(path, "reset to defaults", args["new_version"].as_bool().unwrap_or(false), |_| blank());
                }
                self.store.flush(true);
                text(json!({"reset": paths.len()}))
            }
            "list_presets" => {
                self.presets = settings::Presets::load();
                let list: Vec<Value> = self.presets.list.iter().map(|p| json!({"name": p.name, "white_balance": p.white_balance, "settings": to_json(&p.saved)})).collect();
                text(json!({"presets": list}))
            }
            "apply_preset" => {
                self.presets = settings::Presets::load();
                let name = args["preset"].as_str().ok_or("preset is required")?;
                let preset = self.presets.get(name).cloned().ok_or_else(|| format!("No preset named {name}"))?;
                let paths = self.photos(args)?;
                let summary = format!("preset {}", preset.name);
                for path in &paths {
                    self.ai_edit(path, &summary, args["new_version"].as_bool().unwrap_or(false), |base| preset.apply_to(base));
                }
                self.store.flush(true);
                text(json!({"applied": preset.name, "photos": paths.len()}))
            }
            "save_preset" => {
                let path = self.photo(args)?;
                let name = settings::clean_name(args["name"].as_str().ok_or("name is required")?);
                if name.is_empty() {
                    return Err("name is empty".into());
                }
                let saved = self.store.get(&path).cloned().unwrap_or_else(blank);
                self.presets = settings::Presets::load();
                self.presets.add(settings::Preset { name: name.clone(), white_balance: args["white_balance"].as_bool().unwrap_or(false), saved });
                text(json!({"saved": name}))
            }
            "set_rating" => {
                let paths = self.photos(args)?;
                let stars = args["stars"].as_u64().ok_or("stars (0-5) is required")?.min(5) as u8;
                for path in &paths {
                    self.store.set_rating(path, stars);
                }
                self.store.flush(true);
                text(json!({"rated": paths.len(), "stars": stars}))
            }
            "list_versions" => {
                let path = self.photo(args)?;
                let list: Vec<Value> = self.store.versions(&path).iter().map(|v| json!({"name": v.name, "saved_at": v.time, "settings": to_json(&v.saved)})).collect();
                text(json!({"path": path.display().to_string(), "versions": list}))
            }
            "save_version" => {
                let path = self.photo(args)?;
                let mut versions = self.store.versions(&path).to_vec();
                // A version the AI saves is always labelled as the AI's.
                let name = settings::clean_name(args["name"].as_str().unwrap_or(""));
                let name = if name.is_empty() { format!("Version {}", versions.len() + 1) } else { name };
                let name = settings::clean_name(&format!("{AI_PREFIX}{}", name.trim_start_matches(AI_PREFIX)));
                let saved = self.store.get(&path).cloned().unwrap_or_else(blank);
                versions.push(settings::Version { name: name.clone(), time: settings::now_seconds(), saved });
                self.store.set_versions(&path, versions);
                self.store.flush(true);
                text(json!({"saved": name}))
            }
            "restore_version" => {
                let path = self.photo(args)?;
                let name = args["name"].as_str().ok_or("name is required")?;
                let version = self.store.versions(&path).iter().find(|v| v.name.eq_ignore_ascii_case(name)).cloned().ok_or_else(|| format!("No version named {name}"))?;
                let saved = version.saved.clone();
                self.ai_edit(&path, &format!("restored {}", version.name), args["new_version"].as_bool().unwrap_or(false), move |_| saved.clone());
                self.store.flush(true);
                text(json!({"restored": version.name}))
            }
            "check_photo" => {
                let path = self.photo(args)?;
                let long_edge = args["long_edge"].as_u64().unwrap_or(800).clamp(256, 2000);
                let (mut report, _) = measure_photo(&path, long_edge, 0, false, true)?;
                report["path"] = json!(path.display().to_string());
                report["settings_summary"] = settings_summary(self.store.get(&path));
                text(report)
            }
            "check_photos" => {
                // Many photos at once, one short row each, so a model can survey a whole folder
                // without filling its context with full check_photo reports.
                let all: Vec<PathBuf> = match args["folder"].as_str() {
                    Some(folder) => {
                        let folder = PathBuf::from(folder);
                        if !folder.is_dir() {
                            return Err(format!("{} is not a folder", folder.display()));
                        }
                        self.store.load_folder_fresh(&folder);
                        let mut list: Vec<PathBuf> = std::fs::read_dir(&folder)
                            .map_err(|e| e.to_string())?
                            .filter_map(|e| e.ok().map(|e| e.path()))
                            .filter(|p| crate::filmstrip::is_raw(p) || is_picture(p))
                            .collect();
                        list.sort();
                        list
                    }
                    None => self.photos(args)?,
                };
                let start = (args["start"].as_u64().unwrap_or(0) as usize).min(all.len());
                let count = args["count"].as_u64().unwrap_or(30).clamp(1, 60) as usize;
                let long_edge = args["long_edge"].as_u64().unwrap_or(512).clamp(256, 2000);
                let focus = args["focus"].as_bool().unwrap_or(false);
                let batch = &all[start..(start + count).min(all.len())];
                // A few renders at a time; each is its own Develop process. Stop starting new ones
                // after BATCH_SECONDS so the call returns before the client's tool timeout (often 60
                // seconds); next_start then continues where it stopped.
                let started = std::time::Instant::now();
                let mut reports: Vec<Result<Value, String>> = Vec::with_capacity(batch.len());
                for (n, group) in batch.chunks(4).enumerate() {
                    if started.elapsed().as_secs() >= BATCH_SECONDS {
                        break;
                    }
                    let results: Vec<Result<Value, String>> = std::thread::scope(|s| {
                        let handles: Vec<_> = group.iter().enumerate().map(|(i, p)| s.spawn(move || measure_photo(p, long_edge, n * 4 + i + 1, focus, false).map(|r| r.0))).collect();
                        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("measuring failed".into()))).collect()
                    });
                    reports.extend(results);
                }
                let mut rows = Vec::new();
                let mut failed = Vec::new();
                let batch = &batch[..reports.len()];
                for (path, report) in batch.iter().zip(reports) {
                    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    match report {
                        Ok(r) => {
                            let mut row = vec![
                                json!(file),
                                json!(crate::filmstrip::capture_date(path)),
                                json!(self.store.rating(path)),
                                json!(self.store.contains(path)),
                                r["detail"].clone(),
                                r["brightness"]["mean"].clone(),
                                r["clipping_percent"]["pure_white_all_channels"].clone(),
                                r["clipping_percent"]["any_channel_at_max"].clone(),
                                r["clipping_percent"]["pure_black"].clone(),
                                r["neutral_areas"]["blue_minus_red_half"].clone(),
                                r["neutral_areas"]["green_minus_magenta"].clone(),
                                r["neutral_areas"]["share_percent"].clone(),
                            ];
                            if focus {
                                row.push(r["focus"]["sharpest_edge_px"].clone());
                                row.push(r["focus"]["median_edge_px"].clone());
                                row.push(r["focus"]["sharpest_at"].clone());
                            }
                            rows.push(Value::Array(row));
                        }
                        Err(e) => failed.push(format!("{file}: {e}")),
                    }
                }
                let next = start + batch.len();
                let mut columns = vec!["file", "taken", "rating", "edited", "detail", "mean", "white_clip_pct", "any_channel_max_pct", "black_clip_pct", "neutral_blue_minus_red", "neutral_green_minus_magenta", "neutral_share_pct"];
                if focus {
                    columns.extend(["focus_sharpest_edge_px", "focus_median_edge_px", "focus_sharpest_at"]);
                }
                text(json!({
                    "total": all.len(),
                    "start": start,
                    "next_start": if next < all.len() { json!(next) } else { Value::Null },
                    "columns": columns,
                    "rows": rows,
                    "failed": failed,
                    "how_to_read": "taken: when the photo was taken (camera clock, YYYY:MM:DD HH:MM:SS); frames seconds apart are one burst or scene, a gap of a minute or more usually means a different shot. detail: sharpness and texture at this render size, higher is sharper; compare frames of the same scene (neighbours), not different scenes. mean: brightness 0-255. neutral_*: colour cast in low-colour areas (positive blue_minus_red = too cool, raise temperature; positive green_minus_magenta = too green, raise tint), unreliable when neutral_share_pct is small. focus_* (with focus: true): edge width in pixels at full size of the sharpest area, about 2.7 at best and crisp detail 2.5-3.5, bigger is softer; compare frames of the same scene; focus_sharpest_at is where (fractions of width and height). Call again with start = next_start until it is null; use check_photo for the full report on one photo, and check_focus to see the sharpest area.",
                }))
            }
            "cull_photos" => {
                // Quick rating (see quick.rs): one star on top of a photo's stars for each ticked
                // check it passes that has not counted for it yet, 5 stars at most. Stars keep the user's
                // meaning: nothing is ever set to a fixed number.
                let all: Vec<PathBuf> = if let Some(folder) = args["folder"].as_str() {
                    let folder = PathBuf::from(folder);
                    if !folder.is_dir() {
                        return Err(format!("{} is not a folder", folder.display()));
                    }
                    self.store.load_folder_fresh(&folder);
                    let mut all: Vec<PathBuf> = std::fs::read_dir(&folder)
                        .map_err(|e| e.to_string())?
                        .filter_map(|e| e.ok().map(|e| e.path()))
                        .filter(|p| crate::filmstrip::is_raw(p) || is_picture(p))
                        .collect();
                    all.sort();
                    all
                } else {
                    self.photos(args)?
                };
                if args["remove_quick_stars"].as_bool().unwrap_or(false) {
                    let had = all.iter().filter(|p| self.store.checks(p).stars > 0).count();
                    for p in &all {
                        self.store.remove_quick_stars(p);
                    }
                    self.store.flush(true);
                    return text(json!({ "status": "done", "photos_with_quick_rating_stars_removed": had }));
                }
                let mut checks: Vec<String> = match args["checks"].as_array() {
                    Some(list) => list.iter().filter_map(|c| c.as_str()).map(str::to_owned).collect(),
                    None => vec!["focus".into(), "burst".into()],
                };
                checks.dedup();
                if let Some(bad) = checks.iter().find(|c| !crate::quick::CHECKS.iter().any(|(n, ..)| n == c)) {
                    return Err(format!("unknown check {bad}: use focus, exposure, eyes, burst or edge"));
                }
                if checks.iter().any(|c| !crate::quick::available(c)) {
                    return Err("eyes (eyes open) needs the face points model, which this copy of Develop does not have; leave it out".into());
                }
                if checks.is_empty() {
                    return Err("give at least one check".into());
                }
                let strictness = match args["strictness"].as_str().unwrap_or("normal") {
                    s @ ("relaxed" | "normal" | "strict") => crate::quick::Strictness::from_name(s),
                    other => return Err(format!("strictness must be relaxed, normal or strict, not {other}")),
                };
                // Measure what is not kept yet, one at a time, for up to BATCH_SECONDS.
                let mut cache = crate::quick::load_cache();
                let keys: Vec<String> = all.iter().map(|p| crate::cull::key(p)).collect();
                let kept = |cache: &std::collections::HashMap<PathBuf, (String, crate::quick::Measured)>, i: usize| cache.get(&all[i]).filter(|(k, _)| *k == keys[i]).map(|(_, m)| m.clone());
                let started = std::time::Instant::now();
                let (mut failed, mut measured_now) = (Vec::new(), 0);
                for i in 0..all.len() {
                    if kept(&cache, i).is_some() {
                        continue;
                    }
                    if started.elapsed().as_secs() >= BATCH_SECONDS {
                        break;
                    }
                    match crate::quick::measure_photo(&all[i]) {
                        Ok(m) => {
                            cache.insert(all[i].clone(), (keys[i].clone(), m));
                            measured_now += 1;
                        }
                        Err(e) => failed.push((i, e)),
                    }
                }
                crate::quick::save_cache(&cache);
                let measured: Vec<Option<crate::quick::Measured>> = (0..all.len()).map(|i| kept(&cache, i)).collect();
                let name = |i: usize| all[i].file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let done = measured.iter().filter(|m| m.is_some()).count();
                let failed_rows: Vec<String> = failed.iter().map(|(i, e)| format!("{}: {e}", name(*i))).collect();
                if done + failed.len() < all.len() {
                    return text(json!({
                        "status": "measuring",
                        "measured": done,
                        "total": all.len(),
                        "remaining": all.len() - done - failed.len(),
                        "measured_this_call": measured_now,
                        "failed": failed_rows,
                        "next": "Call cull_photos again with the same arguments to continue. Measurements are kept, so nothing is measured twice.",
                    }));
                }
                let ticked: Vec<&str> = checks.iter().map(String::as_str).collect();
                let rows_in: Vec<(Option<&crate::quick::Measured>, Vec<String>, u8)> = (0..all.len()).map(|i| (measured[i].as_ref(), self.store.checks(&all[i]).counted, self.store.rating(&all[i]))).collect();
                let o = crate::quick::outcome(&rows_in, &ticked, strictness);
                let apply = args["apply"].as_bool().unwrap_or(false);
                let mut rows = Vec::new();
                let mut added = 0;
                for i in 0..all.len() {
                    let new = o.results[i].as_ref().map_or(0, Vec::len) as u8;
                    let mut star = new.min(5u8.saturating_sub(rows_in[i].2));
                    if apply && new > 0 {
                        star = self.store.add_quick_star(&all[i], o.results[i].as_ref().unwrap());
                        added += star as usize;
                    }
                    let counted = &rows_in[i].1;
                    rows.push(json!([
                        name(i),
                        rows_in[i].2,
                        o.passed[i],
                        if measured[i].is_none() { json!("not measured") } else { json!(star) },
                        if counted.is_empty() { Value::Null } else { json!(counted) },
                    ]));
                }
                if apply {
                    self.store.flush(true);
                }
                let mut report = json!({
                    "status": "done",
                    "checks": checks,
                    "strictness": strictness_name(strictness),
                    "total": all.len(),
                    "photos_getting_stars": o.photos,
                    "stars_to_add": o.stars,
                    "passes_per_check": o.per_check,
                    "at_five_stars_already": o.at_five,
                    "checks_counted_already": o.counted_already,
                    "columns": ["photo", "stars_before", "passes", "stars_it_gets", "counted_before"],
                    "rows": rows,
                    "failed": failed_rows,
                    "how_to_read": "This is Quick rating, the same as in Develop's window. A photo gets one star on top of its stars for each given check it passes that has not counted for it before (5 stars at most); each check counts once per photo, ever. passes lists the checks the photo passes. Stars from Quick rating show in teal in Develop. Never set stars to a fixed number to mean good or bad: the user decides what stars mean.",
                });
                if apply {
                    report["stars_added"] = json!(added);
                    report["undo"] = json!("cull_photos with remove_quick_stars: true takes off every star Quick rating gave these photos (and only those).");
                } else {
                    report["next"] = json!("Nothing is changed yet. Call again with apply: true to add the stars.");
                }
                text(report)
            }
            "auto_white_balance" => {
                // Develop finds each photo's white balance itself (see autowb.rs), four photos at a
                // time, and the result goes into the photo's AI version like any other edit.
                let paths = self.photos(args)?;
                let skin_only = match args["from"].as_str().unwrap_or("auto") {
                    "auto" => false,
                    "skin" => true,
                    other => return Err(format!("from must be auto or skin, not {other}")),
                };
                let started = std::time::Instant::now();
                let mut results: Vec<(PathBuf, Result<Value, String>)> = Vec::new();
                for (n, group) in paths.chunks(4).enumerate() {
                    if started.elapsed().as_secs() >= BATCH_SECONDS {
                        break;
                    }
                    let found: Vec<Result<Value, String>> = std::thread::scope(|s| {
                        let handles: Vec<_> = group.iter().enumerate().map(|(i, p)| s.spawn(move || auto_wb(p, n * 4 + i + 1, skin_only))).collect();
                        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("measuring failed".into()))).collect()
                    });
                    results.extend(group.iter().cloned().zip(found));
                }
                let mut rows = Vec::new();
                for (path, result) in &results {
                    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    match result {
                        Ok(r) if r["error"].is_null() => {
                            if r["method"] != "unchanged" {
                                let (k, tint) = (r["temperature"].as_f64().unwrap_or(0.0) as f32, r["tint"].as_f64().unwrap_or(0.0) as f32);
                                self.ai_edit(path, "auto white balance", false, |base| {
                                    let mut saved = base.clone();
                                    saved.values[0] = k;
                                    saved.tint = tint;
                                    saved
                                });
                            }
                            let mut row = r.clone();
                            row["file"] = json!(file);
                            rows.push(row);
                        }
                        Ok(r) => rows.push(json!({"file": file, "error": r["error"]})),
                        Err(e) => rows.push(json!({"file": file, "error": e})),
                    }
                }
                self.store.flush(true);
                let done = results.len();
                text(json!({
                    "done": done,
                    "remaining": paths.len() - done,
                    "photos": rows,
                    "how_to_read": "Develop set each photo's temperature (and, from neutral areas, tint) itself; exposure is unchanged. method says what it went by: skin (faces, measured as if at 20% brightness, brought to natural saturation without turning pink), neutral areas (grey and white parts made neutral) or unchanged (nothing to measure). before and after show the readings. check says why a photo is worth a look. If remaining is above 0, call again with the photos not yet done.",
                }))
            }
            "search_photos" => {
                let query = args["query"].as_str().ok_or("query is required")?.trim().to_owned();
                if query.is_empty() {
                    return Err("query is empty".into());
                }
                let min_rating = args["min_rating"].as_u64().unwrap_or(0).min(5) as u8;
                let limit = args["limit"].as_u64().unwrap_or(40).clamp(1, 200) as usize;
                let (found, by_words, scope) = match args["folder"].as_str() {
                    Some(folder) => {
                        // One folder: words from its sidecars; content from the library's saved
                        // CLIP numbers where it has them, else worked out now.
                        let folder = PathBuf::from(folder);
                        if !folder.is_dir() {
                            return Err(format!("{} is not a folder", folder.display()));
                        }
                        self.store.load_folder_fresh(&folder);
                        let mut photos: Vec<PathBuf> = std::fs::read_dir(&folder)
                            .map_err(|e| e.to_string())?
                            .filter_map(|e| e.ok().map(|e| e.path()))
                            .filter(|p| crate::filmstrip::is_raw(p) || is_picture(p))
                            .filter(|p| self.store.rating(p) >= min_rating)
                            .collect();
                        photos.sort();
                        let library = crate::library::Library::load();
                        let automatic: Vec<Vec<String>> = library.automatic_of(&photos).into_iter().map(|all| all.into_iter().map(|a| a.word).collect()).collect();
                        let mut found: Vec<PathBuf> = photos.iter().enumerate().filter(|(i, p)| crate::filmstrip::matches_search(&query, p, &self.store, automatic.get(*i).map_or(&[], |a| a))).map(|(_, p)| p.clone()).collect();
                        let by_words = found.len();
                        if crate::clip::available() {
                            let cache = library.pictures.lock().map(|p| p.all()).unwrap_or_default();
                            let started = std::time::Instant::now();
                            let mut pictures = Vec::new();
                            for p in &photos {
                                let k = crate::people::key(p);
                                let cached = library.pictures.lock().ok().and_then(|c| c.get(&k).cloned());
                                match cached {
                                    Some(e) => pictures.push((p.clone(), e)),
                                    None if started.elapsed().as_secs() < BATCH_SECONDS => {
                                        if let Ok(e) = crate::clip::embed_photo(p) {
                                            pictures.push((p.clone(), e));
                                        }
                                    }
                                    None => {}
                                }
                            }
                            let _ = cache;
                            if let Ok(phrase) = crate::clip::text_embedding(&query) {
                                for (p, _) in crate::clip::rank(&phrase, &pictures) {
                                    if !found.contains(&p) {
                                        found.push(p);
                                    }
                                }
                            }
                        }
                        (found, by_words, folder.display().to_string())
                    }
                    None => {
                        let library = crate::library::Library::load();
                        if library.folders().is_empty() {
                            return Err("The library has no folders yet. The user adds them in Develop (Faces & Metadata tab, Library, + Add; or right-click a folder, Add to Library); or pass folder to search one folder.".into());
                        }
                        library.refresh_tags();
                        let (found, by_words) = library.search(&query, min_rating);
                        (found, by_words, "library".to_owned())
                    }
                };
                let rows: Vec<Value> = found
                    .iter()
                    .take(limit)
                    .enumerate()
                    .map(|(i, p)| json!({"path": p.display().to_string(), "matched": if i < by_words { "keyword, person or file name" } else { "content" }}))
                    .collect();
                text(json!({
                    "query": query,
                    "searched": scope,
                    "count": found.len(),
                    "shown": rows.len(),
                    "photos": rows,
                    "how_to_read": "Photos whose keywords (their own, or those Develop server found automatically), people or file name contain every word come first (matched: keyword, person or file name); then photos whose content fits the description best, by an image-understanding model (matched: content), best first. Content matches are suggestions: check them with render_preview if you can see images.",
                }))
            }
            "set_keywords" => {
                let paths = self.photos(args)?;
                let words = |key: &str| -> Vec<String> { args[key].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default() };
                let (add, remove, replace) = (words("add"), words("remove"), args.get("replace").map(|_| words("replace")));
                if add.is_empty() && remove.is_empty() && replace.is_none() {
                    return Err("give add, remove or replace (lists of keywords)".into());
                }
                let mut rows = Vec::new();
                for path in &paths {
                    let mut kw: Vec<String> = match &replace {
                        Some(r) => r.clone(),
                        None => self.store.keywords(path).to_vec(),
                    };
                    kw.retain(|k| !remove.iter().any(|r| r.eq_ignore_ascii_case(k)));
                    kw.extend(add.iter().cloned());
                    self.store.set_keywords(path, kw);
                    rows.push(json!({"path": path.display().to_string(), "keywords": self.store.keywords(path)}));
                }
                self.store.flush(true);
                text(json!({"updated": rows.len(), "photos": rows}))
            }
            "suggest_keywords" => {
                if !crate::clip::available() {
                    return Err("The image-understanding model (CLIP) is not installed.".into());
                }
                let paths = self.photos(args)?;
                let library = crate::library::Library::load();
                let started = std::time::Instant::now();
                let mut rows = Vec::new();
                for path in &paths {
                    if started.elapsed().as_secs() >= BATCH_SECONDS {
                        break;
                    }
                    let have = self.store.keywords(path).to_vec();
                    let words: Vec<Value> = library.suggestions(path, &have).into_iter().map(|(w, s)| json!({"keyword": w, "score": (s * 1000.0).round() / 1000.0})).collect();
                    rows.push(json!({"path": path.display().to_string(), "keywords": have, "suggested": words}));
                }
                text(json!({
                    "done": rows.len(),
                    "remaining": paths.len() - rows.len(),
                    "photos": rows,
                    "how_to_read": "suggested: keywords the photo's content fits, best first, not yet on the photo (an image-understanding model's guess; occasionally wrong). Add the right ones with set_keywords. The user can keep their own vocabulary in keyword-vocabulary.txt in Develop's settings folder.",
                }))
            }
            "list_people" => {
                let library = crate::library::Library::load();
                let people = library.people.lock().map(|p| p.list()).unwrap_or_default();
                let named: Vec<Value> = people.iter().filter_map(|(_, name, count, _)| name.as_ref().map(|n| json!({"name": n, "photos": count}))).collect();
                let unnamed = people.iter().filter(|(_, name, ..)| name.is_none()).count();
                text(json!({
                    "people": named,
                    "unnamed_groups": unnamed,
                    "how_to_read": "People the user has named in Develop, with how many photos each is in. To find a person's photos, use search_photos with their name. Faces are grouped by Develop and named by the user (Faces & Metadata tab, People); names are stored in the photos' .dvlp files.",
                }))
            }
            "check_focus" => {
                let path = self.photo(args)?;
                let (report, crop) = measure_photo(&path, 512, 0, true, false)?;
                let mut focus = report["focus"].clone();
                focus["path"] = json!(path.display().to_string());
                let mut content = vec![json!({"type": "text", "text": serde_json::to_string(&focus).unwrap_or_default()})];
                if args["include_crop"].as_bool().unwrap_or(true) {
                    if let Some(bytes) = crop {
                        content.push(json!({"type": "image", "data": base64(&bytes), "mimeType": "image/jpeg"}));
                        content.push(json!({"type": "text", "text": "The image is a 100% crop (512 x 512 px, not resized) centred on the sharpest area of the full-size photo."}));
                    }
                }
                Ok(content)
            }
            "render_preview" => {
                let path = self.photo(args)?;
                let long_edge = args["long_edge"].as_u64().unwrap_or(1024).clamp(256, 3000);
                let out = std::env::temp_dir().join(format!("develop-mcp-preview-{}.jpg", std::process::id()));
                render(&path, &out, &[("--export-long", long_edge.to_string()), ("--export-quality", "85".into())])?;
                let bytes = std::fs::read(&out).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(&out);
                Ok(vec![
                    json!({"type": "image", "data": base64(&bytes), "mimeType": "image/jpeg"}),
                    json!({"type": "text", "text": format!("{} rendered with its current Develop settings, {long_edge} px on the long edge.", path.display())}),
                ])
            }
            "export" => {
                let paths = self.photos(args)?;
                let folder = PathBuf::from(args["folder"].as_str().ok_or("folder is required")?);
                std::fs::create_dir_all(&folder).map_err(|e| format!("Cannot create {}: {e}", folder.display()))?;
                let format = args["format"].as_str().unwrap_or("jpeg").to_lowercase();
                let ext = match format.as_str() {
                    "jpeg" | "jpg" => "jpg",
                    "png" => "png",
                    "tiff" | "tif" => "tif",
                    other => return Err(format!("Unknown format {other} (jpeg, png or tiff)")),
                };
                let mut options = vec![("--export-quality", args["quality"].as_u64().unwrap_or(90).clamp(1, 100).to_string())];
                if let Some(edge) = args["long_edge"].as_u64() {
                    options.push(("--export-long", edge.to_string()));
                }
                let mut done = Vec::new();
                let mut failed = Vec::new();
                for path in &paths {
                    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "photo".into());
                    let out = free_name(&folder, &stem, ext);
                    match render(path, &out, &options) {
                        Ok(()) => done.push(out.display().to_string()),
                        Err(e) => failed.push(format!("{}: {e}", path.display())),
                    }
                }
                text(json!({"exported": done, "failed": failed}))
            }
            "convert_to_dng" => {
                let paths = self.photos(args)?;
                let folder = args["folder"].as_str().map(PathBuf::from);
                let embed = args["embed_original"].as_bool().unwrap_or(false);
                let mut done = Vec::new();
                let mut failed = Vec::new();
                for path in &paths {
                    let dir = folder.clone().unwrap_or_else(|| path.parent().map(Path::to_path_buf).unwrap_or_default());
                    match crate::todng::convert_one(path, &dir, embed, None) {
                        Ok(out) => done.push(out.display().to_string()),
                        Err(e) => failed.push(format!("{}: {e}", path.display())),
                    }
                }
                text(json!({"converted": done, "failed": failed}))
            }
            other => Err(format!("Unknown tool {other}")),
        }
    }

    /// The photo named by `path`, with its folder's sidecars read.
    fn photo(&mut self, args: &Value) -> Result<PathBuf, String> {
        let path = PathBuf::from(args["path"].as_str().ok_or("path is required")?);
        if !path.is_file() {
            return Err(format!("{} does not exist", path.display()));
        }
        if let Some(dir) = path.parent() {
            self.store.load_folder(dir);
        }
        // The app may have changed it since (the newer edit wins).
        self.store.reload_sidecar(&path);
        Ok(path)
    }

    /// The photos named by `paths` (or a single `path`).
    fn photos(&mut self, args: &Value) -> Result<Vec<PathBuf>, String> {
        let list: Vec<PathBuf> = match args["paths"].as_array() {
            Some(items) => items.iter().filter_map(|v| v.as_str()).map(PathBuf::from).collect(),
            None => vec![PathBuf::from(args["path"].as_str().ok_or("paths (or path) is required")?)],
        };
        if list.is_empty() {
            return Err("paths is empty".into());
        }
        for path in &list {
            if !path.is_file() {
                return Err(format!("{} does not exist", path.display()));
            }
            if let Some(dir) = path.parent() {
                self.store.load_folder(dir);
            }
            self.store.reload_sidecar(path);
        }
        Ok(list)
    }
}

/// How long check_photos keeps starting renders before it returns what it has.
const BATCH_SECONDS: u64 = 35;

const INSTRUCTIONS: &str = "Develop is a raw photo editor. Photos are files on disk; each photo's edit lives in a .dvlp file beside it. \
Your changes to a photo are saved automatically in one version per photo per request, labelled 'AI · ...' (it is updated as you keep working on the request; pass new_version: true to set_settings or apply_preset to start a separate version, e.g. for an alternative look such as black and white), and the user's own edit is kept first as 'Before AI · ...'; other versions are never changed. Use list_photos to see a folder, get_settings to read an edit, set_settings to change it (only the settings you name change), \
render_preview to look at the result (or check_photo to measure it with numbers: histogram, clipping, colour cast; use it if you cannot see images), check_photos to measure many photos at once with one short row each (use it for whole folders instead of check_photo on each photo; focus: true adds a full-size focus measurement), cull_photos for Quick rating (a star on top for each check a photo passes, such as focus and best of the burst; call it until status is done, then with apply: true), auto_white_balance to let Develop set photos' white balance itself (from neutral areas, or from skin in warm light), search_photos to find photos by keyword, person or description across the user's library, set_keywords and suggest_keywords for keywords, list_people for the people the user has named, check_focus to measure one photo's focus and see a 100% crop of its sharpest area, and export to write JPEG, PNG or TIFF files. Slider scales: exposure in stops (-5..5), \
most other sliders -100..100, temperature in kelvin (0 = as shot), tint -150..150. Tell the user which AI versions you made. \
If Develop is open on the same folder, it shows changes made here as they happen.";

/// The tools, with their input schemas.
fn tools() -> Value {
    let paths = json!({"type": "array", "items": {"type": "string"}, "description": "Full paths of the photos"});
    let path = json!({"type": "string", "description": "Full path of the photo"});
    json!([
        {"name": "list_photos", "title": "List photos",
         "description": "List the photos in a folder with their star rating and whether they have been edited.",
         "inputSchema": {"type": "object", "properties": {"folder": {"type": "string"}, "min_rating": {"type": "integer", "minimum": 0, "maximum": 5}}, "required": ["folder"]}},
        {"name": "get_settings", "title": "Get a photo's edit",
         "description": "Read a photo's Develop settings (all sliders, tone curve, colour mixer, black & white, crop) and rating.",
         "inputSchema": {"type": "object", "properties": {"path": path}, "required": ["path"]}},
        {"name": "set_settings", "title": "Change photos' edits",
         "description": format!("Change settings on one or more photos; settings not named stay as they are. Names: {}. \
curve is a list of [x, y] points 0..1; hsl_hue / hsl_saturation / hsl_luminance and mono_mix are objects keyed by colour (red, orange, yellow, green, aqua, blue, purple, magenta); crop is [left, top, right, bottom] 0..1.", SETTING_NAMES.join(", ")),
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path, "settings": {"type": "object"}, "new_version": {"type": "boolean", "description": "Start a separate AI version (for an alternative look) instead of adding to this request's"}}, "required": ["settings"]}},
        {"name": "reset_settings", "title": "Reset photos",
         "description": "Put photos back to Develop's defaults (their versions and ratings are kept).",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path}}},
        {"name": "list_presets", "title": "List presets", "description": "List the user's develop presets.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "apply_preset", "title": "Apply a preset",
         "description": "Apply a develop preset to photos (tone, presence, colour, curve, mixer, detail and profile; white balance if the preset carries it).",
         "inputSchema": {"type": "object", "properties": {"preset": {"type": "string"}, "paths": paths, "path": path, "new_version": {"type": "boolean", "description": "Start a separate AI version (for an alternative look) instead of adding to this request's"}}, "required": ["preset"]}},
        {"name": "save_preset", "title": "Save a preset",
         "description": "Save a photo's current look as a develop preset.",
         "inputSchema": {"type": "object", "properties": {"path": path, "name": {"type": "string"}, "white_balance": {"type": "boolean"}}, "required": ["path", "name"]}},
        {"name": "set_rating", "title": "Rate photos", "description": "Set the star rating (0-5) of photos.",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path, "stars": {"type": "integer", "minimum": 0, "maximum": 5}}, "required": ["stars"]}},
        {"name": "list_versions", "title": "List versions", "description": "List a photo's saved versions.",
         "inputSchema": {"type": "object", "properties": {"path": path}, "required": ["path"]}},
        {"name": "save_version", "title": "Save a version", "description": "Save the photo's current edit as a named version.",
         "inputSchema": {"type": "object", "properties": {"path": path, "name": {"type": "string"}}, "required": ["path"]}},
        {"name": "restore_version", "title": "Restore a version", "description": "Make a saved version the photo's current edit.",
         "inputSchema": {"type": "object", "properties": {"path": path, "name": {"type": "string"}}, "required": ["path", "name"]}},
        {"name": "check_photo", "title": "Measure a photo",
         "description": "Render the photo with its current edit and measure it, for checking an edit without looking: brightness histogram (32 bins) and percentiles per channel, clipping (blown highlights, crushed shadows), tone zones, contrast, colour cast in neutral areas (with which way to move temperature and tint), saturation and the share of each Color Mixer colour, brightness in a 3x3 grid, a detail (sharpness) score, and plain-language notes. Use it before and after changes.",
         "inputSchema": {"type": "object", "properties": {"path": path, "long_edge": {"type": "integer", "minimum": 256, "maximum": 2000}}, "required": ["path"]}},
        {"name": "check_photos", "title": "Measure many photos",
         "description": "Measure a batch of photos (a folder, or a list of paths) and return one short row per photo: rating, edited, detail (sharpness) score, mean brightness, clipping and the colour cast in neutral areas. Use it to survey or compare many photos instead of calling check_photo on each. Pass focus: true to also measure focus at full size (edge width of the sharpest area; slower), for example to find the sharp photos in a shoot. Returns up to `count` photos (default 30, max 60) from `start`, fewer if measuring takes more than about 35 seconds (so the call does not time out); call again with next_start until it is null.",
         "inputSchema": {"type": "object", "properties": {"folder": {"type": "string"}, "paths": paths, "start": {"type": "integer", "minimum": 0}, "count": {"type": "integer", "minimum": 1, "maximum": 60}, "long_edge": {"type": "integer", "minimum": 256, "maximum": 2000}, "focus": {"type": "boolean"}}}},
        {"name": "cull_photos", "title": "Quick rating",
         "description": "Quick rating, as in Develop: a photo gets one more star on top of the stars it has for each check you give that it passes (focus: sharp on the eyes when there is a face, else on the sharpest part; exposure: not too bright or dark to bring back; eyes: nobody with eyes shut or mid-blink; burst: the best of near-identical shots taken seconds apart; edge: no face cut by the frame), at most 5 stars. Each check counts once per photo, ever, so running it again adds nothing; stars from Quick rating can be taken off alone with remove_quick_stars: true. It never sets stars to a fixed number: stars mean what the user decides. Measuring takes a few seconds per photo, so a large folder takes several calls: while status is measuring, call again with the same arguments (measurements are kept, also between sessions). Without apply it only reports what would happen.",
         "inputSchema": {"type": "object", "properties": {"folder": {"type": "string"}, "paths": paths, "path": path, "checks": {"type": "array", "items": {"type": "string", "enum": ["focus", "exposure", "eyes", "burst", "edge"]}, "description": "Default focus and burst"}, "strictness": {"type": "string", "enum": ["relaxed", "normal", "strict"], "description": "Default normal"}, "apply": {"type": "boolean"}, "remove_quick_stars": {"type": "boolean", "description": "Take off every star Quick rating gave these photos, and only those"}}}},
        {"name": "auto_white_balance", "title": "Auto white balance",
         "description": "Let Develop set the white balance of photos itself, by measuring renders: from the grey and white parts of the picture when there are enough, otherwise (firelight, tungsten) from people's skin when there are faces (measured as if the faces were at 20%, cooled to a natural colour strength without turning pink). Changes temperature (and tint when going by neutral areas) only, never exposure, and saves into the photo's AI version. Returns, per photo, the temperature set, the method, readings before and after, and anything worth a look. Several seconds per photo; for many photos it may return early with remaining above 0: call again with the rest. Prefer this to adjusting temperature by hand.",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path, "from": {"type": "string", "enum": ["auto", "skin"], "description": "auto (default): neutral areas when there are enough, else skin; skin: go by the faces only (the Skin button), setting temperature for skin colour strength and tint for skin hue"}}}},
        {"name": "search_photos", "title": "Search photos",
         "description": "Find photos by keyword, person's name, file name, or by describing what is in them (\"red car at night\", \"bride and groom dancing\"). Searches the user's library (the folders they added in Develop), or one folder if folder is given. Word matches come first, then the photos whose content fits the description best.",
         "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "folder": {"type": "string"}, "min_rating": {"type": "integer", "minimum": 0, "maximum": 5}, "limit": {"type": "integer", "minimum": 1, "maximum": 200}}, "required": ["query"]}},
        {"name": "set_keywords", "title": "Set keywords",
         "description": "Add or remove keywords on photos (stored in each photo's .dvlp file, so they travel with it). add and remove are lists; replace sets the whole list.",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path, "add": {"type": "array", "items": {"type": "string"}}, "remove": {"type": "array", "items": {"type": "string"}}, "replace": {"type": "array", "items": {"type": "string"}}}}},
        {"name": "suggest_keywords", "title": "Suggest keywords",
         "description": "Suggest keywords for photos from what is in them (wedding, car, flower, beach, dog...), by an image-understanding model running on this computer. Suggestions only: add the right ones with set_keywords.",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path}}},
        {"name": "list_people", "title": "List people",
         "description": "The people the user has named in Develop (faces are recognised across the library), with how many photos each is in. Search for a person's photos with search_photos and their name.",
         "inputSchema": {"type": "object", "properties": {}}},
        {"name": "check_focus", "title": "Check focus",
         "description": "Measure focus on the full-size photo: the edge width in pixels of its sharpest area (about 2.7 at best; crisp detail reads 2.5-3.5; bigger is softer), across and down (a big difference can mean motion blur), where that area is, the typical edge width of the whole picture, and a verdict. Also returns a 100% crop (512 x 512 px) of the sharpest area so you can see whether the subject is in focus; pass include_crop: false if you cannot see images. For many photos use check_photos with focus: true.",
         "inputSchema": {"type": "object", "properties": {"path": path, "include_crop": {"type": "boolean"}}, "required": ["path"]}},
        {"name": "render_preview", "title": "Look at a photo",
         "description": "Render the photo with its current settings and return it as an image (default 1024 px on the long edge).",
         "inputSchema": {"type": "object", "properties": {"path": path, "long_edge": {"type": "integer", "minimum": 256, "maximum": 3000}}, "required": ["path"]}},
        {"name": "export", "title": "Export photos",
         "description": "Export photos with their current settings to a folder as JPEG, PNG or TIFF, optionally resized.",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path, "folder": {"type": "string"}, "format": {"type": "string", "enum": ["jpeg", "png", "tiff"]}, "long_edge": {"type": "integer"}, "quality": {"type": "integer", "minimum": 1, "maximum": 100}}, "required": ["folder"]}},
        {"name": "convert_to_dng", "title": "Convert to DNG",
         "description": "Convert raw photos to DNG (lossless), beside the originals or into a folder.",
         "inputSchema": {"type": "object", "properties": {"paths": paths, "path": path, "folder": {"type": "string"}, "embed_original": {"type": "boolean"}}}},
    ])
}

const SETTING_NAMES: [&str; 44] = [
    "temperature", "tint", "exposure", "contrast", "highlights", "shadows", "whites", "blacks",
    "texture", "clarity", "dehaze", "vibrance", "saturation", "sharpening", "sharpen_radius",
    "sharpen_detail", "sharpen_masking", "noise_luminance", "noise_luminance_detail",
    "noise_luminance_contrast", "noise_color", "noise_color_detail", "noise_color_smoothness", "profile", "shadow_fade", "curve", "curve_highlights", "curve_lights",
    "curve_darks", "curve_shadows", "hsl_hue", "hsl_saturation", "hsl_luminance", "black_and_white",
    "mono_mix", "crop", "straighten", "perspective_vertical", "perspective_horizontal", "perspective_aspect",
    "perspective_scale", "perspective_x_offset", "perspective_y_offset", "lens_correction",
];

const COLOUR_KEYS: [&str; 8] = ["red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta"];

/// Contrast is stored as a factor; the slider shows -100..100.
fn contrast_to_slider(factor: f32) -> f32 {
    // Rounded: the factor is stored, so the slider value comes back with float noise.
    ((crate::CONTRAST_UNITS * factor.max(0.01).log2()).clamp(-100.0, 100.0) * 100.0).round() / 100.0
}

fn blank() -> Saved {
    Saved {
        values: [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        quarter_turns: 255,
        profile: settings::DEFAULT_PROFILE.to_owned(),
        denoise: false,
        crop: crate::crop::FULL,
        angle: 0.0,
        sharpen: settings::SHARPEN_DEFAULT,
        tint: 0.0,
        presence: [0.0; 3],
        shadow_fade: settings::SHADOW_FADE_DEFAULT,
        denoise_amount: settings::DENOISE_AMOUNT_DEFAULT,
        lens: crate::lens::LensSettings::default(),
        spots: Vec::new(),
        curve: crate::tone::identity_curve(),
        regions: [0.0; 4],
        hsl: [[0.0; 8]; 3],
        mono: false,
        mono_mix: [0.0; 8],
        masks: Vec::new(),
        transform: crate::transform::DEFAULT,
    }
}

/// A photo's settings as JSON, on the sliders' own scales.
fn to_json(s: &Saved) -> Value {
    let colours = |row: &[f32; 8]| -> Value { COLOUR_KEYS.iter().zip(row).map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>().into() };
    let mut out = json!({
        "temperature": s.values[0], "tint": s.tint,
        "exposure": s.values[1], "contrast": contrast_to_slider(s.values[2]),
        "highlights": s.values[6], "shadows": s.values[7], "whites": s.values[5], "blacks": s.values[8],
        "texture": s.presence[0], "clarity": s.presence[1], "dehaze": s.presence[2],
        "vibrance": s.values[4], "saturation": s.values[3],
        "sharpening": s.sharpen[0], "sharpen_radius": s.sharpen[1], "sharpen_detail": s.sharpen[2], "sharpen_masking": s.sharpen[3],
        "noise_luminance": s.sharpen[4], "noise_luminance_detail": s.sharpen[6], "noise_luminance_contrast": s.sharpen[7],
        "noise_color": s.sharpen[5], "noise_color_detail": s.sharpen[8], "noise_color_smoothness": s.sharpen[9],
        "profile": s.profile, "shadow_fade": s.shadow_fade,
        "curve": s.curve, "curve_highlights": s.regions[0], "curve_lights": s.regions[1], "curve_darks": s.regions[2], "curve_shadows": s.regions[3],
        "hsl_hue": colours(&s.hsl[0]), "hsl_saturation": colours(&s.hsl[1]), "hsl_luminance": colours(&s.hsl[2]),
        "black_and_white": s.mono, "mono_mix": colours(&s.mono_mix),
        "crop": s.crop, "straighten": s.angle,
        "lens_correction": s.lens.enabled,
        "retouch_spots": s.spots.len(),
        "masks": s.masks.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
        "ai_denoise": s.denoise,
    });
    // Added apart: one more field in the macro above is past its nesting limit.
    let names = ["perspective_vertical", "perspective_horizontal", "perspective_aspect", "perspective_scale", "perspective_x_offset", "perspective_y_offset"];
    for (name, value) in names.iter().zip(s.transform) {
        out[*name] = json!(value);
    }
    out
}

/// Apply the named settings in `changes` to `s`, checking names and ranges.
fn apply_json(s: &mut Saved, changes: &Value) -> Result<(), String> {
    let map = changes.as_object().ok_or("settings must be an object")?;
    let num = |key: &str, v: &Value, lo: f32, hi: f32| -> Result<f32, String> {
        let x = v.as_f64().ok_or_else(|| format!("{key} must be a number"))? as f32;
        Ok(x.clamp(lo, hi))
    };
    let colours = |key: &str, v: &Value, row: &mut [f32; 8]| -> Result<(), String> {
        let m = v.as_object().ok_or_else(|| format!("{key} must be an object keyed by colour"))?;
        for (name, value) in m {
            let i = COLOUR_KEYS.iter().position(|c| c.eq_ignore_ascii_case(name)).ok_or_else(|| format!("{key}: unknown colour {name}"))?;
            row[i] = value.as_f64().ok_or_else(|| format!("{key}.{name} must be a number"))?.clamp(-100.0, 100.0) as f32;
        }
        Ok(())
    };
    for (key, v) in map {
        match key.as_str() {
            "temperature" => s.values[0] = if v.as_f64() == Some(0.0) { 0.0 } else { num(key, v, crate::color::KELVIN_MIN, crate::color::KELVIN_MAX)? },
            "tint" => s.tint = num(key, v, -150.0, 150.0)?,
            "exposure" => s.values[1] = num(key, v, -5.0, 5.0)?,
            "contrast" => s.values[2] = (num(key, v, -100.0, 100.0)? / crate::CONTRAST_UNITS).exp2(),
            "saturation" => s.values[3] = num(key, v, -100.0, 100.0)?,
            "vibrance" => s.values[4] = num(key, v, -100.0, 100.0)?,
            "whites" => s.values[5] = num(key, v, -100.0, 100.0)?,
            "highlights" => s.values[6] = num(key, v, -100.0, 100.0)?,
            "shadows" => s.values[7] = num(key, v, -100.0, 100.0)?,
            "blacks" => s.values[8] = num(key, v, -100.0, 100.0)?,
            "texture" => s.presence[0] = num(key, v, -100.0, 100.0)?,
            "clarity" => s.presence[1] = num(key, v, -100.0, 100.0)?,
            "dehaze" => s.presence[2] = num(key, v, -100.0, 100.0)?,
            "sharpening" => s.sharpen[0] = num(key, v, 0.0, 150.0)?,
            "sharpen_radius" => s.sharpen[1] = num(key, v, 0.5, 3.0)?,
            "sharpen_detail" => s.sharpen[2] = num(key, v, 0.0, 100.0)?,
            "sharpen_masking" => s.sharpen[3] = num(key, v, 0.0, 100.0)?,
            "noise_luminance" => s.sharpen[4] = num(key, v, 0.0, 100.0)?,
            "noise_color" => s.sharpen[5] = num(key, v, 0.0, 100.0)?,
            "noise_luminance_detail" => s.sharpen[6] = num(key, v, 0.0, 100.0)?,
            "noise_luminance_contrast" => s.sharpen[7] = num(key, v, 0.0, 100.0)?,
            "noise_color_detail" => s.sharpen[8] = num(key, v, 0.0, 100.0)?,
            "noise_color_smoothness" => s.sharpen[9] = num(key, v, 0.0, 100.0)?,
            "shadow_fade" => s.shadow_fade = num(key, v, 0.0, 100.0)?,
            "profile" => s.profile = v.as_str().ok_or("profile must be a name")?.to_owned(),
            "curve" => {
                let points: Vec<[f32; 2]> = v
                    .as_array()
                    .ok_or("curve must be a list of [x, y] points")?
                    .iter()
                    .filter_map(|p| Some([p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32]))
                    .collect();
                s.curve = crate::tone::curve_from_field(&crate::tone::curve_to_field(&points));
            }
            "curve_highlights" => s.regions[0] = num(key, v, -100.0, 100.0)?,
            "curve_lights" => s.regions[1] = num(key, v, -100.0, 100.0)?,
            "curve_darks" => s.regions[2] = num(key, v, -100.0, 100.0)?,
            "curve_shadows" => s.regions[3] = num(key, v, -100.0, 100.0)?,
            "hsl_hue" => colours(key, v, &mut s.hsl[0])?,
            "hsl_saturation" => colours(key, v, &mut s.hsl[1])?,
            "hsl_luminance" => colours(key, v, &mut s.hsl[2])?,
            "black_and_white" => s.mono = v.as_bool().ok_or("black_and_white must be true or false")?,
            "mono_mix" => colours(key, v, &mut s.mono_mix)?,
            "crop" => {
                let c: Vec<f32> = v.as_array().ok_or("crop must be [left, top, right, bottom]")?.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
                if c.len() != 4 || c[2] <= c[0] || c[3] <= c[1] {
                    return Err("crop must be [left, top, right, bottom] with right > left and bottom > top".into());
                }
                s.crop = [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0), c[3].clamp(0.0, 1.0)];
            }
            "straighten" => s.angle = num(key, v, -45.0, 45.0)?,
            "perspective_vertical" => s.transform[0] = num(key, v, -100.0, 100.0)?,
            "perspective_horizontal" => s.transform[1] = num(key, v, -100.0, 100.0)?,
            "perspective_aspect" => s.transform[2] = num(key, v, -100.0, 100.0)?,
            "perspective_scale" => s.transform[3] = num(key, v, 50.0, 150.0)?,
            "perspective_x_offset" => s.transform[4] = num(key, v, -100.0, 100.0)?,
            "perspective_y_offset" => s.transform[5] = num(key, v, -100.0, 100.0)?,
            "lens_correction" => s.lens.enabled = v.as_bool().ok_or("lens_correction must be true or false")?,
            other => return Err(format!("Unknown setting {other}. Known: {}", SETTING_NAMES.join(", "))),
        }
    }
    Ok(())
}

/// "17 Nov 14:32 UTC": when an AI version was made.
fn stamp(seconds: u64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (_, m, d) = crate::civil((seconds / 86_400) as i64);
    let t = seconds % 86_400;
    format!("{d} {} {:02}:{:02} UTC", MONTHS[(m - 1) as usize], t / 3600, t / 60 % 60)
}

/// "AI · Claude: exposure, shadows · 17 Nov 14:32 UTC", fitted to the 60 characters a version
/// name may have (the app and what changed are shortened; the prefix and time always stay).
fn ai_label(client: &str, summary: &str, stamp: &str) -> String {
    let tail = format!(" · {stamp}");
    let room = 60usize.saturating_sub(AI_PREFIX.chars().count() + tail.chars().count());
    let mut body: String = format!("{client}: {summary}").chars().take(room).collect();
    if format!("{client}: {summary}").chars().count() > room && room > 1 {
        body = body.chars().take(room - 1).collect::<String>() + "…";
    }
    format!("{AI_PREFIX}{body}{tail}")
}

/// The main settings of an edit in one line, beside the measurements, so the numbers can be
/// related to what was changed.
fn settings_summary(saved: Option<&Saved>) -> Value {
    let Some(s) = saved else { return json!("unedited (Develop's defaults)") };
    let mut parts = Vec::new();
    let names = [(1, "exposure"), (6, "highlights"), (7, "shadows"), (5, "whites"), (8, "blacks"), (4, "vibrance"), (3, "saturation")];
    for (i, name) in names {
        if s.values[i].abs() > 1e-3 {
            parts.push(format!("{name} {}", round_setting(s.values[i])));
        }
    }
    let contrast = contrast_to_slider(s.values[2]);
    if contrast.abs() > 0.05 {
        parts.insert(1, format!("contrast {}", round_setting(contrast)));
    }
    if s.values[0] > 0.0 {
        parts.insert(0, format!("temperature {} K", s.values[0].round()));
    }
    if s.tint.abs() > 1e-3 {
        parts.insert(1.min(parts.len()), format!("tint {}", round_setting(s.tint)));
    }
    for (v, name) in s.presence.iter().zip(["texture", "clarity", "dehaze"]) {
        if v.abs() > 1e-3 {
            parts.push(format!("{name} {}", round_setting(*v)));
        }
    }
    if s.mono {
        parts.push("black & white".into());
    }
    if parts.is_empty() {
        parts.push("only non-slider changes (crop, curve, mixer, retouch...)".into());
    }
    json!(parts.join(", "))
}

fn round_setting(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

fn is_picture(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "tif" | "tiff" | "heic")
}

/// The app's thumbnail of a photo shows its old edit; drop it so it is drawn again.
fn forget_thumbnail(path: &Path) {
    if let Some(file) = settings::thumb_file(path) {
        let _ = std::fs::remove_file(file);
    }
}

fn free_name(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    path
}

/// Render a photo with its edit (PNG, so clipping and the darkest and brightest levels are exact)
/// and measure it. With `focus`, the same render also measures focus on the full-size picture
/// (see `focus.rs`): the report gains `focus`, and the 100% crop of the sharpest area is returned
/// as JPEG bytes. `slot` keeps the temporary files of parallel renders apart.
/// The graphics connection, made on first use and kept for as long as the server runs. The
/// graphics card if it can be reached without a window, else the processor. No window is ever
/// opened.
pub(crate) fn gpu() -> Result<&'static develop_engine::render::Gpu, String> {
    static GPU: std::sync::OnceLock<Result<develop_engine::render::Gpu, String>> = std::sync::OnceLock::new();
    GPU.get_or_init(|| develop_engine::render::Gpu::new(false).or_else(|_| develop_engine::render::Gpu::new(true))).as_ref().map_err(Clone::clone)
}

fn lens_db() -> &'static develop_engine::lens::Database {
    static DB: std::sync::OnceLock<develop_engine::lens::Database> = std::sync::OnceLock::new();
    DB.get_or_init(develop_engine::lens::Database::load)
}

/// Open `photo` with its saved edit, ready to draw.
pub(crate) fn open_photo(photo: &Path, exposure_shift: f32) -> Result<develop_engine::render::Photo<'static>, String> {
    let saved = settings::read_sidecar(photo);
    develop_engine::render::Photo::open(gpu()?, lens_db(), photo, saved.as_ref(), exposure_shift).map_err(|e| format!("Could not open {}: {e}", photo.display()))
}

/// Run Develop's own auto white balance on a photo with its edit (see autowb.rs).
fn auto_wb(photo: &Path, _slot: usize, skin_only: bool) -> Result<Value, String> {
    let gpu = gpu()?;
    let mut opened = open_photo(photo, 0.0)?;
    // Always from the camera's own white balance, as in the app.
    let start = opened.color.as_shot_kelvin;
    let exposure = opened.adjust.exposure;
    let (width, height) = opened.output_size();
    let (w, h) = crate::autowb::probe_size(width, height, 800);
    let probe = |kelvin: f32, tint: f32, shift: f32| {
        opened.adjust.kelvin = kelvin;
        opened.edit.tint = tint;
        opened.adjust.exposure = (exposure + shift).clamp(-5.0, 5.0);
        match opened.render_at(gpu, w, h) {
            Ok(rgb16) => {
                let rgb: Vec<u8> = rgb16.iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect();
                crate::autowb::probe(&rgb, w as usize, h as usize)
            }
            Err(_) => crate::autowb::Probe::default(),
        }
    };
    let outcome = match skin_only {
        false => crate::autowb::solve(start, 0.0, probe),
        true => crate::autowb::solve_skin(start, 0.0, probe),
    };
    Ok(outcome.to_json())
}

fn measure_photo(path: &Path, long_edge: u64, slot: usize, focus: bool, skin: bool) -> Result<(Value, Option<Vec<u8>>), String> {
    let out = std::env::temp_dir().join(format!("develop-mcp-check-{}-{slot}.png", std::process::id()));
    let focus_out = std::env::temp_dir().join(format!("develop-mcp-focus-{}-{slot}.json", std::process::id()));
    let info_out = std::env::temp_dir().join(format!("develop-mcp-info-{}-{slot}.json", std::process::id()));
    let crop_out = crate::focus::crop_path(&focus_out);
    let _ = std::fs::remove_file(&focus_out);
    let _ = std::fs::remove_file(&info_out);
    let mut options = vec![("--export-long", long_edge.to_string()), ("--info-out", info_out.display().to_string())];
    if focus {
        options.push(("--focus-out", focus_out.display().to_string()));
    }
    let rendered = render(path, &out, &options);
    let picture = rendered.and_then(|_| image::open(&out).map_err(|e| format!("Could not read the render: {e}")));
    let _ = std::fs::remove_file(&out);
    let rgb = picture?.to_rgb8();
    let mut report = crate::measure::measure(rgb.as_raw(), rgb.width() as usize, rgb.height() as usize);
    // With `skin`, the skin tone of any faces (see skin.rs), for white balance without neutrals.
    // Skin colour is judged with the faces at 20%: if they are not, the photo is rendered again
    // with its exposure shifted for the measurement only (the edit is not changed).
    if skin {
        let mut reading = crate::skin::measure(rgb.as_raw(), rgb.width() as usize, rgb.height() as usize);
        let mut shift = 0.0;
        for _ in 0..2 {
            let Some(step) = reading["exposure_to_target_stops"].as_f64() else { break };
            if step.abs() < 0.1 {
                break;
            }
            shift = (shift + step).clamp(-5.0, 5.0);
            let out = std::env::temp_dir().join(format!("develop-mcp-skin-{}-{slot}.png", std::process::id()));
            let shifted = render(path, &out, &[("--export-long", long_edge.to_string()), ("--exposure-shift", format!("{shift:.2}"))])
                .and_then(|_| image::open(&out).map_err(|e| e.to_string()));
            let _ = std::fs::remove_file(&out);
            let Ok(shifted) = shifted else { break };
            let shifted = shifted.to_rgb8();
            reading = crate::skin::measure(shifted.as_raw(), shifted.width() as usize, shifted.height() as usize);
        }
        if let Some(obj) = reading.as_object_mut() {
            obj.remove("exposure_to_target_stops");
            obj.insert("measured_with_exposure_shift_stops".into(), json!((shift * 100.0_f64).round() / 100.0));
        }
        report["skin"] = reading;
    }
    // The photo's own white balance, so a temperature change can be made relative to it.
    if let Some(info) = std::fs::read_to_string(&info_out).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        report["white_balance"] = json!({
            "as_shot_temperature": info["as_shot_temperature"],
            "temperature_now": info["temperature"],
            "temperature_stated": info["temperature_stated"],
            "how_to_read": "Kelvin: a higher temperature makes the picture warmer (more yellow), a lower one cooler (bluer). temperature in set_settings is absolute: to warm the photo by 300 K, set as_shot_temperature + 300 (or temperature_now + 300 to build on the current edit); 0 means as shot. tint is relative to the as-shot white balance already (0 = as shot; positive = more magenta, negative = greener). temperature_stated is false when the file does not say what its white balance was (JPEG, HEIC and other finished pictures): its kelvin values are then only a starting point (about 6500 K) to count from, not the light the photo was taken in, and Develop's own panel shows warmer or cooler instead of kelvin; still change it relative to as_shot_temperature.",
        });
    }
    let _ = std::fs::remove_file(&info_out);
    let mut crop = None;
    if focus {
        report["focus"] = std::fs::read_to_string(&focus_out)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| json!("focus could not be measured"));
        crop = std::fs::read(&crop_out).ok();
        let _ = std::fs::remove_file(&focus_out);
        let _ = std::fs::remove_file(&crop_out);
    }
    Ok((report, crop))
}

/// Render `photo` with its saved edit into `out` (JPEG, PNG or TIFF by its name), in this
/// process. `options` are those of Develop's `--export`: `--export-long`, `--export-quality`,
/// `--exposure-shift`, `--info-out` and `--focus-out`.
fn render(photo: &Path, out: &Path, options: &[(&str, String)]) -> Result<(), String> {
    let get = |name: &str| options.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str());
    let number = |name: &str| get(name).and_then(|v| v.parse::<f32>().ok());
    let gpu = gpu()?;
    let mut opened = open_photo(photo, number("--exposure-shift").unwrap_or(0.0))?;
    if let Some(info) = get("--info-out") {
        let info_json = json!({"as_shot_temperature": opened.color.as_shot_kelvin.round(), "temperature": opened.adjust.kelvin.round(), "temperature_stated": opened.color.kelvin_stated});
        let _ = std::fs::write(info, info_json.to_string());
    }
    let (rgb, width, height) = opened.render_full(gpu).map_err(|e| format!("Rendering {} failed: {e}", photo.display()))?;
    let meta = std::mem::take(&mut opened.photo);
    drop(opened); // the picture's GPU memory, before the slow part
    if let Some(focus) = get("--focus-out") {
        if let Err(e) = crate::focus::write(Path::new(focus), &rgb, width, height) {
            eprintln!("Focus measurement failed: {e}");
        }
    }
    let mut export = crate::export::Settings::default();
    if let Some(format) = out.extension().and_then(|e| e.to_str()).and_then(crate::export::Format::from_extension) {
        export.format = format;
    }
    if let Some(quality) = number("--export-quality") {
        export.quality = quality.clamp(1.0, 100.0) as u8;
    }
    if let Some(long) = number("--export-long") {
        export.resize = crate::export::Resize::LongEdge;
        export.resize_value = long;
    }
    crate::export::save(out, rgb, width, height, &export, &meta).map_err(|e| format!("Rendering {} failed: {e}", photo.display()))?;
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn settings_round_trip() {
        let mut s = blank();
        apply_json(&mut s, &json!({"exposure": 0.7, "contrast": 25, "hsl_saturation": {"blue": -40}, "black_and_white": true, "curve": [[0, 0], [0.5, 0.6], [1, 1]]})).unwrap();
        let j = to_json(&s);
        assert!((j["exposure"].as_f64().unwrap() - 0.7).abs() < 1e-6);
        assert!((j["contrast"].as_f64().unwrap() - 25.0).abs() < 1e-3);
        assert_eq!(j["hsl_saturation"]["blue"].as_f64().unwrap(), -40.0);
        assert_eq!(j["black_and_white"], json!(true));
        assert!(apply_json(&mut s, &json!({"nonsense": 1})).is_err());
    }

    #[test]
    fn ai_labels_fit() {
        let label = ai_label("A very long assistant application name", "exposure, shadows, highlights, whites, blacks", "17 Nov 14:32 UTC");
        assert!(label.starts_with(AI_PREFIX));
        assert!(label.ends_with(" · 17 Nov 14:32 UTC"));
        assert!(label.chars().count() <= 60);
        assert_eq!(settings::clean_name(&label), label);
        assert_eq!(stamp(1_763_390_000), "17 Nov 14:33 UTC");
    }

    #[test]
    fn initialize_and_list() {
        let mut server = Server { store: settings::Store::load(), presets: settings::Presets::load(), client: "test".into(), rounds: Default::default(), last_call: None };
        let reply: Value = serde_json::from_str(&server.handle_text(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#).unwrap()).unwrap();
        assert_eq!(reply["result"]["serverInfo"]["name"], "develop");
        assert!(server.handle_text(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        let tools: Value = serde_json::from_str(&server.handle_text(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap()).unwrap();
        assert!(tools["result"]["tools"].as_array().unwrap().len() >= 14);
    }
}

fn strictness_name(s: crate::quick::Strictness) -> &'static str {
    match s {
        crate::quick::Strictness::Relaxed => "relaxed",
        crate::quick::Strictness::Normal => "normal",
        crate::quick::Strictness::Strict => "strict",
    }
}
