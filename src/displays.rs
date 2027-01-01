//! More than one room at a time, for a large display or for two of them. Side by side: Choose
//! (or Tag) at the left of the window and Edit at the right, while the window fills its display.
//! Two windows: Choose (or Tag) in a window of its own, which can go on another display. The
//! photo is drawn once either way. Which room keys go to is the one used last (`App::room`);
//! the other one shown is `State::side`, or Edit.

use super::*;
use rooms::Room;

/// What the user chose, and what shows now (which can be less, see `App::arrange_displays`).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Displays {
    #[default]
    One,
    Beside,
    Two,
}

impl Displays {
    pub fn from_kept(n: f32) -> Displays {
        match n as i32 {
            1 => Displays::Beside,
            2 => Displays::Two,
            _ => Displays::One,
        }
    }
}

/// Side by side needs a window this wide (in points): room for the photos, the photo and the
/// sliders.
pub const BESIDE_FROM: f32 = 1700.0;
/// What Edit keeps of the width, and the least the photos get.
const EDIT_LEAST: f32 = 860.0;
const LIBRARY_LEAST: f32 = 420.0;

const LIBRARY_TITLE: &str = "Develop: Choose";

/// A window's place: left, top, width, height, and 1 when it fills its display. Widths of 0:
/// not known. (Pixels on Windows, points on a Mac.)
pub type Place = [f32; 5];

#[derive(Default)]
pub struct State {
    /// What shows now.
    pub now: Displays,
    /// The room beside Edit, or in the other window: Choose or Tag.
    side: Option<Room>,
    /// The questions and other small windows show in the Choose window.
    at_library: bool,
    /// The display the Choose window was on is gone: all in one window until it is back.
    missing: bool,
    /// How many displays there were.
    count: usize,
    /// The window to bring forward: Edit's, or Choose's.
    forward: Option<Room>,
    /// A mouse button is down in the Choose window.
    pressing: bool,
    /// The keys that are down in the main window and in the Choose window, and those that
    /// brought a window forward.
    down: [Vec<egui::Key>; 2],
    passed: Option<Passed>,
    /// Frames since the Choose window opened; the main window's place was put back.
    frames: u32,
    main_placed: bool,
    looked: Option<std::time::Instant>,
    icon: Option<Arc<egui::IconData>>,
    #[cfg(windows)]
    both: Option<system::Both>,
    #[cfg(windows)]
    settling: Vec<Settling>,
    /// The main window's display is the one that is gone: back there when it returns.
    away: bool,
    /// Where the main window was last seen, whatever is chosen.
    #[cfg(windows)]
    seen: Place,
}

/// A window just put in its place. On a display with another scaling than the one it came from,
/// the system makes it larger or smaller as it arrives: once there, it gets its size again.
#[cfg(windows)]
struct Settling {
    window: isize,
    place: Place,
    /// Frames left to look after it.
    left: u8,
}

/// Keys that were down when a window was brought forward. The system tells that window of them
/// as if they were pressed anew; there they count for nothing until they are let go.
struct Passed {
    to_library: bool,
    keys: Vec<egui::Key>,
    at: std::time::Instant,
}

impl Passed {
    /// How long the window may take to hear of them.
    const WAIT: std::time::Duration = std::time::Duration::from_millis(300);

    /// Take them out of what happened in the window they were passed to. False when all were
    /// let go.
    fn take_out(&mut self, ctx: &egui::Context) -> bool {
        let waiting = self.at.elapsed() < Passed::WAIT;
        ctx.input_mut(|i| {
            let pressed = i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, .. } if self.keys.contains(key)));
            // (With the letter it would type.)
            i.events.retain(|e| match e {
                egui::Event::Key { key, pressed: true, .. } => !self.keys.contains(key),
                egui::Event::Text(_) => !pressed,
                _ => true,
            });
            self.keys.retain(|k| i.key_down(*k) || (waiting && !i.key_released(*k)));
        });
        !self.keys.is_empty()
    }
}

impl State {
    #[cfg(windows)]
    fn put(&mut self, window: isize, place: Place) {
        system::put(window, &place);
        self.settling.retain(|s| s.window != window);
        self.settling.push(Settling { window, place, left: 8 });
    }

    /// See to the windows just put in their places. Whether any still is on its way.
    #[cfg(windows)]
    fn settle(&mut self) -> bool {
        self.settling.retain_mut(|s| {
            if system::place_of(s.window).is_some_and(|now| now != s.place) {
                system::put(s.window, &s.place);
            }
            s.left -= 1;
            s.left > 0
        });
        !self.settling.is_empty()
    }

    /// A minimized window whose display goes, or changes its scaling, can come back with no size
    /// at all: then it gets the one it had.
    #[cfg(windows)]
    fn mend(&mut self, window: isize) {
        if system::minimized(window) || !self.settling.is_empty() {
            return;
        }
        match system::place_of(window) {
            Some(p) if sound(&p) => self.seen = p,
            Some(_) if sound(&self.seen) => self.put(window, system::in_sight(&self.seen)),
            _ => {}
        }
    }

    /// Before a window's keys are looked at.
    fn note_keys(&mut self, ctx: &egui::Context, library: bool) {
        if let Some(mut passed) = self.passed.take() {
            if passed.to_library != library || passed.take_out(ctx) {
                self.passed = Some(passed);
            }
        }
        self.down[library as usize] = ctx.input(|i| i.keys_down.iter().copied().collect());
    }

    /// The Choose window is not showing (any more).
    pub fn put_away(&mut self) {
        self.frames = 0;
        self.pressing = false;
        self.down[1].clear();
        self.passed = None;
        #[cfg(windows)]
        {
            if let Some(both) = &self.both {
                self.settling.retain(|s| s.window != both.library);
            }
            self.both = None;
        }
    }
}

/// Whether a window's place is one to keep: large enough to be used.
#[cfg(windows)]
fn sound(p: &Place) -> bool {
    p[2] >= 200.0 && p[3] >= 150.0
}

/// A window of that size in the middle of what a display has free (left, top, width, height).
#[cfg(any(windows, test))]
fn centered(p: &Place, free: [f32; 4]) -> Place {
    let (w, h) = (p[2].min(free[2]), p[3].min(free[3]));
    [free[0] + ((free[2] - w) * 0.5).floor(), free[1] + ((free[3] - h) * 0.5).floor(), w, h, p[4]]
}

fn library_window() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("develop library window")
}

/// Whether the window fills its display.
fn fills(info: &egui::ViewportInfo) -> bool {
    if info.fullscreen == Some(true) || info.maximized == Some(true) {
        return true;
    }
    // (A Mac doesn't tell that a window is zoomed: by its size, less the menu bar and the Dock.)
    cfg!(not(windows)) && matches!((info.inner_rect, info.monitor_size), (Some(w), Some(m)) if covers(w.size(), m))
}

fn covers(window: egui::Vec2, display: egui::Vec2) -> bool {
    window.x >= display.x * 0.93 && window.y >= display.y * 0.82
}

/// What shows, of what was chosen.
fn in_effect(chosen: Displays, fills: bool, width: f32, missing: bool) -> Displays {
    match chosen {
        Displays::Beside if fills && width >= BESIDE_FROM => Displays::Beside,
        Displays::Two if !missing => Displays::Two,
        _ => Displays::One,
    }
}

/// How wide the photos are beside Edit, in a window this wide; `kept` is what the user dragged
/// it to (0: never).
fn library_width(kept: f32, width: f32) -> f32 {
    let wanted = if kept > 0.0 { kept } else { width * 0.4 };
    wanted.clamp(LIBRARY_LEAST, (width - EDIT_LEAST).max(LIBRARY_LEAST))
}

impl App {
    /// Whether two rooms show at once.
    pub fn split(&self) -> bool {
        self.displays.now != Displays::One
    }

    /// The room that isn't Edit: the one showing, or beside Edit.
    pub fn library_room(&self) -> Room {
        if self.split() {
            self.displays.side.unwrap_or(Room::Choose)
        } else {
            self.room
        }
    }

    /// `go_to` with two rooms showing: nothing closes, the keys go to the other one.
    pub fn go_to_split(&mut self, room: Room) {
        if room != Room::Edit {
            self.displays.side = Some(room);
        }
        self.room = room;
        self.displays.forward = Some(room);
        let keys = self.displays.down.concat();
        if self.displays.now == Displays::Two && !keys.is_empty() {
            self.displays.passed = Some(Passed { to_library: room != Room::Edit, keys, at: std::time::Instant::now() });
        }
        self.filmstrip.set_grid(self.library_room() == Room::Choose);
    }

    /// Draw or ask something as `room`, whichever the keys go to.
    pub fn in_room<R>(&mut self, room: Room, f: impl FnOnce(&mut App) -> R) -> R {
        let was = std::mem::replace(&mut self.room, room);
        let r = f(self);
        // (Another room was gone to meanwhile: that stays.)
        if self.room == room {
            self.room = was;
        }
        r
    }

    /// The photos that stars, keys and Export are for: the picked ones, but in Edit with the
    /// photos beside it only the one being edited.
    pub fn at_hand(&self) -> Vec<PathBuf> {
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        if self.split() && self.editing() {
            return open.into_iter().collect();
        }
        self.filmstrip.targets(open.as_deref())
    }

    /// A mouse button is down, in either window.
    pub fn pressing(&self, ctx: &egui::Context) -> bool {
        self.displays.pressing || ctx.input(|i| i.pointer.any_down())
    }

    /// Whether the small windows (Export, questions) show in the window with Edit, or in the
    /// only one.
    pub fn windows_here(&self) -> bool {
        self.displays.now != Displays::Two || !self.displays.at_library
    }

    /// A small window is open: it stays in the window it is in.
    fn window_open(&self) -> bool {
        self.export_open || self.export_popup.is_some() || self.delete_ask.is_some() || self.delete_note.is_some() || self.settings_win.is_some() || self.send_ask.is_some() || self.share_ask.is_some() || self.quick.as_ref().is_some_and(|q| !q.folded)
    }

    /// Something was used in the window drawn now: clicked on (not in a small window over it),
    /// typed in, or brought forward.
    fn used(ctx: &egui::Context) -> Option<Option<egui::Pos2>> {
        let (pressed, at, other) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.interact_pos(), i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. } | egui::Event::WindowFocused(true)))));
        if pressed {
            return at.filter(|p| ctx.layer_id_at(*p).map_or(true, |l| l.order == egui::Order::Background)).map(Some);
        }
        other.then_some(None)
    }

    fn use_room(&mut self, room: Room) {
        // (The Export window is about the photos at hand: they don't change under it.)
        if !self.export_open {
            self.room = room;
        }
        if !self.window_open() {
            self.displays.at_library = room != Room::Edit;
        }
    }

    /// Before anything is drawn: what shows in this window's size, on the displays there are.
    pub fn arrange_displays(&mut self, ctx: &egui::Context) {
        if !self.remember {
            return;
        }
        self.displays.note_keys(ctx, false);
        #[cfg(windows)]
        if self.displays.settle() {
            ctx.request_repaint();
        }
        if self.displays.looked.map_or(true, |t| t.elapsed().as_millis() > 400) {
            self.displays.looked = Some(std::time::Instant::now());
            let count = system::count();
            #[cfg(windows)]
            self.displays.mend(self.standby.window());
            if count < self.displays.count && self.displays.now == Displays::Two {
                self.displays.missing = true;
                #[cfg(windows)]
                {
                    // (Noted while the display was surely still there.)
                    let seen = self.displays.both.as_ref().and_then(|b| b.seen()).unwrap_or(self.displays.seen);
                    system::keep_in_sight(self.standby.window(), seen);
                }
                self.displays.away = !system::on_a_display(&self.layout.main_place);
            } else if count > self.displays.count && std::mem::take(&mut self.displays.missing) && std::mem::take(&mut self.displays.away) && system::on_a_display(&self.layout.main_place) {
                self.place_main(ctx, self.layout.main_place);
            }
            self.displays.count = count;
            if !self.displays.missing {
                self.keep_places(ctx);
            }
        }
        if !std::mem::replace(&mut self.displays.main_placed, true) && self.layout.displays != Displays::One {
            // (A display one of them was on may be gone.)
            let gone = |p: &Place| p[2] > 0.0 && !system::on_a_display(p);
            let main = self.layout.main_place;
            self.displays.away = gone(&main);
            self.displays.missing = self.displays.away || gone(&self.layout.library_place);
            if std::env::var_os("DEVELOP_WINDOW").is_none() && main[2] > 0.0 {
                #[cfg(windows)]
                self.place_main(ctx, system::in_sight(&main));
                #[cfg(not(windows))]
                if !self.displays.away {
                    self.place_main(ctx, main);
                }
            }
        }
        if self.displays.missing && self.layout.displays == Displays::Two {
            // (Nothing else may say that the display is back.)
            ctx.request_repaint_after(std::time::Duration::from_millis(700));
        }
        let info = ctx.input(|i| i.viewport().clone());
        let now = in_effect(self.layout.displays, fills(&info), ctx.screen_rect().width(), self.displays.missing);
        if now != self.displays.now {
            let was = std::mem::replace(&mut self.displays.now, now);
            if was == Displays::One {
                self.displays.side = Some(if self.room == Room::Tag { Room::Tag } else { Room::Choose });
                self.one_photo = false;
            }
            if was == Displays::Two {
                self.displays.put_away();
                self.displays.at_library = false;
            }
            if now == Displays::One {
                // (Going there closes the tools when it isn't Edit.)
                self.go_to(self.room);
            }
            self.displays.forward = None;
        }
        if self.displays.now == Displays::One {
            return;
        }
        if let Some(at) = App::used(ctx) {
            let library = self.displays.now == Displays::Beside && at.map_or(self.room != Room::Edit, |p| p.x < self.displays_split(ctx));
            self.use_room(if library { self.library_room() } else { Room::Edit });
        }
        if let Some(room) = self.displays.forward.take() {
            if self.displays.now == Displays::Two && self.displays.frames > 3 {
                let window = if room == Room::Edit { egui::ViewportId::ROOT } else { library_window() };
                // (The Choose window may be minimized.)
                ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Focus);
            }
        }
    }

    /// Where Edit begins, beside the photos.
    fn displays_split(&self, ctx: &egui::Context) -> f32 {
        library_width(self.layout.library_width, ctx.screen_rect().width())
    }

    /// The bar at the top with both rooms under it.
    pub fn beside_bar(&mut self, ui: &mut egui::Ui) {
        let all = ui.max_rect();
        let split = self.displays_split(ui.ctx());
        let left = egui::Rect::from_min_max(all.min, egui::pos2(split - 8.0, all.bottom()));
        let right = egui::Rect::from_min_max(egui::pos2(split + 14.0, all.top()), all.max);
        let side = self.library_room();
        ui.allocate_ui_at_rect(left, |ui| self.in_room(side, |app| app.top_bar_part(ui, rooms::Bar::Library)));
        ui.allocate_ui_at_rect(right, |ui| self.in_room(Room::Edit, |app| app.top_bar_part(ui, rooms::Bar::Photo)));
    }

    /// Side by side: the photos, then Edit in what is left.
    pub fn draw_beside(&mut self, ctx: &egui::Context, current: Option<&Path>) -> Option<filmstrip::Action> {
        let width = ctx.screen_rect().width();
        let side = self.library_room();
        let panel = egui::SidePanel::left("library_side")
            .resizable(false)
            .exact_width(library_width(self.layout.library_width, width))
            .frame(egui::Frame::none().fill(theme::CANVAS))
            .show(ctx, |ui| {
                // (In a place of its own: what is in it never pushes the panel wider.)
                let rect = ui.available_rect_before_wrap();
                let mut inner = ui.child_ui(rect, egui::Layout::top_down(egui::Align::Min));
                inner.set_clip_rect(rect.intersect(ui.clip_rect()));
                let action = self.in_room(side, |app| app.draw_library(&mut inner, current));
                ui.allocate_rect(rect, egui::Sense::hover());
                action
            });
        let action = self.in_room(Room::Edit, |app| app.draw_edit(ctx, current));
        self.drag_line(ctx, panel.response.rect);
        panel.inner.or(action)
    }

    /// The line between the photos (here) and Edit, to drag. After both, so that what is beside
    /// it doesn't take the mouse first. (The width is kept only when dragged: until then it goes
    /// on following the window's.)
    fn drag_line(&mut self, ctx: &egui::Context, photos: egui::Rect) {
        let line = egui::Rect::from_x_y_ranges(photos.right() - 5.0..=photos.right() + 5.0, photos.y_range());
        let id = egui::Id::new("library_line");
        let ui = egui::Ui::new(ctx.clone(), egui::LayerId::background(), id, line, line);
        let response = ui.interact(line, id, egui::Sense::drag());
        if response.dragged() {
            if let Some(at) = response.interact_pointer_pos() {
                self.layout.library_width = library_width((at.x - photos.left()).max(1.0), ctx.screen_rect().width()).round();
                ctx.request_repaint();
            }
        }
        if response.dragged() || response.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            ui.painter().vline(photos.right(), photos.y_range(), egui::Stroke::new(2.0_f32, theme::TEAL));
        }
    }

    /// The window with the photos, on the other display or beside this one.
    pub fn draw_library_window(&mut self, ctx: &egui::Context, current: Option<&Path>) -> Option<filmstrip::Action> {
        if self.standby.is_hidden() {
            self.displays.put_away();
            return None;
        }
        let icon = self.displays.icon.get_or_insert_with(|| Arc::new(app_icon())).clone();
        let place = self.layout.library_place;
        let mut builder = egui::ViewportBuilder::default().with_title(LIBRARY_TITLE).with_icon(icon).with_min_inner_size([700.0, 480.0]).with_inner_size([1200.0, 800.0]).with_drag_and_drop(true);
        #[cfg(windows)]
        {
            // Shown once it is where it was.
            builder = builder.with_visible(self.displays.frames > 1);
        }
        #[cfg(not(windows))]
        if place[2] > 0.0 {
            builder = builder.with_position([place[0], place[1]]).with_inner_size([place[2], place[3]]);
        } else if let Some(d) = system::other_display(ctx) {
            builder = builder.with_position([d[0] + 20.0, d[1] + 30.0]).with_inner_size([(d[2] - 40.0).max(700.0), (d[3] - 120.0).max(480.0)]);
        }
        let mut closed = false;
        let action = ctx.show_viewport_immediate(library_window(), builder, |ctx, _| {
            closed = ctx.input(|i| i.viewport().close_requested());
            self.displays.pressing = ctx.input(|i| i.pointer.any_down());
            self.displays.note_keys(ctx, true);
            let side = self.library_room();
            if App::used(ctx).is_some() {
                self.use_room(side);
            }
            // A tool's key opens it in the Edit window, and the keys go there from then on.
            if self.loaded.is_some() && side == Room::Choose && !ctx.wants_keyboard_input() && self.tool_openers(ctx) {
                self.go_to_split(Room::Edit);
            }
            let action = self.in_room(side, |app| {
                app.window_keys(ctx);
                app.room_keys(ctx);
                let mut action = app.photo_keys(ctx, current);
                egui::TopBottomPanel::top("library_bar")
                    .exact_height(rooms::TOP)
                    .show_separator_line(false)
                    .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12.0, 0.0)))
                    .show(ctx, |ui| app.top_bar_part(ui, rooms::Bar::LibraryWindow));
                egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::CANVAS)).show(ctx, |ui| {
                    action = app.draw_library(ui, current).or(action.take());
                });
                action
            });
            if !self.windows_here() {
                self.notes(ctx);
                self.small_windows(ctx);
            }
            action
        });
        self.displays.frames = self.displays.frames.saturating_add(1);
        #[cfg(windows)]
        if self.displays.frames == 1 {
            if let Some(window) = system::window_called(LIBRARY_TITLE) {
                let main = self.standby.window();
                if place[2] > 0.0 && system::on_a_display(&place) {
                    self.displays.put(window, place);
                } else if let Some(other) = system::other_display(main) {
                    self.displays.put(window, other);
                }
                self.displays.both = Some(system::Both::watch(main, window, ctx.clone()));
            }
            ctx.request_repaint();
        }
        if closed {
            // Back to one window, with the photo.
            self.layout.displays = Displays::One;
            self.room = Room::Edit;
            ctx.request_repaint();
        }
        action
    }

    /// Note where the windows are, for the next time.
    fn keep_places(&mut self, ctx: &egui::Context) {
        if self.layout.displays == Displays::One || !self.displays.main_placed {
            return;
        }
        #[cfg(windows)]
        {
            let _ = ctx;
            if !self.displays.settling.is_empty() {
                return;
            }
            if let Some(p) = system::place_of(self.standby.window()).filter(sound) {
                self.layout.main_place = p;
            }
            if let Some(p) = self.displays.both.as_ref().filter(|_| self.displays.frames > 10).and_then(|b| system::place_of(b.library)) {
                self.layout.library_place = p;
            }
        }
        #[cfg(not(windows))]
        {
            let of = |id| ctx.input(|i| i.raw.viewports.get(&id).and_then(|v| Some([v.outer_rect?.left(), v.outer_rect?.top(), v.inner_rect?.width(), v.inner_rect?.height(), 0.0])));
            if let Some(p) = of(egui::ViewportId::ROOT) {
                self.layout.main_place = p;
            }
            if let Some(p) = of(library_window()).filter(|_| self.displays.now == Displays::Two && self.displays.frames > 10) {
                self.layout.library_place = p;
            }
        }
    }

    fn place_main(&mut self, ctx: &egui::Context, p: Place) {
        #[cfg(windows)]
        {
            let _ = ctx;
            self.displays.put(self.standby.window(), p);
        }
        #[cfg(not(windows))]
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(p[0], p[1])));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(p[2], p[3])));
        }
    }

    /// The Displays button and its menu.
    pub fn displays_button(&mut self, ui: &mut egui::Ui, named: bool) {
        let look = if self.split() { ui::Look::teal() } else { ui::Look::bordered() };
        let button = if named {
            ui::button(ui, "Displays", egui::vec2(0.0, 28.0), look, theme::font(12.5), Some(ui::Icon::Screens))
        } else {
            ui::icon_button(ui, ui::Icon::Screens, 28.0, look)
        };
        let id = egui::Id::new("displays_menu");
        // (Not over its open menu.)
        let button = if ui.memory(|m| m.is_popup_open(id)) { button } else { button.on_hover_text("One room at a time, two side by side, or Choose in a window of its own for a second display") };
        if button.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        let info = ui.ctx().input(|i| i.viewport().clone());
        let beside = if !fills(&info) {
            Err("Make the window fill the display to use this")
        } else if ui.ctx().screen_rect().width() < BESIDE_FROM {
            Err("This display is too narrow for it")
        } else {
            Ok("Choose and Edit in this window")
        };
        let two = if self.displays.missing && self.layout.displays == Displays::Two { "The other display is gone. Click to open it here" } else { "Choose in a window of its own" };
        let mut picked = None;
        egui::popup_below_widget(ui, id, &button, |ui| {
            ui.set_min_width(310.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (what, name, note) in [(Displays::One, "One room at a time", Ok("Choose, Edit or Tag fills the window")), (Displays::Beside, "Side by side", beside), (Displays::Two, "Two windows", Ok(two))] {
                if display_row(ui, name, note.unwrap_or_else(|e| e), self.layout.displays == what, note.is_ok()) {
                    picked = Some(what);
                }
            }
        });
        if let Some(what) = picked {
            self.layout.displays = what;
            self.displays.missing = false;
            self.displays.away = false;
            if what == Displays::Two && !system::on_a_display(&self.layout.library_place) {
                self.layout.library_place = Place::default();
            }
            ui.ctx().request_repaint();
        }
    }
}

/// A choice in the Displays menu: its name, what it does (or why it can't be had), a check mark
/// when it is the one chosen.
fn display_row(ui: &mut egui::Ui, name: &str, note: &str, on: bool, can: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), if can { egui::Sense::click() } else { egui::Sense::hover() });
    if on && can {
        ui.painter().rect_filled(rect, 4.0, theme::SELECTED);
    } else if can && response.hovered() {
        ui.painter().rect_filled(rect, 4.0, theme::ELEVATED);
    }
    if on {
        ui::draw_icon(ui.painter(), ui::Icon::Check, egui::Rect::from_center_size(rect.left_center() + egui::vec2(16.0, 0.0), egui::Vec2::splat(13.0)), if can { theme::TEAL } else { theme::FADED });
    }
    let at = rect.left_center() + egui::vec2(34.0, 0.0);
    ui.painter().text(at - egui::vec2(0.0, 9.0), egui::Align2::LEFT_CENTER, name, theme::bold(13.0), if can { theme::TEXT_BRIGHT } else { theme::FADED });
    ui.painter().text(at + egui::vec2(0.0, 9.0), egui::Align2::LEFT_CENTER, note, theme::font(11.5), theme::TEXT_HEADER);
    response.clicked()
}

/// Windows and displays, as the system knows them.
#[cfg(windows)]
mod system {
    use super::Place;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowPlacement, GetWindowThreadProcessId, IsIconic, IsWindow, SetWindowPlacement, ShowWindowAsync, SW_MINIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWNORMAL, WINDOWPLACEMENT, WPF_ASYNCWINDOWPLACEMENT,
        WPF_RESTORETOMAXIMIZED,
    };

    unsafe extern "system" fn note(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        (*(list.0 as *mut Vec<HMONITOR>)).push(monitor);
        BOOL(1)
    }

    /// How many displays there are. (DEVELOP_DISPLAYS=<file>: as many as it says, for tests.)
    pub fn count() -> usize {
        std::env::var_os("DEVELOP_DISPLAYS").and_then(|f| std::fs::read_to_string(f).ok()?.trim().parse().ok()).unwrap_or_else(|| displays().len())
    }

    pub fn minimized(window: isize) -> bool {
        // SAFETY: a question about a window.
        unsafe { IsIconic(HWND(window)) }.as_bool()
    }

    /// The same place, or when its display is gone, one on the nearest display.
    pub fn in_sight(p: &Place) -> Place {
        if on_a_display(p) {
            return *p;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: questions about the displays.
        if !unsafe { GetMonitorInfoW(MonitorFromRect(&rect(p), MONITOR_DEFAULTTONEAREST), &mut info) }.as_bool() {
            return *p;
        }
        let free = info.rcWork;
        super::centered(p, [free.left as f32, free.top as f32, (free.right - free.left) as f32, (free.bottom - free.top) as f32])
    }

    pub fn displays() -> Vec<HMONITOR> {
        let mut list: Vec<HMONITOR> = Vec::new();
        // SAFETY: `note` runs within the call, on this list.
        unsafe {
            let _ = EnumDisplayMonitors(HDC(0), None, Some(note), LPARAM(&mut list as *mut _ as isize));
        }
        list
    }

    fn rect(p: &Place) -> RECT {
        RECT { left: p[0] as i32, top: p[1] as i32, right: (p[0] + p[2]) as i32, bottom: (p[1] + p[3]) as i32 }
    }

    pub fn on_a_display(p: &Place) -> bool {
        // SAFETY: a question about a rectangle.
        p[2] > 0.0 && unsafe { MonitorFromRect(&rect(p), MONITOR_DEFAULTTONULL) }.0 != 0
    }

    /// A place that fills a display the window isn't on.
    pub fn other_display(window: isize) -> Option<Place> {
        // SAFETY: questions about this program's window and the displays.
        unsafe {
            let own = MonitorFromWindow(HWND(window), MONITOR_DEFAULTTONEAREST);
            let other = displays().into_iter().find(|m| *m != own)?;
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(other, &mut info).as_bool() {
                return None;
            }
            let (w, h) = ((info.rcWork.right - info.rcWork.left) as f32, (info.rcWork.bottom - info.rcWork.top) as f32);
            Some([info.rcWork.left as f32 + w * 0.1, info.rcWork.top as f32 + h * 0.1, w * 0.8, h * 0.8, 1.0])
        }
    }

    /// This program's window with that title.
    pub fn window_called(title: &str) -> Option<isize> {
        // SAFETY: looks windows up by title and program.
        unsafe {
            let mut window = HWND(0);
            loop {
                window = FindWindowExW(None, window, None, &HSTRING::from(title));
                if window.0 == 0 {
                    return None;
                }
                let mut of = 0;
                GetWindowThreadProcessId(window, Some(&mut of));
                if of == std::process::id() {
                    return Some(window.0);
                }
            }
        }
    }

    pub fn place_of(window: isize) -> Option<Place> {
        let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // SAFETY: fills in `p`.
        unsafe { GetWindowPlacement(HWND(window), &mut p) }.ok()?;
        let max = p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || (p.showCmd == SW_SHOWMINIMIZED.0 as u32 && p.flags.contains(WPF_RESTORETOMAXIMIZED));
        let r = p.rcNormalPosition;
        Some([r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, max as u8 as f32])
    }

    pub fn put(window: isize, place: &Place) {
        let p = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            flags: WPF_ASYNCWINDOWPLACEMENT,
            showCmd: if place[4] > 0.5 { SW_SHOWMAXIMIZED.0 } else { SW_SHOWNORMAL.0 } as u32,
            rcNormalPosition: rect(place),
            ..Default::default()
        };
        // SAFETY: this program's own window.
        let _ = unsafe { SetWindowPlacement(HWND(window), &p) };
    }

    /// How long after a display went the system may still minimize what was on it.
    const RESCUE: std::time::Duration = std::time::Duration::from_secs(3);

    /// A display went, and the system minimizes the windows that were on it: the main window
    /// comes to one that is left instead. Or the system gives them the places they had the last
    /// time only these displays were there: then a window that wasn't maximized can become so,
    /// and is made as it was.
    pub fn keep_in_sight(main: isize, place: Place) {
        std::thread::spawn(move || {
            let since = std::time::Instant::now();
            while since.elapsed() < RESCUE {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if !minimized(main) && place_of(main).map_or(true, |p| p[4] == place[4]) {
                    continue;
                }
                let place = in_sight(&place);
                for _ in 0..10 {
                    put(main, &place);
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    if !minimized(main) && place_of(main) == Some(place) {
                        break;
                    }
                }
                return;
            }
        });
    }

    /// Keeps the two windows together: the Choose window is drawn by the main one, which isn't
    /// drawn while minimized, so it is minimized and brought back with it. (By itself the Choose
    /// window can be minimized: Edit goes on.)
    pub struct Both {
        pub library: isize,
        done: Arc<AtomicBool>,
        /// Where the main window was last seen with all displays there.
        seen: Arc<Mutex<Option<Place>>>,
    }

    impl Both {
        pub fn watch(main: isize, library: isize, ctx: super::egui::Context) -> Both {
            let done = Arc::new(AtomicBool::new(false));
            let stop = done.clone();
            let noted = Arc::new(Mutex::new(None::<Place>));
            let note = noted.clone();
            std::thread::spawn(move || {
                // Whether the main one and the library were minimized.
                let mut was = (false, false);
                // How many displays there were, and when one went.
                let (mut displays, mut went) = (count(), None::<std::time::Instant>);
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    // (Looked at before the displays are counted: a place the system gave the
                    // window because a display went is not one to go back to.)
                    let place = if minimized(main) { None } else { place_of(main).filter(super::sound) };
                    let there = count();
                    if let (Some(_), true, Ok(mut seen)) = (place, there >= displays, note.lock()) {
                        *seen = place;
                    }
                    if there < displays {
                        went = Some(std::time::Instant::now());
                        let seen = note.lock().ok().and_then(|s| *s);
                        if let (Some(place), false) = (seen, was.0) {
                            keep_in_sight(main, place);
                        }
                    }
                    if there != displays {
                        ctx.request_repaint_of(super::egui::ViewportId::ROOT);
                    }
                    displays = there;
                    if went.is_some_and(|t| t.elapsed() < RESCUE) {
                        // (Minimized by the system, not by hand: the Choose window doesn't follow.)
                        was = (minimized(main), minimized(library));
                        continue;
                    }
                    // SAFETY: questions and requests about this program's own windows.
                    unsafe {
                        let (m, l) = (HWND(main), HWND(library));
                        if !IsWindow(l).as_bool() {
                            return;
                        }
                        let now = (IsIconic(m).as_bool(), IsIconic(l).as_bool());
                        match (was, now) {
                            ((false, _), (true, false)) => {
                                let _ = ShowWindowAsync(l, SW_MINIMIZE);
                                was = (true, true);
                                // (Given time to do it.)
                                std::thread::sleep(std::time::Duration::from_millis(300));
                            }
                            // One was brought back: the other too.
                            ((true, true), (false, true)) => {
                                let _ = ShowWindowAsync(l, SW_RESTORE);
                                was = (false, false);
                                std::thread::sleep(std::time::Duration::from_millis(300));
                            }
                            ((true, true), (true, false)) => {
                                let _ = ShowWindowAsync(m, SW_RESTORE);
                                was = (false, false);
                                std::thread::sleep(std::time::Duration::from_millis(300));
                            }
                            _ => was = now,
                        }
                    }
                }
            });
            Both { library, done, seen: noted }
        }

        pub fn seen(&self) -> Option<Place> {
            self.seen.lock().ok().and_then(|s| *s)
        }
    }

    impl Drop for Both {
        fn drop(&mut self) {
            self.done.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::{egui, Place};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Bounds {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayBounds(display: u32) -> Bounds;
    }

    pub fn count() -> usize {
        displays().len()
    }

    /// The displays' places, in points.
    pub fn displays() -> Vec<[f32; 4]> {
        let (mut ids, mut count) = ([0u32; 16], 0u32);
        // SAFETY: at most 16 are written.
        unsafe {
            if CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) != 0 {
                return Vec::new();
            }
            ids[..(count as usize).min(16)].iter().map(|d| CGDisplayBounds(*d)).map(|b| [b.x as f32, b.y as f32, b.width as f32, b.height as f32]).collect()
        }
    }

    fn holds(d: &[f32; 4], x: f32, y: f32) -> bool {
        x >= d[0] && x < d[0] + d[2] && y >= d[1] && y < d[1] + d[3]
    }

    pub fn on_a_display(p: &Place) -> bool {
        p[2] > 0.0 && displays().iter().any(|d| holds(d, p[0] + p[2] * 0.5, p[1] + 20.0))
    }

    /// A display the main window isn't on.
    pub fn other_display(ctx: &egui::Context) -> Option<[f32; 4]> {
        let own = ctx.input(|i| i.viewport().outer_rect)?.center();
        displays().into_iter().find(|d| !holds(d, own.x, own.y))
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use super::{egui, Place};

    pub fn count() -> usize {
        0
    }

    pub fn on_a_display(p: &Place) -> bool {
        p[2] > 0.0
    }

    pub fn other_display(_: &egui::Context) -> Option<[f32; 4]> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_by_side_only_while_the_window_fills_a_wide_display() {
        assert_eq!(in_effect(Displays::Beside, true, 1920.0, false), Displays::Beside);
        assert_eq!(in_effect(Displays::Beside, false, 2560.0, false), Displays::One);
        assert_eq!(in_effect(Displays::Beside, true, 1536.0, false), Displays::One);
    }

    #[test]
    fn two_windows_need_no_size_but_their_display() {
        assert_eq!(in_effect(Displays::Two, false, 900.0, false), Displays::Two);
        assert_eq!(in_effect(Displays::Two, true, 2560.0, true), Displays::One);
        assert_eq!(in_effect(Displays::One, true, 2560.0, false), Displays::One);
    }

    #[test]
    fn edit_keeps_its_room_beside_the_photos() {
        assert_eq!(library_width(0.0, 2560.0), 1024.0);
        assert_eq!(library_width(2400.0, 1920.0), 1060.0);
        assert_eq!(library_width(100.0, 1920.0), LIBRARY_LEAST);
    }

    #[test]
    fn a_key_passed_to_a_window_counts_there_once_let_go() {
        let key = |pressed| egui::Event::Key { key: egui::Key::R, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let ctx = egui::Context::default();
        let mut state = State { passed: Some(Passed { to_library: false, keys: vec![egui::Key::R], at: std::time::Instant::now() }), ..Default::default() };
        let mut frame = |events: Vec<egui::Event>| {
            let mut seen = (false, false);
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                state.note_keys(ctx, false);
                seen = ctx.input(|i| (i.key_pressed(egui::Key::R), i.events.iter().any(|e| matches!(e, egui::Event::Text(_)))));
            });
            seen
        };
        assert_eq!(frame(vec![]), (false, false));
        assert_eq!(frame(vec![key(true), egui::Event::Text("r".into())]), (false, false));
        // (Held: it repeats.)
        assert_eq!(frame(vec![key(true)]), (false, false));
        assert_eq!(frame(vec![key(false)]), (false, false));
        assert_eq!(frame(vec![key(true)]), (true, false));
    }

    #[test]
    fn a_window_whose_display_is_gone_fits_on_another() {
        assert_eq!(centered(&[2300.0, -1000.0, 1300.0, 800.0, 0.0], [0.0, 0.0, 2560.0, 1392.0]), [630.0, 296.0, 1300.0, 800.0, 0.0]);
        assert_eq!(centered(&[2300.0, -1000.0, 3000.0, 800.0, 1.0], [0.0, 40.0, 1920.0, 700.0]), [0.0, 40.0, 1920.0, 700.0, 1.0]);
    }

    #[test]
    fn a_zoomed_window_fills_a_display_with_a_menu_bar_and_a_dock() {
        let display = egui::vec2(1728.0, 1117.0);
        assert!(covers(egui::vec2(1728.0, 1000.0), display));
        assert!(!covers(egui::vec2(1400.0, 1000.0), display));
        assert!(!covers(egui::vec2(1728.0, 700.0), display));
    }
}
