//! The Settings window (the gear in the top bar, Ctrl+, or Cmd+,): preview while dragging, size
//! of the interface, photo info, space used, and where the AI models run. Choices are kept in
//! prefs.rs.

use crate::prefs::{self, Preview};
use crate::{theme, ui};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// A change slower than this to show at full size, while dragging, makes Automatic switch to the
/// smaller preview (about 20 changes a second still feels smooth).
const SLOW_MS: f32 = 50.0;

/// Automatic preview: the time a change takes to show at full size while dragging (a running
/// average, ms), and whether it was too slow. Measured again for each photo.
static FULL_MS: AtomicU32 = AtomicU32::new(0);
static SLOW: AtomicBool = AtomicBool::new(false);
/// The last frame drawn while dragging at full size, and how many slow ones came one after the other.
static LAST: AtomicU64 = AtomicU64::new(0);
static SLOW_ONES: AtomicU32 = AtomicU32::new(0);
/// This many slow changes in a row mean that the computer can't keep up; fewer are a hiccup.
const TOO_MANY: u32 = 6;

/// A new photo: measure again.
pub fn new_photo() {
    FULL_MS.store(0, Ordering::Relaxed);
    SLOW.store(false, Ordering::Relaxed);
    SLOW_ONES.store(0, Ordering::Relaxed);
}

/// While dragging at full size, note how long the last change took. `frame`: this frame's number,
/// and `dt` the seconds since the one before. The caller draws again at once after this, so between two
/// frames that both come here `dt` is work, not the time the mouse was held still.
pub fn note_full_frame(frame: u64, dt: f32) {
    if LAST.swap(frame, Ordering::Relaxed) + 1 != frame {
        // The first frame of a drag: `dt` is how long nothing happened before it.
        SLOW_ONES.store(0, Ordering::Relaxed);
        return;
    }
    let ms = (dt * 1000.0).clamp(0.0, 2000.0);
    let old = f32::from_bits(FULL_MS.load(Ordering::Relaxed));
    let avg = if old == 0.0 { ms } else { old * 0.8 + ms * 0.2 };
    FULL_MS.store(avg.to_bits(), Ordering::Relaxed);
    if ms <= SLOW_MS {
        SLOW_ONES.store(0, Ordering::Relaxed);
    } else if SLOW_ONES.fetch_add(1, Ordering::Relaxed) + 1 >= TOO_MANY {
        SLOW.store(true, Ordering::Relaxed);
    }
}

/// Whether to draw the smaller preview while dragging.
pub fn use_smaller() -> bool {
    match prefs::preview() {
        Preview::Full => false,
        Preview::Faster => true,
        Preview::Automatic => SLOW.load(Ordering::Relaxed),
    }
}

fn now_text() -> String {
    let ms = f32::from_bits(FULL_MS.load(Ordering::Relaxed));
    match (prefs::preview(), ms > 0.0, SLOW.load(Ordering::Relaxed)) {
        (Preview::Automatic, false, _) => "Now: full size (measured the first time you drag a slider on a photo)".into(),
        (Preview::Automatic, true, true) => format!("Now: smaller preview, as full size took about {ms:.0} ms a change on this photo"),
        (Preview::Automatic, true, false) => format!("Now: full size, about {ms:.0} ms a change"),
        _ => String::new(),
    }
}

fn folder_size(dir: &Path, top_only: bool) -> (u64, usize) {
    let mut total = (0, 0);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_file() {
            total.0 += m.len();
            total.1 += 1;
        } else if m.is_dir() && !top_only {
            let (b, n) = folder_size(&e.path(), false);
            total.0 += b;
            total.1 += n;
        }
    }
    total
}

fn size_text(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.0} MB", b as f64 / (1u64 << 20) as f64),
        b => format!("{} KB", b / 1024),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Speed,
    Display,
    Storage,
    Graphics,
    Phones,
    About,
}

pub struct Window {
    tab: Tab,
    /// Space used, worked out when the Storage tab opens: (photo thumbnails, Quick rating).
    sizes: Option<((u64, usize), u64)>,
    note: Option<String>,
    phones: crate::phones_tab::Tab,
}

impl Window {
    pub fn new() -> Window {
        Window { tab: Tab::Speed, sizes: None, note: None, phones: Default::default() }
    }

    /// The window opened on its Phones or About tab.
    pub fn phones() -> Window {
        Window { tab: Tab::Phones, ..Window::new() }
    }

    pub fn about() -> Window {
        Window { tab: Tab::About, ..Window::new() }
    }

    /// Show the window; returns false when it is closed. `ui_size` is the interface size,
    /// `backend` the graphics API the picture is drawn with.
    pub fn show(&mut self, ctx: &egui::Context, ui_size: &mut f32, backend: &str) -> bool {
        let mut open = true;
        egui::Window::new("Settings").open(&mut open).collapsible(false).resizable(false).default_width(520.0).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (tab, name) in [(Tab::Speed, "Speed"), (Tab::Display, "Display"), (Tab::Storage, "Storage"), (Tab::Graphics, "Graphics"), (Tab::Phones, "Phones"), (Tab::About, "About")] {
                    if ui.selectable_label(self.tab == tab, name).clicked() {
                        self.tab = tab;
                        self.note = None;
                    }
                }
            });
            ui.separator();
            ui.set_min_width(480.0);
            match self.tab {
                Tab::About => crate::about_tab::show(ui),
                Tab::Phones => {
                    if let Some(n) = self.phones.show(ui) {
                        self.note = Some(n);
                    }
                }
                Tab::Speed => {
                    ui.label(egui::RichText::new("Preview while dragging a slider").color(theme::TEXT_BRIGHT));
                    let mut p = prefs::preview();
                    let before = p;
                    ui.radio_value(&mut p, Preview::Automatic, "Automatic (recommended)");
                    ui.label(ui::dim("    Full size while this computer keeps up; a smaller preview only when a change takes too long to show.", 11.0));
                    ui.radio_value(&mut p, Preview::Full, "Always full size (sharpest, can feel slow on big photos)");
                    ui.radio_value(&mut p, Preview::Faster, "Always faster (a smaller preview while dragging)");
                    if p != before {
                        prefs::set_preview(p);
                    }
                    let now = now_text();
                    if !now.is_empty() {
                        ui.add_space(4.0);
                        ui.label(ui::dim(now, 11.0));
                    }
                }
                Tab::Display => {
                    ui.horizontal(|ui| {
                        ui.label("Size of buttons and text");
                        for percent in [80, 90, 100, 110, 125, 150, 175, 200] {
                            let z = percent as f32 / 100.0;
                            if ui.selectable_label((*ui_size - z).abs() < 0.005, format!("{percent}%")).clicked() {
                                *ui_size = z;
                                ctx.set_zoom_factor(z);
                            }
                        }
                    });
                    ui.label(ui::dim("On top of your display's own scaling. Ctrl + and Ctrl − change it too.", 11.0));
                    ui.add_space(8.0);
                    let mut info = prefs::flag("photo_info", true);
                    if ui.checkbox(&mut info, "Show photo info (I)").changed() {
                        prefs::set_flag("photo_info", info);
                    }
                    ui.label(ui::dim("The file's name, camera, size and decode time in the top bar, the hint line, and which graphics API draws the picture.", 11.0));
                    ui.add_space(8.0);
                    if ui::button(ui, "Show tips again", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("The hint line hides itself once you have reset a slider and moved the picture a few times").clicked() {
                        prefs::show_tips_again();
                        self.note = Some("The hint line is back.".into());
                    }
                }
                Tab::Storage => {
                    let dir = crate::settings::settings_dir();
                    let thumbs = dir.as_ref().map(|d| d.join("thumbs"));
                    let quick = dir.as_ref().map(|d| d.join("quick-rating.jsonl"));
                    let (photos, measured) = *self.sizes.get_or_insert_with(|| {
                        (thumbs.as_deref().map(|t| folder_size(t, true)).unwrap_or((0, 0)), quick.as_ref().and_then(|q| std::fs::metadata(q).ok()).map_or(0, |m| m.len()))
                    });
                    ui.label(egui::RichText::new("Space Develop uses for faster browsing").color(theme::TEXT_BRIGHT));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(format!("Photo thumbnails: {} ({} files)", size_text(photos.0), photos.1));
                        if photos.1 > 0 && ui::button(ui, "Clear", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("They are made again as you browse; your photos and edits are not touched").clicked() {
                            if let Some(t) = &thumbs {
                                let removed = remove_files(t);
                                self.note = Some(format!("{removed} thumbnails cleared; they are made again as you browse."));
                            }
                            self.sizes = None;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(format!("Quick rating measurements: {}", size_text(measured)));
                        if measured > 0 && ui::button(ui, "Clear", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Photos are measured again the next time you use Quick rating; stars are not touched").clicked() {
                            if let Some(q) = &quick {
                                let _ = std::fs::remove_file(q);
                            }
                            self.note = Some("Quick rating measurements cleared.".into());
                            self.sizes = None;
                        }
                    });
                    if let Some(d) = &dir {
                        ui.add_space(6.0);
                        ui.label(ui::dim(format!("In {}", d.display()), 11.0));
                    }
                    ui.add_space(10.0);
                    // Opening raws on the file server's working copy (see load_photo in main.rs).
                    let mut on_copy = prefs::flag("open_on_copy", true);
                    if ui.checkbox(&mut on_copy, "Open raws on the file server's working copy while the raw loads").on_hover_text("The photo shows with its edit at once; the raw takes its place when it is read. Exports always use the raw.").changed() {
                        prefs::set_flag("open_on_copy", on_copy);
                    }
                }
                Tab::Graphics => {
                    ui.label(format!("The picture is drawn with {backend} on this computer's graphics card."));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("AI tools (denoise, faces, search, Quick rating) run on").color(theme::TEXT_BRIGHT));
                    let mut d = prefs::ai_device();
                    let before = d.clone();
                    ui.radio_value(&mut d, "auto".to_owned(), "Automatic: timed on this computer, the faster one is used");
                    ui.radio_value(&mut d, "gpu".to_owned(), "The graphics card");
                    ui.radio_value(&mut d, "cpu".to_owned(), "The processor (when the graphics card is busy or causes problems)");
                    if d != before {
                        prefs::set("ai_device", &d);
                        self.note = Some("Used from the next time Develop starts.".into());
                    }
                    ui.add_space(10.0);
                    // Processor threads for background work (thumbnails, previews, reading the
                    // library); work suited to the graphics card stays there.
                    let most = develop_engine::threads::available();
                    ui.label(egui::RichText::new("Background work (thumbnails, previews, reading the library) uses").color(theme::TEXT_BRIGHT));
                    let chosen = prefs::number("threads", 0) as usize;
                    let mut custom = chosen > 0;
                    let was_custom = custom;
                    ui.radio_value(&mut custom, false, "Automatic: as many at once as each drive keeps up with, measured as Develop works");
                    ui.radio_value(&mut custom, true, "A number I choose");
                    let mut n = if chosen > 0 { chosen.min(most) } else { develop_engine::threads::spare() };
                    let before_n = n;
                    if custom {
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut n).clamp_range(1..=most).suffix(" threads"));
                            ui.label(ui::dim("Fewer leaves more for other programs; more finishes a big library sooner", 11.0));
                        });
                    }
                    if custom != was_custom || (custom && n != before_n) {
                        // Used at once (see workers::Gate), and kept for the next start.
                        let chosen = if custom { n } else { 0 };
                        prefs::set("threads", &chosen.to_string());
                        crate::workers::choose(chosen);
                    }
                }
            }
            if let Some(n) = &self.note {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(n).font(theme::font(11.5)).color(theme::TEAL));
            }
        });
        open
    }
}

/// Remove the files directly in `dir` (not its folders); returns how many.
fn remove_files(dir: &Path) -> usize {
    let files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.iter().filter(|f| std::fs::remove_file(f).is_ok()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_still_is_not_slow() {
        new_photo();
        // Quick frames, with the mouse let go for seconds in between, and one hiccup.
        for (first, gap) in [(100, 5.0), (200, 60.0), (300, 0.4)] {
            note_full_frame(first, gap);
            (1..20).for_each(|n| note_full_frame(first + n, if n == 7 { 0.5 } else { 0.01 }));
        }
        assert!(!SLOW.load(Ordering::Relaxed));
        // A computer that really is slow.
        note_full_frame(400, 0.1);
        (1..=TOO_MANY as u64).for_each(|n| note_full_frame(400 + n, 0.12));
        assert!(SLOW.load(Ordering::Relaxed));
        new_photo();
        assert!(!SLOW.load(Ordering::Relaxed));
    }
}
