//! Develop server: looks after a photo library on a file server and makes working copies of its
//! raws for the phone. Computers that share the library help: they take jobs from the queue,
//! decode the raws and send the pictures back. The server makes copies itself only while its
//! host has nothing else to do.
//!
//! It runs on a file server as its own program (`develop-server`, options in `USAGE`), and on a
//! Windows or Mac computer beside Develop, which starts it with `--on-computer`, for
//! those who have no file server. It is the same server; on a computer its page answers only that
//! computer (a laptop also joins networks that aren't its owner's), and it stops with Develop.
//!
//! Nothing about the machine is assumed: the threads follow its processor cores and memory, and
//! the space kept for copies follows the free space (both can be set; the space also on the
//! setup page).
//!
//! The library is only ever read. Everything the server keeps (working copies, the edits made on
//! the phone, paired phones and computers, Tailscale's sign-in) goes in the data folder.

mod auto_words;
mod cull;
mod looking;
mod machine;
mod overview;
mod phones;
mod preparing;
mod search;
mod from_computers;
mod small;
mod tailscale;
mod uploads;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use develop_engine::helper::{self, LEASE};
use develop_engine::{files, workcopy};
use tiny_http::{Header, Method, Request, Response};

/// After this many helpers dropped a job, the server stops handing it out and reports it.
const MAX_TRIES: u32 = 3;
/// The server's page, at its address in a browser on the home network.
const PAGE: &str = include_str!("page.html");
/// How many of the photos that just arrived the page shows, and its pictures' long side.
const PAGE_RECENT: usize = 8;
const PAGE_PICTURE: u32 = 400;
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
    /// When a phone last opened this photo: the most recently opened is made first.
    asked: Option<Instant>,
    /// When the one making it started.
    started: Option<Instant>,
}

#[derive(Default)]
struct HelperInfo {
    speed: f32,
    made: u32,
    seconds: f32,
    last_seen: Option<Instant>,
    /// When it last asked for work.
    asked: Option<Instant>,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    next_id: u64,
    helpers: HashMap<String, HelperInfo>,
    failed: HashMap<String, preparing::Failed>,
    made: u32,
    /// Copies made, newest last, numbered: phones ask for those after the number they last saw.
    ready: std::collections::VecDeque<(u64, String)>,
    ready_seq: u64,
    /// About how long making one copy takes here (seconds, a running average).
    per_copy: f32,
    /// This machine's own worker.
    own: preparing::Own,
}

struct Server {
    /// The folders with photos the server was given, by the name shown for each: the folders in
    /// `--library`, and with `--find-mounts` any other folder mounted into the container.
    roots: Vec<(String, PathBuf)>,
    data: PathBuf,
    cache: PathBuf,
    id: String,
    /// Keys given to computers that showed they can read the library (key -> computer name),
    /// kept in the data folder.
    helper_keys: Mutex<HashMap<String, String>>,
    /// Checks waiting for an answer from a computer offering to help.
    checks: Mutex<HashMap<String, Check>>,
    /// The folders of the library that hold photos (inside `library`), shown to the phone. Found
    /// from the library folders of computers that join, or ticked on the setup page; empty means
    /// the whole library. Kept in the data folder.
    photo_folders: Mutex<Vec<String>>,
    /// Folders unticked on the setup page inside a ticked one: never shown to the phone, even
    /// when a computer adds the folder around them again. Kept in the data folder.
    hidden_folders: Mutex<Vec<String>>,
    /// Folders given to the server twice: (the separate mount, the same folder inside another
    /// mount), for example an upload folder mounted on its own and also inside the photos.
    /// It is listed once, at the second place.
    same_as: Vec<(String, String)>,
    queue: Mutex<Queue>,
    /// Woken when a copy is made, for phones waiting to hear about it.
    made_signal: std::sync::Condvar,
    /// Whether computers can find the server by themselves (its discovery port was free).
    discoverable: AtomicBool,
    /// Paused from the setup page (kept between restarts).
    paused: AtomicBool,
    cache_limit: AtomicU64,
    cache_bytes: AtomicU64,
    /// Which copies are kept (chosen on the setup page): `KEEP_RECENT`, `KEEP_ALL` or `KEEP_NONE`.
    keep: AtomicU8,
    /// Where the phone's edits are kept (in the data folder).
    edits: PathBuf,
    /// The fills phones sent with them.
    fills: PathBuf,
    phones: phones::Phones,
    tailscale: tailscale::Tailscale,
    port: u16,
    /// Run by Develop on someone's computer (see `Options`).
    on_computer: bool,
    /// The upload folder and filing rules (see uploads.rs), kept in the data folder.
    uploads: Mutex<uploads::Settings>,
    /// Photos saved by uploads, with the change number they were saved at (for /v1/changes).
    uploaded: Mutex<Vec<(u64, String)>>,
    /// The photos sent lately and the device each came from, which may send its edit after it even to
    /// a folder phones don't see.
    sent_from: Mutex<Vec<(String, String)>>,
    /// Photos filed into the library that its list may not have yet: path, size and time. Held while
    /// one is saved, so the same photo from two phones at once is saved once.
    just_filed: Mutex<Vec<(String, u64, String)>>,
    /// Quick rating asked for from phones, done by a computer running Develop (see cull.rs).
    culls: cull::Culls,
    /// Small thumbnails, a folder's in one file (see small.rs).
    small: small::Small,
    /// Pictures of photos this machine can't open, from the computers (see from_computers.rs).
    from_computers: from_computers::FromComputers,
    /// What else the server's page shows and sets (see overview.rs).
    overview: overview::Overview,
    /// Photos by the people and keywords in them, for phones (see search.rs).
    search: search::Search,
}

/// How the server is started.
#[derive(Default)]
pub struct Options {
    /// The folder whose folders hold the photos (a file server's container).
    pub library: Option<PathBuf>,
    /// Or a file naming each photo folder, one a line (a computer's library).
    pub folders_file: Option<PathBuf>,
    pub data: PathBuf,
    /// The page's port; on a computer, another free one is used when it is taken.
    pub port: Option<u16>,
    pub discovery_port: Option<u16>,
    /// Where it can be reached: every network this machine is on, unless given.
    pub address: Option<std::net::IpAddr>,
    pub cache_limit_gb: Option<f64>,
    pub threads: Option<usize>,
    pub idle_below: Option<f32>,
    pub no_self: bool,
    pub find_mounts: bool,
    pub thumb_size: Option<u32>,
    pub thumb_quality: Option<u8>,
    /// Run by Develop on someone's computer rather than on a file server.
    pub on_computer: bool,
}

pub const USAGE: &str = "(--library DIR | --folders-file FILE) --data DIR [--port 8740] [--discovery-port 8741] [--address 0.0.0.0] [--cache-limit-gb N] [--threads N] [--idle-below 25] [--no-self] [--find-mounts] [--thumb-size 200] [--thumb-quality 60] [--on-computer]";

impl Options {
    /// None when the photo folders or the data folder aren't given.
    pub fn from_args(args: &[String]) -> Option<Options> {
        fn value<T: std::str::FromStr>(args: &[String], flag: &str) -> Option<T> {
            args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok())
        }
        let has = |flag: &str| args.iter().any(|a| a == flag);
        let o = Options {
            library: value(args, "--library"),
            folders_file: value(args, "--folders-file"),
            data: value(args, "--data")?,
            port: value(args, "--port"),
            discovery_port: value(args, "--discovery-port"),
            address: value(args, "--address"),
            cache_limit_gb: value(args, "--cache-limit-gb"),
            threads: value(args, "--threads").filter(|&n| n > 0),
            idle_below: value(args, "--idle-below"),
            no_self: has("--no-self"),
            find_mounts: has("--find-mounts"),
            thumb_size: value(args, "--thumb-size"),
            thumb_quality: value(args, "--thumb-quality"),
            on_computer: has("--on-computer"),
        };
        (o.library.is_some() || o.folders_file.is_some()).then_some(o)
    }
}

/// The page's usual port.
pub const PORT: u16 = develop_engine::find_server::PORT;

/// Run the server. Ends only with the program.
pub fn run(o: Options) -> ! {
    let data = o.data.clone();
    if o.on_computer {
        develop_engine::threads::step_back();
        // Stops with the program that started it, however that ended: its end of this closes.
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            std::process::exit(0);
        });
    }
    // How many processor threads the server's own copies may use (decoding, compressing): as
    // asked, else worked out from this machine.
    let threads = o.threads.unwrap_or_else(auto_threads);
    std::env::set_var("RAYON_NUM_THREADS", threads.to_string());
    let address = o.address.unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
    let discovery_port = o.discovery_port.unwrap_or(helper::DISCOVERY_PORT);
    let idle_below = o.idle_below.unwrap_or(25.0);
    let cache = data.join("cache");
    std::fs::create_dir_all(&cache).unwrap_or_else(|e| die(&format!("data folder {}: {e}", data.display())));
    // Space for copies: chosen on the setup page, else as asked, else from the free space.
    let chosen = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["cache_limit_gb"].as_f64());
    let cache_limit = (chosen.or_else(|| o.cache_limit_gb).unwrap_or_else(|| auto_cache_gb(&data)) * 1e9) as u64;
    let keep = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["keep"].as_str().map(keep_from)).unwrap_or(KEEP_RECENT);
    // How much of the work this machine does: chosen on the page, else as started.
    let own = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["own_work"].as_str().and_then(overview::own_from)).unwrap_or(if o.no_self {
        overview::OWN_NEVER
    } else if o.on_computer {
        // (At a low priority there, and with no other computer to wait for.)
        overview::OWN_ALWAYS
    } else {
        overview::OWN_IDLE
    });
    // Tailscale runs only for those who turned it on; none until they answered.
    let tailscale_on = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["tailscale"].as_bool());
    lock_down();
    let roots = match (&o.folders_file, &o.library) {
        (Some(file), _) => {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            named_folders(&data, text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect())
        }
        (None, Some(library)) => library_roots(library, o.find_mounts.then_some(data.as_path())),
        (None, None) => Vec::new(),
    };
    let same_as = same_folders(&roots);
    for (root, inner) in &same_as {
        println!("{root} is the same folder as {inner}: it is listed once, as {inner}");
    }
    if roots.is_empty() {
        println!("note: the server was given no photo folders; see the setup notes");
    }
    let id = server_id(&data);
    let paused = data.join("paused").exists();
    let (http, port) = listen(address, o.port, o.on_computer.then_some(data.as_path()));
    if o.on_computer {
        let _ = std::fs::write(data.join(helper::RUNNING), serde_json::json!({ "port": port, "id": id, "version": env!("CARGO_PKG_VERSION") }).to_string());
    }
    let helper_keys = std::fs::read(data.join("helpers.json")).ok().and_then(|b| serde_json::from_slice::<HashMap<String, String>>(&b).ok()).unwrap_or_default();
    let server = Arc::new(Server {
        edits: data.join("phone-edits"),
        fills: data.join("phone-fills"),
        uploads: Mutex::new(uploads::load(&data)),
        uploaded: Mutex::new(Vec::new()),
        sent_from: Mutex::new(Vec::new()),
        just_filed: Mutex::new(Vec::new()),
        culls: cull::Culls::default(),
        small: small::Small::new(&data, o.thumb_size, o.thumb_quality),
        from_computers: from_computers::FromComputers::new(&data),
        overview: overview::Overview::new(&data, own, threads),
        search: search::Search::new(&data),
        roots,
        cache_bytes: AtomicU64::new(folder_size(&cache)),
        cache,
        id,
        helper_keys: Mutex::new(helper_keys),
        checks: Mutex::new(HashMap::new()),
        photo_folders: Mutex::new(std::fs::read(data.join("photo-folders.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()),
        hidden_folders: Mutex::new(std::fs::read(data.join("hidden-folders.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()),
        same_as,
        queue: Mutex::new(Queue { next_id: 1, ..Default::default() }),
        made_signal: std::sync::Condvar::new(),
        discoverable: AtomicBool::new(true),
        paused: AtomicBool::new(paused),
        cache_limit: AtomicU64::new(cache_limit),
        keep: AtomicU8::new(keep),
        phones: phones::Phones::load(&data),
        tailscale: if o.on_computer { tailscale::Tailscale::none(&data) } else { tailscale::Tailscale::new(&data, tailscale_on) },
        port,
        on_computer: o.on_computer,
        data,
    });

    println!("develop-server {} (working copies {}) on port {port}, photo folders [{}], {threads} threads, {:.0} GB for copies", env!("CARGO_PKG_VERSION"), workcopy::version(), server.roots.iter().map(|r| r.0.as_str()).collect::<Vec<_>>().join(", "), cache_limit as f64 / 1e9);
    {
        let id = server.id.clone();
        let server = server.clone();
        std::thread::spawn(move || answer_discovery(&server, &id, address, port, discovery_port));
    }
    // Small thumbnails, on as many threads as the server's copies use.
    for _ in 0..threads {
        let server = server.clone();
        std::thread::spawn(move || server.small.work(&|rel| resolve(&server, rel).ok(), &|rel, path, side| server.from_computers.preview(rel, path, side)));
    }
    {
        let server = server.clone();
        std::thread::spawn(move || preparing::watch(server, move |s, generation| self_worker(s, idle_below, generation)));
    }
    {
        // The page's folder counts and pictures.
        let server = server.clone();
        std::thread::spawn(move || {
            let s = &*server;
            s.overview.work(&|rel| s.real(rel), &|rel| shown(s, rel), &|rel| thumb(s, rel, PAGE_PICTURE).is_ok(), &|| s.paused.load(Ordering::Relaxed))
        });
    }
    {
        let server = server.clone();
        std::thread::spawn(move || {
            let s = &*server;
            let tops = || {
                let chosen = s.photo_folders.lock().unwrap().clone();
                if !chosen.is_empty() {
                    return chosen.iter().map(|f| canonical(s, f)).collect();
                }
                // Everything, with a folder given twice looked in where it is listed.
                s.roots.iter().map(|r| r.0.clone()).filter(|r| canonical(s, r) == *r).collect()
            };
            s.search.work(&search::Around {
                tops: &tops,
                real: &|rel| s.real(rel),
                shown: &|rel| shown(s, rel),
                waiting: &|path| waiting_words(s, path),
                wait: &|| s.paused.load(Ordering::Relaxed),
            })
        });
    }
    {
        let server = server.clone();
        std::thread::spawn(move || looking::work(&server, idle_below));
    }
    {
        // "Don't keep copies": every few minutes, those not used for a while go.
        let server = server.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(300));
            if server.keep.load(Ordering::Relaxed) == KEEP_NONE {
                trim_cache(&server);
            }
        });
    }
    {
        // Fills phones sent that no edit names any more.
        let server = server.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(10 * 60));
            if server.fills.is_dir() {
                if let Ok(gone @ 1..) = develop_engine::leftover::clear(&server.fills, &server.edits, phones::now()) {
                    println!("{gone} fills no edit uses any more deleted");
                }
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        });
    }
    // Enough for phones waiting to hear about new copies, beside everything else.
    let threads: Vec<_> = (0..16)
        .map(|_| {
            let (http, server) = (http.clone(), server.clone());
            std::thread::spawn(move || {
                for request in http.incoming_requests() {
                    // One request that goes wrong gets an error; this thread answers the next.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(&server, request)));
                }
            })
        })
        .collect();
    for t in threads {
        let _ = t.join();
    }
    die("stopped answering")
}

/// Open the page's port. On a computer nobody should have to look for a free one: when none was
/// asked for and the usual one is taken, the next ones are tried. The one found first is kept (in
/// the data folder, `on_computer`), as paired phones go on using it.
fn listen(address: std::net::IpAddr, asked: Option<u16>, on_computer: Option<&Path>) -> (Arc<tiny_http::Server>, u16) {
    let first = asked.unwrap_or(PORT);
    let kept = on_computer.filter(|_| asked.is_none()).map(|d| d.join("port"));
    let before: Option<u16> = kept.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.trim().parse().ok());
    if let Some(port) = before {
        // A server that has only just ended may hold it for a moment longer.
        for _ in 0..10 {
            if let Ok(http) = tiny_http::Server::http((address, port)) {
                return (Arc::new(http), port);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
    let mut last = String::new();
    for port in first..first.saturating_add(if kept.is_some() { 40 } else { 1 }) {
        // The discovery port is for finding the server.
        if port == helper::DISCOVERY_PORT && port != first {
            continue;
        }
        match tiny_http::Server::http((address, port)) {
            Ok(http) => {
                if let Some(f) = kept.as_ref().filter(|_| before.is_none()) {
                    let _ = std::fs::write(f, port.to_string());
                }
                return (Arc::new(http), port);
            }
            Err(e) => last = format!("port {port}: {e}"),
        }
    }
    die(&last)
}

fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries.flatten().map(|e| match e.metadata() {
        Ok(m) if m.is_dir() => folder_size(&e.path()),
        Ok(m) => m.len(),
        Err(_) => 0,
    }).sum()
}

/// When started as root (as a file server's container setup does by default), give up every
/// right but reading and writing files whatever their permissions (to read the photo folders
/// and write the data folder), and never gain any back: the same as the security lines a
/// setup file can give, for setups that can't. Tailscale, started later, inherits this.
#[cfg(target_os = "linux")]
fn lock_down() {
    // SAFETY: plain system calls on this process, with arguments of the documented types.
    unsafe {
        if libc::geteuid() != 0 {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
            return;
        }
        // CAP_CHOWN (uploads belong to the owner of the folder they go in), CAP_DAC_OVERRIDE,
        // CAP_DAC_READ_SEARCH
        const KEEP: [u32; 3] = [0, 1, 2];
        for cap in 0..64u32 {
            if !KEEP.contains(&cap) {
                libc::prctl(libc::PR_CAPBSET_DROP, cap as libc::c_ulong, 0, 0, 0);
            }
        }
        #[repr(C)]
        struct Header {
            version: u32,
            pid: i32,
        }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Data {
            effective: u32,
            permitted: u32,
            inheritable: u32,
        }
        let mut header = Header { version: 0x2008_0522, pid: 0 };
        // Keep only those of the three that this process has (a setup file may have given one).
        let mut now = [Data { effective: 0, permitted: 0, inheritable: 0 }; 2];
        libc::syscall(libc::SYS_capget, &mut header as *mut Header, now.as_mut_ptr());
        let keep = KEEP.iter().fold(0, |k, cap| k | (1u32 << cap)) & now[0].permitted;
        let data = [Data { effective: keep, permitted: keep, inheritable: 0 }, Data { effective: 0, permitted: 0, inheritable: 0 }];
        let ok = libc::syscall(libc::SYS_capset, &mut header as *mut Header, data.as_ptr()) == 0;
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        println!("{}", if ok { "running with only the right to read and write files" } else { "note: could not give up rights" });
    }
}

#[cfg(not(target_os = "linux"))]
fn lock_down() {}

/// Threads for the server's own copies: one core left for the file server's other work (the
/// rule the desktop app uses too, see `develop_engine::threads`), and half a GB of memory each,
/// with half a GB to spare (2 threads on 61-megapixel raws peaked at 0.6 GB in all). Both are
/// read inside the container, so limits set on it count.
fn auto_threads() -> usize {
    let by_cores = develop_engine::threads::spare();
    let by_memory = machine::free_memory().map(|m| ((m.saturating_sub(500_000_000) / 500_000_000) as usize).max(1)).unwrap_or(by_cores);
    by_cores.min(by_memory)
}

/// Space for copies when none was chosen: a tenth of the free space where they are kept, between
/// 2 and 20 GB.
/// Keep the most recently used copies, up to the space limit (the default).
const KEEP_RECENT: u8 = 0;
/// Keep every copy: no limit. A copy is about 0.7 MB whatever the camera (2048 pixels long).
const KEEP_ALL: u8 = 1;
/// Keep copies only while they are in use: removed once unused for `UNUSED_FOR`.
const KEEP_NONE: u8 = 2;
/// How long a copy is kept after it was last used, when copies aren't kept.
const UNUSED_FOR: std::time::Duration = std::time::Duration::from_secs(3600);

fn keep_from(name: &str) -> u8 {
    match name {
        "all" => KEEP_ALL,
        "none" => KEEP_NONE,
        _ => KEEP_RECENT,
    }
}

fn keep_name(keep: u8) -> &'static str {
    match keep {
        KEEP_ALL => "all",
        KEEP_NONE => "none",
        _ => "recent",
    }
}

/// Whether the copies, at `total` bytes, should be trimmed now.
fn over_limit(s: &Server, total: u64) -> bool {
    s.keep.load(Ordering::Relaxed) == KEEP_RECENT && total > s.cache_limit.load(Ordering::Relaxed)
}

/// Save one of the setup page's copy settings, keeping the others as they were (a limit not
/// chosen stays worked out from the free space).
fn save_setting(s: &Server, key: &str, value: serde_json::Value) {
    let file = s.data.join("settings.json");
    let mut v = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({}));
    v[key] = value;
    let _ = std::fs::write(&file, serde_json::to_vec_pretty(&v).unwrap_or_default());
}

fn auto_cache_gb(data: &Path) -> f64 {
    machine::free_space(data).map_or(20.0, |b| (b as f64 / 1e9 / 10.0).clamp(2.0, 20.0)).round()
}

fn die(msg: &str) -> ! {
    eprintln!("develop-server: {msg}");
    std::process::exit(1);
}

/// This server's identity, made on first start and kept in the data folder.
fn server_id(data: &Path) -> String {
    let file = data.join("server.json");
    if let Some(id) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["id"].as_str().map(str::to_string)) {
        return id;
    }
    let id = hex(8);
    std::fs::write(&file, serde_json::to_vec_pretty(&serde_json::json!({ "id": id })).unwrap_or_default()).unwrap_or_else(|e| die(&format!("could not write {}: {e}", file.display())));
    id
}

fn hex(n: usize) -> String {
    use rand::Rng;
    (0..n).map(|_| format!("{:02x}", rand::thread_rng().gen::<u8>())).collect()
}

/// A check sent to a computer offering to help: the answer, and which of its folders are which
/// folders here.
struct Check {
    name: String,
    answer: String,
    folders: Vec<(usize, String)>,
    at: Instant,
}

/// Where one of a computer's library folders is in this library: a folder ending in the same
/// folder names, or else one near the top, that holds the same photos (same path inside the
/// folder, same size).
fn find_folder(s: &Server, folder: &serde_json::Value) -> Option<(String, Vec<(String, u64)>)> {
    let samples: Vec<(String, u64)> = folder["samples"].as_array()?.iter().filter_map(|x| {
        let path = x["path"].as_str()?;
        let ok = !path.split('/').any(|p| p.is_empty() || p == "." || p == ".." || p.contains(':'));
        ok.then(|| (path.to_string(), x["size"].as_u64().unwrap_or(0)))
    }).take(5).collect();
    if samples.is_empty() {
        return None;
    }
    let holds = |dir: &str| samples.iter().all(|(p, size)| std::fs::metadata(s.real(dir).join(p)).is_ok_and(|m| m.is_file() && m.len() == *size));
    let clean = |p: &&str| !p.is_empty() && *p != "." && *p != ".." && !p.starts_with('.');
    let tail: Vec<&str> = folder["tail"].as_str().unwrap_or("").split('/').filter(clean).collect();
    // Same folder names, longest first, in the library or in one of the folders at its top (on a
    // file server, each shared folder the container was given).
    let tops = subfolders(s, "");
    for k in 0..tail.len() {
        let names = tail[k..].join("/");
        for base in std::iter::once("").chain(tops.iter().map(String::as_str)) {
            let dir = if base.is_empty() { names.clone() } else { format!("{base}/{names}") };
            if s.real(&dir).is_dir() && holds(&dir) {
                return Some((dir, samples));
            }
        }
    }
    // Else look through the library's folders, nearest the top first (at most 4 levels down and
    // 3000 folders, so a huge library is not walked in full).
    let mut queue = std::collections::VecDeque::from([(String::new(), 0)]);
    let mut seen = 0;
    while let Some((dir, depth)) = queue.pop_front() {
        if holds(&dir) {
            return Some((dir, samples));
        }
        seen += 1;
        if seen > 3000 {
            break;
        }
        if depth < 4 {
            queue.extend(subfolders(s, &dir).into_iter().map(|d| (d, depth + 1)));
        }
    }
    None
}

/// The photo folders the server was given: the folders inside `library`, and with `mounts` (the
/// data folder, which isn't one) every other folder mounted into the container, wherever it was
/// mounted. A file server's container setup asks where to mount each folder; any place works.
fn library_roots(library: &Path, mounts: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let mut add = |path: PathBuf| {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.starts_with(['.', '@', '#'])) else { return };
        if !path.is_dir() || roots.iter().any(|r| r.1 == path) {
            return;
        }
        let mut shown = name.clone();
        let mut n = 2;
        while roots.iter().any(|r| r.0 == shown) {
            shown = format!("{name} ({n})");
            n += 1;
        }
        roots.push((shown, path));
    };
    for e in std::fs::read_dir(library).into_iter().flatten().flatten() {
        add(e.path());
    }
    if let Some(data) = mounts {
        let system = ["/proc", "/sys", "/dev", "/etc", "/run", "/tmp", "/var", "/usr", "/opt", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/root", "/home"];
        let info = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        for line in info.lines() {
            // Field 5 is where it is mounted (spaces written as \040).
            let Some(at) = line.split(' ').nth(4).map(|m| m.replace("\\040", " ")) else { continue };
            let at = PathBuf::from(at);
            let inside = |p: &Path| at == p || at.starts_with(p);
            if at == Path::new("/") || system.iter().any(|d| inside(Path::new(d))) || inside(data) || inside(library) {
                continue;
            }
            add(at);
        }
    }
    roots.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    roots
}

/// The photo folders of a computer's library, each with the name phones see it by: the folder's
/// own. Names are kept, so that adding a second folder of the same name changes nothing for the
/// first. A folder inside another one of the list comes with that one.
fn named_folders(data: &Path, folders: Vec<PathBuf>) -> Vec<(String, PathBuf)> {
    let file = data.join("folder-names.json");
    let mut names: std::collections::BTreeMap<String, String> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    for (i, f) in folders.iter().enumerate() {
        if folders.iter().enumerate().any(|(j, o)| (f != o && f.starts_with(o)) || (f == o && j < i)) {
            continue;
        }
        let key = f.to_string_lossy().into_owned();
        let name = names.get(&key).cloned().unwrap_or_else(|| {
            let own = place_name(f);
            let free = |n: &String| !names.values().any(|v| v.to_lowercase() == n.to_lowercase());
            std::iter::once(own.clone()).chain((2..).map(|n| format!("{own} ({n})"))).find(free).unwrap()
        });
        names.insert(key, name.clone());
        roots.push((name, f.clone()));
    }
    let _ = std::fs::write(&file, serde_json::to_vec_pretty(&names).unwrap_or_default());
    roots.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    roots
}

/// What to call a folder: its own name; for a whole drive or shared folder, the drive's letter
/// or the share's name.
fn place_name(f: &Path) -> String {
    let own = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| {
        f.to_string_lossy().split(['/', '\\']).filter(|p| !p.is_empty()).last().unwrap_or("").to_owned()
    });
    let own = own.trim_end_matches(':').trim_start_matches(['.', '@', '#']);
    if own.is_empty() { "Photos".into() } else { own.to_owned() }
}

impl Server {
    /// The queue. Should a thread ever have ended while it held it, the others carry on.
    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where `rel` (a path inside the library: a photo folder's name, then the path inside it)
    /// is on this machine.
    fn real(&self, rel: &str) -> PathBuf {
        let rel = rel.trim_matches(['/', '\\']);
        let (first, rest) = rel.split_once(['/', '\\']).unwrap_or((rel, ""));
        match self.roots.iter().find(|r| r.0 == first) {
            Some(r) if rest.is_empty() => r.1.clone(),
            Some(r) => r.1.join(rest),
            None => PathBuf::from("/nonexistent-develop-folder"),
        }
    }
}

/// The folders inside `rel` (paths inside the library), leaving out hidden and system folders.
fn subfolders(s: &Server, rel: &str) -> Vec<String> {
    if rel.trim_matches('/').is_empty() {
        return s.roots.iter().map(|r| r.0.clone()).collect();
    }
    let mut out: Vec<String> = std::fs::read_dir(s.real(rel)).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with(['.', '@', '#']))
        .map(|n| if rel.is_empty() { n } else { format!("{rel}/{n}") })
        .collect();
    out.sort_by(|a, b| files::natural_cmp(a, b));
    out
}

/// A computer offers to help. It describes the folders in Develop's library on that computer
/// (folder names and a few photos); the server finds them here and asks for a fingerprint of
/// part of one photo, which only a computer that can read the library can give.
fn helper_join(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    use rand::Rng;
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let name: String = v["helper"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(60).collect();
    if name.is_empty() || name == SELF {
        return json(400, serde_json::json!({ "error": "helper needs a name" }));
    }
    if v["version"].as_str() != Some(workcopy::version().as_str()) {
        return json(409, serde_json::json!({ "error": format!("this server makes working copies {}; update Develop to help", workcopy::version()) }));
    }
    let mut found = Vec::new();
    for (i, f) in v["folders"].as_array().into_iter().flatten().take(50).enumerate() {
        if let Some((dir, samples)) = find_folder(s, f) {
            found.push((i, dir, samples));
        }
    }
    if found.is_empty() {
        return json(404, serde_json::json!({ "error": "none of this computer's library folders are in the server's library" }));
    }
    let mut rng = rand::thread_rng();
    let (i, dir, samples) = &found[rng.gen_range(0..found.len())];
    let (sample, size) = &samples[rng.gen_range(0..samples.len())];
    if *size < helper::PROOF_BYTES * 2 {
        return json(404, serde_json::json!({ "error": "photos too small to check" }));
    }
    let offset = rng.gen_range(0..size - helper::PROOF_BYTES);
    let mut bytes = vec![0u8; helper::PROOF_BYTES as usize];
    let read = (|| -> std::io::Result<()> {
        use std::io::Seek;
        let mut f = std::fs::File::open(s.real(dir).join(sample))?;
        f.seek(std::io::SeekFrom::Start(offset))?;
        f.read_exact(&mut bytes)
    })();
    if read.is_err() {
        return json(500, serde_json::json!({ "error": "could not read the library" }));
    }
    let (id, nonce) = (hex(12), hex(16));
    let mut checks = s.checks.lock().unwrap();
    checks.retain(|_, c| c.at.elapsed() < Duration::from_secs(60));
    if checks.len() > 50 {
        return json(429, serde_json::json!({ "error": "too many offers to help; try again in a minute" }));
    }
    let folders = found.iter().map(|(i, d, _)| (*i, d.clone())).collect();
    checks.insert(id.clone(), Check { name, answer: helper::proof(&nonce, &bytes), folders, at: Instant::now() });
    json(200, serde_json::json!({ "id": id, "folder": i, "sample": sample, "offset": offset, "len": helper::PROOF_BYTES, "nonce": nonce }))
}

/// The computer's answer: a key if it is right. Which folders phones see stays as it is: only
/// the person at the server's page chooses that.
fn helper_prove(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let check = s.checks.lock().unwrap().remove(v["id"].as_str().unwrap_or(""));
    let Some(check) = check.filter(|c| c.at.elapsed() < Duration::from_secs(60)) else {
        return json(403, serde_json::json!({ "error": "check expired; offer again" }));
    };
    if v["answer"].as_str() != Some(check.answer.as_str()) {
        return json(403, serde_json::json!({ "error": "this computer could not read the photo the server asked about" }));
    }
    let key = hex(24);
    {
        let mut keys = s.helper_keys.lock().unwrap();
        // One key per computer name: an older one is replaced.
        keys.retain(|_, n| *n != check.name);
        keys.insert(key.clone(), check.name.clone());
        let _ = std::fs::write(s.data.join("helpers.json"), serde_json::to_vec_pretty(&*keys).unwrap_or_default());
    }
    println!("{} can help now", check.name);
    let folders: Vec<_> = check.folders.iter().map(|(i, d)| serde_json::json!({ "folder": i, "server": d })).collect();
    json(200, serde_json::json!({ "helper_key": key, "library_id": s.id, "folders": folders }))
}

fn inside(dir: &str, parent: &str) -> bool {
    parent.is_empty() || dir == parent || dir.strip_prefix(parent).is_some_and(|r| r.starts_with('/'))
}

/// Add a photo folder, unless a folder it's in is already one; folders inside it are dropped.
fn add_photo_folder(list: &mut Vec<String>, dir: &str) {
    if list.iter().any(|p| inside(dir, p)) {
        return;
    }
    list.retain(|p| !inside(p, dir));
    list.push(dir.to_string());
    list.sort();
}

fn save_photo_folders(s: &Server, list: Vec<String>) {
    let _ = std::fs::write(s.data.join("photo-folders.json"), serde_json::to_vec_pretty(&list).unwrap_or_default());
    *s.photo_folders.lock().unwrap() = list;
    s.search.look_again();
}

/// Whether the phone may see `rel`: inside a photo folder (or anywhere, before any is chosen).
fn shown(s: &Server, rel: &str) -> bool {
    let rel = canonical(s, &rel.trim_matches(['/', '\\']).replace('\\', "/"));
    if s.hidden_folders.lock().unwrap().iter().any(|h| inside(&rel, h)) {
        return false;
    }
    let list = s.photo_folders.lock().unwrap();
    list.is_empty() || list.iter().any(|p| inside(&rel, p))
}

/// The file of the fill `name`, if an edit of this photo names it: the one in the library, else the
/// one a phone sent.
fn fill_of(s: &Server, rel: &str, photo: &Path, name: &str) -> Option<Vec<u8>> {
    use develop_engine::remove;
    if !develop_engine::removals::is_name(name) {
        return None;
    }
    let beside = develop_engine::dvlp::read_file(&develop_engine::dvlp::sidecar_path(photo)).ok().flatten().unwrap_or_default();
    let sent = || phones::load_edit_with(&s.edits, rel).is_some_and(|(b, ..)| String::from_utf8_lossy(&b).contains(name));
    if !beside.contains(name) && !sent() {
        return None;
    }
    // No higher than the folder the server was given.
    let top = s.roots.iter().map(|r| r.1.as_path()).filter(|r| photo.starts_with(r)).min_by_key(|r| r.components().count())?;
    let file = remove::in_library(photo, name, Some(top)).unwrap_or_else(|| remove::file(&s.fills, name));
    std::fs::read(file).ok().filter(|b| b.len() <= remove::MOST_BYTES)
}

/// What a phone is called where its key itself must not be kept.
fn phone_id(key: &str) -> String {
    format!("phone {}", key.chars().take(16).collect::<String>())
}

/// A photo this phone sent itself: just now, or one whose edit here is the phone's own. `key`: the phone's.
fn own_photo(s: &Server, rel: &str, key: Option<String>) -> bool {
    key.is_some_and(|k| sent_by(s, rel, &phone_id(&k)))
}

fn sent_by(s: &Server, rel: &str, phone: &str) -> bool {
    let path = canonical(s, rel);
    s.sent_from.lock().unwrap().iter().any(|(p, by)| *p == path && by == phone) || phones::sent_by(&s.edits, rel, phone)
}

/// An edit file, with who made it, when, and where it is from ("phone", "library" or "start").
fn edit_answer(bytes: Vec<u8>, by: &str, saved: u64, from: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(bytes)
        .with_header(Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap())
        .with_header(Header::from_bytes("X-Develop-By", helper::percent_encode(by)).unwrap())
        .with_header(Header::from_bytes("X-Develop-Saved", saved.to_string()).unwrap())
        .with_header(Header::from_bytes("X-Develop-From", from).unwrap())
}

/// A path inside a folder given twice, through its own mount, where the server may be allowed
/// to write (the copy inside the photos is usually read-only).
fn write_place(s: &Server, rel: &str) -> String {
    for (root, inner) in &s.same_as {
        if inside(rel, inner) {
            return format!("{root}{}", &rel[inner.len()..]);
        }
    }
    rel.to_owned()
}

/// A path through a folder given twice, as the place it is listed (see `same_as`).
fn canonical(s: &Server, rel: &str) -> String {
    for (root, inner) in &s.same_as {
        if inside(rel, root) {
            return format!("{inner}{}", &rel[root.len()..]);
        }
    }
    rel.to_owned()
}

/// Folders given to the server twice (the same folder on the disk, mounted at two places):
/// a mount that is also a folder, one or two levels down, inside another mount.
fn same_folders(roots: &[(String, PathBuf)]) -> Vec<(String, String)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        let mut out = Vec::new();
        for (name, dir) in roots {
            let Some(want) = id(dir) else { continue };
            'others: for (other, odir) in roots.iter().filter(|r| r.0 != *name) {
                let mut level: Vec<(String, PathBuf)> = vec![(other.clone(), odir.clone())];
                for _ in 0..2 {
                    let mut next = Vec::new();
                    for (rel, d) in &level {
                        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                                continue;
                            }
                            let child = (format!("{rel}/{}", e.file_name().to_string_lossy()), e.path());
                            if id(&child.1) == Some(want) {
                                out.push((name.clone(), child.0));
                                break 'others;
                            }
                            next.push(child);
                        }
                    }
                    level = next;
                }
            }
        }
        out
    }
    #[cfg(not(unix))]
    {
        let _ = roots;
        Vec::new()
    }
}

/// Answer computers and phones looking for the server. If the port is taken, the server still
/// works; Develop then needs its address (DEVELOP_SERVER on computers, typed on the phone).
fn answer_discovery(s: &Server, library_id: &str, address: std::net::IpAddr, port: u16, discovery_port: u16) {
    let Ok(socket) = std::net::UdpSocket::bind((address, discovery_port)) else {
        eprintln!("develop-server: discovery port {discovery_port} is taken, so computers can't find the server by themselves; give them its address, or choose another port with --discovery-port");
        s.discoverable.store(false, Ordering::Relaxed);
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

fn cull_answer(a: cull::Answer) -> Response<std::io::Cursor<Vec<u8>>> {
    let cull::Answer::Json(code, v) = a;
    json(code, v)
}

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

/// Every value given under this name.
fn queries(url: &str, name: &str) -> Vec<String> {
    let q = url.split_once('?').map_or("", |u| u.1);
    q.split('&').filter_map(|kv| kv.split_once('=')).filter(|(k, _)| *k == name).map(|(_, v)| percent_decode(v)).collect()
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

/// Who sent a request.
#[derive(PartialEq)]
enum Who {
    /// A computer that shares the library (it has the library key).
    Helper,
    /// A paired phone, by name.
    Phone(String),
    Nobody,
}

/// The setup page answers only on the home network (and through a VPN into it: those give
/// private addresses, or Tailscale's own 100.64-127).
fn from_home(r: &Request) -> bool {
    match r.remote_addr().map(|a| a.ip()) {
        Some(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])),
        Some(std::net::IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        None => false,
    }
}

/// Sent to anyone else who opens the page of a server on someone's computer.
const ELSEWHERE: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Develop server</title><p style='font:16px sans-serif;max-width:40em;margin:3em auto;padding:0 1em'>This is Develop's server. Its page opens only on the computer it runs on: there, choose <b>Server page</b> from Develop's icon.</p>";

/// Whether a request comes from this computer itself, asked for by an address of this computer
/// (a web page elsewhere can point a name of its own at it).
fn from_here(r: &Request) -> bool {
    let local = r.remote_addr().is_some_and(|a| a.ip().is_loopback());
    let host = header(r, "Host").unwrap_or_default();
    let host = host.rsplit_once(':').map_or(host.as_str(), |h| h.0);
    local && matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn handle(s: &Arc<Server>, mut r: Request) {
    let url = r.url().to_string();
    let path = url.split('?').next().unwrap_or("").to_string();
    let method = r.method().clone();
    let mut body = Vec::new();
    if matches!(method, Method::Post | Method::Put) && r.as_reader().take(512 << 20).read_to_end(&mut body).is_err() {
        let _ = r.respond(json(400, serde_json::json!({ "error": "could not read the request" })));
        return;
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();

    // Open to anyone who can reach the server: hello, and pairing (which needs the code).
    match (&method, parts.as_slice()) {
        (Method::Get, ["v1", "hello"]) => {
            let _ = r.respond(json(200, serde_json::json!({ "app": "develop-server", "version": env!("CARGO_PKG_VERSION"), "workcopy": workcopy::version(), "library_id": s.id, "checks": s.culls.checks(), "features": ["cull_status", "fills", develop_engine::keywords::FEATURE, "library", "search", "thumbs", "tiny", "words"] })));
            return;
        }
        (Method::Post, ["v1", "helpers", "join"]) => {
            let _ = r.respond(helper_join(s, &body));
            return;
        }
        (Method::Post, ["v1", "helpers", "prove"]) => {
            let _ = r.respond(helper_prove(s, &body));
            return;
        }
        (Method::Post, ["v1", "pair"]) => {
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let response = match s.phones.pair(v["code"].as_str().unwrap_or(""), v["name"].as_str().unwrap_or("")) {
                Ok(key) => json(200, serde_json::json!({ "device_key": key, "library_id": s.id })),
                Err(e) => json(403, serde_json::json!({ "error": e })),
            };
            let _ = r.respond(response);
            return;
        }
        _ => {}
    }
    if parts.first() == Some(&"admin") || path == "/" {
        let response = if s.on_computer && !from_here(&r) {
            Response::from_data(ELSEWHERE.as_bytes().to_vec()).with_status_code(403).with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap())
        } else if from_home(&r) { admin(s, &method, &parts, &url, &body) } else { json(403, serde_json::json!({ "error": "the setup page is only open on the home network" })) };
        let _ = r.respond(response);
        return;
    }

    let who = if header(&r, "X-Develop-Key").is_some_and(|k| s.helper_keys.lock().unwrap().contains_key(&k)) {
        Who::Helper
    } else if let Some(name) = header(&r, "X-Develop-Device").and_then(|k| s.phones.check(&k)) {
        Who::Phone(name)
    } else {
        Who::Nobody
    };
    if who == Who::Nobody {
        let _ = r.respond(json(401, serde_json::json!({ "error": "wrong or missing key" })));
        return;
    }
    let helper_name = header(&r, "X-Develop-Helper").unwrap_or_default();
    // (What is asked is done only for a computer: refused, it leaves no trace.)
    let helper_only = |done: &dyn Fn() -> Response<std::io::Cursor<Vec<u8>>>| if who == Who::Helper { done() } else { json(403, serde_json::json!({ "error": "for computers that share the library" })) };
    let response = match (&method, parts.as_slice()) {
        (Method::Get, ["v1", "status"]) => status(s),
        (Method::Get, ["v1", "list"]) => list(s, &query(&url, "dir").unwrap_or_default(), query(&url, "tiny").and_then(|n| n.parse().ok()).unwrap_or(0)),
        (Method::Get, ["v1", "tags"]) => {
            let (t, folders) = s.search.tags(&|f| shown(s, f));
            let list = |tags: Vec<develop_engine::library::Tag<String>>| tags.into_iter().map(|t| serde_json::json!({ "name": t.text, "photos": t.photos, "cover": t.cover })).collect::<Vec<_>>();
            json(200, serde_json::json!({
                "people": list(t.people), "keywords": list(t.keywords), "cameras": list(t.cameras), "lenses": list(t.lenses), "folders": list(folders),
                "first": t.first, "last": t.last, "updating": s.search.updating(),
            }))
        }
        (Method::Get, ["v1", "search"]) => found(s, &url),
        (Method::Get, ["v1", "library"]) => {
            let small = header(&r, "Accept-Encoding").is_some_and(|e| e.to_lowercase().contains("gzip"));
            library_page(s, &url, small)
        }
        (Method::Post, ["v1", "library"]) => helper_only(&|| library_told(s, &body)),
        (Method::Get, ["v1", "pictures"]) => helper_only(&|| pictures_asked(s, &url, &helper_name)),
        (Method::Post, ["v1", "pictures"]) => helper_only(&|| picture_told(s, &url, &body)),
        (Method::Get, ["v1", "words"]) => helper_only(&|| words_asked(s, &url)),
        (Method::Post, ["v1", "words"]) => helper_only(&|| words_told(s, &body)),
        (Method::Post, ["v1", "words", "refuse"]) => {
            let refused = develop_engine::phone_search::read_refused(&String::from_utf8_lossy(&body));
            // (A phone only for photos it may see.)
            let place = |p: String| canonical(s, &p.trim_matches(['/', '\\']).replace('\\', "/"));
            s.search.refuse_words(refused.into_iter().map(|(p, w)| (place(p), w)).filter(|(p, _)| who == Who::Helper || shown(s, p)).collect());
            json(200, serde_json::json!({}))
        }
        (Method::Get, ["v1", "copy"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            if who != Who::Helper && shown(s, &rel) {
                if let Ok(path) = resolve(s, &rel).and_then(|p| if is_picture(&p) { Ok(p) } else { Err((0, String::new())) }) {
                    let answer = std::fs::metadata(&path).map_err(|_| (404, "no such photo".to_string())).and_then(|m| picture_copy(s, &rel, &path, &m));
                    match answer.and_then(|(f, t)| std::fs::File::open(&f).map(|f| (f, t)).map_err(|e| (500, e.to_string()))) {
                        Ok((file, mime)) => {
                            let _ = r.respond(Response::from_file(file).with_header(Header::from_bytes("Content-Type", mime).unwrap()).with_header(Header::from_bytes("X-Develop-Copy", "picture").unwrap()));
                            return;
                        }
                        Err((code, e)) => {
                            let _ = r.respond(json(code, serde_json::json!({ "error": e })));
                            return;
                        }
                    }
                }
            }
            match if who == Who::Helper || shown(s, &rel) { copy(s, &rel) } else { Err((404, "no such photo".into())) } {
                Ok(Some(mut file)) => {
                    // With the raw's lens details, which a phone has no other way to know.
                    let mut bytes = Vec::new();
                    match std::io::Read::read_to_end(&mut file, &mut bytes) {
                        Ok(_) => {
                            if let Ok(raw) = resolve(s, &rel) {
                                bytes = workcopy::with_lens(bytes, &raw);
                            }
                            let _ = r.respond(Response::from_data(bytes).with_header(Header::from_bytes("Content-Type", "application/x-develop-working-copy").unwrap()));
                            return;
                        }
                        Err(e) => json(500, serde_json::json!({ "error": e.to_string() })),
                    }
                }
                Ok(None) => {
                    let q = s.queue();
                    let rel = rel.trim_start_matches(['/', '\\']);
                    let mine = queue_state(&q).into_iter().find(|j| j["path"].as_str() == Some(rel)).unwrap_or_default();
                    let mut v = serde_json::json!({ "state": if s.paused.load(Ordering::Relaxed) { "paused" } else { "queued" }, "seconds_per_copy": q.per_copy, "stuck": preparing::stuck(&q) });
                    for k in ["place", "by", "seconds"] {
                        if !mine[k].is_null() {
                            v[k] = mine[k].clone();
                        }
                    }
                    if mine["state"] == "making" {
                        v["state"] = serde_json::json!("making");
                    }
                    json(202, v)
                }
                Err((code, e)) => json(code, serde_json::json!({ "error": e })),
            }
        }
        (Method::Post, ["v1", "want"]) => want(s, &body),
        (Method::Get, ["v1", "changes"]) => changes(s, query(&url, "since").and_then(|v| v.parse().ok()).unwrap_or(0), query(&url, "wait").and_then(|v| v.parse().ok()).unwrap_or(0)),
        // The last resort when making copies is stuck ("stuck" in /v1/changes).
        (Method::Post, ["v1", "preparing", "restart"]) if who != Who::Helper => json(200, serde_json::json!({ "restarted": preparing::restart(s) })),
        (Method::Get, ["v1", "thumb"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            let size = query(&url, "size").and_then(|v| v.parse::<u32>().ok()).unwrap_or(320).clamp(64, 1024);
            match if shown(s, &rel) { thumb(s, &rel, size) } else { Err((404, "no such photo".into())) } {
                Ok(bytes) => Response::from_data(bytes).with_header(Header::from_bytes("Content-Type", "image/jpeg").unwrap()),
                Err((c, e)) => json(c, serde_json::json!({ "error": e })),
            }
        }
        (Method::Post, ["v1", "thumbs"]) => {
            // {"paths": [...], "wait_ms": 1000}: small thumbnails of them all in one answer.
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let paths: Vec<String> = v["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(str::to_owned).collect();
            if paths.is_empty() || paths.len() > small::MOST_ASKED {
                json(400, serde_json::json!({ "error": format!("give 1 to {} photos in \"paths\"", small::MOST_ASKED) }))
            } else {
                let asked: Vec<_> = paths
                    .into_iter()
                    .map(|p| {
                        let rel = canonical(s, &p.trim_matches(['/', '\\']).replace('\\', "/"));
                        let path = if shown(s, &rel) { resolve(s, &rel).ok().filter(|f| files::is_supported(f)) } else { None };
                        (p, path.map(|f| (rel, f)))
                    })
                    .collect();
                let bytes = s.small.answer(&asked, Duration::from_millis(v["wait_ms"].as_u64().unwrap_or(1000)));
                Response::from_data(bytes).with_header(Header::from_bytes("Content-Type", "application/x-develop-thumbnails").unwrap())
            }
        }
        (Method::Get, ["v1", "edits"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            let seen = who == Who::Helper || shown(s, &rel);
            match resolve(s, &rel).and_then(|p| if p.is_file() && (seen || own_photo(s, &rel, header(&r, "X-Develop-Device"))) { Ok(p) } else { Err((404, "no such photo".into())) }) {
                Err((c, e)) => json(c, serde_json::json!({ "error": e })),
                // A photo it sent to a folder phones don't see: only what it sent itself.
                Ok(path) if !seen => {
                    let from = header(&r, "X-Develop-Device").map(|k| phone_id(&k)).unwrap_or_default();
                    match phones::load_edit_with(&s.edits, &rel).filter(|_| phones::sent_by(&s.edits, &rel, &from)) {
                        Some((bytes, by, saved)) => edit_answer(bytes, &by, saved, "phone"),
                        None => edit_answer(starting_edit(s, &rel, &path).into_bytes(), "", 0, "start"),
                    }
                }
                Ok(path) => match develop_engine::dvlp::read_file(&develop_engine::dvlp::sidecar_path(&path)) {
                    // An edit file is there, but can't be read: a phone is told so, and doesn't open
                    // the photo as if it had no edits. A computer fetching the phone's edit gets it;
                    // it looks at the file itself before it takes the edit in.
                    Err(e) if who != Who::Helper => json(409, serde_json::json!({ "error": e })),
                    beside => {
                    // The phone's own edit; else the edit Develop keeps beside the photo in the
                    // library; else the engine's starting edit (X-Develop-Saved 0 for both).
                    // Once Develop has taken the phone's edit into the edit beside the photo,
                    // that one is newer (it may have been changed since, a version edited on
                    // the computer for one), so phones get it rather than their own old copy.
                    let library = beside.ok().flatten().filter(|t| develop_engine::dvlp::is_edit_file(t));
                    let phone = phones::load_edit_with(&s.edits, &rel).filter(|(bytes, by, saved)| {
                        let held = library.as_deref().is_some_and(|ours| std::str::from_utf8(bytes).is_ok_and(|theirs| develop_engine::dvlp::holds_phone_edit(ours, theirs, by, *saved)));
                        !held
                    });
                    let (bytes, by, saved, from) = match phone {
                        Some((bytes, by, saved)) => (bytes, by, saved, "phone"),
                        None => match library {
                            Some(text) => (text.into_bytes(), String::new(), 0, "library"),
                            None => (starting_edit(s, &rel, &path).into_bytes(), String::new(), 0, "start"),
                        },
                    };
                    edit_answer(bytes, &by, saved, from)
                    }
                }
            }
        }
        (Method::Put, ["v1", "edits"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            let by = match &who {
                Who::Phone(n) => n.clone(),
                _ => helper_name.clone(),
            };
            let device = header(&r, "X-Develop-Device");
            let own = || own_photo(s, &rel, device.clone());
            match resolve(s, &rel).and_then(|p| if p.is_file() && (who == Who::Helper || shown(s, &rel) || own()) { Ok(()) } else { Err((404, "no such photo".into())) }) {
                Err((c, e)) => json(c, serde_json::json!({ "error": e })),
                Ok(()) => match phones::save_edit(&s.edits, &rel, &body, &by, device.as_deref().map(phone_id).as_deref()) {
                    Ok(saved) => {
                        let path = canonical(s, &rel);
                        let words = waiting_words(s, Some(&path)).remove(&path);
                        s.search.phone_edit(path, words);
                        // Fills it names that aren't here (sent so long ago that they were cleared
                        // away, say): the phone sends them again.
                        let side = develop_engine::dvlp::parse_sidecar(&String::from_utf8_lossy(&body));
                        let all = side.saved.iter().chain(side.versions.iter().map(|v| &v.saved)).flat_map(|s| &s.removals);
                        let mut missing: Vec<&str> = all.map(|r| r.fill()).filter(|n| resolve(s, &rel).ok().and_then(|p| fill_of(s, &rel, &p, n)).is_none()).collect();
                        missing.sort_unstable();
                        missing.dedup();
                        json(200, if missing.is_empty() { serde_json::json!({ "saved": saved }) } else { serde_json::json!({ "saved": saved, "missing_fills": missing }) })
                    }
                    Err(e) => json(400, serde_json::json!({ "error": e })),
                },
            }
        }
        // The picture that fills a place someone removed something from: a file of its own, named in
        // the edit. A phone sends it before the edit that names it.
        (Method::Get, ["v1", "fill"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            let seen = who == Who::Helper || shown(s, &rel) || own_photo(s, &rel, header(&r, "X-Develop-Device"));
            match resolve(s, &rel).ok().filter(|p| seen && p.is_file()).and_then(|p| fill_of(s, &rel, &p, &query(&url, "name").unwrap_or_default())) {
                Some(bytes) => Response::from_data(bytes).with_header(Header::from_bytes("Content-Type", "application/x-develop-fill").unwrap()),
                None => json(404, serde_json::json!({ "error": "no such fill" })),
            }
        }
        (Method::Put, ["v1", "fill"]) => {
            let rel = query(&url, "path").unwrap_or_default();
            let seen = who == Who::Helper || shown(s, &rel) || own_photo(s, &rel, header(&r, "X-Develop-Device"));
            if !seen || !resolve(s, &rel).is_ok_and(|p| p.is_file()) {
                json(404, serde_json::json!({ "error": "no such photo" }))
            } else {
                match phones::save_fill(&s.fills, &query(&url, "name").unwrap_or_default(), &body) {
                    Ok(()) => json(200, serde_json::json!({ "kept": true })),
                    Err((c, e)) => json(c, serde_json::json!({ "error": e })),
                }
            }
        }
        (Method::Get, ["v1", "edits", "changed"]) => {
            let since = query(&url, "since").and_then(|v| v.parse().ok()).unwrap_or(0);
            json(200, serde_json::json!({ "now": phones::now(), "edits": phones::changed_since(&s.edits, since) }))
        }
        (_, ["v1", "uploads", rest @ ..]) => {
            let size = header(&r, "X-Develop-Size").and_then(|v| v.trim().parse().ok());
            let by = match &who {
                Who::Phone(n) => n,
                _ => &helper_name,
            };
            // Phones by their key: two may have the same name.
            let device = match (&who, header(&r, "X-Develop-Device"), header(&r, "X-Develop-Key").and_then(|k| s.helper_keys.lock().unwrap().get(&k).cloned())) {
                (Who::Phone(n), Some(key), _) => Some((phone_id(&key), n.clone())),
                (Who::Helper, _, Some(n)) => Some((format!("computer {n}"), n)),
                _ => None,
            };
            uploads_request(s, &method, rest, &url, &body, size, by, device)
        }
        (Method::Post, ["v1", "cull"]) if who != Who::Helper => cull_answer(s.culls.ask(&body, &|rel| shown(s, rel) && resolve(s, rel).is_ok_and(|p| p.is_file()))),
        (Method::Post, ["v1", "cull", "undo"]) if who != Who::Helper => cull_answer(s.culls.undo(&body)),
        (Method::Get, ["v1", "cull", "status"]) if who != Who::Helper => cull_answer(s.culls.status(&query(&url, "job").unwrap_or_default())),
        (Method::Get, ["v1", "cull", "next"]) => helper_only(&|| cull_answer(s.culls.next(std::time::Duration::from_secs(query(&url, "wait").and_then(|w| w.parse().ok()).unwrap_or(25)), &helper_name, header(&r, "X-Develop-Checks").as_deref(), &|| header(&r, "X-Develop-Key").is_some_and(|k| s.helper_keys.lock().unwrap().contains_key(&k))))),
        (Method::Post, ["v1", "cull", "report"]) => helper_only(&|| cull_answer(s.culls.report(&body))),
        (Method::Post, ["v1", "jobs", "claim"]) => helper_only(&|| claim_request(s, &body)),
        (Method::Get, ["v1", "jobs", id, "source"]) if who == Who::Helper => match source(s, id.parse().unwrap_or(0), &helper_name) {
            Ok(file) => {
                let _ = r.respond(Response::from_file(file));
                return;
            }
            Err((code, e)) => json(code, serde_json::json!({ "error": e })),
        },
        (Method::Post, ["v1", "jobs", id, "renew"]) => helper_only(&|| renew(s, id.parse().unwrap_or(0), &helper_name)),
        (Method::Post, ["v1", "jobs", id, "done"]) => helper_only(&|| done(s, id.parse().unwrap_or(0), &helper_name, &body)),
        (Method::Post, ["v1", "jobs", id, "fail"]) => helper_only(&|| fail(s, id.parse().unwrap_or(0), &helper_name, &String::from_utf8_lossy(&body))),
        _ => json(404, serde_json::json!({ "error": "no such page" })),
    };
    let _ = r.respond(response);
}

/// The setup page and what its buttons do.
fn admin(s: &Arc<Server>, method: &Method, parts: &[&str], url: &str, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let ok = || json(200, serde_json::json!({ "ok": true }));
    match (method, parts) {
        (Method::Get, [""]) => Response::from_data(PAGE.as_bytes().to_vec()).with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()),
        (Method::Get, ["admin", "status"]) => {
            s.tailscale.refresh();
            let mut v: serde_json::Value = status_value(s);
            let code = s.phones.current_code();
            let t = s.tailscale.state.lock().unwrap();
            v["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
            v["on_computer"] = serde_json::json!(s.on_computer);
            v["paused"] = serde_json::json!(s.paused.load(Ordering::Relaxed));
            v["cache_bytes"] = serde_json::json!(s.cache_bytes.load(Ordering::Relaxed));
            v["cache_limit"] = serde_json::json!(s.cache_limit.load(Ordering::Relaxed));
            v["keep"] = serde_json::json!(keep_name(s.keep.load(Ordering::Relaxed)));
            v["discoverable"] = serde_json::json!(s.discoverable.load(Ordering::Relaxed));
            v["code"] = serde_json::json!(code.as_ref().map(|c| c.0.clone()));
            v["code_seconds"] = serde_json::json!(code.map(|c| c.1));
            v["phones"] = serde_json::json!(s.phones.list().iter().map(|p| serde_json::json!({ "name": p.name, "seen_seconds_ago": phones::now().saturating_sub(p.last_seen) })).collect::<Vec<_>>());
            let o = &s.overview;
            v["threads"] = serde_json::json!(o.threads);
            v["cores"] = serde_json::json!(std::thread::available_parallelism().map_or(o.threads, |n| n.get()));
            v["own_work"] = serde_json::json!(overview::own_name(o.own.load(Ordering::Relaxed)));
            v["busy"] = serde_json::json!(o.busy.load(Ordering::Relaxed));
            // Computers that may help, also those not heard from since the server started.
            let ago = |at: u64| phones::now().saturating_sub(at);
            let mut computers: std::collections::BTreeSet<String> = s.helper_keys.lock().unwrap().values().cloned().collect();
            computers.extend(v["helpers"].as_array().into_iter().flatten().filter_map(|h| h["name"].as_str()).filter(|n| *n != SELF).map(str::to_owned));
            v["computers"] = computers.iter().map(|n| serde_json::json!({ "name": n, "paused": o.is_paused(n) })).collect();
            v["last_sent"] = o.last_sent().into_iter().map(|(n, at)| (n, serde_json::json!(ago(at)))).collect::<serde_json::Map<_, _>>().into();
            if let Some(b) = o.last_batch(PAGE_RECENT) {
                v["arrived"] = serde_json::json!({ "by": b.by, "seconds_ago": ago(b.at), "count": b.count, "at_least": b.count >= overview::SENT_KEPT, "paths": b.paths });
            }
            v["words"] = s.search.words.status(&|waits| s.search.with_photos(|p| p.iter().filter(|(k, p)| waits(k, p)).count()));
            v["remote"] = serde_json::json!({ "available": t.available, "chosen": t.chosen, "looking": t.looking, "starting": t.starting, "port": s.port, "running": t.running, "login_url": t.login_url, "name": t.name, "address": t.address, "problem": t.problem });
            json(200, v)
        }
        (Method::Post, ["admin", "uploads", "folder"]) => {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let folder = v["folder"].as_str().map(|f| f.trim_matches(['/', '\\']).to_owned()).filter(|f| !f.is_empty());
            if let Some(f) = &folder {
                match resolve(s, f) {
                    Ok(p) if p.is_dir() => uploads::tidy(&p),
                    _ => return json(400, serde_json::json!({ "error": "no such folder in the library" })),
                }
            }
            // Filed straight into the library: the rule for everyone goes with it, set here too.
            let library = folder.is_some() && v["library"].as_bool().unwrap_or(false);
            let pattern = v["pattern"].as_str().map(|p| p.trim().trim_matches('/').to_owned()).filter(|p| !p.is_empty());
            if let Some(Err(e)) = pattern.as_deref().filter(|_| library).map(uploads::check_pattern) {
                return json(400, serde_json::json!({ "error": e }));
            }
            let mut u = s.uploads.lock().unwrap();
            u.folder = folder;
            u.library = library;
            if library {
                u.pattern = pattern;
            }
            match uploads::save(&s.data, &u) {
                Ok(()) => ok(),
                Err(e) => json(500, serde_json::json!({ "error": e })),
            }
        }
        (Method::Get, ["admin", "folder-counts"]) => {
            let (folders, counting) = s.overview.folders(&|f| shown(s, f));
            json(200, serde_json::json!({ "folders": folders, "counting": counting }))
        }
        (Method::Get, ["admin", "picture"]) => {
            // Only of the photos the page shows.
            let rel = query(url, "path").unwrap_or_default();
            let picture = if s.overview.on_page(&rel) { thumb(s, &rel, PAGE_PICTURE) } else { Err((404, "not on the page".into())) };
            match picture {
                Ok(bytes) => Response::from_data(bytes).with_header(Header::from_bytes("Content-Type", "image/jpeg").unwrap()).with_header(Header::from_bytes("Cache-Control", "private, max-age=3600").unwrap()),
                Err((c, e)) => json(c, serde_json::json!({ "error": e })),
            }
        }
        (Method::Post, ["admin", "own-work"]) => {
            let name = String::from_utf8_lossy(body).trim().to_owned();
            let Some(own) = overview::own_from(&name) else {
                return json(400, serde_json::json!({ "error": "own work is \"idle\", \"always\" or \"never\"" }));
            };
            s.overview.own.store(own, Ordering::Relaxed);
            save_setting(s, "own_work", serde_json::json!(name));
            ok()
        }
        (Method::Post, ["admin", "computers", what @ ("pause" | "resume")]) => {
            let name = String::from_utf8_lossy(body);
            s.overview.pause_computer(&name, *what == "pause");
            if *what == "pause" {
                // Its unfinished photo goes to another machine at once.
                for j in s.queue().jobs.iter_mut().filter(|j| j.held.as_ref().is_some_and(|(h, _)| *h == name)) {
                    j.held = None;
                    j.started = None;
                }
            }
            ok()
        }
        (Method::Post, ["admin", "pause"]) => {
            s.paused.store(true, Ordering::Relaxed);
            let _ = std::fs::write(s.data.join("paused"), "");
            ok()
        }
        (Method::Post, ["admin", "resume"]) => {
            s.paused.store(false, Ordering::Relaxed);
            let _ = std::fs::remove_file(s.data.join("paused"));
            ok()
        }
        (Method::Post, ["admin", "restart-preparing"]) => {
            preparing::restart(s);
            ok()
        }
        (Method::Get, ["admin", "folders"]) => {
            // The library's first two levels, to tick the folders that hold photos.
            let photo = s.photo_folders.lock().unwrap().clone();
            let hidden = s.hidden_folders.lock().unwrap().clone();
            // A folder given twice is listed once, inside the other folder.
            let tree: Vec<_> = subfolders(s, "").into_iter().filter(|top| !s.same_as.iter().any(|(r, _)| r == top)).map(|top| {
                let inner = subfolders(s, &top);
                serde_json::json!({ "path": top, "folders": inner })
            }).collect();
            // Count them, with what's in a folder counted at the second level.
            let mut count = Vec::new();
            for t in &tree {
                let inner: Vec<String> = t["folders"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(str::to_owned).collect();
                count.push((t["path"].as_str().unwrap_or("").to_owned(), inner.is_empty()));
                count.extend(inner.into_iter().map(|f| (f, true)));
            }
            count.extend(photo.iter().filter(|p| p.matches('/').count() > 1).map(|p| (p.clone(), true)));
            count.retain(|(f, _)| shown(s, f));
            s.overview.want(count);
            let same: serde_json::Map<String, serde_json::Value> = s.same_as.iter().map(|(r, i)| (i.clone(), serde_json::json!(r))).collect();
            json(200, serde_json::json!({ "photo_folders": photo, "hidden_folders": hidden, "tree": tree, "same": same }))
        }
        (Method::Post, ["admin", "folders"]) => {
            // {"show": [...], "hide": [...]}, or a plain list (shown) from older pages.
            let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let names = |v: &serde_json::Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|d| d.as_str()).map(|d| canonical(s, d.trim_matches('/'))).filter(|d| resolve(s, d).is_ok_and(|p| p.is_dir())).collect() };
            let (show, hide) = if v.is_array() { (names(&v), Vec::new()) } else { (names(&v["show"]), names(&v["hide"])) };
            if !v.is_array() && !v.is_object() {
                return json(400, serde_json::json!({ "error": "expected the folders to show and hide" }));
            }
            let mut list = Vec::new();
            for dir in &show {
                add_photo_folder(&mut list, dir);
            }
            // Only folders inside a shown one need hiding.
            let mut hidden: Vec<String> = hide.into_iter().filter(|h| list.iter().any(|p| inside(h, p) && p != h)).collect();
            hidden.sort();
            hidden.dedup();
            let _ = std::fs::write(s.data.join("hidden-folders.json"), serde_json::to_vec_pretty(&hidden).unwrap_or_default());
            *s.hidden_folders.lock().unwrap() = hidden;
            save_photo_folders(s, list);
            s.overview.keep_folders(&|f| shown(s, f));
            ok()
        }
        (Method::Post, ["admin", "cache-limit"]) => {
            let Some(gb) = String::from_utf8_lossy(body).trim().parse::<f64>().ok().filter(|g| (1.0..=10000.0).contains(g)) else {
                return json(400, serde_json::json!({ "error": "give the space in GB, 1 or more" }));
            };
            s.cache_limit.store((gb * 1e9) as u64, Ordering::Relaxed);
            save_setting(s, "cache_limit_gb", serde_json::json!(gb));
            if over_limit(s, s.cache_bytes.load(Ordering::Relaxed)) {
                trim_cache(s);
            }
            ok()
        }
        (Method::Post, ["admin", "keep"]) => {
            let name = String::from_utf8_lossy(body).trim().to_owned();
            if !matches!(name.as_str(), "recent" | "all" | "none") {
                return json(400, serde_json::json!({ "error": "keep is \"recent\", \"all\" or \"none\"" }));
            }
            s.keep.store(keep_from(&name), Ordering::Relaxed);
            save_setting(s, "keep", serde_json::json!(name));
            if over_limit(s, s.cache_bytes.load(Ordering::Relaxed)) || name == "none" {
                trim_cache(s);
            }
            ok()
        }
        (Method::Post, ["admin", "pair-code"]) => json(200, serde_json::json!({ "code": s.phones.new_code() })),
        (Method::Post, ["admin", "phones", "remove"]) => {
            if let Ok(i) = String::from_utf8_lossy(body).trim().parse() {
                s.phones.remove(i);
            }
            ok()
        }
        (Method::Post, ["admin", "words", what @ ("on" | "off")]) => {
            set_words(s, |w| w.on = Some(*what == "on"));
            ok()
        }
        (Method::Post, ["admin", "words", "sure"]) => {
            let likely_too = String::from_utf8_lossy(body).trim() == "likely";
            set_words(s, |w| w.likely_too = likely_too);
            ok()
        }
        (Method::Post, ["admin", "words", "list"]) => {
            // One word a line; nothing, or the built-in words: the built-in ones.
            let own = auto_words::own_list(&String::from_utf8_lossy(body));
            set_words(s, |w| w.own = own);
            ok()
        }
        (Method::Post, ["admin", "remote", "connect"]) => {
            save_setting(s, "tailscale", serde_json::json!(true));
            s.tailscale.connect();
            ok()
        }
        (Method::Post, ["admin", "remote", "off"]) => {
            save_setting(s, "tailscale", serde_json::json!(false));
            s.tailscale.off();
            ok()
        }
        _ => json(404, serde_json::json!({ "error": "no such page" })),
    }
}

/// A path inside the library, refusing anything that would step outside it.
fn resolve(s: &Server, rel: &str) -> Result<PathBuf, (u16, String)> {
    let rel = rel.trim_start_matches(['/', '\\']);
    if rel.split(['/', '\\']).any(|p| p == ".." || p.contains(':') || p.starts_with('.')) {
        return Err((400, "bad path".into()));
    }
    let path = s.real(rel);
    #[cfg(any(windows, target_os = "macos"))]
    if !by_its_own_name(s, rel, &path) {
        return Err((404, "no such photo".into()));
    }
    Ok(path)
}

/// On Windows and Mac a file also answers to other spellings of its name (capitals, a short
/// name, a dot at the end). A folder hidden from phones must stay hidden however it is asked
/// for, so what the disk calls it has to be shown too.
#[cfg(any(windows, target_os = "macos"))]
fn by_its_own_name(s: &Server, rel: &str, path: &Path) -> bool {
    if s.hidden_folders.lock().unwrap().is_empty() && s.photo_folders.lock().unwrap().is_empty() {
        return true;
    }
    let first = rel.split(['/', '\\']).next().unwrap_or("");
    let Some(root) = s.roots.iter().find(|r| r.0 == first) else { return true };
    let (Ok(real), Ok(top)) = (std::fs::canonicalize(path), std::fs::canonicalize(&root.1)) else { return true };
    let Ok(inside) = real.strip_prefix(&top) else { return true };
    let own = std::iter::once(first.to_owned()).chain(inside.components().map(|c| c.as_os_str().to_string_lossy().into_owned())).collect::<Vec<_>>().join("/");
    own == rel.trim_end_matches(['/', '\\']).replace('\\', "/") || !shown(s, rel) || shown(s, &own)
}

/// A finished picture (JPEG, HEIC, PNG, TIFF): shown and opened as it is, no working copy to make.
fn is_picture(p: &Path) -> bool {
    files::PICTURE_EXTENSIONS.contains(&files::extension_of(p).as_str())
}

/// A camera raw (every format Develop's decoder reads, and DNG): its working copy is made on the queue.
fn is_raw(p: &Path) -> bool {
    !is_picture(p) && files::is_raw(p)
}

/// HEIC can't be decoded on every system the server runs on, but every phone opens it: it is sent as it is.
fn is_heic(p: &Path) -> bool {
    matches!(files::extension_of(p).as_str(), "heic" | "heif")
}

/// The copy of a finished picture for the phone: HEIC as it is; anything else as a JPEG of at most
/// the working copy's size, turned as the file stores it, with the turn in its EXIF (kept with the
/// working copies). Fast, so made when asked.
fn picture_copy(s: &Server, rel: &str, path: &Path, meta: &std::fs::Metadata) -> Result<(PathBuf, &'static str), (u16, String)> {
    if is_heic(path) {
        return Ok((path.to_path_buf(), "image/heic"));
    }
    let key = cache_key(&format!("picture as stored|{rel}"), meta);
    let file = s.cache.join(&key[..2]).join(format!("{key}.jpg"));
    if file.exists() {
        let _ = std::fs::File::options().write(true).open(&file).and_then(|w| w.set_modified(std::time::SystemTime::now()));
        return Ok((file, "image/jpeg"));
    }
    let bytes = files::picture_copy(path, workcopy::LONG).map_err(|e| (500, e))?;
    std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| (500, e.to_string()))?;
    let temp = file.with_extension("part");
    std::fs::write(&temp, &bytes).and_then(|_| std::fs::rename(&temp, &file)).map_err(|e| (500, e.to_string()))?;
    if over_limit(s, s.cache_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed) + bytes.len() as u64) {
        trim_cache(s);
    }
    Ok((file, "image/jpeg"))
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

/// A folder's folders and photos. The first `tiny` photos carry a tiny preview, those whose small
/// thumbnail is made (see small.rs): the app draws it, enlarged and smooth, until the thumbnail comes.
fn list(s: &Server, dir: &str, tiny: usize) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut photo = s.photo_folders.lock().unwrap().clone();
    if photo.is_empty() {
        // None chosen: everything the server was given, less what was unticked.
        photo = s.roots.iter().map(|r| r.0.clone()).filter(|r| canonical(s, r) == *r && shown(s, r)).collect();
    }
    photo.sort_by(|a, b| files::natural_cmp(a, b));
    if dir.trim_matches(['/', '\\']).is_empty() && !photo.is_empty() {
        return json(200, serde_json::json!({ "dir": "", "dirs": photo, "photos": [], "raws": [] }));
    }
    if !shown(s, dir) {
        return json(404, serde_json::json!({ "error": "no such folder" }));
    }
    let folder = match resolve(s, dir) {
        Ok(f) => f,
        Err((c, e)) => return json(c, serde_json::json!({ "error": e })),
    };
    let Ok(entries) = std::fs::read_dir(&folder) else { return json(404, serde_json::json!({ "error": "no such folder" })) };
    let entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    // Edit files beside the photos, for each photo's rating.
    let sidecars: std::collections::HashSet<String> = entries.iter().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".dvlp")).collect();
    let (mut dirs, mut raws, mut photos) = (Vec::new(), Vec::new(), Vec::new());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('@') || name.starts_with('#') {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            // Not a folder unticked on the setup page.
            let child = format!("{}/{}", dir.trim_matches(['/', '\\']), name).trim_start_matches('/').to_string();
            if shown(s, &child) {
                dirs.push(serde_json::json!(name));
            }
        } else if is_raw(&e.path()) || is_picture(&e.path()) {
            let rel = format!("{}/{}", dir.trim_matches(['/', '\\']), name).trim_start_matches('/').to_string();
            let entry = photo_entry(s, &rel, &e.path(), &name, &meta, sidecars.contains(&format!("{name}.dvlp")));
            let (raw, ready) = (entry["raw"] == true, entry["ready"].clone());
            photos.push(entry);
            if raw {
                raws.push(serde_json::json!({ "name": name, "bytes": meta.len(), "ready": ready }));
            }
        }
    }
    // As people read them: case ignored, numbers by value ("Trip 9" before "Trip 10").
    dirs.sort_by(|a, b| files::natural_cmp(a.as_str().unwrap_or(""), b.as_str().unwrap_or("")));
    raws.sort_by(|a, b| files::natural_cmp(a["name"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or("")));
    photos.sort_by(|a, b| files::natural_cmp(a["name"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or("")));
    let first = tiny.min(small::MOST_TINY).min(photos.len());
    if first > 0 {
        let at = canonical(s, &dir.trim_matches(['/', '\\']).replace('\\', "/"));
        let names: Vec<String> = photos[..first].iter().filter_map(|p| p["name"].as_str()).map(str::to_owned).collect();
        for (p, t) in photos.iter_mut().zip(s.small.tiny(&at, &folder, &names)) {
            if let Some(t) = t {
                p["tiny"] = serde_json::json!(t);
            }
        }
    }
    // "raws" stays for phone builds from before pictures were listed.
    json(200, serde_json::json!({ "dir": dir, "dirs": dirs, "photos": photos, "raws": raws }))
}

/// What phones are told about a photo in a list.
fn photo_entry(s: &Server, rel: &str, path: &Path, name: &str, meta: &std::fs::Metadata, has_sidecar: bool) -> serde_json::Value {
    let raw = is_raw(path);
    let ready = !raw || cache_path(s, &cache_key(rel, meta)).exists();
    let kind = files::extension_of(path).to_uppercase();
    let (rating, checks, counted) = rating_of(s, rel, path, has_sidecar);
    // "checks": how many of the stars Quick rating gave (drawn in teal on the phone);
    // "counted": the Quick rating checks that have counted for the photo already.
    let mut entry = serde_json::json!({ "name": name, "bytes": meta.len(), "ready": ready, "type": kind, "raw": raw, "rating": rating, "checks": checks });
    if !counted.is_empty() {
        entry["counted"] = serde_json::json!(counted);
    }
    entry
}

/// The photos a search finds: see search.rs for what can be asked.
fn found(s: &Server, url: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let text = |name: &str| query(url, name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let number = |name: &str| text(name).and_then(|n| n.parse::<usize>().ok());
    // Something it doesn't understand is said, not left out: the answer would hold too much.
    let bad = |name: &str| json(400, serde_json::json!({ "error": format!("\"{name}\" is not something to search by like this") }));
    for name in ["from", "to"] {
        let day = |d: &str| d.len() == 10 && d.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
        if text(name).is_some_and(|d| !day(&d)) {
            return bad(name);
        }
    }
    let choice = |name: &str, yes: &str, no: &str| match text(name) {
        None => Ok(None),
        Some(v) if v == yes => Ok(Some(true)),
        Some(v) if v == no => Ok(Some(false)),
        Some(_) => Err(()),
    };
    let (Ok(raw), Ok(edited), Ok(oldest)) = (choice("type", "raw", "picture"), choice("edited", "yes", "no"), choice("order", "oldest", "newest")) else {
        return bad(if choice("type", "raw", "picture").is_err() { "type" } else if choice("edited", "yes", "no").is_err() { "edited" } else { "order" });
    };
    if text("stars").is_some_and(|n| n.parse::<u8>().is_err()) {
        return bad("stars");
    }
    let asked = develop_engine::search::Asked {
        words: text("q").unwrap_or_default(),
        people: queries(url, "person"),
        keywords: queries(url, "keyword"),
        cameras: queries(url, "camera"),
        lenses: queries(url, "lens"),
        from: text("from"),
        to: text("to"),
        stars: number("stars").unwrap_or(0) as u8,
        raw,
        edited,
        folder: text("folder").map(|f| canonical(s, &f.trim_matches(['/', '\\']).replace('\\', "/"))).unwrap_or_default(),
        oldest_first: oldest == Some(true),
    };
    let hits = s.search.find(&asked, &|f| shown(s, f));
    let limit = number("limit").unwrap_or(search::MOST_FOUND).min(search::MOST_FOUND);
    let photos: Vec<_> = hits
        .iter()
        .skip(number("offset").unwrap_or(0))
        .take(limit)
        .filter_map(|h| {
            let rel = &h.path;
            let path = resolve(s, rel).ok()?;
            let meta = std::fs::metadata(&path).ok()?;
            let mut entry = photo_entry(s, rel, &path, search::name_of(rel), &meta, develop_engine::dvlp::sidecar_path(&path).exists());
            entry["path"] = serde_json::json!(rel);
            entry["taken"] = serde_json::json!(h.taken);
            Some(entry)
        })
        .collect();
    json(200, serde_json::json!({ "total": hits.len(), "photos": photos, "updating": s.search.updating() }))
}

/// A page of the library's list, for the copies phones and computers keep (see search.rs).
fn library_page(s: &Server, url: &str, small: bool) -> Response<std::io::Cursor<Vec<u8>>> {
    // Which photos are shown: when that changes, copies get the whole list again.
    let view = {
        let (mut chosen, mut hidden) = (s.photo_folders.lock().unwrap().clone(), s.hidden_folders.lock().unwrap().clone());
        chosen.sort();
        hidden.sort();
        develop_engine::dvlp::fields_check(&format!("{}\n\n{}", chosen.join("\n"), hidden.join("\n")))
    };
    let look = query(url, "look").is_some_and(|l| l == "1");
    // (With automatic keywords the list is another one: an app that begins to ask for them gets
    // it all once.)
    let words = query(url, "words").is_some_and(|w| w == "1");
    let view = if words { format!("{view}w") } else { view };
    let page = match s.search.page(&query(url, "since").unwrap_or_default(), &view, look, words, &|f| shown(s, f)) {
        Ok(p) => p.into_bytes(),
        Err(e) => return json(500, serde_json::json!({ "error": format!("the list of photos can't be read just now ({e})") })),
    };
    let kind = Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap();
    if small && page.len() > 1000 {
        use std::io::Write;
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        if let Ok(bytes) = out.write_all(&page).and_then(|()| out.finish()) {
            return Response::from_data(bytes).with_header(kind).with_header(Header::from_bytes("Content-Encoding", "gzip").unwrap());
        }
    }
    Response::from_data(page).with_header(kind)
}

/// What a computer says changed in the library, and what it has read (see search.rs).
fn library_told(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let place = |v: &serde_json::Value| v.as_str().map(|p| canonical(s, &p.trim_matches(['/', '\\']).replace('\\', "/")));
    if v["all"] == true {
        s.search.look_again();
    } else {
        s.search.told(v["look"].as_array().into_iter().flatten().filter_map(place));
    }
    let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_owned();
    let read = v["read"].as_array().into_iter().flatten().filter_map(|r| {
        Some(search::ReadElsewhere { path: place(&r["path"])?, size: r["size"].as_u64()?, changed: r["changed"].as_u64()?, taken: text(&r["taken"]), camera: text(&r["camera"]), lens: text(&r["lens"]) })
    });
    let read: Vec<_> = read.collect();
    if !read.is_empty() {
        s.search.read_elsewhere(read);
    }
    json(200, serde_json::json!({}))
}

/// The photos a computer may find words for (see auto_words.rs).
fn words_asked(s: &Server, url: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let words = &s.search.words;
    let mut v = words.asked();
    if v["on"] == true {
        let after = query(url, "after").unwrap_or_default();
        let (photos, more) = s.search.with_photos(|p| words.waiting(p.iter(), &after));
        v["photos"] = photos.into_iter().map(|(path, size, changed)| serde_json::json!({ "path": path, "size": size, "changed": changed })).collect();
        v["more"] = serde_json::json!(more);
    }
    json(200, v)
}

/// The photos a computer is asked to make a picture of, after a path (`after`): those this machine
/// can't open itself.
fn pictures_asked(s: &Server, url: &str, computer: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let first = s.search.with_photos(|p| from_computers::FromComputers::first(p));
    if s.overview.is_paused(computer) || s.from_computers.own(|| first.iter().filter_map(|rel| resolve(s, rel).ok()).collect()) {
        return json(200, serde_json::json!({ "photos": [], "more": false }));
    }
    let after = query(url, "after").unwrap_or_default();
    let (photos, more) = s.search.with_photos(|p| s.from_computers.ask(p, &after, computer));
    let photos: Vec<_> = photos.into_iter().map(|(path, size, changed)| serde_json::json!({ "path": path, "size": size, "changed": changed })).collect();
    json(200, serde_json::json!({ "photos": photos, "more": more, "side": from_computers::SIDE }))
}

/// The picture a computer made of the photo at `path`, as it was asked for (`size`, `changed`);
/// none when it can't be made.
fn picture_told(s: &Server, url: &str, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let rel = canonical(s, &query(url, "path").unwrap_or_default().trim_matches(['/', '\\']).replace('\\', "/"));
    let number = |name: &str| query(url, name).and_then(|n| n.parse::<u64>().ok());
    let Some(photo) = s.search.photo(&rel).filter(|p| (Some(p.stamp.0), Some(p.stamp.1 / 1000)) == (number("size"), number("changed"))) else {
        return json(409, serde_json::json!({ "error": "the photo has changed" }));
    };
    if let Err(e) = s.from_computers.take(&rel, &photo, body) {
        return json(400, serde_json::json!({ "error": e }));
    }
    if !body.is_empty() {
        s.small.again(&rel);
        s.search.words.unskip(&rel, &photo);
    }
    json(200, serde_json::json!({}))
}

/// The words a computer found, or the numbers of someone's own words.
fn words_told(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    if v["numbers"].is_object() {
        s.search.words.take_numbers(&v["numbers"]);
    }
    let found = auto_words::read_found(&v, &|p| canonical(s, &p.trim_matches(['/', '\\']).replace('\\', "/")));
    if !found.is_empty() && !s.search.found_words(v["list"].as_str().unwrap_or(""), found, true) {
        return json(409, serde_json::json!({ "error": "other words are looked for now" }));
    }
    json(200, serde_json::json!({}))
}

/// Change something about the automatic keywords; the list is gone through afterwards, which can
/// take a while in a big library.
fn set_words(s: &Arc<Server>, change: impl FnOnce(&mut auto_words::Settings)) {
    let mut now = s.search.words.settings();
    let before = now.clone();
    change(&mut now);
    if now == before {
        return;
    }
    save_setting(s, "auto_words", serde_json::json!(now.on));
    save_setting(s, "auto_words_likely", serde_json::json!(now.likely_too));
    save_setting(s, "auto_words_list", serde_json::json!(now.own));
    s.search.words.set(now);
    let s = s.clone();
    std::thread::spawn(move || s.search.apply_words());
}

/// What a photo's edit file will say once a computer has taken in the edit a phone sent, for the
/// photo at `path` or every one with such an edit, by path. Not those taken in already.
fn waiting_words(s: &Server, path: Option<&str>) -> HashMap<String, develop_engine::library::Words> {
    let edits = match path {
        Some(p) => vec![p.to_owned()],
        None => phones::changed_since(&s.edits, 0).iter().filter_map(|v| v["photo"].as_str().map(str::to_owned)).collect(),
    };
    let words = |rel: &str| {
        let (bytes, by, saved) = phones::load_edit_with(&s.edits, rel)?;
        let beside = develop_engine::dvlp::read_file(&develop_engine::dvlp::sidecar_path(&resolve(s, rel).ok()?)).ok()?;
        develop_engine::library::Words::with_phone_edit(&beside.unwrap_or_default(), std::str::from_utf8(&bytes).ok()?, &by, saved)
    };
    edits.into_iter().filter_map(|rel| Some((canonical(s, &rel), words(&rel)?))).collect()
}

/// A photo's stars (0-5), as they will be once a computer has put an edit a phone sent into the
/// photo's edit file.
fn rating_of(s: &Server, rel: &str, path: &Path, has_sidecar: bool) -> (u8, u8, Vec<String>) {
    let library = has_sidecar.then(|| std::fs::read_to_string(develop_engine::dvlp::sidecar_path(path)).ok()).flatten().unwrap_or_default();
    let phone = phones::load_edit_with(&s.edits, rel).and_then(|(bytes, by, saved)| {
        let theirs = String::from_utf8(bytes).ok()?;
        // (One taken in already, and the photo changed since: the photo's file is the newer.)
        if develop_engine::dvlp::holds_phone_edit(&library, &theirs, &by, saved) {
            return None;
        }
        develop_engine::dvlp::with_phone_edit(&library, &theirs, &by, saved, "")
    });
    let side = develop_engine::dvlp::parse_sidecar(phone.as_deref().unwrap_or(&library));
    (side.rating, side.checks.stars.min(side.rating), side.checks.counted)
}

/// The engine's starting edit of a photo nobody has edited: Temperature at the as-shot Kelvin
/// from its working copy when made (else 0, which means as shot when it opens).
fn starting_edit(s: &Server, rel: &str, path: &Path) -> String {
    let kelvin = std::fs::metadata(path)
        .ok()
        .and_then(|m| std::fs::read(cache_path(s, &cache_key(rel, &m))).ok())
        .and_then(|b| workcopy::split(&b).ok().and_then(|(h, _)| h["as_shot_kelvin"].as_f64()))
        .unwrap_or(0.0) as f32;
    develop_engine::dvlp::starting_file(kelvin, is_picture(path))
}

/// A small JPEG of a photo for the phone's grid: the preview the camera put inside the raw (no
/// raw decoding), long side at most `size`, kept in the data folder's `thumbs`.
fn thumb(s: &Server, rel: &str, size: u32) -> Result<Vec<u8>, (u16, String)> {
    let path = resolve(s, rel)?;
    let meta = std::fs::metadata(&path).map_err(|_| (404, "no such photo".to_string()))?;
    let key = cache_key(&format!("thumb{size}|{rel}"), &meta);
    let file = s.data.join("thumbs").join(&key[..2]).join(format!("{key}.jpg"));
    if let Ok(bytes) = std::fs::read(&file) {
        return Ok(bytes);
    }
    let picture = s.from_computers.preview(&canonical(s, &rel.trim_matches(['/', '\\']).replace('\\', "/")), &path, size).ok_or((404, "no preview in this photo".to_string()))?;
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85).encode_image(&picture).map_err(|e| (500, e.to_string()))?;
    if file.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) {
        let _ = std::fs::write(&file, &bytes);
    }
    Ok(bytes)
}

/// The working copy if it is made, else queued for the phone (ahead of everything else).
fn copy(s: &Server, rel: &str) -> Result<Option<std::fs::File>, (u16, String)> {
    let path = resolve(s, rel)?;
    let meta = std::fs::metadata(&path).map_err(|_| (404, "no such photo".to_string()))?;
    if !is_raw(&path) {
        return Err((400, "not a raw".into()));
    }
    let key = cache_key(rel, &meta);
    let cached = cache_path(s, &key);
    if let Ok(f) = std::fs::File::open(&cached) {
        // Recently used: kept longest when the copies are trimmed.
        let _ = std::fs::File::options().write(true).open(&cached).and_then(|w| w.set_modified(std::time::SystemTime::now()));
        return Ok(Some(f));
    }
    let mut q = s.queue();
    if let Some(e) = q.failed.get(&key) {
        return Err((500, format!("could not make it: {}", e.why)));
    }
    enqueue(&mut q, rel, key, meta.len(), true);
    Ok(None)
}

/// Put a copy on the queue. `urgent`: a phone has the photo open now, so it goes ahead of copies
/// asked for in advance (and of photos opened before it).
fn enqueue(q: &mut Queue, rel: &str, key: String, bytes: u64, urgent: bool) {
    if let Some(j) = q.jobs.iter_mut().find(|j| j.key == key) {
        if urgent {
            j.urgent = true;
            j.asked = Some(Instant::now());
        }
        return;
    }
    let id = q.next_id;
    q.next_id += 1;
    q.jobs.push(Job { id, rel: rel.trim_start_matches(['/', '\\']).to_string(), key, bytes, urgent, held: None, tries: 0, queued: Instant::now(), asked: urgent.then(Instant::now), started: None });
}

/// The order copies are made in: photos open on a phone first, the most recently opened first;
/// then the rest in the order asked. One that went wrong before waits behind the others.
fn order(j: &Job) -> (bool, u32, std::cmp::Reverse<Option<Instant>>, Instant) {
    (!j.urgent, j.tries, std::cmp::Reverse(j.asked), j.queued)
}

/// Record a finished copy, for phones waiting to hear.
fn finished(s: &Server, q: &mut Queue, rel: &str, took: Option<Duration>) {
    s.small.soon(&canonical(s, rel));
    q.own.made();
    q.failed.retain(|_, f| f.rel != rel);
    q.ready_seq += 1;
    let seq = q.ready_seq;
    q.ready.push_back((seq, rel.to_string()));
    while q.ready.len() > 2000 {
        q.ready.pop_front();
    }
    if let Some(t) = took {
        let t = t.as_secs_f32();
        q.per_copy = if q.per_copy == 0.0 { t } else { q.per_copy * 0.8 + t * 0.2 };
    }
    s.made_signal.notify_all();
}

/// Where each waiting copy stands: its place in the queue (1 = next), or who is making it and
/// for how long.
fn queue_state(q: &Queue) -> Vec<serde_json::Value> {
    let mut jobs: Vec<&Job> = q.jobs.iter().collect();
    jobs.sort_by_key(|j| (j.held.is_none(), order(j)));
    let mut place = 0;
    jobs.iter().map(|j| match &j.held {
        Some((by, _)) => serde_json::json!({ "path": j.rel, "state": "making", "by": by, "seconds": j.started.map_or(0.0, |t| t.elapsed().as_secs_f32()) }),
        None => {
            place += 1;
            serde_json::json!({ "path": j.rel, "state": "waiting", "place": place })
        }
    }).collect()
}

/// What phones poll: the copies made since `since` (a number from the last answer), and where
/// every waiting copy stands. With `wait`, holds the answer up to that many seconds (at most
/// 10) until a copy is made.
fn changes(s: &Server, since: u64, wait: u64) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut q = s.queue();
    if wait > 0 && q.ready_seq <= since {
        q = s.made_signal.wait_timeout_while(q, Duration::from_secs(wait.min(10)), |q| q.ready_seq <= since).unwrap_or_else(|e| e.into_inner()).0;
    }
    let ready: Vec<&String> = q.ready.iter().filter(|(n, _)| *n > since).map(|(_, r)| r).collect();
    let uploaded: Vec<String> = s.uploaded.lock().unwrap().iter().filter(|(n, _)| *n > since).map(|(_, r)| r.clone()).collect();
    json(200, serde_json::json!({
        "seq": q.ready_seq,
        "ready": ready,
        "uploaded": uploaded,
        "queue": queue_state(&q),
        "seconds_per_copy": q.per_copy,
        "failed": preparing::failed_photos(&q),
        "stuck": preparing::stuck(&q),
        "paused": s.paused.load(Ordering::Relaxed),
    }))
}

/// The phone asks for working copies ahead of time (for example, a whole folder).
fn want(s: &Server, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return json(400, serde_json::json!({ "error": "expected {\"paths\": [...]}" })) };
    let (mut queued, mut ready, mut bad) = (0, 0, 0);
    for rel in v["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
        let Ok(path) = resolve(s, rel).map_err(|_| ()).and_then(|p| if shown(s, rel) { Ok(p) } else { Err(()) }) else {
            bad += 1;
            continue;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            bad += 1;
            continue;
        };
        if is_picture(&path) {
            // Made when the phone asks, in a moment.
            ready += 1;
            continue;
        }
        if !is_raw(&path) {
            bad += 1;
            continue;
        }
        let key = cache_key(rel, &meta);
        if cache_path(s, &key).exists() {
            ready += 1;
            continue;
        }
        let mut q = s.queue();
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
    if s.paused.load(Ordering::Relaxed) {
        return None;
    }
    let mut q = s.queue();
    preparing::free(&mut q);
    let pick = q.jobs.iter().enumerate().filter(|(_, j)| j.held.is_none()).min_by_key(|(_, j)| order(j)).map(|(i, _)| i)?;
    let j = &mut q.jobs[pick];
    j.held = Some((who.to_string(), Instant::now()));
    j.started = Some(Instant::now());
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
        let mut q = s.queue();
        let h = q.helpers.entry(who.clone()).or_default();
        h.speed = v["speed"].as_f64().unwrap_or(0.0) as f32;
        h.last_seen = Some(Instant::now());
    }
    if s.overview.is_paused(&who) {
        return Response::from_data(Vec::new()).with_status_code(204);
    }
    if let Some(h) = s.queue().helpers.get_mut(&who) {
        h.asked = Some(Instant::now());
    }
    match claim(s, &who) {
        Some((id, rel, bytes)) => json(200, serde_json::json!({ "id": id, "path": rel, "bytes": bytes, "lease_seconds": LEASE.as_secs(), "finished": true })),
        None => Response::from_data(Vec::new()).with_status_code(204),
    }
}

fn held_by(q: &Queue, id: u64, who: &str) -> Option<usize> {
    q.jobs.iter().position(|j| j.id == id && j.held.as_ref().is_some_and(|(h, _)| h == who))
}

fn source(s: &Server, id: u64, who: &str) -> Result<std::fs::File, (u16, String)> {
    let rel = {
        let q = s.queue();
        let i = held_by(&q, id, who).ok_or((404, "not your job".to_string()))?;
        q.jobs[i].rel.clone()
    };
    std::fs::File::open(resolve(s, &rel)?).map_err(|e| (404, e.to_string()))
}

fn renew(s: &Server, id: u64, who: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut q = s.queue();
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

/// A helper sent its copy back: keep it. (One from 0.6.7 or before sends the picture for the server
/// to compress.)
fn done(s: &Server, id: u64, who: &str, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let (key, rel, queued, started) = {
        let q = s.queue();
        let Some(j) = q.jobs.iter().find(|j| j.id == id) else { return json(404, serde_json::json!({ "error": "no such job (made already?)" })) };
        (j.key.clone(), j.rel.clone(), j.queued, j.started)
    };
    let copy = if workcopy::is_finished(body) {
        workcopy::finished(body).map(|()| std::borrow::Cow::Borrowed(body))
    } else {
        workcopy::from_upload(body).and_then(|p| workcopy::encode(&p)).map(std::borrow::Cow::Owned)
    };
    let copy = match copy {
        Ok(c) => c,
        Err(e) => return json(400, serde_json::json!({ "error": e })),
    };
    match store(s, &key, &copy) {
        Ok(size) => {
            let mut q = s.queue();
            q.jobs.retain(|j| j.id != id);
            q.made += 1;
            finished(s, &mut q, &rel, started.map(|t| t.elapsed()));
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

fn store(s: &Server, key: &str, bytes: &[u8]) -> Result<u64, String> {
    let path = cache_path(s, key);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let temp = path.with_extension("part");
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &path).map_err(|e| e.to_string())?;
    if over_limit(s, s.cache_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed) + bytes.len() as u64) {
        trim_cache(s);
    }
    Ok(bytes.len() as u64)
}

/// Keep the working copies under the size limit: the least recently used go first, down to
/// 90% of the limit. When copies aren't kept, those unused for `UNUSED_FOR` go instead. They
/// are made again if a phone asks for them.
fn trim_cache(s: &Server) {
    static TRIMMING: AtomicBool = AtomicBool::new(false);
    if TRIMMING.swap(true, Ordering::Relaxed) {
        return;
    }
    let mut files = Vec::new();
    if let Ok(dirs) = std::fs::read_dir(&s.cache) {
        for d in dirs.flatten() {
            for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                if let Ok(m) = f.metadata() {
                    if m.is_file() {
                        files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), f.path()));
                    }
                }
            }
        }
    }
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    let keep = s.keep.load(Ordering::Relaxed);
    let target = s.cache_limit.load(Ordering::Relaxed) / 10 * 9;
    let unused_since = std::time::SystemTime::now() - UNUSED_FOR;
    let mut removed = 0;
    for (used, len, path) in files {
        let stop = match keep {
            KEEP_ALL => true,
            KEEP_NONE => used > unused_since,
            _ => total <= target,
        };
        if stop {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
            removed += 1;
        }
    }
    s.cache_bytes.store(total, Ordering::Relaxed);
    if removed > 0 {
        match keep {
            KEEP_NONE => println!("removed {removed} copies unused for an hour"),
            _ => println!("kept copies under {:.1} GB: removed {removed} least recently used", s.cache_limit.load(Ordering::Relaxed) as f64 / 1e9),
        }
    }
    TRIMMING.store(false, Ordering::Relaxed);
}

fn fail(s: &Server, id: u64, who: &str, why: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut q = s.queue();
    let Some(i) = held_by(&q, id, who) else { return json(404, serde_json::json!({ "error": "not your job" })) };
    eprintln!("{who} could not make {}: {why}", q.jobs[i].rel);
    q.jobs[i].held = None;
    q.jobs[i].tries += 1;
    if q.jobs[i].tries >= MAX_TRIES {
        let j = q.jobs.remove(i);
        q.failed.insert(j.key, preparing::Failed { rel: j.rel, why: preparing::in_words(why).to_string() });
    }
    json(200, serde_json::json!({ "ok": true }))
}

fn status(s: &Server) -> Response<std::io::Cursor<Vec<u8>>> {
    json(200, status_value(s))
}

fn status_value(s: &Server) -> serde_json::Value {
    let q = s.queue();
    let helpers: Vec<_> = q
        .helpers
        .iter()
        .map(|(name, h)| serde_json::json!({ "name": name, "speed_test_seconds": h.speed, "made": h.made, "average_wait_seconds": if h.made > 0 { h.seconds / h.made as f32 } else { 0.0 }, "last_seen_seconds_ago": h.last_seen.map(|t| t.elapsed().as_secs()) }))
        .collect();
    let working: Vec<_> = q.jobs.iter().filter_map(|j| j.held.as_ref().map(|(h, _)| serde_json::json!({ "path": j.rel, "by": h }))).collect();
    serde_json::json!({
        "waiting": q.jobs.iter().filter(|j| j.held.is_none()).count(),
        "waiting_for_phone": q.jobs.iter().filter(|j| j.held.is_none() && j.urgent).count(),
        "working": working,
        "made": q.made,
        "failed": q.failed.len(),
        "failed_photos": preparing::failed_photos(&q),
        "stuck": preparing::stuck(&q),
        "helpers": helpers,
        "uploads": uploads_value(s, None),
    })
}

/// The upload settings as the apps see them (`device`: with that one's own rules, when it has them)
/// and the setup page.
fn uploads_value(s: &Server, device: Option<&str>) -> serde_json::Value {
    let all = s.uploads.lock().unwrap().clone();
    let u = all.of(device.unwrap_or(""));
    let writable = u.folder.as_deref().and_then(|f| resolve(s, &write_place(s, f)).ok()).is_some_and(|p| uploads::writable(&p));
    serde_json::json!({ "folder": u.folder, "writable": writable, "pattern": u.pattern, "no_date": u.no_date, "tokens": uploads::TOKENS, "library": u.library, "own": device.is_some_and(|d| all.own.contains_key(d)), "own_rules": if device.is_none() { all.own.values().map(|o| serde_json::json!({ "name": o.name, "pattern": o.pattern })).collect() } else { Vec::new() } })
}

/// Handle /v1/uploads/...: settings, filing rules, preview, check and the upload itself.
fn uploads_request(s: &Server, method: &Method, rest: &[&str], url: &str, body: &[u8], size: Option<u64>, by: &str, device: Option<(String, String)>) -> Response<std::io::Cursor<Vec<u8>>> {
    let id = device.as_ref().map(|d| d.0.as_str());
    let settings = || s.uploads.lock().unwrap().of(id.unwrap_or(""));
    let err = |code: u16, e: &str| json(code, serde_json::json!({ "error": e }));
    match (method, rest) {
        (Method::Get, []) => json(200, uploads_value(s, id)),
        (Method::Put, ["rules"]) => {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let pattern = v["pattern"].as_str().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned);
            if let Some(p) = &pattern {
                if let Err(e) = uploads::check_pattern(p) {
                    return err(400, &e);
                }
            }
            let no_date: uploads::NoDate = serde_json::from_value(v["no_date"].clone()).unwrap_or_default();
            if !matches!(no_date.action.as_str(), "skip" | "folder") || no_date.folder.as_deref().is_some_and(|f| uploads::check_pattern(f).is_err() || f.contains('{')) {
                return err(400, "no_date: action is \"skip\" or \"folder\", with a folder inside the upload folder");
            }
            let mut u = s.uploads.lock().unwrap();
            // `own`: true, only for this device; false, for everyone, and this device goes by them
            // again. An app that doesn't say changes the rules it was shown.
            match (v["own"].as_bool(), device) {
                (Some(true), None) => return err(409, "the server doesn't know this device, so it can't have rules of its own"),
                (own, Some((id, name))) if own.unwrap_or_else(|| u.own.contains_key(&id)) => {
                    u.own.insert(id, uploads::Own { name, pattern, no_date });
                }
                (_, device) => {
                    if let Some((id, _)) = device {
                        u.own.remove(&id);
                    }
                    (u.pattern, u.no_date) = (pattern, no_date);
                }
            }
            match uploads::save(&s.data, &u) {
                Ok(()) => json(200, serde_json::json!({ "ok": true })),
                Err(e) => err(500, &e),
            }
        }
        (Method::Post, ["preview"]) => {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let mut u = settings();
            // A pattern sent with the preview is tried without being saved.
            if let Some(p) = v["pattern"].as_str() {
                if let Err(e) = uploads::check_pattern(p) {
                    return err(400, &e);
                }
                u.pattern = Some(p.to_owned()).filter(|p| !p.trim().is_empty());
            }
            let Some(folder) = u.folder.clone() else { return err(409, "no upload folder chosen") };
            let Some(file) = uploads::file_name(v["file"].as_str().unwrap_or("photo.jpg")) else { return err(400, "bad file name") };
            match uploads::target(&u, v["taken"].as_str().and_then(uploads::ymd), v["name"].as_str().unwrap_or(""), &file) {
                Ok(rel) => json(200, serde_json::json!({ "path": canonical(s, &format!("{folder}/{rel}")) })),
                Err(()) => json(200, serde_json::json!({ "skipped": "no capture date" })),
            }
        }
        (Method::Post, ["check"]) => {
            let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let list = v["files"].as_array().cloned().unwrap_or_default();
            if list.len() > 500 {
                return err(400, "at most 500 files per check");
            }
            let u = settings();
            let Some(root) = u.folder.as_deref().and_then(|f| resolve(s, &write_place(s, f)).ok()) else { return err(409, "no upload folder chosen") };
            let files: Vec<(String, u64, Option<String>, String)> = list
                .iter()
                .map(|f| (f["file"].as_str().unwrap_or("").to_owned(), f["bytes"].as_u64().unwrap_or(0), f["taken"].as_str().map(str::to_owned), f["name"].as_str().unwrap_or("").to_owned()))
                .collect();
            let mut sent = uploads::already_sent(&u, &root, &files);
            // Anywhere in the library, by name, size and time: the places of each.
            let of = |file: &str, bytes: u64, taken: &str| Some((file.to_lowercase(), bytes, uploads::second(taken)?));
            let mut places: Vec<Vec<String>> = vec![Vec::new(); files.len()];
            let mut asked: HashMap<_, Vec<usize>> = HashMap::new();
            for (i, (file, bytes, taken, _)) in files.iter().enumerate() {
                if let Some(k) = of(file, *bytes, taken.as_deref().unwrap_or("")) {
                    asked.entry(k).or_default().push(i);
                }
            }
            let mut found = |path: &str, bytes: u64, taken: &str| {
                for i in of(search::name_of(path), bytes, taken).and_then(|k| asked.get(&k)).into_iter().flatten() {
                    places[*i].push(path.to_owned());
                }
            };
            s.just_filed.lock().unwrap().iter().for_each(|(path, bytes, taken)| found(path, *bytes, taken));
            s.search.with_photos(|p| p.iter().for_each(|(path, p)| found(path, p.stamp.0, &p.taken)));
            // (The list may not know yet that one was removed.)
            let is_there = |p: &str| resolve(s, p).is_ok_and(|f| f.is_file());
            places.iter_mut().for_each(|p| p.retain(|p| is_there(p)));
            if u.library {
                sent.extend(places.iter().enumerate().filter(|(_, p)| !p.is_empty()).map(|(i, _)| i));
                sent.sort();
                sent.dedup();
            }
            // Where each of them is, for an edit that is to go to it: only a place phones see or a photo
            // this one sent, and only where the time agrees too, as many cameras make every raw the same size.
            let may_see = |p: &str| shown(s, p) || id.is_some_and(|id| sent_by(s, p, id));
            let paths: Vec<Option<String>> = sent
                .iter()
                .map(|i| places[*i].iter().map(|p| canonical(s, p)).filter(|p| may_see(p)).min())
                .collect();
            // Photos the phone sent before (`path`: where it noted they went) that are neither there nor
            // found elsewhere: removed, so the person may send them again. Not said when the library folder
            // itself is away, or of a place this phone can't see.
            // Or another photo has the place now, by its time.
            let another = |i: usize, p: &str| {
                let there = s.search.with_photos(|all| all.get(p).and_then(|q| uploads::second(&q.taken)));
                matches!((there, files[i].2.as_deref().and_then(uploads::second)), (Some(a), Some(b)) if a != b)
            };
            let gone: Vec<usize> = (0..files.len())
                .filter(|i| !sent.contains(i) && places[*i].is_empty())
                .filter(|i| list[*i]["path"].as_str().map(|p| canonical(s, p.trim_matches('/'))).is_some_and(|p| {
                    let library = p.split('/').next().is_some_and(|top| std::fs::read_dir(s.real(top)).is_ok_and(|mut d| d.next().is_some()));
                    p.contains('/') && may_see(&p) && library && resolve(s, &p).is_ok_and(|f| !f.exists() || another(*i, &p))
                }))
                .collect();
            json(200, serde_json::json!({ "sent": sent, "paths": paths, "gone": gone }))
        }
        (Method::Put, ["file"]) => {
            let u = settings();
            let Some(folder) = u.folder.clone().map(|f| write_place(s, &f)) else { return err(409, "no upload folder chosen") };
            let Ok(root) = resolve(s, &folder) else { return err(409, "no upload folder chosen") };
            let Some(file) = query(url, "file").as_deref().and_then(uploads::file_name) else { return err(400, "bad file name") };
            if !uploads::is_photo(&file) {
                return err(415, "not a photo");
            }
            if size.is_some_and(|n| n != body.len() as u64) {
                return err(400, "the upload was cut off; send it again");
            }
            if body.is_empty() {
                return err(400, "empty file");
            }
            if !uploads::writable(&root) {
                return err(507, "upload folder is not writable");
            }
            let name = query(url, "name").unwrap_or_default();
            let taken = query(url, "taken");
            let mut just = u.library.then(|| s.just_filed.lock().unwrap());
            let when = std::cell::RefCell::new(String::new());
            let find = |taken: Option<&str>| {
                *when.borrow_mut() = taken.unwrap_or("").to_owned();
                let places = s.search.with_photos(|p| {
                    let listed = p.iter().map(|(path, p)| uploads::Known { path, bytes: p.stamp.0, taken: &p.taken });
                    let new = just.iter().flat_map(|j| j.iter()).map(|(path, bytes, taken)| uploads::Known { path, bytes: *bytes, taken });
                    uploads::alike(listed.chain(new), &file, body.len() as u64, taken)
                });
                places.into_iter().filter_map(|p| resolve(s, &p).ok().map(|on_disk| (p, on_disk))).collect()
            };
            let saved = uploads::save_upload(&u, &root, &folder, &file, &name, taken.as_deref(), body, &find);
            if let Ok(uploads::Saved::New(path)) = &saved {
                phones::set_aside(&s.edits, path);
                phones::set_aside(&s.edits, &canonical(s, path));
                // Also with an upload folder of its own: the check says where a photo just sent is.
                let just = just.get_or_insert_with(|| s.just_filed.lock().unwrap());
                let when = when.take();
                let when = if when.is_empty() { taken.clone().unwrap_or_default() } else { when };
                if just.len() >= 1000 {
                    s.search.with_photos(|p| just.retain(|j| !p.contains_key(&j.0)));
                }
                just.push((canonical(s, path), body.len() as u64, when));
            }
            drop(just);
            match saved {
                Ok(uploads::Saved::New(path)) => {
                    let path = canonical(s, &path);
                    s.overview.arrived(&path, by);
                    if let Some((id, _)) = &device {
                        let mut sent = s.sent_from.lock().unwrap();
                        sent.push((path.clone(), id.clone()));
                        let n = sent.len();
                        if n > 1000 {
                            sent.drain(..n - 1000);
                        }
                    }
                    // Phones waiting on /v1/changes hear about it at once.
                    let mut q = s.queue();
                    q.ready_seq += 1;
                    let seq = q.ready_seq;
                    drop(q);
                    let mut list = s.uploaded.lock().unwrap();
                    list.push((seq, path.clone()));
                    let n = list.len();
                    if n > 1000 {
                        list.drain(..n - 1000);
                    }
                    drop(list);
                    s.made_signal.notify_all();
                    json(200, serde_json::json!({ "saved": path }))
                }
                Ok(uploads::Saved::Already(path)) => json(200, serde_json::json!({ "already": canonical(s, &path) })),
                Ok(uploads::Saved::Skipped) => json(422, serde_json::json!({ "skipped": "no capture date" })),
                Err(e) => err(500, &e),
            }
        }
        _ => err(404, "no such page"),
    }
}

// ---- the server's own work ---------------------------------------------------------------

/// Make working copies on this machine, but only while its processor is otherwise idle: other
/// programs on a home file server (backups, media, cameras) come first. The page can choose
/// always, or never. `generation`: it stops when another worker has taken its place.
fn self_worker(s: &Server, idle_below: f32, generation: u64) {
    while s.queue().own.begins(generation) {
        let own = s.overview.own.load(Ordering::Relaxed);
        if own == overview::OWN_NEVER {
            s.overview.busy.store(false, Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        let busy = own == overview::OWN_IDLE && machine::busy().is_some_and(|b| b >= idle_below);
        s.overview.busy.store(busy, Ordering::Relaxed);
        if busy {
            std::thread::sleep(Duration::from_secs(5));
            continue;
        }
        let Some((id, rel, _)) = claim(s, SELF) else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let started = Instant::now();
        let key = s.queue().jobs.iter().find(|j| j.id == id).map(|j| j.key.clone());
        let Some(key) = key else { continue };
        let result = workcopy::guarded(|| {
            let prepared = resolve(s, &rel).map_err(|e| e.1).and_then(|p| workcopy::prepare(&p, None))?;
            // Kept also when this took so long that the photo was given up on.
            store(s, &key, &workcopy::encode(&prepared)?)
        });
        match result {
            Ok(size) => {
                let mut q = s.queue();
                let waiting = q.jobs.len();
                q.jobs.retain(|j| j.id != id);
                // A helper finished it first.
                if q.jobs.len() == waiting && !q.failed.contains_key(&key) {
                    continue;
                }
                q.made += 1;
                finished(s, &mut q, &rel, Some(started.elapsed()));
                let h = q.helpers.entry(SELF.into()).or_default();
                h.made += 1;
                h.seconds += started.elapsed().as_secs_f32();
                h.last_seen = Some(Instant::now());
                println!("server made {rel} ({:.2} MB) in {:.1} s", size as f64 / 1e6, started.elapsed().as_secs_f32());
            }
            // Nothing to do when a helper finished it first.
            Err(e) => {
                fail(s, id, SELF, &e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computers_server_keeps_its_port() {
        let data = std::env::temp_dir().join(format!("develop-port-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let here = std::net::IpAddr::from([127, 0, 0, 1]);
        let (first, port) = listen(here, None, Some(&data));
        // Taken by another program: the next free one for now, but the first is still the one kept.
        let (_second, other) = listen(here, None, Some(&data));
        assert_ne!(port, other);
        drop(first);
        assert_eq!(listen(here, None, Some(&data)).1, port);
        let _ = std::fs::remove_dir_all(&data);
    }
}
