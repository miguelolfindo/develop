//! Helping the Develop server make working copies for the phone, in the background: when the
//! library is on a file server that runs Develop server, this computer takes jobs from its
//! queue while the user is not busy in Develop. Nothing to set up: it finds the server by
//! itself, and the server checks that this computer can read the library. It can be paused
//! (remembered: a `phone-helper-paused` file in the settings folder).
//!
//! It also fetches the edits made on the phone, into the settings folder's `phone-edits`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use develop_engine::helper::{self, Controls};
use develop_engine::workcopy;

static USER_PAUSED: AtomicBool = AtomicBool::new(false);

fn paused_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("phone-helper-paused"))
}

/// The first-photo choice between the GPU and the processor, kept between starts.
fn choice_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("phone-helper-gpu.txt"))
}

pub fn user_paused() -> bool {
    USER_PAUSED.load(Ordering::Relaxed)
}

pub fn set_user_paused(paused: bool) {
    USER_PAUSED.store(paused, Ordering::Relaxed);
    if let Some(file) = paused_file() {
        if paused {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&file, "");
        } else {
            let _ = std::fs::remove_file(&file);
        }
    }
}

#[derive(Default)]
pub struct Status {
    /// Set once a server was found.
    pub server: bool,
    pub made: u32,
    /// Phone edits fetched this session.
    pub phone_edits: u32,
    pub problem: Option<String>,
}

pub struct PhoneHelper {
    controls: Controls,
    pub status: Arc<Mutex<Status>>,
}

impl PhoneHelper {
    /// Start looking for a server for these library folders (in the background).
    pub fn start(folders: Vec<PathBuf>) -> Self {
        USER_PAUSED.store(paused_file().is_some_and(|f| f.exists()), Ordering::Relaxed);
        let controls = Controls::default();
        let status = Arc::new(Mutex::new(Status::default()));
        let (c, st) = (controls.clone(), status.clone());
        let _ = std::thread::Builder::new().name("phone helper".into()).spawn(move || run(folders, c, st));
        Self { controls, status }
    }

    /// Called every frame: the helper takes no new job while the user is busy or paused it.
    pub fn set_busy(&self, busy: bool) {
        self.controls.busy.store(busy || user_paused(), Ordering::Relaxed);
    }
}

impl Drop for PhoneHelper {
    fn drop(&mut self) {
        self.controls.stop.store(true, Ordering::Relaxed);
    }
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "Develop".into())
}

fn run(folders: Vec<PathBuf>, controls: Controls, status: Arc<Mutex<Status>>) {
    // Look again now and then: the server may be set up after Develop started.
    let joined = loop {
        if controls.stop.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(j) = helper::find_and_join(&folders, &computer_name()) {
            break j;
        }
        for _ in 0..300 {
            if controls.stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    };
    let (library, key, server) = (joined.library.clone(), joined.key.clone(), joined.server.clone());
    {
        let (joined, controls, status) = (joined.clone(), controls.clone(), status.clone());
        let _ = std::thread::Builder::new().name("phone edits".into()).spawn(move || fetch_phone_edits(&joined, &controls, &status));
    }
    status.lock().unwrap().server = true;
    crate::timing(&format!("phone helper: found the server at {server}"), std::time::Instant::now());

    // The GPU or the processor: decided on the first photo, then kept (redone when the engine
    // or the graphics chip changes).
    let mut maker = workcopy::Maker::new(true);
    let tag = format!("{}|{}", workcopy::version(), maker.gpu_name().unwrap_or("none"));
    let saved = choice_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.strip_prefix(&format!("{tag}|")).map(|v| v.trim() == "gpu"));
    if let Some(use_gpu) = saved {
        maker = maker.with_choice(use_gpu);
    }
    let settings = helper::Settings {
        library,
        server,
        key,
        name: computer_name(),
        speed: helper::rate(),
        temp: std::env::temp_dir().join("develop-helper"),
        maker,
    };
    let saved_choice = AtomicBool::new(saved.is_some());
    helper::run(&settings, &controls, &|msg| {
        let mut st = status.lock().unwrap();
        if msg.starts_with("made ") {
            st.made += 1;
            st.problem = None;
        } else {
            st.problem = Some(msg.trim_start_matches("helper: ").to_string());
        }
        drop(st);
        if !saved_choice.load(Ordering::Relaxed) {
            if let (Some(use_gpu), Some(file)) = (settings.maker.choice(), choice_file()) {
                let _ = std::fs::write(file, format!("{tag}|{}\n", if use_gpu { "gpu" } else { "processor" }));
                crate::timing(&format!("phone helper: {}", settings.maker.note.lock().unwrap()), std::time::Instant::now());
                saved_choice.store(true, Ordering::Relaxed);
            }
        }
    });
}

/// Fetch the edits made on the phone, every minute, into the settings folder's `phone-edits`
/// (one folder per server, under each photo's path in the library). Using them in the library
/// waits for the phone's edit format to be settled.
fn fetch_phone_edits(joined: &helper::Joined, controls: &Controls, status: &Arc<Mutex<Status>>) {
    let Some(dir) = crate::settings::settings_dir().map(|d| d.join("phone-edits").join(&joined.library_id)) else { return };
    let since_file = dir.join("since.txt");
    let mut since: u64 = std::fs::read_to_string(&since_file).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    while !controls.stop.load(Ordering::Relaxed) {
        if let Ok((now, edits)) = helper::phone_edits_since(joined, since) {
            let mut kept = 0;
            for (rel, bytes) in edits {
                if rel.split(['/', '\\']).any(|p| p == ".." || p.is_empty() || p.contains(':')) {
                    continue;
                }
                let path = dir.join(format!("{rel}.dvlp"));
                if path.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::write(&path, bytes).is_ok() {
                    kept += 1;
                }
            }
            status.lock().unwrap().phone_edits += kept;
            since = now;
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(&since_file, since.to_string());
        }
        for _ in 0..60 {
            if controls.stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
