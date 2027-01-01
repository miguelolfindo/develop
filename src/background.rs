//! What of Develop runs without its window: Develop server on this computer, and helping a
//! server elsewhere after the window is closed. Both are off until someone turns them on in
//! Settings > Phones. A small program of its own does it (`develop --background`, the icon in
//! tray.rs), which starts and looks after the server (`develop-server`, the same one a file server
//! runs, installed beside Develop), so that closing the window frees everything the window used.
//!
//! The window and this program are apart, and tell each other what they need through files in
//! the settings folder's `background`:
//! - `window`, `hidden`, `icon` and `phones` are held locked by whoever is that just now (a lock
//!   goes with its program, however that ended);
//! - `show` asks a hidden window to come back (with the photo to open, if any), `stop` asks this
//!   program to end;
//! - `changed` lists the photos rated while the window was hidden, for it to read again.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::phone_helper::{Duties, PhoneHelper, To};
use crate::prefs;
use crate::tray::{Choice, Event, Menu, Reply};

/// The choices, by their names in prefs.tsv.
pub const SERVER: &str = "server_here";
pub const HELP: &str = "help_after_closing";
pub const AWAKE: &str = "keep_awake";
pub const LOGIN: &str = "start_with_computer";
/// "server" or "all" (the whole window stays, hidden).
pub const CLOSING: &str = "on_closing";

/// Whether anything is to run without the window.
pub fn wanted() -> bool {
    prefs::flag(SERVER, false) || prefs::flag(HELP, false)
}

/// Whether closing the window only hides it.
pub fn hides() -> bool {
    wanted() && prefs::get(CLOSING).as_deref() == Some("all")
}

fn place(name: &str) -> Option<PathBuf> {
    let dir = crate::settings::settings_dir()?.join("background");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

/// The server's own data: its settings, paired phones, their edits, and the copies.
fn server_data() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("server"))
}

fn open(name: &str) -> Option<File> {
    File::options().create(true).truncate(false).read(true).write(true).open(place(name)?).ok()
}

/// Be `name` until the file is dropped; None while someone else is.
fn hold(name: &str) -> Option<File> {
    let f = open(name)?;
    // (More than once: someone may be asking who it is at this very moment.)
    for _ in 0..3 {
        if f.try_lock().is_ok() {
            return Some(f);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

/// Whether some program is `name` just now. (Asked with a shared lock, let go at once.)
fn held(name: &str) -> bool {
    open(name).is_some_and(|f| matches!(f.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock)))
}

// ---- the server on this computer --------------------------------------------------------

/// The server on this computer, while it runs: its address and its library's name.
#[derive(Clone, PartialEq, Debug)]
pub struct Here {
    pub address: String,
    pub id: String,
}

pub fn here() -> Option<Here> {
    if !prefs::flag(SERVER, false) || !held("icon") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(server_data()?.join(develop_engine::helper::RUNNING)).ok()?).ok()?;
    Some(Here { address: format!("http://127.0.0.1:{}", v["port"].as_u64()?), id: v["id"].as_str()?.to_owned() })
}

/// The name of the library the server here looks after, also while it is off.
pub fn own_id() -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(server_data()?.join("server.json")).ok()?).ok()?;
    v["id"].as_str().map(str::to_owned)
}

/// The server's program, beside this one.
fn server_program() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name(if cfg!(windows) { "develop-server.exe" } else { "develop-server" });
    p.is_file().then_some(p)
}

/// Whether the server came with this Develop. (One built from its source may not have it.)
pub fn has_server() -> bool {
    server_program().is_some()
}

/// Something a window running nowhere needs no console window for.
fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// The server's program, kept running with the library's folders as they are.
#[derive(Default)]
struct Keeper {
    child: Option<Child>,
    /// The folders it was started with.
    folders: Vec<PathBuf>,
    started: Option<Instant>,
    /// Ended by itself this many times in a row soon after starting.
    fails: u32,
}

impl Keeper {
    /// Called about every second.
    fn keep(&mut self, wanted: bool) {
        let folders = if wanted { crate::library::folder_list() } else { Vec::new() };
        let ended = self.child.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None)));
        if ended {
            let soon = self.started.is_some_and(|t| t.elapsed() < Duration::from_secs(60));
            self.fails = if soon { self.fails + 1 } else { 0 };
            self.child = None;
            Self::forget_port();
        }
        if self.child.is_some() && (!wanted || folders != self.folders) {
            self.stop();
            self.fails = 0;
        }
        // One that can't run is tried less and less often, up to every five minutes.
        let wait = Duration::from_secs(if self.fails == 0 { 0 } else { (5u64 << self.fails.min(6)).min(300) });
        if self.child.is_none() && wanted && !folders.is_empty() && self.started.is_none_or(|t| t.elapsed() >= wait) {
            self.started = Some(Instant::now());
            self.folders = folders;
            self.child = self.start();
        }
    }

    fn start(&self) -> Option<Child> {
        let data = server_data()?;
        std::fs::create_dir_all(&data).ok()?;
        let list = data.join("library-folders.txt");
        std::fs::write(&list, self.folders.iter().map(|f| format!("{}\n", f.display())).collect::<String>()).ok()?;
        Self::forget_port();
        let log = File::create(data.join("server.log")).ok()?;
        let mut c = quiet(server_program()?);
        c.arg("--on-computer").arg("--folders-file").arg(&list).arg("--data").arg(&data);
        // DEVELOP_SERVER_ADDRESS, DEVELOP_SERVER_PORT, DEVELOP_DISCOVERY_PORT: other than the
        // usual ones (several networks, a port that is taken, tests).
        for (name, flag) in [("DEVELOP_SERVER_ADDRESS", "--address"), ("DEVELOP_SERVER_PORT", "--port"), ("DEVELOP_DISCOVERY_PORT", "--discovery-port")] {
            if let Some(v) = std::env::var_os(name).filter(|v| !v.is_empty()) {
                c.arg(flag).arg(v);
            }
        }
        // It ends when this end of its input closes, which this program's end does too.
        c.stdin(Stdio::piped()).stdout(log.try_clone().ok()?).stderr(log).spawn().ok()
    }

    fn forget_port() {
        if let Some(d) = server_data() {
            let _ = std::fs::remove_file(d.join(develop_engine::helper::RUNNING));
        }
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            drop(c.stdin.take());
            for _ in 0..20 {
                if !matches!(c.try_wait(), Ok(None)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        Self::forget_port();
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---- the program with the icon ----------------------------------------------------------

/// Start the program with the icon, unless it runs or nothing is wanted of it.
pub fn start() {
    if !develop_engine::apart::on() && wanted() && !held("icon") {
        if let Ok(exe) = std::env::current_exe() {
            let _ = quiet(exe).arg("--background").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        }
    }
}

/// End it and wait until it has (before an update replaces the program). It starts again with
/// Develop's next start.
pub fn stop() {
    if !held("icon") {
        return;
    }
    if let Some(f) = place("stop") {
        let _ = std::fs::write(f, "");
    }
    let since = Instant::now();
    while held("icon") && since.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Background {
    keeper: Keeper,
    awake: Awake,
    /// Doing the phones' work while no window does (and `phones`, held meanwhile).
    helpers: Vec<PhoneHelper>,
    turn: Option<File>,
    quick: QuickWork,
    /// Develop's window was open when last looked.
    window: bool,
    /// Said once that Develop goes on here.
    told: bool,
}

/// `develop --background`: the icon, and what runs behind it.
pub fn run() {
    let Some(_icon) = hold("icon") else { return };
    if let Some(f) = place("stop") {
        let _ = std::fs::remove_file(f);
    }
    // The window, and everything else on the computer, comes first.
    develop_engine::threads::step_back();
    let mut b = Background { keeper: Keeper::default(), awake: Awake::default(), helpers: Vec::new(), turn: None, quick: QuickWork::default(), window: held("window"), told: prefs::flag("told_of_icon", false) };
    crate::tray::run(Box::new(move |e| {
        let _icon = &_icon;
        b.happened(e)
    }));
}

impl Background {
    fn happened(&mut self, e: Event) -> Reply {
        // The window writes the choices; so does this.
        prefs::read_again();
        let mut quit = place("stop").is_some_and(|f| f.exists() && std::fs::remove_file(f).is_ok());
        match e {
            Event::Tick => {}
            Event::Chosen(Choice::Open) => open_window(None),
            Event::Chosen(Choice::Page) => open_page(""),
            Event::Chosen(Choice::TurnOff) => prefs::set_flag(SERVER, false),
            Event::Chosen(Choice::Quit) => {
                // A hidden window goes with it.
                ask_window("quit");
                quit = true;
            }
        }
        let server = prefs::flag(SERVER, false);
        if quit || !wanted() {
            self.end();
            return Reply { end: true, ..Default::default() };
        }
        let window = held("window");
        self.keeper.keep(server);
        self.awake.keep(server && prefs::flag(AWAKE, false));
        self.phones(window, server);
        let mut say = None;
        if self.window && !window && !self.told {
            self.told = true;
            prefs::set_flag("told_of_icon", true);
            say = Some(if server { "Develop is still here, so your phones can reach your photos. Click this icon to open it." } else { "Develop keeps helping your file server. Click this icon to open it." }.to_owned());
        }
        self.window = window;
        let status = match (server, self.keeper.child.is_some()) {
            (true, true) => "your phones can reach your photos",
            (true, false) if self.keeper.folders.is_empty() => "add your photo folders to the library for your phones",
            (true, false) => "the server isn't running; trying again",
            _ if window => "helps your file server while it is closed",
            _ => "helping your file server",
        };
        Reply { menu: Menu { status: status.into(), server }, say, end: false }
    }

    /// The phones' work that needs more than the server: Quick rating, and for a file server
    /// also copies. Develop's window does it while it is open.
    fn phones(&mut self, window: bool, server: bool) {
        self.quick.step();
        if window {
            // Once a rating under way is done.
            if !self.quick.busy() {
                self.helpers.clear();
                self.turn = None;
            }
            return;
        }
        let folders = crate::library::folder_list();
        if self.turn.is_none() && !folders.is_empty() {
            self.turn = hold("phones");
        }
        if self.turn.is_none() {
            return;
        }
        let help = prefs::flag(HELP, false);
        for (to, on) in [(To::Here, server), (To::Others, help)] {
            let at = self.helpers.iter().position(|h| h.to == to);
            match (on, at) {
                (true, None) => self.helpers.push(PhoneHelper::start(folders.clone(), to, Duties { copies: to == To::Others, quick: true, rest: false })),
                (false, Some(i)) => drop(self.helpers.remove(i)),
                (true, Some(i)) => self.helpers[i].set_folders(&folders),
                _ => {}
            }
        }
        for h in &self.helpers {
            h.set_busy(false);
        }
    }

    fn end(&mut self) {
        self.helpers.clear();
        self.quick.finish();
        self.turn = None;
        self.keeper.stop();
        self.awake.keep(false);
    }
}

/// Quick ratings asked for from phones, done without a window.
#[derive(Default)]
struct QuickWork {
    store: Option<crate::settings::Store>,
    ctx: eframe::egui::Context,
    photos: Vec<PathBuf>,
}

impl QuickWork {
    fn busy(&self) -> bool {
        self.store.is_some() || crate::quick::remote_busy()
    }

    fn step(&mut self) {
        if let Some(photos) = crate::quick::remote_photos() {
            // The stars as they are now, read for this one request.
            let store = self.store.get_or_insert_with(crate::settings::Store::load);
            for photo in photos.iter().filter(|p| !self.photos.contains(p)) {
                if let Some(dir) = photo.parent() {
                    store.load_folder(dir);
                }
            }
            self.photos = photos;
            crate::quick::remote_step(store, &self.ctx);
        }
        if crate::quick::remote_photos().is_none() {
            self.finish();
        }
    }

    fn finish(&mut self) {
        let Some(mut store) = self.store.take() else { return };
        store.flush(true);
        use std::io::Write;
        if let Some(mut f) = place("changed").and_then(|f| File::options().create(true).append(true).open(f).ok()) {
            let _ = f.write_all(self.photos.iter().map(|p| format!("{}\n", p.display())).collect::<String>().as_bytes());
        }
        self.photos.clear();
    }
}

/// Before the window hides: a request it is at is finished first, then the program with the icon
/// takes over.
pub fn finish_first() {
    if !crate::quick::remote_busy() {
        return;
    }
    if let Some(turn) = hold("phones") {
        std::thread::spawn(move || {
            while crate::quick::remote_busy() {
                std::thread::sleep(Duration::from_millis(250));
            }
            drop(turn);
        });
    }
}

/// Do the request being done to its end in Develop's own program, while its window isn't drawn.
pub fn rate_without_window() {
    let mut work = QuickWork::default();
    loop {
        work.step();
        if crate::quick::remote_photos().is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    CHANGED.store(true, Ordering::SeqCst);
}

static CHANGED: AtomicBool = AtomicBool::new(false);

/// Whether this program rated photos without its window since this was last asked.
pub fn changed_without_window() -> bool {
    CHANGED.swap(false, Ordering::SeqCst)
}

/// The photos rated without the window since this was last asked.
pub fn changed_photos() -> Vec<PathBuf> {
    let Some(f) = place("changed") else { return Vec::new() };
    let text = std::fs::read_to_string(&f).unwrap_or_default();
    let _ = std::fs::remove_file(&f);
    text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect()
}

/// Wait until the program with the icon has let go of the phones' work (a rating it had begun is
/// finished first). `go_on`: false to stop waiting.
pub fn wait_for_turn(go_on: &dyn Fn() -> bool) {
    while held("phones") && go_on() {
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Keeps the computer from going to sleep by itself, while asked to.
#[derive(Default)]
struct Awake {
    on: bool,
    #[cfg(target_os = "macos")]
    child: Option<Child>,
}

impl Awake {
    fn keep(&mut self, on: bool) {
        if self.on == on {
            return;
        }
        self.on = on;
        #[cfg(windows)]
        {
            use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
            // SAFETY: a wish of this thread, which lasts until it is changed or the thread ends.
            // (The screen may still go off.)
            unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(mut c) = self.child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            if on {
                self.child = Command::new("/usr/bin/caffeinate").arg("-i").arg("-w").arg(std::process::id().to_string()).spawn().ok();
            }
        }
    }
}

/// Start with the computer, or no longer. Returns what went wrong.
pub fn set_login(on: bool) -> Result<(), String> {
    if develop_engine::apart::on() {
        return Err(crate::store::LEFT_ALONE.into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut c = quiet("reg");
        match on {
            true => c.args(["add", RUN, "/v", "Develop", "/t", "REG_SZ", "/f", "/d"]).arg(format!("\"{}\" --background", exe.display())),
            false => c.args(["delete", RUN, "/v", "Develop", "/f"]),
        };
        let done = c.stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| e.to_string())?;
        // (Nothing to take away is fine.)
        if on && !done.success() {
            return Err("Windows didn't allow it".into());
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let dir = PathBuf::from(std::env::var_os("HOME").ok_or("no home folder")?).join("Library/LaunchAgents");
        let file = dir.join("com.develop.rawprocessor.background.plist");
        if !on {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&file, login_file(&exe)).map_err(|e| e.to_string())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (on, exe);
        Err("not available on this system".into())
    }
}

/// What tells macOS to start it when the user signs in.
#[cfg(any(target_os = "macos", test))]
fn login_file(exe: &Path) -> String {
    let exe = exe.display().to_string().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>com.develop.rawprocessor.background</string>\n<key>ProgramArguments</key><array><string>{exe}</string><string>--background</string></array>\n<key>RunAtLoad</key><true/>\n</dict></plist>\n")
}

// ---- the window ---------------------------------------------------------------------------

/// Ask a hidden window something: "show" (then a photo to open), or "quit".
fn ask_window(what: &str) -> bool {
    let hidden = held("hidden");
    if hidden {
        if let Some(f) = place("show") {
            // (Whole at once, as the window looks for it.)
            let part = f.with_extension("part");
            let _ = std::fs::write(&part, what).and_then(|_| std::fs::rename(&part, &f));
        }
    }
    hidden
}

/// Bring Develop's window: the hidden one, the one that is open, or a new one.
fn open_window(photo: Option<&Path>) {
    if ask_hidden(photo) {
        return;
    }
    if photo.is_none() && held("window") && to_front() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut c = Command::new(exe);
        if let Some(p) = photo {
            c.arg(p);
        }
        let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
}

/// Have the hidden window come back, with this photo. False when none is hidden.
pub fn ask_hidden(photo: Option<&Path>) -> bool {
    // A photo named from the folder this was started in.
    let photo = photo.map(|p| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
    let asked = ask_window(&format!("show\n{}", photo.map(|p| p.display().to_string()).unwrap_or_default()));
    #[cfg(windows)]
    if asked {
        // Only the program the user just used may bring a window to the front; it may pass that on.
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        // SAFETY: a plain permission.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }
    asked
}

/// The server's page in the browser; `part`: "#devices" and such.
pub fn open_page(part: &str) {
    if let Some(h) = here() {
        open_link(&format!("{}/{part}", h.address));
    }
}

fn open_link(link: &str) {
    #[cfg(windows)]
    let _ = quiet("rundll32").arg("url.dll,FileProtocolHandler").arg(link).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg(link).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(link).spawn();
}

/// What the hidden window was asked.
enum Asked {
    Show(Option<PathBuf>),
    Quit,
}

/// The window's side: says that it is open or hidden, and hides and shows it.
#[derive(Default)]
pub struct Standby {
    open: Option<File>,
    hidden: Option<File>,
    tried: Option<Instant>,
    asked: Arc<Mutex<Option<Asked>>>,
    /// The window, for showing it again: a hidden one is not drawn, so it can't do that itself.
    #[cfg(windows)]
    window: isize,
}

/// What the window does after `Standby::back`.
pub enum Back {
    /// It is shown again, with this photo to open.
    Shown(Option<PathBuf>),
    Quit,
}

impl Standby {
    pub fn new(cc: &eframe::CreationContext) -> Standby {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let window = cc.window_handle().ok().and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                _ => None,
            });
            Standby { window: window.unwrap_or(0), ..Default::default() }
        }
        #[cfg(not(windows))]
        {
            let _ = cc;
            Standby::default()
        }
    }

    /// The main window, as the system knows it.
    #[cfg(windows)]
    pub fn window(&self) -> isize {
        self.window
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden.is_some()
    }

    /// Say that a window is open. Called every frame; looks every two seconds (with two windows
    /// open, the second takes over when the first is closed).
    pub fn here(&mut self) {
        if self.open.is_none() && self.hidden.is_none() && self.tried.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.tried = Some(Instant::now());
            self.open = hold("window");
            if self.open.is_some() {
                if let Some(f) = place("window-program") {
                    let _ = std::fs::write(f, std::process::id().to_string());
                }
            }
        }
    }

    /// Hide the window instead of closing it. False when it can't be (another one is hidden).
    pub fn hide(&mut self, ctx: &eframe::egui::Context) -> bool {
        if let Some(f) = place("show") {
            let _ = std::fs::remove_file(f);
        }
        let Some(hidden) = hold("hidden") else { return false };
        self.hidden = Some(hidden);
        self.open = None;
        #[cfg(windows)]
        ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Visible(false));
        #[cfg(target_os = "macos")]
        mac::hide();
        // Looks for `show` beside the window, which does nothing while hidden.
        let (asked, ctx) = (self.asked.clone(), ctx.clone());
        #[cfg(windows)]
        let window = self.window;
        std::thread::spawn(move || {
            let Some(file) = place("show") else { return };
            loop {
                std::thread::sleep(Duration::from_millis(150));
                let Ok(text) = std::fs::read_to_string(&file) else { continue };
                let _ = std::fs::remove_file(&file);
                let quit = text.starts_with("quit");
                let photo = text.lines().nth(1).filter(|p| !p.is_empty()).map(PathBuf::from);
                *asked.lock().unwrap() = Some(if quit { Asked::Quit } else { Asked::Show(photo) });
                #[cfg(windows)]
                {
                    use windows::Win32::Foundation::HWND;
                    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE};
                    // SAFETY: this program's own window. (Quitting: shown for a moment, as only a
                    // window that is drawn can close itself.)
                    unsafe {
                        let how = if quit { SW_SHOWNOACTIVATE } else if IsIconic(HWND(window)).as_bool() { SW_RESTORE } else { SW_SHOW };
                        let _ = ShowWindow(HWND(window), how);
                        if !quit {
                            let _ = SetForegroundWindow(HWND(window));
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                mac::to_front(std::process::id() as i32);
                ctx.request_repaint();
                return;
            }
        });
        true
    }

    /// Called every frame: what the hidden window was asked, once. On a Mac the user can also
    /// bring it back themself, from the Dock.
    pub fn back(&mut self, ctx: &eframe::egui::Context) -> Option<Back> {
        self.hidden.as_ref()?;
        let asked = self.asked.lock().unwrap().take();
        let back = match asked {
            Some(Asked::Quit) => Back::Quit,
            Some(Asked::Show(photo)) => Back::Shown(photo),
            None if cfg!(target_os = "macos") && ctx.input(|i| i.focused) => {
                // Ends the look-out for `show`; what it says comes too late to matter.
                ask_window("show");
                Back::Shown(None)
            }
            None => return None,
        };
        // The window library must know that it shows again, or it couldn't hide it next time.
        #[cfg(windows)]
        ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Visible(true));
        self.hidden = None;
        self.tried = None;
        self.here();
        Some(back)
    }
}

/// The program whose window is open.
#[cfg(any(windows, target_os = "macos"))]
fn window_program() -> Option<u32> {
    std::fs::read_to_string(place("window-program")?).ok()?.trim().parse().ok()
}

/// Bring the open window to the front, where the system lets another program do that.
fn to_front() -> bool {
    #[cfg(windows)]
    {
        use windows::core::w;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
        let Some(program) = window_program() else { return false };
        // SAFETY: looks a window up by its kind (the window library's), title and program, and
        // shows it.
        unsafe {
            let mut window = HWND(0);
            loop {
                window = FindWindowExW(None, window, w!("Window Class"), w!("Develop"));
                if window.0 == 0 {
                    return false;
                }
                let mut of = 0;
                GetWindowThreadProcessId(window, Some(&mut of));
                if of == program {
                    break;
                }
            }
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            SetForegroundWindow(window).as_bool()
        }
    }
    #[cfg(target_os = "macos")]
    {
        window_program().is_some_and(|p| mac::to_front(p as i32))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication};

    pub fn hide() {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).hide(None);
        }
    }

    pub fn to_front(program: i32) -> bool {
        NSRunningApplication::runningApplicationWithProcessIdentifier(program).is_some_and(|a| {
            a.unhide();
            a.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn the_computer_stays_awake_only_while_asked_to() {
        use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
        // What this thread wished until now. (Asking also takes it back.)
        let wished = || unsafe { SetThreadExecutionState(ES_CONTINUOUS) }.0 & ES_SYSTEM_REQUIRED.0 != 0;
        let mut a = Awake::default();
        a.keep(true);
        assert!(wished());
        a.keep(false);
        a.keep(true);
        a.keep(false);
        assert!(!wished());
    }

    /// Changes what this user's computer starts at sign-in, so only when asked for by name.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn starting_at_sign_in_is_set_and_taken_away() {
        let entry = || Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "Develop"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap();
        assert!(!entry().contains("REG_SZ"), "this user has it on; not touched");
        set_login(true).unwrap();
        let set = entry();
        set_login(false).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert!(set.contains(&format!("\"{}\" --background", exe.display())), "{set}");
        assert!(!entry().contains("REG_SZ"));
        set_login(false).unwrap();
    }

    #[test]
    fn a_macs_login_file_names_the_program() {
        let text = login_file(Path::new("/Applications/A & B.app/Contents/MacOS/develop"));
        assert!(text.contains("<string>/Applications/A &amp; B.app/Contents/MacOS/develop</string><string>--background</string>"));
    }
}
