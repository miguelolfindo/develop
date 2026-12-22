//! The choices made in the Settings window, kept in `prefs.tsv` in the settings folder (one
//! `name<TAB>value` line each). Anything not chosen keeps its default.

use std::collections::HashMap;
use std::sync::Mutex;

static PREFS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn file() -> Option<std::path::PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("prefs.tsv"))
}

fn with<T>(f: impl FnOnce(&mut HashMap<String, String>) -> T) -> T {
    let mut guard = PREFS.lock().unwrap();
    let map = guard.get_or_insert_with(|| {
        file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    });
    f(map)
}

pub fn get(name: &str) -> Option<String> {
    with(|m| m.get(name).cloned())
}

pub fn set(name: &str, value: &str) {
    let text = with(|m| {
        m.insert(name.to_owned(), value.to_owned());
        let mut lines: Vec<String> = m.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
        lines.sort();
        lines.concat()
    });
    if let Some(f) = file() {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(f, text);
    }
}

pub fn flag(name: &str, default: bool) -> bool {
    get(name).map_or(default, |v| v == "1")
}

pub fn set_flag(name: &str, on: bool) {
    set(name, if on { "1" } else { "0" });
}

pub fn number(name: &str, default: u32) -> u32 {
    get(name).and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// How the picture is drawn while a slider is dragged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Preview {
    /// Full size while this computer keeps up, smaller only when a change takes too long.
    Automatic,
    Full,
    Faster,
}

pub fn preview() -> Preview {
    match get("preview").as_deref() {
        Some("full") => Preview::Full,
        Some("faster") => Preview::Faster,
        _ => Preview::Automatic,
    }
}

pub fn set_preview(p: Preview) {
    set("preview", match p {
        Preview::Automatic => "auto",
        Preview::Full => "full",
        Preview::Faster => "faster",
    });
}

/// Where the AI models (denoise, faces, search, Quick rating) run: "auto", "gpu" or "cpu".
/// Applied when Develop starts (the models are opened once).
pub fn ai_device() -> String {
    get("ai_device").filter(|v| v == "gpu" || v == "cpu").unwrap_or_else(|| "auto".into())
}

/// The hint line ("Double-click label to reset • Drag canvas to pan") shows until both have
/// been done this many times.
pub const HINT_USES: u32 = 3;

/// Count one use of something the hint line explains ("reset" or "pan").
pub fn used(what: &str) {
    let key = format!("used_{what}");
    let n = number(&key, 0);
    if n < HINT_USES {
        set(&key, &(n + 1).to_string());
    }
}

/// Whether the hint line is still worth showing.
pub fn hint_wanted() -> bool {
    number("used_reset", 0) < HINT_USES || number("used_pan", 0) < HINT_USES
}

pub fn show_tips_again() {
    set("used_reset", "0");
    set("used_pan", "0");
}
