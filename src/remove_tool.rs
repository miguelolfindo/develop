//! Remove on the desktop: painting over something, having the place filled, and the list of what
//! was removed. How a place is filled and put into the photo is the engine's (see its `remove`);
//! this is the panel, the brush and keeping the photo on the graphics card in step with the edit.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use develop_engine::color::Mat3;
use develop_engine::raw::MipLevel;
use develop_engine::remove::{self, Fill, Job, Levels, Placed, Removal, Stroke, Way};
use eframe::egui;

use crate::pipeline::ImageRenderer;
use crate::{masks, spots, theme, ui, App};

/// A fill as it is in the photo now.
struct InPhoto {
    strokes: Vec<Stroke>,
    fill: String,
    /// None when there is no fill for it or it lies outside the picture.
    placed: Option<Placed>,
}

/// A fill the edit names, and what became of it.
enum Known {
    Here(Arc<Fill>),
    /// Found nowhere: it has to be made again.
    Lost,
    /// And that can't be done.
    Failed(String),
}

/// Fills being looked for, or one being made again: their names, and what there is.
type Coming = Receiver<Vec<(String, Known)>>;

/// A fill being made.
struct Making {
    /// Its name and the fill, kept already.
    done: Receiver<Result<(String, Fill), String>>,
    /// The photo's removals when it was started; what is made only fits those.
    before: Vec<Removal>,
    strokes: Vec<Stroke>,
    /// The removal it is another fill for; None for a new one.
    of: Option<usize>,
    way: Way,
}

pub struct RemoveTool {
    /// What was removed from the open photo, in order.
    pub list: Vec<Removal>,
    in_photo: Vec<InPhoto>,
    pub on: bool,
    /// Painted, not removed yet.
    painted: Vec<Stroke>,
    painting: bool,
    radius: f32,
    erase: bool,
    making: Option<Making>,
    /// The open photo's fills, by name.
    known: HashMap<String, Known>,
    coming: Option<Coming>,
    /// To have the window drawn again when something is ready.
    pub window: Option<egui::Context>,
    note: Option<String>,
    /// The one the pointer is over in the list.
    pointed: Option<usize>,
    /// The painted area as a picture, and what it was made from.
    red: Option<(Vec<Stroke>, [f32; 4], egui::TextureHandle)>,
    /// The photo's camera colours.
    pub camera: (Mat3, [f32; 3]),
}

impl Default for RemoveTool {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            in_photo: Vec::new(),
            on: false,
            painted: Vec::new(),
            painting: false,
            radius: remove::START_RADIUS,
            erase: false,
            making: None,
            known: HashMap::new(),
            coming: None,
            window: None,
            note: None,
            pointed: None,
            red: None,
            camera: ([[0.0; 3]; 3], [1.0; 3]),
        }
    }
}

impl RemoveTool {
    /// The photo on the graphics card was replaced (another photo, or the raw in place of its
    /// working copy): nothing is filled in it yet.
    pub fn photo_replaced(&mut self, camera: (Mat3, [f32; 3])) {
        self.in_photo.clear();
        self.coming = None;
        self.known.retain(|_, k| matches!(k, Known::Here(_)));
        self.camera = camera;
    }

    /// Another photo, or its edit starts over.
    pub fn clear(&mut self) {
        self.list.clear();
        self.painted.clear();
        self.painting = false;
        self.making = None;
        self.known.clear();
        self.coming = None;
        self.note = None;
        self.pointed = None;
    }

    pub fn busy(&self) -> bool {
        self.making.is_some() || self.coming.is_some()
    }

    pub fn painting(&self) -> bool {
        self.painting
    }
}

impl RemoveTool {
    /// The brush on the photo: drags paint, clicks dab.
    pub fn input(&mut self, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, pan: bool) {
        let r = self;
        if r.making.is_some() {
            return;
        }
        let erase = r.erase ^ ui.input(|i| i.modifiers.alt);
        let radius = r.radius;
        let room = r.painted.len() < remove::MAX_STROKES;
        let inside = |t: [f32; 2]| (0.0..=1.0).contains(&t[0]) && (0.0..=1.0).contains(&t[1]);
        if response.drag_started_by(egui::PointerButton::Primary) && !pan && room {
            if let Some(t) = ui.input(|i| i.pointer.press_origin()).map(|p| map.to_texture(p)).filter(|t| inside(*t)) {
                r.painted.push(Stroke::new(t, radius, erase));
                r.painting = true;
            }
        }
        if r.painting {
            if let (Some(p), Some(s)) = (response.interact_pointer_pos(), r.painted.last_mut()) {
                let t = map.to_texture(p);
                let far = s.points.last().is_none_or(|l| ((l[0] - t[0]) * map.aspect()).hypot(l[1] - t[1]) > s.radius * 0.15);
                if far {
                    s.add(t);
                }
            }
            if response.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
                r.painting = false;
            }
        }
        if response.clicked() && !pan && room {
            if let Some(t) = response.interact_pointer_pos().map(|p| map.to_texture(p)).filter(|t| inside(*t)) {
                r.painted.push(Stroke::new(t, radius, erase));
            }
        }
    }

    /// What is painted, in red; the brush under the pointer; and the removal pointed at in the list.
    pub fn overlay(&mut self, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, rect: egui::Rect) {
        let painter = ui.painter().with_clip_rect(rect);
        let shown = match self.pointed.and_then(|i| self.list.get(i)) {
            Some(r) => r.strokes.clone(),
            None if self.on => self.painted.clone(),
            None => Vec::new(),
        };
        if let Some(b) = remove::bounds(&shown, map.aspect()) {
            if self.red.as_ref().is_none_or(|(s, ..)| *s != shown) {
                self.red = Some((shown.clone(), b, ui.ctx().load_texture("to remove", red(&shown, b, map.aspect()), egui::TextureOptions::LINEAR)));
            }
            if let Some((_, b, texture)) = &self.red {
                // In small squares, so that it follows a photo that is turned or straightened.
                const N: u32 = 12;
                let mut mesh = egui::Mesh::with_texture(texture.id());
                for j in 0..=N {
                    for i in 0..=N {
                        let uv = [i as f32 / N as f32, j as f32 / N as f32];
                        let t = [b[0] + (b[2] - b[0]) * uv[0], b[1] + (b[3] - b[1]) * uv[1]];
                        mesh.vertices.push(egui::epaint::Vertex { pos: map.to_screen(t), uv: egui::pos2(uv[0], uv[1]), color: egui::Color32::WHITE });
                        if i < N && j < N {
                            let k = j * (N + 1) + i;
                            mesh.add_triangle(k, k + 1, k + N + 1);
                            mesh.add_triangle(k + 1, k + N + 1, k + N + 2);
                        }
                    }
                }
                painter.add(mesh);
            }
        }
        if !self.on {
            return;
        }
        if self.busy() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Progress);
        } else if ui.input(|i| i.key_down(egui::Key::Space)) {
            ui.ctx().set_cursor_icon(if response.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        } else if let Some(p) = response.hover_pos() {
            let erase = self.erase ^ ui.input(|i| i.modifiers.alt);
            let radius = self.radius * map.points_per_height(map.to_texture(p));
            painter.circle_stroke(p, radius, egui::Stroke::new(3.0_f32, egui::Color32::from_black_alpha(110)));
            painter.circle_stroke(p, radius, egui::Stroke::new(1.25_f32, egui::Color32::WHITE));
            painter.line_segment([p - egui::vec2(4.0, 0.0), p + egui::vec2(4.0, 0.0)], egui::Stroke::new(1.25_f32, egui::Color32::WHITE));
            if !erase {
                painter.line_segment([p - egui::vec2(0.0, 4.0), p + egui::vec2(0.0, 4.0)], egui::Stroke::new(1.25_f32, egui::Color32::WHITE));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let hint = if self.busy() { "Remove  ·  Filling the place…" } else { "Remove  ·  Paint over what should go  ·  Alt erases  ·  Enter removes it  ·  Space+drag pans  ·  [ ] size  ·  Esc done" };
        App::hint_over(&painter, rect, hint.to_owned());
    }
}

/// Make a fill, and its file.
fn make_fill(job: Job) -> Result<(Vec<u8>, Fill), String> {
    let started = std::time::Instant::now();
    let fill = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run())).unwrap_or_else(|_| Err("Filling failed.".to_owned()))?;
    crate::timing("a place filled", started);
    Ok((fill.to_bytes()?, fill))
}

/// Make a new fill and keep it. Its name, and the fill.
fn make(job: Job, photo: &Path) -> Result<(String, Fill), String> {
    let (bytes, fill) = make_fill(job)?;
    let name = Fill::name(&bytes);
    crate::fills::keep(photo, &name, &bytes)?;
    Ok((name, fill))
}

/// A fill found nowhere. When it can't be kept it still shows; it is made again next time.
fn make_again(job: Result<Job, String>, photo: &Path, name: String) -> Known {
    let made = job.and_then(make_fill);
    match made {
        Ok((bytes, fill)) => {
            let _ = crate::fills::keep(photo, &name, &bytes);
            Known::Here(Arc::new(fill))
        }
        Err(e) => Known::Failed(e),
    }
}

fn way_name(way: Way) -> &'static str {
    match way {
        Way::Network => "AI fill",
        Way::Pieces => "Fill from the photo",
    }
}

impl App {
    /// Switch the tool on or off. The other tools on the photo go off.
    pub fn set_remove_tool(&mut self, on: bool) {
        if on {
            self.set_spot_tool(false);
            self.set_mask_tool(false);
            self.wb_pick = false;
            self.guide_tool = false;
            self.crop_mode = false;
        }
        self.remove.on = on;
        self.remove.painting = false;
    }

    /// Another tool was switched on: this one goes off.
    pub fn remove_gives_way(&mut self) {
        if self.remove.on && (self.spot_tool || self.mask_tool || self.wb_pick || self.guide_tool || self.crop_mode) {
            self.set_remove_tool(false);
        }
    }

    /// Bring the photo on the graphics card in step with what was removed: fills taken out in
    /// reverse order down to the first that differs, then the others put in. Costs nothing when
    /// nothing changed. Before anything is drawn, as `sync_heal`, which it comes before.
    /// A fill that isn't here yet is looked for, and made again when it is found nowhere; until
    /// then it and those after it aren't in the photo (see `removals_waiting`).
    pub fn sync_removals(&mut self) {
        self.take_in_coming(None);
        let same = |i: &InPhoto, r: &Removal| i.fill == r.fill() && i.strokes == r.strokes;
        let r = &mut self.remove;
        let kept = r.in_photo.iter().zip(&r.list).take_while(|(i, r)| same(i, r)).count();
        if self.loaded.is_none() || (kept == r.in_photo.len() && kept == r.list.len()) {
            return;
        }
        // Waiting for one, and nothing else changed.
        if kept == r.in_photo.len() && (r.coming.is_some() || (self.stand_in && matches!(r.known.get(r.list[kept].fill()), Some(Known::Lost)))) {
            return;
        }
        crate::freeze::step("removals");
        let rs = &self.render_state;
        let renderer = rs.renderer.read();
        let Some(res) = renderer.callback_resources.get::<ImageRenderer>() else { return };
        let mut levels = res.levels(&rs.device, &rs.queue);
        let mut failed = None;
        while r.in_photo.len() > kept {
            if let Some(p) = r.in_photo.pop().and_then(|i| i.placed) {
                remove::take_out(&mut levels, &p);
            }
        }
        let mut missing = None;
        for removal in &r.list[kept..] {
            let placed = match r.known.get(removal.fill()) {
                Some(Known::Here(fill)) => remove::place(&mut levels, &removal.strokes, fill).unwrap_or_else(|e| {
                    failed = Some(e);
                    None
                }),
                Some(Known::Failed(e)) => {
                    failed = Some(format!("The picture that fills a removed place is missing and could not be made again, so that place shows as it was. {e}"));
                    None
                }
                lost => {
                    missing = Some((removal.clone(), lost.is_some()));
                    break;
                }
            };
            r.in_photo.push(InPhoto { strokes: removal.strokes.clone(), fill: removal.fill().to_owned(), placed });
        }
        // What Heal, the masks and the measuring look at.
        let sizes = levels.sizes();
        let small = sizes.iter().position(|(w, h)| *w.max(h) <= 2400).unwrap_or(sizes.len() - 1);
        let (width, height) = sizes[small];
        match levels.read(small, [0, 0, width, height]) {
            Ok(rgba) => self.spot_preview = spots::Preview::from_mips(&[MipLevel { width, height, rgba }], u32::MAX),
            Err(e) => failed = Some(e),
        }
        // Made again from the photo as it is now, with the ones before it in place. (Not from the
        // working copy shown while a raw is read: the raw itself comes in a moment.)
        let again = match &missing {
            Some((m, true)) if !self.stand_in => Some((m.fill().to_owned(), Job::read(&levels, m.way, &m.strokes, self.quarter_turns, r.camera.0, r.camera.1))),
            _ => None,
        };
        drop(levels);
        drop(renderer);
        if failed.is_some() {
            self.remove.note = failed;
        }
        self.heal_grids.borrow_mut().clear();
        *self.mask_state.borrow_mut() = masks::Drawn::default();
        self.render_key = None;
        let Some(photo) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        match (missing, again) {
            (_, Some((name, job))) => self.come(move || vec![(name.clone(), make_again(job, &photo, name))]),
            (Some((_, false)), None) if self.remove.coming.is_none() => {
                let mut names: Vec<String> = self.remove.list.iter().map(|r| r.fill().to_owned()).filter(|n| !self.remove.known.contains_key(n)).collect();
                names.sort();
                names.dedup();
                self.come(move || {
                    let find = |n: String| {
                        let known = crate::fills::find(&photo, &n).map_or(Known::Lost, |f| Known::Here(Arc::new(f)));
                        (n, known)
                    };
                    names.into_iter().map(find).collect()
                });
                // Usually there at once: then the photo never shows without it.
                self.take_in_coming(Some(std::time::Duration::from_millis(150)));
                if self.remove.coming.is_none() {
                    self.sync_removals();
                }
            }
            _ => {}
        }
    }

    /// Have fills looked for or made, away from the window.
    fn come(&mut self, get: impl FnOnce() -> Vec<(String, Known)> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let window = self.remove.window.clone();
        std::thread::spawn(move || {
            let _ = tx.send(get());
            if let Some(ctx) = window {
                ctx.request_repaint();
            }
        });
        self.remove.coming = Some(rx);
    }

    /// Take in the fills that came, waiting for them at most `wait`.
    fn take_in_coming(&mut self, wait: Option<std::time::Duration>) {
        let Some(rx) = &self.remove.coming else { return };
        let came = match wait {
            Some(wait) => rx.recv_timeout(wait).map_err(|e| e == mpsc::RecvTimeoutError::Timeout),
            None => rx.try_recv().map_err(|e| e == mpsc::TryRecvError::Empty),
        };
        match came {
            Ok(fills) => self.remove.known.extend(fills),
            Err(true) => return,
            // It stopped without a word: said for those there is nothing about.
            Err(false) => {
                for r in &self.remove.list {
                    let known = self.remove.known.entry(r.fill().to_owned()).or_insert(Known::Lost);
                    if matches!(known, Known::Lost) {
                        *known = Known::Failed("Filling failed.".to_owned());
                    }
                }
            }
        }
        self.remove.coming = None;
    }

    /// Whether the photo still shows something that was removed, since what fills its place is being
    /// looked for or made again. No export or small picture is made meanwhile.
    pub fn removals_waiting(&self) -> bool {
        self.loaded.is_some() && self.remove.in_photo.len() < self.remove.list.len()
    }

    /// Why a removed thing shows after all, if one does.
    pub fn removal_failed(&self) -> Option<&str> {
        self.remove.list.iter().find_map(|r| match self.remove.known.get(r.fill()) {
            Some(Known::Failed(e)) => Some(e.as_str()),
            _ => None,
        })
    }

    /// The same, waiting until every fill is in the photo or can't be had.
    pub fn sync_removals_now(&mut self) {
        self.sync_removals();
        while self.removals_waiting() && self.remove.coming.is_some() {
            self.take_in_coming(Some(std::time::Duration::from_secs(1)));
            self.sync_removals();
        }
    }

    /// Read what a fill takes: for a new place (`of` None), or another one for a removal there is,
    /// from the photo as it was before that one.
    fn read_for_fill(&mut self, way: Way, strokes: &[Stroke], of: Option<usize>) -> Result<Job, String> {
        let all = self.remove.list.clone();
        if let Some(i) = of {
            self.remove.list.truncate(i);
        }
        self.sync_removals();
        let job = {
            let rs = &self.render_state;
            let renderer = rs.renderer.read();
            let turns = self.quarter_turns;
            match renderer.callback_resources.get::<ImageRenderer>() {
                Some(res) => Job::read(&res.levels(&rs.device, &rs.queue), way, strokes, turns, self.remove.camera.0, self.remove.camera.1),
                None => Err("No photo is open.".to_owned()),
            }
        };
        self.remove.list = all;
        self.sync_removals();
        job
    }

    fn start_fill(&mut self, way: Way, strokes: Vec<Stroke>, of: Option<usize>, ctx: &egui::Context) {
        self.sync_removals();
        let Some(photo) = self.loaded.as_ref().map(|l| l.path.clone()).filter(|_| !self.removals_waiting()) else { return };
        self.remove.note = None;
        let job = match self.read_for_fill(way, &strokes, of) {
            Ok(job) => job,
            Err(e) => {
                self.remove.note = Some(e);
                return;
            }
        };
        let (tx, done) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(make(job, &photo));
            ctx.request_repaint();
        });
        self.remove.making = Some(Making { done, before: self.remove.list.clone(), strokes, of, way });
    }

    /// Take in a fill that is ready.
    pub fn poll_removal(&mut self) {
        let Some(m) = &self.remove.making else { return };
        let result = match m.done.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Filling failed.".to_owned()),
        };
        let Some(m) = self.remove.making.take() else { return };
        // The edit was changed meanwhile (undone, for one): what was made doesn't fit it.
        if m.before != self.remove.list {
            return;
        }
        let made = result.map(|(name, fill)| {
            self.remove.known.insert(name.clone(), Known::Here(Arc::new(fill)));
            name
        });
        match made {
            Err(e) => self.remove.note = Some(e),
            Ok(name) => match m.of {
                Some(i) => {
                    let r = &mut self.remove.list[i];
                    r.way = m.way;
                    r.fills[m.way as usize] = name;
                }
                None => {
                    let mut fills = <[String; 2]>::default();
                    fills[m.way as usize] = name;
                    self.remove.list.push(Removal { strokes: m.strokes, way: m.way, fills });
                    self.remove.painted.clear();
                }
            },
        }
        self.sync_removals();
    }

    /// Whether what is painted can be removed now.
    fn can_remove(&self) -> bool {
        self.loaded.is_some() && !self.stand_in && !self.remove.busy() && !self.remove.painting && self.remove.list.len() < remove::MAX_REMOVALS && self.remove.painted.iter().any(|s| !s.erase)
    }

    /// Remove what is painted.
    pub fn remove_painted(&mut self, ctx: &egui::Context) {
        if self.can_remove() {
            let way = if remove::has_network() { Way::Network } else { Way::Pieces };
            self.start_fill(way, self.remove.painted.clone(), None, ctx);
        }
    }

    /// Show the other fill of a removal, making it the first time.
    fn try_another(&mut self, i: usize, ctx: &egui::Context) {
        let Some(r) = self.remove.list.get_mut(i) else { return };
        let way = r.way.other();
        if r.fills[way as usize].is_empty() {
            let strokes = r.strokes.clone();
            self.start_fill(way, strokes, Some(i), ctx);
        } else {
            r.way = way;
        }
    }

    /// Paint and remove from the command line, for testing: `way` 0 or 1.
    pub fn remove_now(&mut self, way: usize) {
        let ctx = egui::Context::default();
        let way = if way == 0 { Way::Network } else { Way::Pieces };
        let strokes = self.remove.painted.clone();
        self.start_fill(way, strokes, None, &ctx);
        while self.remove.busy() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll_removal();
        }
        if let Some(note) = &self.remove.note {
            eprintln!("remove: {note}");
        }
    }

    /// A stroke from the command line, for testing.
    pub fn remove_stroke(&mut self, points: Vec<[f32; 2]>, radius: f32, erase: bool) {
        self.remove.painted.push(Stroke { points, radius, erase });
    }

    /// [ and ]: a smaller or bigger brush.
    pub fn remove_keys(&mut self, up: bool) {
        let r = self.remove.radius;
        self.remove.radius = (if up { r * 1.15 } else { r / 1.15 }).clamp(remove::MIN_RADIUS, remove::MAX_RADIUS);
    }

    /// Esc: what is painted goes, then the tool. Enter: remove. Delete / Backspace: the last stroke.
    pub fn remove_tool_keys(&mut self, ctx: &egui::Context, esc: bool, delete: bool) {
        if esc {
            if self.remove.painted.is_empty() || self.remove.busy() {
                self.set_remove_tool(false);
            } else {
                self.remove.painted.clear();
            }
        }
        if delete && !self.remove.busy() {
            self.remove.painted.pop();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.remove_painted(ctx);
        }
    }

    /// The "Remove" section.
    pub fn remove_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.remove.pointed = None;
        ui.add_enabled_ui(self.loaded.is_some(), |ui| {
            ui.label(ui::dim("Paint over something you want gone, with as many strokes as it takes, then press Remove. Develop fills the place with what could be behind it.", 11.5));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Brush").color(theme::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.selectable_value(&mut self.remove.erase, true, "Erase").on_hover_text("Take away where you painted too far (or hold Alt)");
                    ui.selectable_value(&mut self.remove.erase, false, "Add").on_hover_text("Mark more of what should go");
                });
            });
            let mut size = self.remove.radius * 1000.0;
            if ui::pro_slider_with(ui, "Size", &mut size, remove::MIN_RADIUS * 1000.0..=remove::MAX_RADIUS * 1000.0, remove::START_RADIUS * 1000.0, "", theme::ACCENT, 0, 1.0, true) {
                self.remove.radius = (size / 1000.0).clamp(remove::MIN_RADIUS, remove::MAX_RADIUS);
            }
            ui.add_space(4.0);
            let can = self.can_remove();
            ui.horizontal(|ui| {
                let text = if self.remove.busy() { "Filling…" } else { "Remove" };
                let width = ui.available_width();
                let button = ui.add_enabled_ui(can, |ui| ui::button(ui, text, egui::vec2(width, 28.0), ui::Look::primary(), theme::font(12.5), None)).inner;
                if button.on_hover_text("Fill what is painted (Enter)").on_disabled_hover_text(if self.stand_in { "The raw is still being read" } else { "Paint over something first" }).clicked() {
                    self.remove_painted(&ctx);
                }
            });
            let some = !self.remove.painted.is_empty() && !self.remove.busy();
            if some && ui::button(ui, "Clear what is painted", egui::vec2(ui.available_width(), 24.0), ui::Look::secondary(), theme::font(11.5), None).on_hover_text("Start painting again  (Esc)").clicked() {
                self.remove.painted.clear();
            }
            if let Some(note) = &self.remove.note {
                ui.label(egui::RichText::new(note).color(theme::ACCENT).size(11.5));
            }
            self.removed_list(ui, &ctx);
        });
    }

    fn removed_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(6.0);
        if self.remove.list.is_empty() {
            ui.label(ui::dim("Nothing removed yet", 11.5));
            return;
        }
        let (mut another, mut put_back) = (None, None);
        let idle = !self.remove.busy() && !self.stand_in;
        for i in 0..self.remove.list.len() {
            let way = self.remove.list[i].way;
            let row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new(format!("{}", i + 1)).color(theme::TEXT));
                ui.label(ui::dim(way_name(way), 11.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add_enabled_ui(idle, |ui| {
                        if ui::button(ui, "Put back", egui::vec2(0.0, 22.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text("Show what was there again").clicked() {
                            put_back = Some(i);
                        }
                        let hint = match way {
                            Way::Network => "Fill it the other way: from pieces of this photo, without AI. Press again for the first one.",
                            Way::Pieces => "Fill it the other way: with the trained model. Press again for this one.",
                        };
                        let can = way == Way::Pieces || remove::has_network() || !self.remove.list[i].fills[0].is_empty();
                        if can && ui::button(ui, "Try another", egui::vec2(0.0, 22.0), ui::Look::secondary(), theme::font(11.5), None).on_hover_text(hint).clicked() {
                            another = Some(i);
                        }
                    });
                });
            });
            if ui.rect_contains_pointer(row.response.rect) && !ui.input(|i| i.pointer.any_down()) {
                // Its number and name only: over the buttons, the fill itself is what one looks at.
                if ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| p.x < row.response.rect.left() + row.response.rect.width() * 0.4) {
                    self.remove.pointed = Some(i);
                }
            }
        }
        if let Some(i) = put_back {
            self.remove.list.remove(i);
        }
        if let Some(i) = another {
            self.try_another(i, ctx);
        }
    }
}

/// The marked area as a see-through red picture of the box `b`.
fn red(strokes: &[Stroke], b: [f32; 4], aspect: f32) -> egui::ColorImage {
    use rayon::prelude::*;
    let (w, h) = ((b[2] - b[0]) * aspect, b[3] - b[1]);
    let scale = 256.0 / w.max(h);
    let size = [((w * scale) as usize).max(8), ((h * scale) as usize).max(8)];
    let soft = 1.5 * h / size[1] as f32;
    let pixels = (0..size[0] * size[1])
        .into_par_iter()
        .map(|i| {
            let at = |k: usize, n: usize| (k as f32 + 0.5) / n as f32;
            let t = [b[0] + (b[2] - b[0]) * at(i % size[0], size[0]), b[1] + (b[3] - b[1]) * at(i / size[0], size[1])];
            egui::Color32::from_rgba_unmultiplied(235, 45, 40, (remove::cover(strokes, t, aspect, 0.0, soft) * 130.0) as u8)
        })
        .collect();
    egui::ColorImage { size, pixels }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// The app without a window, given what a mouse and keyboard would.
    struct Driver {
        app: App,
        ctx: egui::Context,
        time: f64,
    }

    impl Driver {
        fn open(photo: &Path) -> Self {
            let ctx = egui::Context::default();
            let mut app = App::with_gpu(&ctx, crate::headless::gpu().expect("a graphics card"), Some(photo.to_owned()));
            app.remember = true;
            let mut d = Self { app, ctx, time: 0.0 };
            d.until(|a| a.loaded.is_some() && a.loading.is_none() && !a.stand_in);
            d.frames(3);
            d
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.02;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(self.time), events, ..Default::default() };
            let _ = self.ctx.run(input, |ctx| self.app.frame(ctx));
        }

        fn frames(&mut self, n: usize) {
            (0..n).for_each(|_| self.frame(Vec::new()));
        }

        fn until(&mut self, done: impl Fn(&App) -> bool) {
            let started = Instant::now();
            while !done(&self.app) {
                assert!(started.elapsed() < Duration::from_secs(60), "took too long");
                self.frame(Vec::new());
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn key(&mut self, key: egui::Key) {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }]);
            }
            self.frames(2);
        }

        fn drag(&mut self, points: &[egui::Pos2]) {
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(points[0])]);
            self.frame(vec![button(points[0], true)]);
            for p in points {
                self.frame(vec![egui::Event::PointerMoved(*p)]);
            }
            self.frame(vec![button(points[points.len() - 1], false)]);
            self.frames(2);
        }

        /// The full picture on the graphics card and its smallest copy.
        fn pixels(&self) -> (Vec<u16>, Vec<u16>) {
            let rs = &self.app.render_state;
            let renderer = rs.renderer.read();
            let levels = renderer.callback_resources.get::<ImageRenderer>().unwrap();
            let levels = levels.levels(&rs.device, &rs.queue);
            let sizes = levels.sizes();
            let all = |l: usize| levels.read(l, [0, 0, sizes[l].0, sizes[l].1]).unwrap();
            (all(0), all(sizes.len() - 1))
        }
    }

    /// The whole tool on a real photo, by pointer and keys: `DEVELOP_REMOVE_PHOTO` is a scratch copy
    /// in a folder of its own (nothing is written there), `DEVELOP_REMOVE_OWN` where to keep things.
    #[test]
    #[ignore]
    fn paint_remove_try_another_undo_put_back_and_open_again() {
        let photo = PathBuf::from(std::env::var_os("DEVELOP_REMOVE_PHOTO").expect("a photo"));
        develop_engine::apart::set(PathBuf::from(std::env::var_os("DEVELOP_REMOVE_OWN").expect("a folder")));
        std::env::set_var("DEVELOP_SERVER", "http://127.0.0.1:9");
        let mut d = Driver::open(&photo);
        let before = d.app.snapshot();
        let clean = d.pixels();
        d.app.set_remove_tool(true);
        d.frames(3);
        // Somewhere on the photo, whatever is there.
        let line: Vec<egui::Pos2> = (0..10).map(|i| egui::pos2(700.0 + i as f32 * 6.0, 420.0 + i as f32 * 3.0)).collect();
        d.drag(&line);
        assert_eq!(d.app.remove.painted.len(), 1, "the drag painted");
        assert!(d.app.remove.painted[0].points.len() > 3);
        assert_eq!(d.app.zoom, None, "and did not pan");
        assert!(d.app.can_remove());
        assert!(d.pixels() == clean, "nothing is filled before Remove is pressed");
        d.key(egui::Key::Enter);
        d.until(|a| !a.remove.busy());
        d.frames(3);
        assert_eq!(d.app.remove.note, None);
        assert_eq!((d.app.remove.list.len(), d.app.remove.list[0].way, d.app.remove.painted.len()), (1, Way::Network, 0));
        let ai = d.pixels();
        assert!(ai.0 != clean.0 && ai.1 != clean.1);

        let ctx = d.ctx.clone();
        d.app.try_another(0, &ctx);
        d.until(|a| !a.remove.busy());
        d.frames(3);
        assert_eq!((d.app.remove.note.clone(), d.app.remove.list[0].way), (None, Way::Pieces));
        let pieces = d.pixels();
        assert!(pieces.0 != ai.0 && pieces.0 != clean.0);
        // Again: the first one, at once.
        d.app.try_another(0, &ctx);
        assert!(!d.app.remove.busy());
        d.frames(3);
        assert!(d.pixels() == ai);

        // A second one over the first, then the first alone put back.
        d.drag(&line.iter().map(|p| *p + egui::vec2(20.0, -10.0)).collect::<Vec<_>>());
        d.key(egui::Key::Enter);
        d.until(|a| !a.remove.busy());
        d.frames(3);
        assert_eq!(d.app.remove.list.len(), 2);
        let both = d.pixels();
        d.app.remove.list.remove(0);
        d.frames(3);
        assert!(d.pixels() != both);
        d.app.step_history(true);
        d.frames(3);
        assert!(d.pixels() == both, "undone");
        d.app.step_history(true);
        d.frames(3);
        assert!(d.pixels() == ai);

        // Another photo gets the look pasted, not the removals; then this one opens as it was left.
        let saved = d.app.snapshot();
        d.app.store.flush(true);
        d.until(|a| a.store.get(&photo).is_some_and(|s| s.removals == saved.removals));
        d.app.store.flush(true);
        drop(d);
        let mut d = Driver::open(&photo);
        d.frames(5);
        assert_eq!(d.app.snapshot().removals, saved.removals);
        assert!(d.pixels() == ai, "the same after opening it again");
        // Everything undone by Reset: the photo's own pixels, to the last bit.
        d.app.remove.list.clear();
        d.frames(3);
        assert!(d.pixels() == clean);
        assert_eq!(d.app.snapshot(), settings::Saved { removals: Vec::new(), ..before });
    }
    /// Fills in a real library: `DEVELOP_REMOVE_TRAVEL` is a scratch folder with `home` (a library)
    /// holding `2025/07/<photo>`; `APPDATA` has to be a scratch folder too. One computer removes
    /// something, another opens the photo, and then the photo and its `.dvlp` alone go elsewhere.
    #[test]
    #[ignore]
    fn fills_are_found_in_the_library_and_made_again_elsewhere() {
        let top = PathBuf::from(std::env::var_os("DEVELOP_REMOVE_TRAVEL").expect("a folder"));
        let settings = settings::settings_dir().unwrap();
        assert!(settings.starts_with(&top), "a scratch APPDATA inside it");
        std::env::set_var("DEVELOP_SERVER", "http://127.0.0.1:9");
        let home = top.join("home");
        let folder = home.join("2025").join("07");
        let photo = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path()).find(|p| develop_engine::files::is_raw(p)).unwrap();
        let another_computer = |library: &Path| {
            let _ = std::fs::remove_dir_all(&settings);
            std::fs::create_dir_all(&settings).unwrap();
            std::fs::write(settings.join("library.txt"), format!("{}\n", library.display())).unwrap();
        };
        let line: Vec<egui::Pos2> = (0..10).map(|i| egui::pos2(700.0 + i as f32 * 6.0, 420.0 + i as f32 * 3.0)).collect();
        let shift = |by: f32| line.iter().map(|p| *p + egui::vec2(by, -by)).collect::<Vec<_>>();
        let shown = |d: &Driver| !d.app.removals_waiting() && !d.app.remove.busy();

        another_computer(&home);
        let mut d = Driver::open(&photo);
        let clean = d.pixels();
        d.app.set_remove_tool(true);
        d.frames(3);
        // Two over each other, the second one with the other way of filling.
        for (i, by) in [0.0, 12.0].into_iter().enumerate() {
            d.drag(&shift(by));
            d.key(egui::Key::Enter);
            d.until(|a| a.remove.list.len() == i + 1 && !a.remove.busy());
        }
        let ctx = d.ctx.clone();
        d.app.try_another(1, &ctx);
        d.until(|a| !a.remove.busy());
        d.frames(3);
        assert_eq!(d.app.remove.note, None);
        let (list, there) = (d.app.remove.list.clone(), d.pixels());
        assert!(there.0 != clean.0);
        d.until(|a| a.store.get(&photo).is_some_and(|s| s.removals == list));
        d.app.store.flush(true);
        drop(d);
        let hidden = home.join(remove::FOLDER);
        for r in &list {
            assert!(remove::file(&hidden, r.fill()).is_file());
        }
        assert!(!settings.join("fills").exists(), "only in the library");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "beside the photo only its edit file");
        let edit = std::fs::read(settings::sidecar_path(&photo)).unwrap();

        // Another computer with the same library.
        another_computer(&home);
        let mut d = Driver::open(&photo);
        d.until(|_| true);
        assert!(shown(&d) && d.pixels() == there, "at once, and the same");
        drop(d);

        // The photo and its edit file alone, in a library of their own.
        let away = top.join("away");
        std::fs::create_dir_all(away.join("Sub")).unwrap();
        let moved = away.join("Sub").join(photo.file_name().unwrap());
        std::fs::copy(&photo, &moved).unwrap();
        std::fs::write(settings::sidecar_path(&moved), &edit).unwrap();
        another_computer(&away);
        let started = Instant::now();
        let mut d = Driver::open(&moved);
        // Exported at once: it waits for the fills.
        let out = top.join("out.jpg");
        d.app.start_export(out.clone(), &ctx);
        d.until(|a| !a.removals_waiting() && !a.remove.busy());
        println!("made again within {:.1} s of opening", started.elapsed().as_secs_f32());
        d.frames(3);
        assert_eq!((d.app.remove.note.clone(), d.app.removal_failed()), (None, None));
        let again = d.pixels();
        let off = again.0.iter().zip(&there.0).filter(|(a, b)| (half::f16::from_bits(**a).to_f32() - half::f16::from_bits(**b).to_f32()).abs() > 0.002).count();
        println!("{off} of {} numbers differ from the first fills", again.0.len());
        assert!(again.0 != clean.0 && off == 0);
        d.until(|a| a.export_job.is_none() && a.export_after_full.is_none());
        assert!(out.is_file());
        d.app.store.flush(true);
        d.frames(20);
        d.app.store.flush(true);
        drop(d);
        assert_eq!(std::fs::read(settings::sidecar_path(&moved)).unwrap(), edit, "opening it doesn't change its edit");
        for r in &list {
            assert!(remove::file(&away.join(remove::FOLDER), r.fill()).is_file(), "kept for the next one");
        }

        // The hidden folder can't be used: the settings folder takes them.
        std::fs::remove_dir_all(away.join(remove::FOLDER)).unwrap();
        std::fs::write(away.join(remove::FOLDER), "in the way").unwrap();
        another_computer(&away);
        let mut d = Driver::open(&moved);
        d.until(|a| !a.removals_waiting() && !a.remove.busy());
        assert!(d.pixels().0 == again.0 && settings.join("fills").is_dir());
    }

    /// Exporting several photos, and AI Denoise staying on, with a server that has the photos'
    /// small copies ready. Ignored: needs a graphics card, a running server (`DEVELOP_SERVER`) and a
    /// scratch copy of a folder of raws that is in its library and in the scratch settings'
    /// (`DEVELOP_COPY_FOLDER`).
    #[test]
    #[ignore]
    fn exports_and_ai_denoise_with_a_servers_small_copies() {
        let dir = PathBuf::from(std::env::var_os("DEVELOP_COPY_FOLDER").expect("DEVELOP_COPY_FOLDER"));
        let mut photos: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()).filter(|p| develop_engine::files::is_raw(p)).collect();
        photos.sort();
        assert!(photos.len() >= 3);
        let duties = crate::phone_helper::Duties { copies: true, quick: false, rest: false };
        let _helper = crate::phone_helper::PhoneHelper::start(vec![dir.clone()], crate::phone_helper::To::Others, duties);
        let started = Instant::now();
        while !photos.iter().all(|p| crate::phone_helper::working_copy(p, Duration::from_secs(5)).is_some()) {
            assert!(started.elapsed() < Duration::from_secs(60), "the server has no small copies");
            std::thread::sleep(Duration::from_millis(300));
        }
        println!("small copies ready after {:.0} s", started.elapsed().as_secs_f32());
        let mut d = Driver::open(&photos[0]);
        let mut wrong = Vec::new();

        // Several photos, from the one that is open.
        let batch = |photos: &[PathBuf], out: &Path| crate::Batch {
            total: photos.len(),
            queue: photos.iter().cloned().collect(),
            dir: out.to_owned(),
            done: 0,
            failed: Vec::new(),
            current: None,
            exporting: false,
            return_to: None,
            quit: false,
            look: None,
            stale: None,
        };
        d.app.export.resize = crate::export::Resize::LongEdge;
        d.app.export.resize_value = 800.0;
        for (what, out) in [("all ready", "out-1"), ("the open one still on its small copy", "out-2")] {
            let out = dir.parent().unwrap().join(out);
            if what != "all ready" {
                let ctx = d.ctx.clone();
                d.app.load_photo(photos[1].clone(), &ctx);
                d.until(|a| a.loading.is_none());
                println!("on its small copy: {}", d.app.stand_in);
            }
            let first = if what == "all ready" { 0 } else { 1 };
            d.app.batch = Some(batch(&photos[first..], &out));
            d.until(|a| a.batch.is_none());
            let made = std::fs::read_dir(&out).map_or(0, |f| f.count());
            println!("{what}: {made} of {} exported; {:?}", photos.len() - first, d.app.export_status);
            if made != photos.len() - first {
                wrong.push(format!("{what}: {made} exported"));
            }
            d.until(|a| a.loading.is_none() && !a.stand_in);
        }

        // One that can't be read, and back to the photo that was open: the result stays up.
        let back = d.app.loaded.as_ref().unwrap().path.clone();
        let broken = dir.join("BROKEN01.ARW");
        std::fs::write(&broken, b"not a raw").unwrap();
        let mut list: Vec<PathBuf> = photos.iter().filter(|p| **p != back).cloned().collect();
        list.insert(1, broken.clone());
        let out = dir.parent().unwrap().join("out-3");
        d.app.batch = Some(crate::Batch { return_to: Some(back.clone()), ..batch(&list, &out) });
        d.until(|a| a.batch.is_none());
        d.until(|a| a.loading.is_none() && !a.stand_in);
        d.frames(100);
        let made = std::fs::read_dir(&out).map_or(0, |f| f.count());
        let failed = d.app.export_popup.as_ref().map(|r| r.failed.clone()).unwrap_or_default();
        println!("failed: {failed:?}");
        let (up, open) = (failed.len() == 1 && failed[0].0 == broken && !failed[0].1.is_empty(), d.app.loaded.as_ref().unwrap().path == back);
        println!("one unreadable: {made} of {} exported, back at the open photo {open}, result still up {up}", list.len());
        if made != list.len() - 1 || !up || !open {
            wrong.push(format!("one unreadable: {made} exported, result up {up}"));
        }
        std::fs::remove_file(&broken).unwrap();

        // AI Denoise on, then off to another photo before the raw is in.
        d.app.denoise_override = Some(true);
        d.app.reload = true;
        d.frames(2);
        d.until(|a| a.loading.is_none());
        d.frames(3);
        let photo = d.app.loaded.as_ref().unwrap().path.clone();
        let other = photos.iter().find(|p| **p != photo).unwrap().clone();
        let saved = |d: &Driver| d.app.store.get(&photo).is_some_and(|s| s.denoise);
        println!("switched on: ran {}, saved {}", d.app.denoise, saved(&d));
        for round in 1..=2 {
            let ctx = d.ctx.clone();
            d.app.load_photo(other.clone(), &ctx);
            d.until(|a| a.loading.is_none());
            d.app.load_photo(photo.clone(), &ctx);
            d.until(|a| a.loading.is_none());
            d.frames(5);
            println!("opened again ({round}): on its small copy {}, switch {}, saved {}", d.app.stand_in, d.app.denoise, saved(&d));
            if !d.app.denoise || !saved(&d) {
                wrong.push(format!("AI Denoise off when opened again ({round})"));
            }
        }
        d.until(|a| a.loading.is_none() && !a.stand_in);
        d.frames(3);
        println!("raw in: switch {}, saved {}; {}", d.app.denoise, saved(&d), d.app.loaded.as_ref().unwrap().info.replace('\n', " | "));
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// AI Denoise in a version and in the main edit, each its own. Ignored: needs a graphics card
    /// and `DEVELOP_COPY_FOLDER` (see above).
    #[test]
    #[ignore]
    fn versions_and_the_main_edit_keep_their_own_ai_denoise() {
        let dir = PathBuf::from(std::env::var_os("DEVELOP_COPY_FOLDER").expect("DEVELOP_COPY_FOLDER"));
        let photo = dir.join("VERSION1.ARW");
        let first = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()).find(|p| develop_engine::files::is_raw(p)).unwrap();
        std::fs::copy(first, &photo).unwrap();
        let mut d = Driver::open(&photo);
        d.app.adjust.exposure = 1.0;
        d.frames(3);
        let base = d.app.snapshot();
        let version = settings::Version { name: "Night".into(), time: 1, saved: settings::Saved { values: { let mut v = crate::Adjust::from_array(base.values); v.exposure = -2.0; v.to_array() }, ..base.clone() } };
        d.app.store.set_versions(&photo, vec![version]);
        let main = d.app.store.get(&photo).unwrap().clone();
        let settle = |d: &mut Driver| {
            d.frames(3);
            d.until(|a| !a.reload && a.loading.is_none() && a.pending_version.is_none());
            d.frames(3);
        };
        let exposure = |s: &settings::Saved| crate::Adjust::from_array(s.values).exposure;
        d.app.edit_version(&photo, 0);
        settle(&mut d);
        let dark = exposure(&d.app.store.versions(&photo)[0].saved);
        assert_eq!((dark, exposure(&main)), (-2.0, 1.0));
        // On in the version: it is still the one edited, and the main edit is as it was.
        d.app.denoise_override = Some(true);
        d.app.reload = true;
        settle(&mut d);
        assert_eq!(d.app.store.get(&photo), Some(&main), "the main edit changed");
        assert!(d.app.editing_version.as_ref().is_some_and(|(_, n)| n == "Night"));
        let v = d.app.store.versions(&photo)[0].saved.clone();
        assert!(v.denoise && d.app.denoise && exposure(&v) == dark, "{} {} {}", v.denoise, d.app.denoise, exposure(&v));
        // Back to the main edit, and to the version again.
        d.app.edit_main();
        settle(&mut d);
        assert!(!d.app.denoise && d.app.editing_version.is_none());
        assert_eq!(d.app.store.get(&photo), Some(&main));
        assert!(d.app.store.versions(&photo)[0].saved.denoise, "the version lost it");
        d.app.edit_version(&photo, 0);
        settle(&mut d);
        assert!(d.app.denoise && d.app.store.versions(&photo)[0].saved.denoise);
        assert_eq!(d.app.store.get(&photo), Some(&main));
        // The version opened from another photo.
        let other = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path()).find(|p| develop_engine::files::is_raw(p) && *p != photo).unwrap();
        let ctx = d.ctx.clone();
        d.app.load_photo(other, &ctx);
        settle(&mut d);
        assert_eq!(d.app.store.get(&photo), Some(&main), "leaving the version changed the main edit");
        // One that can't be opened: the version is still the one edited.
        d.app.load_photo(photo.clone(), &ctx);
        settle(&mut d);
        d.app.edit_version(&photo, 0);
        settle(&mut d);
        d.app.load_photo(dir.join("MISSING.ARW"), &ctx);
        settle(&mut d);
        assert!(d.app.editing_version.is_some());
        assert_eq!(d.app.store.get(&photo), Some(&main));
        d.app.apply_action(crate::filmstrip::Action::OpenVersion(photo.clone(), 0), &ctx);
        settle(&mut d);
        assert!(d.app.denoise && d.app.editing_version.is_some());
        assert_eq!(d.app.store.get(&photo), Some(&main));
        std::fs::remove_file(&photo).unwrap();
    }
}
