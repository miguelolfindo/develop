//! The app's own widgets, painted by hand so nothing looks like stock egui: the slider,
//! section headers, buttons, toggles, badges, pills and the small vector icons.

use std::ops::RangeInclusive;

use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};

use crate::theme::{self, ACCENT, ELEVATED, FADED, TEAL, TEXT, TEXT_BRIGHT, TEXT_HEADER, TEXT_VALUE, TRACK};

// ---------------------------------------------------------------------------------------
// Slider
// ---------------------------------------------------------------------------------------

/// The app's slider. Row 1: name on the left (double-click resets), value on the right
/// (borderless; click to type, drag to nudge). Now on one row (see `pro_slider_with`): a thin dark track with the fill in
/// `accent_color`, from the centre tick outward when the default sits inside the range
/// (Exposure, Contrast, Tint...) and from the left edge otherwise (Sharpening...).
/// Returns true when the value changed. Precision follows the size of the range.
pub fn pro_slider(ui: &mut Ui, label: &str, value: &mut f32, range: RangeInclusive<f32>, default_val: f32, suffix: &str, accent_color: Color32) -> bool {
    let span = range.end() - range.start();
    let (decimals, step) = if span <= 20.0 {
        (2, 0.01)
    } else if span < 100.0 {
        (1, 0.1)
    } else {
        (0, 1.0)
    };
    // Ranges that start at zero (Sharpening, Detail, Masking) fill from the left edge.
    let from_left = *range.start() == 0.0;
    pro_slider_with(ui, label, value, range, default_val, suffix, accent_color, decimals, step, from_left)
}

/// `pro_slider` with the number of decimals and the step chosen by the caller.
#[allow(clippy::too_many_arguments)]
pub fn pro_slider_with(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default_val: f32,
    suffix: &str,
    accent_color: Color32,
    decimals: usize,
    step: f32,
    from_left: bool,
) -> bool {
    let before = *value;
    let (min, max) = (*range.start(), *range.end());
    // One thin bar, the name and the value inside it: drag anywhere to change (Shift for fine
    // steps), click the number to type one, double-click to reset. The mouse wheel is left to
    // the panel, so scrolling past a slider never changes it.
    const ROW: f32 = 22.0;
    let enabled = ui.is_enabled();
    let fade = |c: Color32| if enabled { c } else { c.linear_multiply(0.4) };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::click_and_drag());
    let id = response.id;
    let value_w = 58.0;
    let value_rect = Rect::from_min_max(egui::pos2(rect.right() - value_w, rect.top()), rect.max);
    let typing_id = id.with("typing");
    let mut typing: Option<String> = ui.data(|d| d.get_temp(typing_id));
    let format = move |v: f32| {
        // (Never "-0.00".)
        let v = if v.abs() * 10f32.powi(decimals as i32) < 0.5 { 0.0 } else { v };
        if min < 0.0 && v > 0.0 {
            format!("+{v:.decimals$}")
        } else {
            format!("{v:.decimals$}")
        }
    };
    let snap = |v: f32| ((v / step).round() * step).clamp(min, max);

    if response.double_clicked() {
        *value = default_val;
        typing = None;
        crate::prefs::used("reset");
    } else if response.dragged() {
        let dx = response.drag_delta().x;
        let fine = if ui.input(|i| i.modifiers.shift) { 0.1 } else { 1.0 };
        // Kept unrounded while dragging (in memory), so slow drags still move.
        let exact_id = id.with("exact");
        let exact: f32 = ui.data(|d| d.get_temp(exact_id)).unwrap_or(*value);
        let exact = (exact + dx / rect.width().max(1.0) * (max - min) * fine).clamp(min, max);
        ui.data_mut(|d| d.insert_temp(exact_id, exact));
        *value = snap(exact);
    } else if response.drag_stopped() {
        ui.data_mut(|d| d.remove::<f32>(id.with("exact")));
    } else if response.clicked() && response.interact_pointer_pos().is_some_and(|p| value_rect.contains(p)) {
        typing = Some(format(*value));
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }

    // The bar, the fill (from the default when it sits inside the range, else from the left)
    // and a tick at the default.
    let painter = ui.painter();
    let hot = response.hovered() || response.dragged();
    painter.rect_filled(rect, 4.0, fade(if hot { Color32::from_rgb(0x2A, 0x2E, 0x36) } else { ELEVATED }));
    let x_of = |v: f32| rect.left() + rect.width() * ((v - min) / (max - min)).clamp(0.0, 1.0);
    let epsilon = (max - min) * 1.0e-4;
    let bipolar = !from_left && default_val > min + epsilon && default_val < max - epsilon;
    let from = if bipolar { x_of(default_val) } else { rect.left() };
    let to = x_of(*value);
    if (to - from).abs() > 0.5 {
        let fill = Rect::from_min_max(egui::pos2(from.min(to), rect.top()), egui::pos2(from.max(to), rect.bottom()));
        painter.rect_filled(fill, 4.0, fade(accent_color.linear_multiply(0.38)));
        painter.vline(to, rect.y_range(), Stroke::new(2.0_f32, fade(accent_color)));
    }
    if bipolar {
        painter.vline(from, (rect.top() + 4.0)..=(rect.bottom() - 4.0), Stroke::new(1.0_f32, Color32::from_white_alpha(if enabled { 50 } else { 20 })));
    }
    let mut job = egui::text::LayoutJob::single_section(label.to_owned(), egui::TextFormat { font_id: theme::font(11.0), color: fade(TEXT), ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: rect.width() - value_w - 12.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.fonts(|f| f.layout_job(job));
    painter.galley(egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5), galley, fade(TEXT));

    // The value, or a box to type one in.
    if let Some(mut text) = typing.take() {
        let edit = ui.put(value_rect.shrink2(egui::vec2(2.0, 2.0)), egui::TextEdit::singleline(&mut text).font(theme::font(11.0)).horizontal_align(egui::Align::RIGHT));
        if !edit.has_focus() && !edit.lost_focus() {
            edit.request_focus();
        }
        let done = edit.lost_focus();
        if done {
            if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                let cleaned: String = text.trim().trim_end_matches(suffix.trim()).trim().replace(',', ".");
                if let Ok(v) = cleaned.parse::<f32>() {
                    *value = snap(v);
                }
            }
            ui.data_mut(|d| d.remove::<String>(typing_id));
        } else {
            ui.data_mut(|d| d.insert_temp(typing_id, text));
        }
    } else {
        ui.data_mut(|d| d.remove::<String>(typing_id));
        painter.text(egui::pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, format!("{}{suffix}", format(*value)), theme::font(11.0), fade(TEXT_VALUE));
    }
    let _ = response.on_hover_text(format!("{label}: drag to change (Shift for fine steps), click the number to type, double-click to reset"));
    ui.add_space(3.0);
    *value != before
}

// ---------------------------------------------------------------------------------------
// Sections and dividers
// ---------------------------------------------------------------------------------------

/// A full-width one-pixel divider.
pub fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, theme::divider());
}

/// Uppercase, letter-spaced text for section headers.
fn tracked(text: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(&text.to_uppercase(), 0.0, egui::TextFormat { font_id: theme::bold(size), color, extra_letter_spacing: 0.9, ..Default::default() });
    job
}

/// Which sections are open, by title, remembered between runs in `sections.tsv` in the
/// settings folder. Every section starts open until the user closes it.
static SECTIONS: std::sync::Mutex<Option<std::collections::HashMap<String, bool>>> = std::sync::Mutex::new(None);

fn sections_file() -> Option<std::path::PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("sections.tsv"))
}

/// The remembered sections in `text`. The Color group was "Colour" up to 0.6.8.
fn read_sections(text: &str) -> std::collections::HashMap<String, bool> {
    let mut map: std::collections::HashMap<String, bool> = text.lines().filter_map(|l| l.split_once('\t')).map(|(k, v)| (k.to_owned(), v.trim() != "0")).collect();
    if let Some(open) = map.remove("group Colour") {
        map.entry("group Color".to_owned()).or_insert(open);
    }
    map
}

/// Whether the section `title` is open (open unless the user closed it).
pub fn section_open(title: &str) -> bool {
    let Ok(mut guard) = SECTIONS.lock() else { return true };
    let map = guard.get_or_insert_with(|| {
        let text = sections_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        read_sections(&text)
    });
    *map.get(title).unwrap_or(&true)
}

/// Open or close the section `title`, and remember it.
pub fn set_section_open(title: &str, open: bool) {
    if section_open(title) == open {
        return;
    }
    let Ok(mut guard) = SECTIONS.lock() else { return };
    let Some(map) = guard.as_mut() else { return };
    map.insert(title.to_owned(), open);
    let mut lines: Vec<String> = map.iter().map(|(k, v)| format!("{k}\t{}\n", *v as u8)).collect();
    lines.sort();
    if let Some(file) = sections_file() {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, lines.concat());
    }
}

/// The header just clicked to open or close a section or group: its key and where it was on
/// screen, and for how many more frames to hold it there. Opening a group closes the open one
/// (often above it), and content above that shrinks or grows moves everything below it, so the
/// clicked header would jump away from the pointer, or off the screen. For a few frames (the
/// layout settles a frame after the click) the panel is scrolled back by however far the
/// header moved, so it stays under the pointer.
static ANCHOR: std::sync::Mutex<Option<(String, f32, u8)>> = std::sync::Mutex::new(None);

/// Frames the clicked header is held in place for.
const ANCHOR_FRAMES: u8 = 3;

/// Note that the header `key` at `rect` was clicked.
fn anchor_clicked(key: &str, rect: Rect) {
    if let Ok(mut a) = ANCHOR.lock() {
        *a = Some((key.to_owned(), rect.top(), ANCHOR_FRAMES));
    }
}

/// Drawing the header `key` at `rect`: if it is the one just clicked and it has moved, scroll
/// the panel back so it is where it was.
fn hold_anchor(ui: &Ui, key: &str, rect: Rect) {
    let Ok(mut a) = ANCHOR.lock() else { return };
    let Some((k, y, frames)) = a.as_mut() else { return };
    if k != key {
        return;
    }
    let moved = *y - rect.top();
    if moved.abs() > 0.5 {
        // Positive: the content moves down, back under the pointer.
        ui.scroll_with_delta(egui::vec2(0.0, moved));
        ui.ctx().request_repaint();
    }
    *frames = frames.saturating_sub(1);
    if *frames == 0 {
        *a = None;
    } else {
        ui.ctx().request_repaint();
    }
}

/// A collapsible section: an uppercase header with a chevron at the right, its contents
/// when open, and a hairline underneath. `tooltip` explains the section on hover. Whether it
/// is open is remembered between runs; every section starts open (`_default_open` is no longer
/// used).
pub fn section(ui: &mut Ui, title: &str, _default_open: bool, tooltip: &str, add_contents: impl FnOnce(&mut Ui)) {
    let open = section_open(title);
    if section_header(ui, title, open, tooltip, add_contents) {
        set_section_open(title, !open);
    }
}

/// A section drawn open or closed as `open` says, whatever is remembered for it. Returns
/// whether its header was clicked.
pub fn section_header(ui: &mut Ui, title: &str, mut open: bool, tooltip: &str, add_contents: impl FnOnce(&mut Ui)) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
    if !tooltip.is_empty() {
        response = response.on_hover_text(tooltip);
    }
    if response.clicked() {
        open = !open;
        anchor_clicked(title, rect);
    } else {
        hold_anchor(ui, title, rect);
    }
    let color = if response.hovered() { TEXT } else { TEXT_HEADER };
    let galley = ui.fonts(|f| f.layout_job(tracked(title, 11.5, color)));
    ui.painter().galley(egui::pos2(rect.left(), rect.center().y - galley.size().y * 0.5), galley, color);
    let chevron = Rect::from_center_size(egui::pos2(rect.right() - 6.0, rect.center().y), Vec2::splat(8.0));
    draw_icon(ui.painter(), if open { Icon::ChevronDown } else { Icon::ChevronRight }, chevron, color);
    if open {
        ui.add_space(2.0);
        add_contents(ui);
        ui.add_space(6.0);
    }
    hairline(ui);
    response.clicked()
}

/// The editing panel's groups (Light, Colour, Detail, Effects, Optics), in order.
pub const GROUPS: [&str; 5] = ["Light", "Color", "Detail", "Effects", "Optics"];

/// Open `title` and close the other groups (one is open at a time).
pub fn open_group(title: &str) {
    for g in GROUPS {
        set_section_open(&format!("group {g}"), g == title);
    }
}

/// One of the editing panel's groups: a taller header than a section, a teal dot when any of
/// its settings differ from the photo's defaults, and only one group open at a time (opening
/// one closes the others; Light starts open). Remembered between runs like the sections.
pub fn group(ui: &mut Ui, title: &str, edited: bool, add_contents: impl FnOnce(&mut Ui)) {
    let key = format!("group {title}");
    // Before anything was chosen, Light is the open one.
    let chosen = GROUPS.iter().any(|g| {
        let Ok(guard) = SECTIONS.lock() else { return false };
        guard.as_ref().is_some_and(|m| m.contains_key(&format!("group {g}")))
    });
    let mut open = if chosen { section_open(&key) } else { title == GROUPS[0] };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::click());
    if response.clicked() {
        anchor_clicked(&key, rect);
    } else {
        hold_anchor(ui, &key, rect);
    }
    if response.clicked() {
        open = !open;
        if open {
            open_group(title);
        } else {
            set_section_open(&key, false);
            for g in GROUPS.iter().filter(|g| **g != title) {
                set_section_open(&format!("group {g}"), false);
            }
        }
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if open || response.hovered() { TEXT_BRIGHT } else { TEXT };
    let chevron = Rect::from_center_size(egui::pos2(rect.left() + 5.0, rect.center().y), Vec2::splat(8.0));
    draw_icon(ui.painter(), if open { Icon::ChevronDown } else { Icon::ChevronRight }, chevron, TEXT_HEADER);
    let galley = ui.fonts(|f| f.layout_job(tracked(title, 12.0, color)));
    let text_x = rect.left() + 16.0;
    let width = galley.size().x;
    ui.painter().galley(egui::pos2(text_x, rect.center().y - galley.size().y * 0.5), galley, color);
    if edited {
        dot(ui.painter(), egui::pos2(text_x + width + 9.0, rect.center().y), TEAL);
    }
    let response = response.on_hover_text(if edited { format!("{title}: has edits") } else { title.to_owned() });
    let _ = response;
    if open {
        ui.add_space(4.0);
        add_contents(ui);
        ui.add_space(8.0);
    }
    hairline(ui);
}

// ---------------------------------------------------------------------------------------
// Buttons, toggles, badges, pills
// ---------------------------------------------------------------------------------------

/// How a painted button looks.
#[derive(Clone, Copy)]
pub struct Look {
    pub fill: Color32,
    pub hover_fill: Color32,
    pub border: Stroke,
    pub text: Color32,
    pub rounding: f32,
}

impl Look {
    /// Compact bordered button on a panel (Reset All).
    pub fn bordered() -> Self {
        Self { fill: Color32::from_rgb(0x1D, 0x20, 0x26), hover_fill: ELEVATED, border: theme::hairline(), text: TEXT, rounding: 4.0 }
    }

    /// A quieter secondary button.
    pub fn secondary() -> Self {
        Self { fill: Color32::from_rgb(0x1A, 0x1C, 0x21), hover_fill: ELEVATED, border: Stroke::NONE, text: TEXT_HEADER, rounding: 4.0 }
    }

    /// A raised tool button (Crop & Straighten).
    pub fn raised() -> Self {
        Self { fill: Color32::from_rgb(0x23, 0x26, 0x2D), hover_fill: Color32::from_rgb(0x2B, 0x2F, 0x37), border: Stroke::new(1.0_f32, Color32::from_white_alpha(28)), text: TEXT, rounding: 5.0 }
    }

    /// An active view or tool toggle.
    pub fn teal() -> Self {
        Self { fill: theme::SELECTED, hover_fill: theme::SELECTED_HOVER, border: Stroke::new(1.0_f32, theme::tint(TEAL, 0.55)), text: TEXT_BRIGHT, rounding: 4.0 }
    }

    /// The primary action (Export).
    pub fn primary() -> Self {
        Self { fill: ACCENT, hover_fill: Color32::from_rgb(0xFB, 0xB0, 0x2A), border: Stroke::NONE, text: Color32::from_rgb(0x11, 0x12, 0x14), rounding: 6.0 }
    }

    /// No fill until hovered (icon buttons in headers).
    pub fn ghost() -> Self {
        Self { fill: Color32::TRANSPARENT, hover_fill: ELEVATED, border: Stroke::NONE, text: TEXT_HEADER, rounding: 4.0 }
    }
}

/// A painted text button. `size.x == 0` means "as wide as the text needs".
pub fn button(ui: &mut Ui, text: &str, size: Vec2, look: Look, font: egui::FontId, icon: Option<Icon>) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, look.text);
    let icon_room = if icon.is_some() { 20.0 } else { 0.0 };
    let width = if size.x > 0.0 { size.x } else { galley.size().x + icon_room + 20.0 };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, size.y), Sense::click());
    let enabled = ui.is_enabled();
    let fade = |c: Color32| if enabled { c } else { c.linear_multiply(0.45) };
    let fill = if response.hovered() && enabled { look.hover_fill } else { look.fill };
    ui.painter().rect(rect, look.rounding, fade(fill), Stroke::new(look.border.width, fade(look.border.color)));
    let content = galley.size().x + icon_room;
    let mut x = rect.center().x - content * 0.5;
    if let Some(icon) = icon {
        draw_icon(ui.painter(), icon, Rect::from_center_size(egui::pos2(x + 7.0, rect.center().y), Vec2::splat(13.0)), fade(look.text));
        x += icon_room;
    }
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y * 0.5), galley, fade(look.text));
    response
}

/// A square button holding one vector icon.
/// A search bar over a list, which gets shorter with every letter typed: a framed field with a
/// magnifying glass, and × to empty it.
pub fn search_bar(ui: &mut Ui, id: &str, text: &mut String, hint: &str, width: f32) -> Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
    let id = ui.id().with(id);
    let focused = ui.memory(|m| m.has_focus(id));
    let line = if focused { theme::TEAL } else { theme::FADED };
    ui.painter().rect(rect, 5.0, theme::WELL, Stroke::new(1.0_f32, line));
    let glass = rect.left_center() + Vec2::new(13.0, -1.0);
    let stroke = Stroke::new(1.5_f32, theme::TEXT_HEADER);
    ui.painter().circle_stroke(glass, 4.2, stroke);
    ui.painter().line_segment([glass + Vec2::splat(3.0), glass + Vec2::splat(6.8)], stroke);
    let mut inner = rect;
    inner.min.x += 25.0;
    inner.max.x -= 24.0;
    let mut field = ui.child_ui(inner, egui::Layout::left_to_right(egui::Align::Center));
    let hint = egui::RichText::new(hint).color(theme::TEXT_HEADER);
    let response = field.add(egui::TextEdit::singleline(text).id(id).hint_text(hint).frame(false).desired_width(inner.width()));
    if !text.is_empty() {
        let at = Rect::from_center_size(rect.right_center() - Vec2::new(13.0, 0.0), Vec2::splat(20.0));
        let clear = ui.interact(at, id.with("clear"), Sense::click()).on_hover_text("Show all again");
        let color = if clear.hovered() { theme::TEXT_BRIGHT } else { theme::TEXT_HEADER };
        ui.painter().text(at.center(), egui::Align2::CENTER_CENTER, "×", theme::font(15.0), color);
        if clear.clicked() {
            text.clear();
            response.request_focus();
        }
    }
    response
}

pub fn icon_button(ui: &mut Ui, icon: Icon, side: f32, look: Look) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let fill = if response.hovered() { look.hover_fill } else { look.fill };
    ui.painter().rect(rect, look.rounding, fill, look.border);
    let color = if response.hovered() { TEXT_BRIGHT } else { look.text };
    draw_icon(ui.painter(), icon, rect.shrink(side * 0.24), color);
    response
}

/// A small outlined label such as a file-format badge. Returns the rectangle it used.
pub fn badge_at(painter: &egui::Painter, top_left: Pos2, text: &str, color: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_uppercase(), theme::bold(10.5), color);
    let rect = Rect::from_min_size(top_left, galley.size() + egui::vec2(8.0, 2.0));
    painter.rect(rect, 3.0, theme::tint(color, 0.12), Stroke::new(1.0_f32, theme::tint(color, 0.45)));
    painter.galley(rect.min + egui::vec2(4.0, 1.0), galley, color);
    rect
}

/// A file-format badge laid out inline.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), theme::bold(10.5), color);
    let (rect, _) = ui.allocate_exact_size(galley.size() + egui::vec2(8.0, 2.0), Sense::hover());
    badge_at(ui.painter(), rect.min, text, color);
}

/// A filled dot, for status indicators.
pub fn dot(painter: &egui::Painter, centre: Pos2, color: Color32) {
    painter.circle_filled(centre, 3.0, color);
}

// ---------------------------------------------------------------------------------------
// Vector icons
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    RotateCcw,
    RotateCw,
    Refresh,
    Crop,
    Folder,
    ChevronDown,
    ChevronRight,
    Ascending,
    Descending,
    Gear,
    Computer,
    Server,
    Phone,
    Sliders,
    Plaster,
    Eraser,
    HalfCircle,
    Sparkle,
    Stack,
    Check,
    Screens,
}

/// Points along an arc; angles in radians, clockwise from the positive x axis (screen y down).
fn arc(centre: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    (0..=24).map(|i| {
        let a = from + (to - from) * i as f32 / 24.0;
        centre + egui::vec2(a.cos(), a.sin()) * radius
    })
    .collect()
}

/// Draw `icon` inside `rect` in one colour.
pub fn draw_icon(painter: &egui::Painter, icon: Icon, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.5;
    let tau = std::f32::consts::TAU;
    match icon {
        Icon::RotateCcw | Icon::RotateCw | Icon::Refresh => {
            // Three quarters of a circle with an arrow head at the open end.
            let clockwise = icon != Icon::RotateCcw;
            let _ = tau;
            let (from, to) = if clockwise { (-2.2, 2.4) } else { (-0.94, -5.54) };
            let points = arc(c, r * 0.82, from, to);
            let (tip, before_tip) = (points[points.len() - 1], points[points.len() - 3]);
            painter.add(Shape::line(points, stroke));
            // The head sits at the end of the arc, pointing the way it turns.
            let along = (tip - before_tip).normalized();
            let across = egui::vec2(-along.y, along.x);
            let head = r * 0.55;
            painter.add(Shape::convex_polygon(
                vec![tip + along * head * 0.9, tip - along * head * 0.2 + across * head * 0.6, tip - along * head * 0.2 - across * head * 0.6],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Gear => {
            // A ring with eight teeth.
            for k in 0..8 {
                let a = k as f32 / 8.0 * tau;
                let d = egui::vec2(a.cos(), a.sin());
                painter.line_segment([c + d * r * 0.62, c + d * r * 0.98], Stroke::new(2.2_f32, color));
            }
            painter.circle_stroke(c, r * 0.62, stroke);
            painter.circle_stroke(c, r * 0.26, stroke);
        }
        // (These three are drawn small, on the filmstrip's cards.)
        Icon::Computer => {
            // A screen on its foot.
            let thin = Stroke::new(1.1_f32, color);
            let (w, h) = (rect.width(), rect.height());
            painter.rect_stroke(Rect::from_min_size(rect.min + egui::vec2(0.0, h * 0.08), egui::vec2(w, h * 0.62)), 1.0, thin);
            painter.line_segment([egui::pos2(c.x, rect.top() + h * 0.7), egui::pos2(c.x, rect.bottom() - h * 0.06)], thin);
            painter.line_segment([egui::pos2(c.x - w * 0.26, rect.bottom() - h * 0.04), egui::pos2(c.x + w * 0.26, rect.bottom() - h * 0.04)], thin);
        }
        Icon::Server => {
            // Two boxes, one on the other, each with a light.
            let thin = Stroke::new(1.1_f32, color);
            let size = egui::vec2(rect.width(), rect.height() * 0.44);
            for y in [rect.top(), rect.bottom() - size.y] {
                let one = Rect::from_min_size(egui::pos2(rect.left(), y), size);
                painter.rect_stroke(one, 1.0, thin);
                painter.circle_filled(egui::pos2(one.left() + rect.width() * 0.25, one.center().y), 0.8, color);
            }
        }
        Icon::Phone => {
            let one = Rect::from_center_size(c, egui::vec2(rect.width() * 0.6, rect.height() * 1.06));
            painter.rect_stroke(one, 1.5, Stroke::new(1.1_f32, color));
            painter.circle_filled(egui::pos2(c.x, one.bottom() - rect.height() * 0.2), 0.8, color);
        }
        Icon::Sliders => {
            for (row, knob) in [(-0.62_f32, 0.35_f32), (0.0, -0.35), (0.62, 0.1)] {
                let y = c.y + row * r;
                painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], stroke);
                painter.circle_filled(egui::pos2(c.x + knob * r, y), 2.3, color);
            }
        }
        Icon::Plaster => {
            // A sticking plaster, lying at an angle, with its pad.
            let (along, across) = (egui::vec2(0.707, 0.707), egui::vec2(-0.707, 0.707));
            let (long, half) = (r * 0.62, r * 0.42);
            let turn = std::f32::consts::FRAC_PI_4;
            let mut outline = arc(c + along * long, half, turn - tau * 0.25, turn + tau * 0.25);
            outline.extend(arc(c - along * long, half, turn + tau * 0.25, turn + tau * 0.75));
            painter.add(Shape::closed_line(outline, stroke));
            for side in [-0.32_f32, 0.32] {
                painter.line_segment([c + along * r * side - across * half, c + along * r * side + across * half], Stroke::new(1.0_f32, color));
            }
        }
        Icon::Eraser => {
            let at = |x: f32, y: f32| c + egui::vec2(x, y) * r;
            painter.add(Shape::closed_line(vec![at(-0.9, 0.25), at(0.2, -0.85), at(0.9, -0.15), at(-0.1, 0.85), at(-0.35, 0.85)], stroke));
            painter.line_segment([at(-0.35, -0.3), at(0.35, 0.4)], stroke);
            painter.line_segment([at(-0.35, 0.85), at(0.95, 0.85)], stroke);
        }
        Icon::HalfCircle => {
            painter.circle_stroke(c, r * 0.88, stroke);
            painter.add(Shape::convex_polygon(arc(c, r * 0.88, -tau * 0.25, tau * 0.25), color, Stroke::NONE));
        }
        Icon::Sparkle => {
            let points = (0..8).map(|k| {
                let a = k as f32 / 8.0 * tau;
                c + egui::vec2(a.cos(), a.sin()) * r * if k % 2 == 0 { 1.0 } else { 0.32 }
            });
            painter.add(Shape::closed_line(points.collect(), stroke));
        }
        Icon::Stack => {
            let one = Rect::from_min_size(egui::pos2(rect.left(), rect.top() + r * 0.55), Vec2::splat(r * 1.4));
            painter.rect_stroke(one, 1.5, stroke);
            let (l, t) = (rect.left() + r * 0.55, rect.top() + r * 0.02);
            painter.add(Shape::line(vec![egui::pos2(l, t + r * 0.25), egui::pos2(l, t), egui::pos2(rect.right(), t), egui::pos2(rect.right(), t + r * 1.4), egui::pos2(rect.right() - r * 0.28, t + r * 1.4)], stroke));
        }
        Icon::Crop => {
            let (l, t, rt, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
            let inset = rect.width() * 0.26;
            painter.add(Shape::line(vec![egui::pos2(l + inset, t), egui::pos2(l + inset, b - inset), egui::pos2(rt, b - inset)], stroke));
            painter.add(Shape::line(vec![egui::pos2(l, t + inset), egui::pos2(rt - inset, t + inset), egui::pos2(rt - inset, b)], stroke));
        }
        Icon::Folder => {
            let (l, t, rt, b) = (rect.left(), rect.top() + rect.height() * 0.12, rect.right(), rect.bottom() - rect.height() * 0.08);
            let tab = rect.width() * 0.42;
            let lip = rect.height() * 0.2;
            painter.add(Shape::closed_line(
                vec![egui::pos2(l, t), egui::pos2(l + tab * 0.8, t), egui::pos2(l + tab, t + lip), egui::pos2(rt, t + lip), egui::pos2(rt, b), egui::pos2(l, b)],
                Stroke::new(1.2_f32, color),
            ));
        }
        // Two displays, one in front of the other.
        Icon::Screens => {
            let (w, h) = (r * 1.25, r * 0.95);
            let back = Rect::from_min_size(c + egui::vec2(-r, -r * 0.8), egui::vec2(w, h));
            let front = Rect::from_min_size(c + egui::vec2(r - w, r * 0.8 - h), egui::vec2(w, h));
            painter.add(Shape::line(vec![egui::pos2(front.left() - r * 0.2, back.bottom()), back.left_bottom(), back.left_top(), back.right_top(), egui::pos2(back.right(), front.top() - r * 0.2)], stroke));
            painter.rect_stroke(front, 1.0, stroke);
        }
        Icon::Check => {
            painter.add(Shape::line(vec![c + egui::vec2(-r * 0.7, 0.0), c + egui::vec2(-r * 0.2, r * 0.5), c + egui::vec2(r * 0.75, -r * 0.55)], stroke));
        }
        Icon::ChevronDown => {
            painter.add(Shape::line(vec![c + egui::vec2(-r * 0.7, -r * 0.35), c + egui::vec2(0.0, r * 0.35), c + egui::vec2(r * 0.7, -r * 0.35)], stroke));
        }
        Icon::ChevronRight => {
            painter.add(Shape::line(vec![c + egui::vec2(-r * 0.35, -r * 0.7), c + egui::vec2(r * 0.35, 0.0), c + egui::vec2(-r * 0.35, r * 0.7)], stroke));
        }
        Icon::Ascending | Icon::Descending => {
            let up = icon == Icon::Ascending;
            let (tail, tip) = if up { (egui::pos2(c.x, rect.bottom()), egui::pos2(c.x, rect.top())) } else { (egui::pos2(c.x, rect.top()), egui::pos2(c.x, rect.bottom())) };
            let dir = if up { -1.0 } else { 1.0 };
            painter.line_segment([tail, tip], stroke);
            painter.add(Shape::line(vec![tip + egui::vec2(-r * 0.6, -dir * r * 0.6), tip, tip + egui::vec2(r * 0.6, -dir * r * 0.6)], stroke));
        }
    }
}

/// A rounded "pill" background for inline groups (telemetry, HUD). Returns the inner response.
pub fn pill<R>(ui: &mut Ui, fill: Color32, border: Stroke, rounding: f32, margin: egui::Margin, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::none().fill(fill).stroke(border).rounding(rounding).inner_margin(margin).show(ui, add_contents).inner
}

/// Dim text for secondary information.
pub fn dim(text: impl Into<String>, size: f32) -> egui::RichText {
    egui::RichText::new(text).font(theme::font(size)).color(FADED)
}

/// A thin vertical divider between inline items.
pub fn vdivider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 16.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0_f32, Color32::from_white_alpha(26)));
}

/// An on/off switch with its label. Returns true when it was flipped.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::font(12.5), TEXT);
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(34.0 + galley.size().x, 20.0), Sense::click());
    let enabled = ui.is_enabled();
    if response.clicked() && enabled {
        *on = !*on;
        response.mark_changed();
    }
    let fade = |c: Color32| if enabled { c } else { c.linear_multiply(0.4) };
    let track = Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 7.0), egui::vec2(26.0, 14.0));
    ui.painter().rect_filled(track, 7.0, fade(if *on { theme::tint(TEAL, 0.85) } else { TRACK }));
    let knob_x = if *on { track.right() - 7.0 } else { track.left() + 7.0 };
    ui.painter().circle_filled(egui::pos2(knob_x, track.center().y), 5.0, fade(TEXT_BRIGHT));
    ui.painter().galley(egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y * 0.5), galley, fade(TEXT));
    response
}
#[cfg(test)]
mod tests {
    use super::*;

    /// How many times brighter the lighter of two colours is, as reading rules measure it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let l = egui::Rgba::from(c);
            0.2126 * l.r() + 0.7152 * l.g() + 0.0722 * l.b() + 0.05
        };
        (light(a) / light(b)).max(light(b) / light(a))
    }

    #[test]
    fn text_on_selected_and_main_buttons_is_easy_to_read() {
        for look in [Look::teal(), Look::primary(), Look::bordered(), Look::raised()] {
            assert!(contrast(look.text, look.fill) >= 4.5 && contrast(look.text, look.hover_fill) >= 4.5);
        }
        assert!(contrast(TEAL, theme::SELECTED) >= 4.5, "names on the pills");
    }

    #[test]
    fn the_color_group_stays_as_it_was_left_under_its_old_name() {
        assert_eq!(read_sections("group Colour\t0\nView\t1\n").get("group Color"), Some(&false));
        assert_eq!(read_sections("group Colour\t0\ngroup Color\t1\n").get("group Color"), Some(&true));
    }
}
