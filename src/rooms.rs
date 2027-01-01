//! The rooms of the window. Choose is for finding and picking photos: the library and folders
//! on the left, the photos in the middle, their details on the right, and a bar with
//! what can be done to the picked ones. Edit is one photo, large, with the editing tools (see
//! tools_column.rs). Tag is for who is in the photos (see tag.rs). G goes between Choose and
//! Edit, T to Tag; double-clicking a photo opens it in Edit.

use super::*;
use tools_column::Page;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Room {
    Choose,
    Edit,
    Tag,
}

/// Which part of the bar at the top: all of it, or that of the photos or of Edit when both show.
#[derive(Clone, Copy, PartialEq)]
pub enum Bar {
    Whole,
    /// Beside Edit, and in the window of its own.
    Library,
    LibraryWindow,
    Photo,
}

/// Heights of the bar at the top, the bars above and under the photos.
pub const TOP: f32 = 46.0;
pub const BAR: f32 = 42.0;

/// In a window narrower than this the details in Choose show only when asked for.
const DETAILS_FROM: f32 = 1100.0;

/// Five stars to click: the number of stars, 0 for the one that is there already.
fn star_row(ui: &mut egui::Ui, now: u8, hint: &str) -> Option<u8> {
    let mut picked = None;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(5.0 * 18.0, 24.0), egui::Sense::click());
    let over = response.interact_pointer_pos().or(response.hover_pos()).map(|p| (((p.x - rect.left()) / 18.0) as u8 + 1).clamp(1, 5));
    for n in 1..=5u8 {
        let color = match over {
            Some(o) if n <= o => theme::ACCENT.linear_multiply(if n <= now { 1.0 } else { 0.6 }),
            _ if n <= now => theme::ACCENT,
            _ => theme::FADED.linear_multiply(0.7),
        };
        ui.painter().text(egui::pos2(rect.left() + (n as f32 - 0.5) * 18.0, rect.center().y + 1.0), egui::Align2::CENTER_CENTER, "★", theme::font(16.0), color);
    }
    if response.clicked() {
        picked = over.map(|n| if n == now { 0 } else { n });
    }
    response.on_hover_text(hint);
    picked
}

/// One row of the list on the left.
pub fn list_row(ui: &mut egui::Ui, text: &str, count: &str, on: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    if on {
        ui.painter().rect_filled(rect, 4.0, theme::SELECTED);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, theme::ELEVATED);
    }
    let color = if on { theme::TEXT_BRIGHT } else { theme::TEXT };
    ui.painter().text(rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, text, theme::font(12.5), color);
    ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, count, theme::font(11.5), theme::TEXT_HEADER);
    response
}

impl App {
    /// Whether the Choose room shows. (Runs from the command line are always in Edit.)
    pub fn choosing(&self) -> bool {
        self.remember && self.room == Room::Choose
    }

    /// Whether the Edit room shows.
    pub fn editing(&self) -> bool {
        !self.choosing() && !self.tagging()
    }

    /// Whether the open photo can be seen: always in Edit, never in Tag; in Choose, not when the
    /// folder, search or filter showing doesn't have it.
    pub fn open_photo_in_sight(&self) -> bool {
        if self.editing() {
            return true;
        }
        if self.tagging() {
            return false;
        }
        self.split() || self.one_photo || self.loaded.as_ref().is_some_and(|l| self.filmstrip.in_sight(&l.path, &self.store))
    }

    /// Go to `room`. Tools are left as Done leaves them; a person's page stays open in Tag.
    pub fn go_to(&mut self, room: Room) {
        if self.split() {
            return self.go_to_split(room);
        }
        match room {
            Room::Choose | Room::Tag => {
                self.set_page_quietly(Page::Adjust);
                self.wb_pick = false;
                self.guide_tool = false;
            }
            Room::Edit => {
                self.one_photo = false;
            }
        }
        self.room = room;
        self.filmstrip.set_grid(self.choosing() && !self.one_photo);
    }

    fn set_page_quietly(&mut self, page: Page) {
        let shown = self.show_right;
        self.set_page(page);
        self.show_right = shown;
    }

    /// Whether the details at the right of Choose show, in a window this wide.
    fn details_shown(&self, width: f32) -> bool {
        if width >= DETAILS_FROM {
            self.layout.details
        } else {
            self.details_narrow
        }
    }

    /// Keys for the rooms and the panels at the sides, and those that open a tool.
    pub fn room_keys(&mut self, ctx: &egui::Context) {
        if !self.remember || ctx.wants_keyboard_input() {
            return;
        }
        let plain = |key| ctx.input(|i| !i.modifiers.any() && i.key_pressed(key));
        if plain(egui::Key::G) {
            self.go_to(if self.choosing() { Room::Edit } else { Room::Choose });
            return;
        }
        if plain(egui::Key::T) {
            self.go_to(Room::Tag);
            return;
        }
        if !self.editing() {
            // (Beside Edit a tool may be open, and these keys are for its brush then.)
            let tool = self.split() && (self.spot_tool || self.mask_tool || self.remove.on) && self.windows_here();
            let (left, right) = ctx.input(|i| (!tool && i.key_pressed(egui::Key::OpenBracket), !tool && i.key_pressed(egui::Key::CloseBracket)));
            self.show_left ^= left;
            if right && (self.choosing() || self.on_person() || (self.tagging() && self.place_of_words())) {
                self.switch_details(ctx.screen_rect().width());
            }
            // (Space presses the button that has the keyboard, when one has.)
            if self.choosing() && !self.split() && ctx.memory(|m| m.focused().is_none()) && plain(egui::Key::Space) {
                self.one_photo = !self.one_photo;
            }
        }
    }

    fn switch_details(&mut self, width: f32) {
        if width >= DETAILS_FROM {
            self.layout.details = !self.layout.details;
        } else {
            self.details_narrow = !self.details_narrow;
        }
    }

    /// The bar at the top of the window.
    pub fn top_bar(&mut self, ui: &mut egui::Ui) {
        freeze::step("top bar");
        match self.displays.now {
            displays::Displays::One => self.top_bar_part(ui, Bar::Whole),
            displays::Displays::Beside => self.beside_bar(ui),
            displays::Displays::Two => self.in_room(Room::Edit, |app| app.top_bar_part(ui, Bar::Photo)),
        }
    }

    /// The bar at the top, or a part: the rooms, then the search (Choose) or the open photo (Edit).
    pub fn top_bar_part(&mut self, ui: &mut egui::Ui, part: Bar) {
        let width = ui.available_width();
        let choosing = self.choosing();
        let beside = self.displays.now == displays::Displays::Beside;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if !(part == Bar::Photo && beside) {
                if let Some(icon) = &self.icon {
                    ui.add(egui::Image::new(icon).fit_to_exact_size(egui::vec2(18.0, 18.0)));
                }
                if width > if part == Bar::Library { 620.0 } else { 1000.0 } {
                    ui.label(egui::RichText::new("Develop").font(theme::bold(14.0)).color(theme::TEXT_BRIGHT));
                }
            }
            if part == Bar::Photo && !beside {
                ui.add_space(10.0);
            }
            if self.remember && part != Bar::Photo {
                ui.add_space(4.0);
                for (room, name, hint) in [(Room::Choose, "Choose", "Find and pick photos  (G)"), (Room::Edit, "Edit", "Work on one photo  (G)"), (Room::Tag, "Tag", "Say who is in the photos  (T)")] {
                    // (Edit shows already.)
                    if room == Room::Edit && part != Bar::Whole {
                        continue;
                    }
                    let look = if self.room == room { ui::Look::teal() } else { ui::Look::bordered() };
                    if ui::button(ui, name, egui::vec2(66.0, 28.0), look, theme::font(13.0), None).on_hover_text(hint).clicked() {
                        self.go_to(room);
                    }
                    ui.add_space(-6.0);
                }
                ui.add_space(12.0);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if part != Bar::Library {
                    // Settings (Ctrl+, or Cmd+,).
                    let shortcut = if cfg!(target_os = "macos") { "Cmd+," } else { "Ctrl+," };
                    if ui::icon_button(ui, ui::Icon::Gear, 26.0, ui::Look::ghost()).on_hover_text(format!("Settings ({shortcut})")).clicked() {
                        self.toggle_settings();
                    }
                }
                if self.remember && matches!(part, Bar::Whole | Bar::Photo) {
                    self.displays_button(ui, width > 1200.0);
                }
                if self.editing() {
                    // (Beside the photos it is for the one being edited; the picked ones have their own.)
                    let count = if self.split() { 1 } else { self.export_targets().len() };
                    let label = if count > 1 { format!("Export {count} photos…") } else { "Export…".to_owned() };
                    let clicked = ui
                        .add_enabled_ui(self.loaded.is_some(), |ui| ui::button(ui, &label, egui::vec2(0.0, 28.0), ui::Look::primary(), theme::bold(13.0), None))
                        .inner
                        .on_hover_text(if cfg!(target_os = "macos") { "Cmd+E" } else { "Ctrl+E" })
                        .clicked();
                    if clicked {
                        self.export_open = true;
                    }
                }
                if matches!(part, Bar::Whole | Bar::Photo) {
                    self.jobs(ui);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if choosing {
                        let room = (ui.available_width() - 130.0).clamp(120.0, 340.0);
                        self.filmstrip.search_box(ui, room);
                    } else if self.editing() {
                        self.photo_title(ui);
                    }
                });
            });
        });
    }

    /// Edit: the open photo's name, its place among the others, and its stars.
    fn photo_title(&mut self, ui: &mut egui::Ui) {
        // A photo opened from a person's page: the way back to it (where it was scrolled to).
        if self.person_return.as_ref().is_some_and(|(.., serial)| *serial != self.filmstrip.results_serial()) {
            self.person_return = None;
        }
        if let Some((id, name, _)) = self.person_return.clone() {
            let (first, whose) = match name.split_whitespace().next() {
                Some(first) => (format!("{first}'s photos"), format!("{name}'s page")),
                None => ("This person".to_owned(), "this person's page".to_owned()),
            };
            if ui::button(ui, &format!("\u{2039} {first}"), egui::vec2(0.0, 24.0), ui::Look::teal(), theme::font(12.0), None).on_hover_text(format!("Back to {whose}, where you were")).clicked() {
                self.go_to(Room::Tag);
                self.person_view = Some(id);
                self.person_return = None;
            }
        }
        if let Some((name, _)) = &self.loading {
            ui.spinner();
            let text = match denoise::progress() {
                Some((done, total)) => format!("Denoising {name}… {done} of {total}"),
                None => format!("Opening {name}…"),
            };
            ui.add(egui::Label::new(egui::RichText::new(text).color(theme::TEXT)).truncate(true));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        let Some(loaded) = &self.loaded else {
            ui.label(egui::RichText::new("No photo open").color(theme::FADED));
            return;
        };
        let path = loaded.path.clone();
        let room = ui.available_width();
        ui.allocate_ui_with_layout(egui::vec2((room - 250.0).clamp(60.0, 260.0), 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(egui::RichText::new(&loaded.name).font(theme::bold(13.5)).color(theme::TEXT_BRIGHT)).truncate(true)).on_hover_text(match &loaded.taken {
                Some(taken) => format!("{}\nTaken {taken}", path.display()),
                None => path.display().to_string(),
            });
        });
        ui::badge(ui, &loaded.ext, theme::ACCENT);
        if self.remember {
            if let (Some(at), count) = self.filmstrip.place(Some(&path), &self.store) {
                ui.label(ui::dim(format!("{at} of {count}"), 12.0));
            }
            let targets = self.at_hand();
            let hint = match targets.len() {
                0 | 1 => "Click a star to rate, the same one again to take the rating off  (1 to 5, 0)".to_owned(),
                n => format!("Rates the {n} picked photos  (1 to 5, 0)"),
            };
            if let Some(stars) = star_row(ui, self.store.rating(&path), &hint) {
                self.menu_action = Some(filmstrip::Action::Rate(targets.clone(), stars));
            }
            if targets.len() > 1 && ui::button(ui, &format!("{} picked  ×", targets.len()), egui::vec2(0.0, 22.0), ui::Look::teal(), theme::font(11.5), None).on_hover_text("Pick only the open photo").clicked() {
                self.filmstrip.clear_picked(Some(&path));
            }
        }
        // The photo in one line (Settings, Show photo info; key I).
        if prefs::flag("photo_info", true) && ui.available_width() > 120.0 {
            let megapixels = loaded.full_size.0 as f32 * loaded.full_size.1 as f32 / 1.0e6;
            let kind = match self.input_mode {
                0 => format!("{}-bit raw", loaded.bits),
                1 => format!("{}-bit linear raw", loaded.bits),
                _ => format!("{}-bit {}", loaded.bits, loaded.ext.to_uppercase()),
            };
            let line = format!("{}  •  {megapixels:.1} MP ({}×{})  •  {kind}", loaded.camera, loaded.full_size.0, loaded.full_size.1);
            ui.add(egui::Label::new(ui::dim(line, 11.5)).truncate(true)).on_hover_text(format!("{}\nRead in {:.2} s\nKey I hides this line", loaded.info, loaded.seconds));
        }
    }

    /// Work going on in the background, in one place: click for how far each has got.
    fn jobs(&mut self, ui: &mut egui::Ui) {
        let faces = self.library.reading();
        let sharing = self.sharing_text();
        let quick = self.quick.as_ref().and_then(|q| q.top_bar());
        let sending = uploads::progress();
        let count = faces.is_some() as usize + sharing.is_some() as usize + quick.is_some() as usize + sending.running as usize;
        if count == 0 {
            return;
        }
        let paused = library::user_paused();
        let finished = quick.as_ref().is_some_and(|q| q.1);
        let label = match (count, &quick, &sharing, &faces) {
            (1, Some((text, _)), ..) => text.clone(),
            (1, _, Some((text, _)), _) => text.clone(),
            (1, _, _, Some((read, total, _))) => format!("Finding faces{}  {read} of {total}", if paused { " paused" } else { "" }),
            (1, ..) => format!("Sending {} of {}", (sending.done + 1).min(sending.total), sending.total),
            _ if finished => format!("{count} jobs, one finished"),
            _ => format!("{count} jobs"),
        };
        let color = if finished { theme::ACCENT } else { theme::TEAL };
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        ui.menu_button(egui::RichText::new(format!("●  {label}")).font(theme::font(12.0)).color(color), |ui| {
            ui.set_min_width(290.0);
            ui.set_max_width(290.0);
            let row = |ui: &mut egui::Ui, text: &str, part: Option<f32>, button: Option<(&str, &str)>| -> bool {
                let mut pressed = false;
                ui.horizontal(|ui| {
                    ui.set_height(26.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some((word, tip)) = button {
                            pressed = ui::button(ui, word, egui::vec2(66.0, 22.0), ui::Look::bordered(), theme::font(11.5), None).on_hover_text(tip).clicked();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(text).font(theme::font(12.0)).color(theme::TEXT)).truncate(true)).on_hover_text(text);
                        });
                    });
                });
                if let Some(part) = part {
                    ui.add(egui::ProgressBar::new(part).desired_height(6.0).fill(theme::TEAL));
                }
                ui.add_space(4.0);
                pressed
            };
            if let Some((read, total, left)) = faces {
                let moving = library::PAUSED.load(std::sync::atomic::Ordering::Relaxed);
                let text = if paused {
                    format!("Finding faces: paused, {read} of {total}")
                } else if moving {
                    format!("Finding faces: paused while moving, {read} of {total}")
                } else {
                    format!("Finding faces: {read} of {total}, {} left", time_left(left))
                };
                let (word, tip) = if paused {
                    ("Resume", "Carry on finding faces and reading what is in the photos")
                } else {
                    ("Pause", "Stop finding faces for now; what is done is kept. Stays paused until you resume it, also after closing Develop.")
                };
                if row(ui, &text, Some(read as f32 / total.max(1) as f32), Some((word, tip))) {
                    library::set_user_paused(!paused);
                }
            }
            if let Some((text, part)) = sharing {
                if row(ui, &text, part, Some(("Details", "What sharing does, and how far it has got"))) {
                    self.sharing_open = true;
                    ui.close_menu();
                }
            }
            if let Some((text, finished)) = quick {
                if row(ui, &text, None, Some((if finished { "Show" } else { "Open" }, "Show the Quick rating window: the checks, the counts, Add the stars or Cancel"))) {
                    if let Some(q) = &mut self.quick {
                        q.folded = false;
                    }
                    ui.close_menu();
                }
            }
            if sending.running {
                let text = format!("Sending to the server: {} of {}", (sending.done + 1).min(sending.total), sending.total);
                row(ui, &text, Some(sending.done as f32 / sending.total.max(1) as f32), None);
            }
        });
    }

    /// Messages about the open photo, over the top of the window's middle.
    pub fn notes(&mut self, ctx: &egui::Context) {
        let outside = match (&self.outside_note, &self.loaded) {
            (Some((photo, at)), Some(loaded)) => self.editing() && *photo == loaded.path && at.elapsed() < OUTSIDE_NOTE_TIME,
            _ => false,
        };
        if self.error.is_none() && !outside {
            return;
        }
        let mut close = false;
        egui::Area::new(egui::Id::new("photo_notes")).order(egui::Order::Middle).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, TOP + 10.0)).show(ctx, |ui| {
            ui::pill(ui, theme::ELEVATED, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(28)), 6.0, egui::Margin::symmetric(12.0, 8.0), |ui| {
                ui.set_max_width(460.0);
                if let Some(error) = &self.error {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui(egui::vec2(420.0, 0.0), |ui| ui.add(egui::Label::new(egui::RichText::new(error).color(ui.visuals().error_fg_color)).wrap(true)));
                        close = ui.small_button("×").on_hover_text("Put this message away").clicked();
                    });
                }
                if outside {
                    ui.label(egui::RichText::new("Edited by another program. Undo reverts.").font(theme::font(12.0)).color(theme::TEAL))
                        .on_hover_text("Another program saved new settings for this photo: an AI assistant using Develop's tools, or another copy of Develop.");
                }
            });
        });
        if close {
            self.error = None;
        }
    }

    /// Choose, left: the library and the other folders, in one list.
    /// Returns a folder clicked to show.
    pub fn list_panel(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        freeze::step("list panel");
        let mut folder = None;
        egui::ScrollArea::vertical().id_source("choose_list").auto_shrink([false, false]).show(ui, |ui| {
            ui::section(ui, "Library", true, "The folders searched together, whose faces Develop recognizes", |ui| {
                folder = self.library_panel(ui);
                self.phone_copies(ui);
            });
            ui.add_space(4.0);
            self.explorer.library = self.library.folders().to_vec();
            if let Some(clicked) = self.explorer.show(ui, self.filmstrip.dir()) {
                folder = Some(clicked);
            } else if folder.is_some() {
                self.explorer.stay = true;
            }
            ui.add_space(12.0);
        });
        self.explorer_asks(ui.ctx());
        folder
    }

    /// What was asked for in a folder's menu.
    fn explorer_asks(&mut self, ctx: &egui::Context) {
        if let Some(folder) = self.explorer.move_request.take() {
            self.ask_move(folder);
        }
        if let Some(top) = self.explorer.share_request.take() {
            self.share_ask = Some(top);
        }
        let photos_in = |dir: &Path| {
            let mut photos: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && develop_engine::files::is_supported(p)).collect();
            photos.sort();
            photos
        };
        if let Some(dir) = self.explorer.quick_request.take() {
            let photos = photos_in(&dir);
            if photos.is_empty() {
                self.share_result = Some(("There are no photos in that folder (its subfolders are rated one at a time).".to_owned(), false));
            } else if self.quick.is_none() {
                self.quick = Some(quick::Window::open(photos, ctx));
            }
        }
        if let Some(dir) = self.explorer.send_request.take() {
            let photos = photos_in(&dir);
            if photos.is_empty() {
                self.share_result = Some(("There are no photos in that folder (its subfolders are sent one at a time).".to_owned(), false));
            } else {
                uploads::refresh_rules();
                self.send_ask = Some((photos, String::new()));
            }
        }
        if let Some((f, add)) = self.explorer.library_change.take() {
            if add {
                self.library.add_folder(f, ctx);
            } else {
                self.library.remove_folder(&f, ctx);
            }
        }
    }

    /// Copies for phones being made with this computer's help.
    fn phone_copies(&mut self, ui: &mut egui::Ui) {
        let Some((made, edits, problem)) = self.phone_helper.as_ref().and_then(|h| h.status.lock().ok().filter(|st| st.server).map(|st| (st.made, st.phone_edits, st.problem.clone()))) else { return };
        let paused = phone_helper::user_paused();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let word = if paused { "Resume" } else { "Pause" };
                if ui::button(ui, word, egui::vec2(60.0, 20.0), ui::Look::ghost(), theme::font(11.0), None)
                    .on_hover_text("Your file server runs Develop server, which makes copies of your raws for Develop on your phone. While you are not busy in Develop, this computer helps it, which is much faster. Paused, it stays paused until you resume it.")
                    .clicked()
                {
                    phone_helper::set_user_paused(!paused);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let title = if paused { "Phone copies: paused" } else { "Helping make phone copies" };
                    ui.add(egui::Label::new(egui::RichText::new(title).font(theme::font(11.5)).color(theme::TEXT)).truncate(true));
                });
            });
        });
        let edits = if edits > 0 { format!("  •  {edits} phone edits received") } else { String::new() };
        let note = match problem {
            Some(p) if !paused => format!("{made} made this session{edits}  •  {p}"),
            _ => format!("{made} made this session{edits}"),
        };
        ui.label(ui::dim(&note, 11.0));
    }

    /// Choose, right: how the photo was taken, its keywords and who is in it.
    pub fn details_panel(&mut self, ui: &mut egui::Ui) {
        freeze::step("details panel");
        if self.sharing.is_some() {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("Sharing the library").font(theme::bold(13.0)).color(theme::TEXT_BRIGHT));
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Keywords, people and faces come back here when sharing is done. You can keep editing photos meanwhile.").font(theme::font(12.0)).color(theme::TEXT));
            return;
        }
        egui::ScrollArea::vertical().id_source("details").auto_shrink([false, false]).show(ui, |ui| {
            let targets = self.keyword_targets();
            let which = match targets.len() {
                0 => String::new(),
                1 => targets[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                n => format!("{n} photos picked"),
            };
            if !which.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(which).font(theme::bold(13.5)).color(theme::TEXT_BRIGHT)).truncate(true));
                ui.add_space(4.0);
            }
            // (Among the photos with a keyword none is open.)
            if !(self.tagging() && self.place_of_words()) {
                ui::section(ui, "Camera", true, "How the photo was taken, as the camera recorded it", |ui| self.exif_panel(ui));
            }
            ui::section(ui, "Keywords", true, "Words to find photos by: type and press Enter to add (commas for several), click × to remove one. With several photos picked, changes apply to all of them.", |ui| self.keywords_panel(ui));
        });
    }

    /// Choose, bottom: what can be done to the picked photos. Always there, so nothing moves
    /// when the first one is picked.
    pub fn picked_bar(&mut self, ui: &mut egui::Ui) -> Option<filmstrip::Action> {
        use filmstrip::Action;
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        let targets = self.filmstrip.targets(open.as_deref());
        let shown = targets.first().is_some_and(|t| self.filmstrip.in_sight(t, &self.store));
        let width = ui.available_width();
        let mut action = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            ui.spacing_mut().button_padding = egui::vec2(10.0, 5.0);
            // The menus' buttons look like the others.
            let look = ui::Look::bordered();
            ui.visuals_mut().widgets.inactive.weak_bg_fill = look.fill;
            ui.visuals_mut().widgets.inactive.bg_stroke = look.border;
            if targets.is_empty() || !shown {
                ui.label(ui::dim("Click a photo to pick it, or check several to work on them together. Double-click one to edit it.", 12.0));
                return;
            }
            let n = targets.len();
            ui.label(egui::RichText::new(format!("{n} picked")).font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
            if n > 1 && ui::button(ui, "×", egui::vec2(22.0, 22.0), ui::Look::ghost(), theme::font(13.0), None).on_hover_text("Pick only the open photo").clicked() {
                self.filmstrip.clear_picked(open.as_deref());
            }
            // The stars they all have; none shown when they differ.
            let rating = self.store.rating(&targets[0]);
            let same = targets.iter().all(|t| self.store.rating(t) == rating);
            if let Some(stars) = star_row(ui, if same { rating } else { 0 }, "Click a star to rate, the same one again to take the rating off  (1 to 5, 0)") {
                action = Some(Action::Rate(targets.clone(), stars));
            }
            // What has no room goes under More.
            let (quick, looks, send) = (width > 560.0, width > 440.0, width > 700.0 && uploads::available());
            if quick && ui::button(ui, "Quick rating…", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(filmstrip::QUICK_HINT).clicked() {
                action = Some(Action::QuickRate(targets.clone()));
            }
            if looks {
                ui.menu_button(egui::RichText::new("Looks…").font(theme::font(12.0)), |ui| self.looks_menu(ui, &targets, &mut action));
            }
            if send && ui::button(ui, "Send to the server…", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(filmstrip::SEND_HINT).clicked() {
                action = Some(Action::Send(targets.clone()));
            }
            let has_quick = targets.iter().any(|t| self.store.checks(t).stars > 0);
            let photo = &targets[0];
            let can_copy = n == 1 && (open.as_ref() == Some(photo) || self.store.contains(photo));
            let can_paste = self.clipboard.is_some();
            ui.menu_button(egui::RichText::new("More").font(theme::font(12.0)), |ui| {
                ui.set_min_width(260.0);
                filmstrip::copy_paste(ui, photo, &targets, can_copy, can_paste, &mut action);
                ui.separator();
                if !quick {
                    filmstrip::quick_item(ui, &targets, &mut action);
                }
                if !looks {
                    ui.menu_button("Looks", |ui| self.looks_menu(ui, &targets, &mut action));
                }
                if !send {
                    filmstrip::send_item(ui, &targets, &mut action);
                }
                filmstrip::more_items(ui, &targets, has_quick, &mut action);
                ui.separator();
                filmstrip::show_and_delete(ui, photo, &targets, &mut action);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if n > 1 { format!("Export {n} photos…") } else { "Export…".to_owned() };
                if ui::button(ui, &label, egui::vec2(0.0, 28.0), ui::Look::primary(), theme::bold(12.5), None).on_hover_text(if cfg!(target_os = "macos") { "Cmd+E" } else { "Ctrl+E" }).clicked() {
                    action = Some(Action::Export(targets.clone()));
                }
            });
        });
        action
    }

    /// Looks for the picked photos: worked out for each one, or the same settings on all.
    fn looks_menu(&mut self, ui: &mut egui::Ui, targets: &[PathBuf], action: &mut Option<filmstrip::Action>) {
        let ready = self.loading.is_none() && self.batch.is_none() && self.export_job.is_none();
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        ui.set_min_width(230.0);
        ui.label(ui::dim("Auto, worked out for each photo", 11.0));
        for (look, name, hint) in looks::LOOKS {
            if ui.add_enabled(ready, egui::Button::new(name)).on_hover_text(hint).clicked() {
                match targets {
                    [one] if open.as_ref() == Some(one) => self.apply_look(look, 100.0),
                    _ => self.ask_look_batch(look, targets.to_vec()),
                }
                ui.close_menu();
            }
        }
        ui.separator();
        ui.label(ui::dim("The same settings for all", 11.0));
        let mut preset = None;
        for p in &self.develop_presets.list {
            if ui.button(&p.name).clicked() {
                preset = Some(p.name.clone());
                ui.close_menu();
            }
        }
        if let Some(name) = preset {
            self.apply_preset(&name, targets);
        }
        if ui.add_enabled(self.clipboard.is_some(), egui::Button::new("Paste settings")).on_disabled_hover_text("Copy a photo's settings first").clicked() {
            *action = Some(filmstrip::Action::Paste(targets.to_vec()));
            ui.close_menu();
        }
    }

    /// Edit, under the photo: how it is looked at, and going back and forth in the edit.
    pub fn photo_bar(&mut self, ui: &mut egui::Ui) {
        freeze::step("photo bar");
        let wide = ui.available_width() > 680.0;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let look = |on: bool| if on { ui::Look::teal() } else { ui::Look::ghost() };
            let button = |ui: &mut egui::Ui, text: &str, on: bool, hint: &str| ui::button(ui, text, egui::vec2(0.0, 26.0), look(on), theme::font(12.0), None).on_hover_text(hint).clicked();
            for (label, mode) in [("Fit", None), ("100%", Some(1.0_f32)), ("200%", Some(2.0_f32))] {
                let on = match (self.zoom, mode) {
                    (None, None) => true,
                    (Some(zoom), Some(mode)) => (zoom - mode).abs() < 0.005,
                    _ => false,
                };
                if (wide || label != "200%") && button(ui, label, on, "Scroll to zoom, drag to move, double-click for 100% or fit") {
                    self.zoom = mode;
                }
            }
            if wide {
                ui.label(egui::RichText::new(format!("{:.0}%", self.shown_zoom * 100.0)).font(theme::mono(11.5)).color(theme::TEXT_HEADER)).on_hover_text("How large the photo shows now");
                ui::vdivider(ui);
            }
            if button(ui, if wide { "Before / after" } else { "A/B" }, self.ab_split, "Before on the left, after on the right; drag the divider") {
                self.ab_split = !self.ab_split;
            }
            if button(ui, "Clipping", self.clipping, "Mark blown highlights in red (all channels) or amber (some), and crushed blacks in blue") {
                self.clipping = !self.clipping;
            }
            if button(ui, "Faces", self.show_faces, "F. Show the faces found in this photo; click a face to name it") {
                self.show_faces = !self.show_faces;
                self.face_naming = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.remember && !self.split() && button(ui, if wide { "Filmstrip" } else { "Strip" }, self.layout.strip, "The other photos, in a strip under this one") {
                    self.layout.strip = !self.layout.strip;
                }
                if ui::button(ui, "Reset", egui::vec2(0.0, 26.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Everything back to how the photo came: sliders, crop, tools").clicked() {
                    self.reset_all();
                }
                let (redo_key, undo_key) = if cfg!(target_os = "macos") { ("Shift+Cmd+Z", "Cmd+Z") } else { ("Ctrl+Shift+Z or Ctrl+Y", "Ctrl+Z") };
                for (text, back, can, key) in [("Redo", false, self.can_redo(), redo_key), ("Undo", true, self.can_undo(), undo_key)] {
                    if ui.add_enabled_ui(can, |ui| ui::button(ui, text, egui::vec2(0.0, 26.0), ui::Look::ghost(), theme::font(12.0), None)).inner.on_hover_text(key).clicked() {
                        self.step_history(back);
                    }
                }
                if prefs::flag("photo_info", true) && prefs::hint_wanted() && ui.available_width() > 330.0 {
                    ui.label(ui::dim("Double-click label to reset • Drag canvas to pan", 11.5));
                }
            });
        });
    }

    /// The panels of the window for the room that shows, or the two, and what was asked for in them.
    pub fn draw_room(&mut self, ctx: &egui::Context, current: Option<&Path>) {
        self.filmstrip.set_grid(self.library_room() == Room::Choose && !self.one_photo);
        let action = match self.displays.now {
            displays::Displays::Beside => self.draw_beside(ctx, current),
            displays::Displays::Two => {
                let action = self.draw_library_window(ctx, current);
                let edit = self.in_room(Room::Edit, |app| app.draw_edit(ctx, current));
                action.or(edit)
            }
            displays::Displays::One if self.editing() => self.draw_edit(ctx, current),
            displays::Displays::One => {
                self.sync_profile();
                self.feed_scopes();
                egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::CANVAS)).show(ctx, |ui| self.draw_library(ui, current)).inner
            }
        };
        // (A batch export is switching photos by itself.)
        if let Some(action) = action.filter(|_| self.batch.is_none()) {
            self.apply_action(action, ctx);
        }
    }

    /// Edit: the tools at the right, the photo with its bar, and the filmstrip (which the photos
    /// beside it take the place of).
    pub fn draw_edit(&mut self, ctx: &egui::Context, current: Option<&Path>) -> Option<filmstrip::Action> {
        // A panel's width is remembered once it has finished sliding in.
        let settled = |id: &str| ctx.animate_bool(egui::Id::new(id).with("animation"), true) >= 1.0;
        let panel = egui::Frame::none().fill(theme::PANEL);
        let can_paste = self.clipboard.is_some();
        let mut action = None;
        egui::SidePanel::right("tools").exact_width(tools_column::WIDTH - 8.0).resizable(false).frame(panel.inner_margin(egui::Margin::symmetric(4.0, 6.0))).show(ctx, |ui| self.tools_column(ui));
        let right = egui::SidePanel::right("controls")
            .resizable(true)
            .default_width(if self.remember { self.layout.right_width.clamp(260.0, 600.0) } else { 300.0 })
            .width_range(260.0..=600.0)
            .frame(panel)
            .show_animated(ctx, self.show_right, |ui| self.edit_panel(ui));
        if let Some(r) = right.filter(|_| self.remember && self.show_right && settled("controls")) {
            self.layout.right_width = r.response.rect.width().round();
        }
        self.sync_profile();
        self.feed_scopes();
        if self.remember && self.layout.strip && !self.split() {
            action = self.strip_panel_under(ctx, current, can_paste);
        }
        egui::TopBottomPanel::bottom("photo_bar").exact_height(BAR).frame(egui::Frame::none().fill(theme::CANVAS).inner_margin(egui::Margin::symmetric(12.0, 0.0))).show_separator_line(false).show(ctx, |ui| self.photo_bar(ui));
        egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::CANVAS)).show(ctx, |ui| self.viewport(ui));
        action
    }

    /// Choose or Tag: the list at the left, the photos or people, the details at the right.
    pub fn draw_library(&mut self, ui: &mut egui::Ui, current: Option<&Path>) -> Option<filmstrip::Action> {
        let ctx = ui.ctx().clone();
        let all = ui.available_width();
        let split = self.split();
        let settled = |id: &str| ctx.animate_bool(egui::Id::new(id).with("animation"), true) >= 1.0;
        let panel = egui::Frame::none().fill(theme::PANEL);
        let can_paste = self.clipboard.is_some();
        let mut action = None;
        let tagging = self.tagging();
        if tagging && self.sharing.is_none() {
            self.tag_update(&ctx);
        }
        // (While faces are dragged, the list is there to drop them on.)
        let list_shown = self.show_left || (tagging && egui::DragAndDrop::has_payload_of_type::<DragFace>(&ctx));
        let left = egui::SidePanel::left("explorer")
            .resizable(true)
            .default_width(self.layout.left_width.clamp(180.0, 560.0))
            .width_range(180.0..=560.0)
            .frame(panel.inner_margin(egui::Margin::symmetric(8.0, 6.0)))
            .show_animated_inside(ui, list_shown, |ui| {
                if tagging {
                    self.tag_list(ui);
                    return None;
                }
                self.list_panel(ui)
            });
        if let Some(r) = left {
            if self.show_left && settled("explorer") {
                self.layout.left_width = r.response.rect.width().round();
            }
            if let Some(folder) = r.inner {
                self.filmstrip.set_folder(Some(&folder));
            }
        }
        let width = all;
        let details = self.details_shown(width) && (!tagging || self.on_person() || self.place_of_words());
        let right = egui::SidePanel::right("details")
            .resizable(true)
            .default_width(self.layout.details_width.clamp(200.0, 500.0))
            .width_range(200.0..=500.0)
            .frame(panel.inner_margin(egui::Margin::symmetric(12.0, 8.0)))
            .show_animated_inside(ui, details, |ui| self.details_panel(ui));
        if let Some(r) = right.filter(|_| details && settled("details")) {
            self.layout.details_width = r.response.rect.width().round();
        }
        let canvas = egui::Frame::none().fill(theme::CANVAS);
        if self.on_person() {
            egui::CentralPanel::default().frame(canvas.inner_margin(egui::Margin::symmetric(16.0, 0.0))).show_inside(ui, |ui| self.person_view_ui(ui));
        } else if tagging {
            egui::TopBottomPanel::bottom("tag_bar").exact_height(BAR + 2.0).frame(panel.fill(theme::ELEVATED).inner_margin(egui::Margin::symmetric(12.0, 0.0))).show_separator_line(false).show_inside(ui, |ui| self.tag_bar(ui));
            egui::CentralPanel::default().frame(canvas.inner_margin(egui::Margin::symmetric(16.0, 0.0))).show_inside(ui, |ui| self.tag_page(ui));
        } else {
            egui::TopBottomPanel::bottom("picked").exact_height(BAR + 2.0).frame(panel.fill(theme::ELEVATED).inner_margin(egui::Margin::symmetric(12.0, 0.0))).show_separator_line(false).show_inside(ui, |ui| {
                action = self.picked_bar(ui);
            });
            let (mut list, mut show, mut one) = (self.show_left, details, self.one_photo);
            egui::TopBottomPanel::top("photos_head").exact_height(BAR).frame(canvas.inner_margin(egui::Margin::symmetric(12.0, 0.0))).show_separator_line(false).show_inside(ui, |ui| {
                self.filmstrip.header(ui, current, &self.store, &mut list, &mut show, (!split).then_some(&mut one));
            });
            self.show_left = list;
            self.one_photo = one;
            if show != details {
                self.switch_details(width);
            }
            if self.filmstrip.grid() {
                egui::CentralPanel::default().frame(canvas.inner_margin(egui::Margin::symmetric(12.0, 0.0))).show_inside(ui, |ui| {
                    if let Some(a) = self.filmstrip.show(ui, current, &self.store, can_paste) {
                        action = Some(a);
                    }
                });
            } else {
                action = self.strip_panel(ui, current, can_paste).or(action);
                egui::CentralPanel::default().frame(canvas).show_inside(ui, |ui| self.viewport(ui));
            }
        }
        action
    }

    /// The filmstrip under the photo, with its height remembered.
    fn strip_panel(&mut self, ui: &mut egui::Ui, current: Option<&Path>, can_paste: bool) -> Option<filmstrip::Action> {
        let strip = self.strip_frame().show_inside(ui, |ui| self.filmstrip.show(ui, current, &self.store, can_paste));
        self.layout.strip_height = strip.response.rect.height().round();
        strip.inner
    }

    fn strip_panel_under(&mut self, ctx: &egui::Context, current: Option<&Path>, can_paste: bool) -> Option<filmstrip::Action> {
        let strip = self.strip_frame().show(ctx, |ui| self.filmstrip.show(ui, current, &self.store, can_paste));
        self.layout.strip_height = strip.response.rect.height().round();
        strip.inner
    }

    fn strip_frame(&self) -> egui::TopBottomPanel {
        let height = if self.layout.strip_height > 0.0 { self.layout.strip_height } else { filmstrip::PANEL_HEIGHT };
        egui::TopBottomPanel::bottom("filmstrip")
            .resizable(true)
            .default_height(height.clamp(filmstrip::MIN_HEIGHT, filmstrip::MAX_HEIGHT))
            .height_range(filmstrip::MIN_HEIGHT..=filmstrip::MAX_HEIGHT)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10.0, 0.0)))
    }
}
