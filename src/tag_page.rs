//! How the Tag room draws faces (see tag.rs): tiles, a list, sets of look-alikes, and one group at
//! a time; the rows above them, and the bar below.

use super::tag::*;
use super::*;
use library::{Group, GroupFace};

/// Tiles at least this wide have a box for the name under them.
const NAMING_FROM: f32 = 108.0;
/// Faces drawn wider than this are cut from the photo; smaller ones are there at once.
const SHARP_FROM: f32 = 84.0;
const GAP: f32 = 10.0;
/// A row of the list, and a face in it.
const LINE: f32 = 58.0;
const FACE: f32 = 46.0;
/// From here up someone looks clearly like a named person; below it, only maybe.
const CLEARLY: f32 = 0.5;
/// The part of a set of look-alikes that holds its name and buttons.
const SET_SIDE: f32 = 230.0;

/// A row of the page: a heading, a row of tiles (from one place on the page to another), a line of
/// the list, or a set of look-alikes with so many tiles in a row.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Row {
    Head(usize),
    Tiles(usize, usize),
    Line(usize),
    Set(usize, usize),
    End,
}

/// "December 29, 2026" from 20261229.
fn day_text(day: u32) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    match MONTHS.get((day / 100 % 100).wrapping_sub(1) as usize) {
        Some(month) => format!("{month} {}, {}", day % 100, day / 10_000),
        None => (day / 10_000).to_string(),
    }
}

/// "2009 – 2026", or one year.
fn years_text(g: &Group) -> String {
    match (g.first.map(|d| d / 10_000), g.last.map(|d| d / 10_000)) {
        (Some(a), Some(b)) if a != b => format!("{a} \u{2013} {b}"),
        (_, Some(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// How much of a picture the largest face fills.
fn share_text(g: &Group) -> String {
    let percent = g.largest * 100.0;
    if percent < 1.0 { "less than 1%".to_owned() } else { format!("{percent:.0}%") }
}

/// Where the columns of the list are, for a width: those that don't fit are left out.
struct Columns {
    faces: usize,
    name: (f32, f32),
    photos: f32,
    days: Option<f32>,
    seen: Option<f32>,
    with: Option<(f32, f32)>,
    like: Option<f32>,
}

impl Columns {
    fn of(width: f32, picks: bool, likes: bool) -> Self {
        let mut left = width - if picks { 36.0 } else { 8.0 } - 70.0;
        let mut take = |wanted: f32, keep: f32| {
            let fits = left - wanted >= keep;
            if fits {
                left -= wanted;
            }
            fits
        };
        // The name and two faces come first; then the days, whom they look like, when they were
        // seen, whom with; what is left goes to more faces.
        let least = 150.0 + 2.0 * (FACE + 4.0) + 24.0;
        let days = take(64.0, least);
        let like = likes && take(210.0, least);
        let seen = take(110.0, least);
        let with = take(170.0, least);
        let name = (left * 0.4).clamp(130.0, 230.0);
        let faces = (((left - name - 24.0) / (FACE + 4.0)).floor().max(1.0) as usize).min(8);
        let mut x = if picks { 36.0 } else { 8.0 } + faces as f32 * (FACE + 4.0) + 8.0;
        let mut next = |wide: f32| {
            let at = x;
            x += wide;
            at
        };
        let name = (next(name + 16.0), name);
        let photos = next(70.0);
        let days = days.then(|| next(64.0));
        let seen = seen.then(|| next(110.0));
        let with = with.then(|| (next(170.0), 160.0));
        let like = like.then(|| next(210.0));
        Columns { faces, name, photos, days, seen, with, like }
    }
}

/// A row of the page as tall as it is drawn.
fn rows(tag: &Tag, width: f32, side: f32, columns: usize, cell: f32, list: bool) -> Vec<(f32, Row)> {
    let mut rows = Vec::new();
    let mut y = 0.0;
    let mut add = |row: Row, tall: f32| {
        rows.push((y, row));
        y += tall;
    };
    for (i, s) in tag.sections.iter().enumerate() {
        if tag.arrange == Arrange::Alike && tag.place == Place::Unnamed && tag.view != View::One {
            if s.ids.first().is_some_and(|id| tag.put_away.contains(id)) {
                continue;
            }
            let across = (((width - SET_SIDE - 24.0 + GAP) / (side + GAP)).floor() as usize).max(1);
            let tall = s.ids.len().div_ceil(across) as f32 * (side + 22.0 + GAP) - GAP;
            add(Row::Set(i, across), tall.max(132.0) + 34.0);
            continue;
        }
        if !s.title.is_empty() {
            add(Row::Head(i), if s.named.is_empty() && s.only_here.is_empty() { 40.0 } else { 62.0 });
        }
        let end = s.from + s.ids.len();
        if list {
            (s.from..end).for_each(|index| add(Row::Line(index), LINE));
        } else {
            (s.from..end).step_by(columns).for_each(|from| add(Row::Tiles(from, (from + columns).min(end)), cell + GAP));
        }
    }
    add(Row::End, 0.0);
    rows
}

impl App {
    /// The best face of a group, cut from its photo.
    pub fn paint_face(&mut self, ui: &egui::Ui, rect: egui::Rect, face: Option<&GroupFace>, faded: bool) {
        ui.painter().rect_filled(rect, 5.0, theme::WELL);
        let Some(face) = face else { return };
        // The small one is there at once; the sharp one takes its place when it is ready.
        let small = self.face_texture(ui.ctx(), Some(&(face.key.clone(), face.n)));
        let sharp = if rect.width() > SHARP_FROM || small.is_none() { self.people_pictures.card_face(&face.photo, face.area) } else { None };
        if let Some(t) = sharp.or(small) {
            let tint = if faded { egui::Color32::from_white_alpha(110) } else { egui::Color32::WHITE };
            egui::Image::new(&t).rounding(5.0).tint(tint).paint_at(ui, rect);
        }
    }

    /// Tag, middle: the people named, the faces to go through, or the keywords.
    pub fn tag_page(&mut self, ui: &mut egui::Ui) {
        freeze::step("tag page");
        if self.sharing.is_some() {
            return;
        }
        self.people_pictures.poll(ui.ctx());
        self.face_loads_left = 24;
        if self.tag.place.words() {
            return self.words_page(ui);
        }
        if self.tag.place == Place::ToCheck {
            return self.check_page(ui);
        }
        self.tag_head(ui);
        if self.tag.groups.is_none() {
            ui.add_space(20.0);
            ui.label(ui::dim("Reading the people in the library\u{2026}", 13.0));
            return;
        }
        if self.tag.looking() {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(theme::ACCENT));
                ui.label(ui::dim("Looking for groups that may be the same person\u{2026}", 13.0));
            });
            return;
        }
        if self.tag.shown() == 0 {
            self.nobody_here(ui);
            return;
        }
        let mut ask = None;
        if !ui.ctx().wants_keyboard_input() && self.tag.question.is_none() {
            let sets = self.tag.arrange == Arrange::Alike;
            if self.tag.place != Place::People && self.tag.view != View::One && !sets && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) {
                let all = (0..self.tag.shown()).filter_map(|i| self.tag.id_at(i)).filter(|id| !self.tag.done.contains_key(id)).collect();
                self.tag.picked = all;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.tag.picked.clear();
            }
        }
        if self.tag.view_now() == View::One {
            self.tag_one(ui, &mut ask);
        } else {
            self.tag_rows(ui, &mut ask);
        }
        if let Some(ask) = ask {
            self.tag_do(ask, ui.ctx());
        }
    }

    /// Why the page is empty.
    fn nobody_here(&mut self, ui: &mut egui::Ui) {
        ui.add_space(20.0);
        let none = self.tag.counts == (0, 0, 0);
        let looking = self.library.reading().map(|(read, total, _)| format!("Develop is looking for faces: {} of {} photos so far. They show here as they are found.", thousands(read), thousands(total)));
        let text = match self.tag.place {
            Place::Aside => "Nobody is set aside. Set strangers aside under To go through, and they wait here, out of the way.",
            _ if none && looking.is_some() => looking.as_deref().unwrap_or_default(),
            _ if none => "Faces found in your library's photos come here, for you to name. Add a folder under Library in Choose, and Develop looks for them in the background.",
            Place::People if self.tag.counts.0 == 0 => "Nobody has a name yet. Type a name under a face, and they come here.",
            Place::People => "No one by that name.",
            _ if self.tag.counts.1 == 0 => "Everyone found has a name or is set aside.",
            _ if self.tag.arrange == Arrange::Alike => "No two of the groups shown look like the same person.",
            _ => "Nobody fits all of that. Take something off Show only above.",
        };
        ui.add(egui::Label::new(ui::dim(text, 13.0)).wrap(true));
        if self.tag.place == Place::People && self.tag.counts.0 == 0 && self.tag.counts.1 > 0 {
            ui.add_space(10.0);
            if ui::button(ui, "Show the faces without a name", egui::vec2(0.0, 30.0), ui::Look::teal(), theme::font(13.0), None).clicked() {
                self.tag.go(Place::Unnamed);
            }
        }
    }

    /// The rows above the faces: what this is, how it is shown, and what is left out.
    fn tag_head(&mut self, ui: &mut egui::Ui) {
        let place = self.tag.place;
        let people = place == Place::People;
        ui.add_space(9.0);
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            let title = match place {
                Place::People => "People",
                Place::Aside => "Set aside",
                _ => "Unnamed faces",
            };
            ui.label(egui::RichText::new(title).font(theme::bold(16.0)).color(theme::TEXT_BRIGHT));
            let all = self.tag.in_place();
            let text = if !people {
                many(all, "group")
            } else if self.tag.find.trim().is_empty() {
                format!("{} named", thousands(all))
            } else {
                format!("{} of {} named", thousands(self.tag.shown()), thousands(all))
            };
            let label = ui.label(ui::dim(text, 12.0));
            if let Some(alone) = self.tag.groups.as_ref().map(|g| g.alone).filter(|n| !people && *n > 0) {
                label.on_hover_text(format!("{} in one photo only {} not listed. Open the photo in Choose to see who is in it.", many(alone, "more face"), if alone == 1 { "is" } else { "are" }));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let views: &[(View, &str, &str)] = &[
                    (View::One, "One at a time", "One group at a time, with several of its faces"),
                    (View::List, "List", "One under the other, with more about each"),
                    (View::Tiles, "Tiles", "Faces side by side"),
                ];
                for (view, text, hint) in views.iter().skip(people as usize) {
                    let look = if self.tag.view_now() == *view { ui::Look::teal() } else { ui::Look::bordered() };
                    if ui::button(ui, text, egui::vec2(0.0, 26.0), look, theme::font(12.0), None).on_hover_text(*hint).clicked() {
                        if people {
                            self.tag.people_view = *view;
                        } else {
                            self.tag.view = *view;
                            self.tag.picked.clear();
                            self.tag.typing = None;
                        }
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(26.0);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 5.0);
            if people {
                ui.add(egui::TextEdit::singleline(&mut self.tag.find).id_source("tag_find").hint_text("Find a person").desired_width(170.0));
            }
            let now = self.tag.sort_now();
            let mut to = now;
            let allowed = if people { &PEOPLE_SORTS } else { &UNNAMED_SORTS };
            let text = SORTS.iter().find(|s| s.0 == now).map_or("", |s| s.1);
            egui::ComboBox::from_id_source("tag_sort").width(150.0).height(320.0).selected_text(format!("Sort: {text}")).show_ui(ui, |ui| {
                for (sort, text, hint) in SORTS.iter().filter(|s| allowed.contains(&s.0)) {
                    ui.selectable_value(&mut to, *sort, *text).on_hover_text(*hint);
                }
            });
            if to != now {
                self.set_sort(to);
            }
            if place == Place::Unnamed && self.tag.view != View::One {
                let mut arrange = self.tag.arrange;
                let text = ARRANGES.iter().find(|a| a.0 == arrange).map_or("", |a| a.1);
                egui::ComboBox::from_id_source("tag_arrange").width(150.0).selected_text(format!("Arrange by: {text}")).show_ui(ui, |ui| {
                    for (a, text) in ARRANGES {
                        ui.selectable_value(&mut arrange, a, text);
                    }
                });
                if arrange != self.tag.arrange {
                    self.tag.arrange = arrange;
                    self.tag.settle();
                }
            }
            let sets = place == Place::Unnamed && self.tag.arrange == Arrange::Alike;
            if self.tag.view_now() == View::Tiles || (sets && self.tag.view == View::List) {
                let size = if people { &mut self.tag.people_size } else { &mut self.tag.size };
                ui.spacing_mut().slider_width = 110.0;
                ui.add(egui::Slider::new(size, TILE_MIN..=TILE_MAX).show_value(false)).on_hover_text("How large the faces are");
            }
            let done = self.tag.done.len();
            if done > 0 {
                if ui::button(ui, &format!("Put away the {} named", thousands(done)), egui::vec2(0.0, 24.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Those you just named keep their place until you do this, so nothing moves while you go through them").clicked() {
                    self.tag.settle();
                }
            } else if self.tag.stale && ui::button(ui, "Bring up to date", egui::vec2(0.0, 24.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("More faces were found or changed since this was put in order. It stays as it is until you do this.").clicked() {
                self.tag.settle();
            }
        });
        if place == Place::Unnamed {
            ui.add_space(5.0);
            self.show_only(ui);
        }
        ui.add_space(8.0);
    }

    fn set_sort(&mut self, to: Sort) {
        if self.tag.place == Place::People {
            self.tag.people_sort = to;
        } else {
            self.tag.sort = to;
        }
        self.tag.settle();
    }

    /// Show only: leave out groups by what is known of them.
    fn show_only(&mut self, ui: &mut egui::Ui) {
        let mut only = self.tag.only.clone();
        let Some(groups) = self.tag.groups.clone() else { return };
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(26.0);
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
            // (Drawn once it is known where the buttons beside it are.)
            let label = |ui: &egui::Ui, text: &str| ui.painter().layout_no_wrap(text.to_owned(), theme::font(12.0), theme::TEXT_HEADER);
            let galley = label(ui, "Show only");
            let (space, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
            let middle = std::cell::Cell::new((0.0, 0.0));
            // A button that opens a menu, and once something is chosen, × to take it off.
            let chip = |ui: &mut egui::Ui, text: &str, on: bool, hint: &str, menu: &mut dyn FnMut(&mut egui::Ui)| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    let look = if on { ui::Look::teal() } else { ui::Look::bordered() };
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = look.fill;
                    ui.visuals_mut().widgets.inactive.bg_stroke = look.border;
                    let text = egui::RichText::new(text).font(theme::font(12.0)).color(look.text);
                    let shown = ui.menu_button(text, |ui| {
                        ui.set_min_width(190.0);
                        menu(ui);
                    });
                    let y = shown.response.on_hover_text(hint).rect.center().y;
                    let first = if middle.get().0 == 0.0 { y } else { middle.get().0 };
                    middle.set((first, y));
                    on && ui::button(ui, "×", egui::vec2(20.0, 22.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Take this off").clicked()
                })
                .inner
            };
            // The usual numbers, and any other.
            let number = |ui: &mut egui::Ui, value: &mut u32, choices: &[u32], suffix: &str, most: u32| {
                for n in choices {
                    if ui.selectable_label(*value == *n, format!("{n}{suffix}")).clicked() {
                        *value = *n;
                        ui.close_menu();
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Another number");
                    ui.add(egui::DragValue::new(value).clamp_range(0..=most));
                });
            };
            let text = match only.days {
                0 => "+ Days".to_owned(),
                n => format!("On {}", many(n as usize, "day") + if n > 1 { " or more" } else { "" }),
            };
            if chip(ui, &text, only.days > 0, "Seen on at least so many different days", &mut |ui| number(ui, &mut only.days, &[2, 3, 5, 10, 20], " days or more", 9999)) {
                only.days = 0;
            }
            let text = match only.photos {
                0 => "+ Photos".to_owned(),
                n => format!("In {}", many(n as usize, "photo") + if n > 1 { " or more" } else { "" }),
            };
            if chip(ui, &text, only.photos > 0, "In at least so many photos", &mut |ui| number(ui, &mut only.photos, &[3, 5, 10, 20, 50], " photos or more", 99_999)) {
                only.photos = 0;
            }
            let text = match only.years {
                None => "+ Years".to_owned(),
                Some(Years::LastFrom(y)) => format!("Seen in {y} or later"),
                Some(Years::LastBefore(y)) => format!("Not seen since {y} began"),
                Some(Years::FirstFrom(y)) => format!("First seen in {y} or later"),
            };
            let years = &self.tag.years;
            if chip(ui, &text, only.years.is_some(), "By when they were first or last seen", &mut |ui| {
                let kinds: [(&str, fn(u32) -> Years); 3] = [("Seen in this year or later", Years::LastFrom), ("Not seen since this year began", Years::LastBefore), ("First seen in this year or later", Years::FirstFrom)];
                for (text, kind) in kinds {
                    ui.menu_button(text, |ui| {
                        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                            for &y in years {
                                if ui.selectable_label(only.years == Some(kind(y)), y.to_string()).clicked() {
                                    only.years = Some(kind(y));
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                }
            }) {
                only.years = None;
            }
            let last = |p: &Path| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
            let find = &mut self.tag.menu_find;
            let text = only.folder.as_ref().map_or("+ Folder".to_owned(), |f| last(f));
            if chip(ui, &text, only.folder.is_some(), "In photos of one folder, and the folders in it", &mut |ui| {
                ui.add(egui::TextEdit::singleline(find).hint_text("Find a folder").desired_width(280.0));
                let typed = find.trim().to_lowercase();
                // The folders with faces, and those they are in, up to the library's own.
                let mut all: Vec<&Path> = groups.folders.iter().map(PathBuf::as_path).collect();
                let parents: Vec<&Path> = all.iter().filter_map(|f| f.parent()).collect();
                all.extend(parents);
                all.retain(|f| f.file_name().is_some() && (typed.is_empty() || last(f).to_lowercase().contains(&typed)));
                all.sort();
                all.dedup();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    ui.set_min_width(280.0);
                    for f in all.iter().take(200) {
                        if ui.selectable_label(only.folder.as_deref() == Some(*f), last(f)).on_hover_text(f.display().to_string()).clicked() {
                            only.folder = Some(f.to_path_buf());
                            ui.close_menu();
                        }
                    }
                    if all.len() > 200 {
                        ui.label(ui::dim("Type part of its name to see the rest", 11.5));
                    }
                });
            }) {
                only.folder = None;
            }
            let name = |id: u32| groups.get(id).and_then(|g| g.name.clone()).unwrap_or_default();
            let text = only.with.map_or("+ Seen with".to_owned(), |id| format!("Seen with {}", name(id)));
            if chip(ui, &text, only.with.is_some(), "Often in the same photos as someone you named", &mut |ui| {
                ui.add(egui::TextEdit::singleline(find).hint_text("Find a person").desired_width(200.0));
                let typed = find.trim().to_lowercase();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    ui.set_min_width(200.0);
                    for g in groups.list.iter().take_while(|g| g.name.is_some()).filter(|g| typed.is_empty() || g.name.as_ref().is_some_and(|n| n.to_lowercase().contains(&typed))).take(200) {
                        if ui.selectable_label(only.with == Some(g.id), g.name.as_deref().unwrap_or_default()).clicked() {
                            only.with = Some(g.id);
                            ui.close_menu();
                        }
                    }
                });
            }) {
                only.with = None;
            }
            let text = match only.share {
                0 => "+ Face size".to_owned(),
                n => format!("Filling {n}% or more"),
            };
            if chip(ui, &text, only.share > 0, "A face that fills at least this much of a picture", &mut |ui| number(ui, &mut only.share, &[1, 3, 5, 10, 20], "% of the picture or more", 100)) {
                only.share = 0;
            }
            ui.painter().galley(egui::pos2(space.left(), middle.get().0 - galley.size().y / 2.0), galley, theme::TEXT_HEADER);
            if only != self.tag.only {
                self.tag.only = only.clone();
                self.tag.settle();
            }
            if only != Only::default() || self.tag.arrange == Arrange::Alike {
                let sets = self.tag.arrange == Arrange::Alike && self.tag.view != View::One;
                let shown: std::collections::HashSet<u32> = self.tag.sections.iter().flat_map(|s| s.ids.iter().copied()).collect();
                let text = if sets { format!("{} in {}", many(shown.len(), "group"), many(self.tag.sections.len(), "set")) } else { format!("{} shown, {} left out", thousands(shown.len()), thousands(self.tag.in_place().saturating_sub(shown.len()))) };
                if !self.tag.looking() {
                    let galley = label(ui, &text);
                    let (space, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                    // (Beside the last button, or alone in the next row.)
                    let y = if (space.center().y - middle.get().1).abs() < 13.0 { middle.get().1 } else { space.center().y };
                    ui.painter().galley(egui::pos2(space.left(), y - galley.size().y / 2.0), galley, theme::TEXT_HEADER);
                }
            }
        });
    }

    /// Everything but one at a time: headings with tiles, lines or sets. Only what is on screen
    /// is made and drawn.
    fn tag_rows(&mut self, ui: &mut egui::Ui, ask: &mut Option<Ask>) {
        let people = self.tag.place == Place::People;
        let list = self.tag.view_now() == View::List;
        let sets = self.tag.place == Place::Unnamed && self.tag.arrange == Arrange::Alike;
        let picks = !people;
        let width = ui.available_width() - 12.0;
        let columns = Columns::of(width, picks, self.tag.place == Place::Unnamed);
        if list && !sets {
            self.list_headings(ui, &columns);
        }
        let key = (self.tag.place, self.tag.view_now(), self.tag.arrange, self.tag.sort_now());
        let shown = egui::ScrollArea::vertical().id_source(("tag_rows", format!("{key:?}"))).auto_shrink([false, false]).show(ui, |ui| {
            let wish = if people { self.tag.people_size } else { self.tag.size };
            let across = (((width + GAP) / (wish + GAP)).floor() as usize).max(1);
            // (A row filled edge to edge, unless there are too few to fill one.)
            let side = if self.tag.shown() >= across && !sets { (width - GAP * (across - 1) as f32) / across as f32 } else { wish.min(width) };
            let naming = !people && side >= NAMING_FROM;
            let cell = egui::vec2(side, side + if naming { 34.0 } else { 22.0 });
            let key = (self.tag.version, width.to_bits(), side.to_bits(), list);
            if self.tag.rows_key != key {
                self.tag.rows = rows(&self.tag, width, side, across, cell.y, list);
                self.tag.rows_key = key;
            }
            let tall = self.tag.rows.last().map_or(0.0, |r| r.0);
            let (all, _) = ui.allocate_exact_size(egui::vec2(width, tall), egui::Sense::hover());
            let clip = ui.clip_rect();
            let first = self.tag.rows.partition_point(|r| r.0 <= clip.top() - all.top()).saturating_sub(1);
            let mut at = first;
            while let Some(&(y, row)) = self.tag.rows.get(at) {
                let top = all.top() + y;
                if top > clip.bottom() || row == Row::End {
                    break;
                }
                let next = self.tag.rows.get(at + 1).map_or(tall, |r| r.0);
                let rect = egui::Rect::from_min_max(egui::pos2(all.left(), top), egui::pos2(all.right(), all.top() + next));
                match row {
                    Row::Head(s) => self.tag_heading(ui, rect, s, ask),
                    Row::Tiles(from, to) => {
                        for index in from..to {
                            let min = rect.min + egui::vec2((index - from) as f32 * (side + GAP), 0.0);
                            self.tag_tile(ui, egui::Rect::from_min_size(min, cell), index, naming, ask);
                        }
                    }
                    Row::Line(index) => self.tag_line(ui, rect, index, &columns, picks, ask),
                    Row::Set(s, across) => self.tag_set(ui, rect, s, across, side, ask),
                    Row::End => {}
                }
                at += 1;
            }
        });
        self.tag.scrolled = shown.state.offset.y > 4.0;
    }

    /// The headings of the list: a click sorts by them.
    fn list_headings(&mut self, ui: &mut egui::Ui, columns: &Columns) {
        let people = self.tag.place == Place::People;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
        let now = self.tag.sort_now();
        let mut to = None;
        let mut heading = |x: f32, text: &str, sorts: &[Sort]| {
            let on = sorts.contains(&now);
            let color = if on { theme::TEXT_BRIGHT } else { theme::TEXT_HEADER };
            let galley = ui.painter().layout_no_wrap(text.to_owned(), theme::font(11.5), color);
            let at = egui::pos2(rect.left() + x, rect.center().y - galley.size().y / 2.0);
            let place = egui::Rect::from_min_size(at, galley.size());
            ui.painter().galley(at, galley, color);
            if on {
                ui::draw_icon(ui.painter(), ui::Icon::ChevronDown, egui::Rect::from_center_size(egui::pos2(place.right() + 9.0, place.center().y), egui::vec2(7.0, 7.0)), color);
            }
            if sorts.is_empty() {
                return;
            }
            let response = ui.interact(place.expand(5.0), ui.id().with(("tag-heading", x as i32)), egui::Sense::click()).on_hover_text("Click to sort by this");
            if response.clicked() {
                // (Clicked again: the other way round, where there is one.)
                let next = sorts.iter().position(|s| *s == now).map_or(0, |i| (i + 1) % sorts.len());
                to = Some(sorts[next]);
            }
        };
        heading(columns.name.0, "Name", if people { &[Sort::Name] } else { &[] });
        heading(columns.photos, "Photos", if people { &[Sort::MostPhotos, Sort::FewestPhotos] } else { &[Sort::MostPhotos] });
        if let Some(x) = columns.days {
            heading(x, "Days", &[Sort::MostDays]);
        }
        if let Some(x) = columns.seen {
            heading(x, "First, last seen", &[Sort::SeenLast, Sort::SeenFirst, Sort::MostYears]);
        }
        if let Some((x, _)) = columns.with {
            heading(x, "Often seen with", &[]);
        }
        if let Some(x) = columns.like {
            heading(x, "Looks like", &[Sort::MostLike]);
        }
        ui.painter().hline(rect.x_range(), rect.bottom(), theme::divider());
        if let Some(to) = to {
            self.set_sort(to);
        }
    }

    fn tag_heading(&mut self, ui: &mut egui::Ui, rect: egui::Rect, section: usize, ask: &mut Option<Ask>) {
        let Some(s) = self.tag.sections.get(section) else { return };
        let line = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 8.0), egui::vec2(rect.width(), 24.0));
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let title = painter.text(line.left_center(), egui::Align2::LEFT_CENTER, &s.title, theme::bold(13.5), theme::TEXT_BRIGHT);
        painter.text(egui::pos2(title.right() + 10.0, line.center().y), egui::Align2::LEFT_CENTER, many(s.ids.len(), "group"), theme::font(12.0), theme::FADED);
        if !s.hint.is_empty() {
            ui.interact(title, ui.id().with(("tag-head", section)), egui::Sense::hover()).on_hover_text(&s.hint);
        }
        if !s.named.is_empty() {
            painter.text(egui::pos2(rect.left(), line.bottom() + 10.0), egui::Align2::LEFT_CENTER, format!("Already named here: {}", s.named.join(", ")), theme::font(12.0), theme::TEXT_HEADER);
        }
        let only: Vec<u32> = s.only_here.iter().copied().filter(|id| !self.tag.done.contains_key(id)).collect();
        if !only.is_empty() && rect.width() > 420.0 {
            let which = format!("seen only in \u{201c}{}\u{201d}", s.title);
            let spot = egui::Rect::from_min_max(egui::pos2(rect.right() - 260.0, line.top()), egui::pos2(rect.right(), line.bottom() + 2.0));
            ui.allocate_ui_at_rect(spot, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::button(ui, "Set aside everyone seen only here\u{2026}", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(format!("{} in no other folder. Develop asks first.", many(only.len(), "group"))).clicked() {
                        *ask = Some(Ask::Question(Question::Aside(only.clone(), which.clone())));
                    }
                });
            });
        }
    }

    /// The fact that the page is sorted by, for under a tile.
    fn fact(&self, id: u32) -> String {
        let photos = |n: u32| many(n as usize, "photo");
        let Some(g) = self.tag.group(id) else { return self.tag.done.get(&id).map(|d| photos(d.photos)).unwrap_or_default() };
        let text = match self.tag.sort_now() {
            Sort::MostDays if g.days > 0 => many(g.days as usize, "day"),
            Sort::SeenLast | Sort::SeenFirst => g.last.map(day_text).unwrap_or_default(),
            Sort::MostYears => years_text(g),
            Sort::Largest => format!("{} of a picture", share_text(g)),
            Sort::MostLike => self.tag.like.get(&id).and_then(|(p, how)| Some((self.tag.group(*p)?.name.clone()?, *how))).map(|(n, how)| if how >= CLEARLY { format!("{n}?") } else { format!("Maybe {n}?") }).unwrap_or_default(),
            _ => String::new(),
        };
        if text.is_empty() { photos(g.photos) } else { text }
    }

    fn tag_tile(&mut self, ui: &mut egui::Ui, rect: egui::Rect, index: usize, naming: bool, ask: &mut Option<Ask>) {
        let Some(id) = self.tag.id_at(index) else { return };
        let side = rect.width();
        let people = self.tag.place == Place::People;
        let face = egui::Rect::from_min_size(rect.min, egui::Vec2::splat(side));
        let sense = if people { rect } else { face };
        let response = ui.interact(sense, ui.id().with(("tag-face", id, index)), egui::Sense::click());
        let done = self.tag.done.get(&id).map(|d| d.name.clone());
        let picked = self.tag.picked.contains(&id);
        let faces = self.faces_of_group(id, ui.ctx());
        self.paint_face(ui, face, faces.first(), done.is_some());
        let painter = ui.painter().clone();
        if picked {
            painter.rect_stroke(face.expand(2.0), 6.0, egui::Stroke::new(2.0_f32, theme::TEAL));
        } else if response.hovered() {
            painter.rect_stroke(face.expand(1.0), 6.0, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(90)));
        }
        // A check mark to pick several with, as on the photos in Choose.
        let check = egui::Rect::from_center_size(face.right_top() + egui::vec2(-14.0, 14.0), egui::vec2(18.0, 18.0));
        let on_check = !people && response.hover_pos().or(response.interact_pointer_pos()).is_some_and(|p| check.expand(4.0).contains(p));
        if !people && done.is_none() && (picked || response.hovered()) {
            let border = if on_check { theme::TEXT_BRIGHT } else { egui::Color32::from_white_alpha(130) };
            painter.rect(check, 4.0, if picked { theme::SELECTED } else { egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0) }, egui::Stroke::new(1.2_f32, border));
            if picked {
                ui::draw_icon(&painter, ui::Icon::Check, check.shrink(3.0), theme::TEXT_BRIGHT);
            }
        }
        let under = egui::Rect::from_min_max(egui::pos2(face.left(), face.bottom() + 4.0), rect.max);
        let line = painter.with_clip_rect(under.intersect(ui.clip_rect()));
        if people {
            let fact = match self.tag.people_sort {
                Sort::Name | Sort::MostPhotos | Sort::FewestPhotos => thousands(self.tag.group(id).map_or(0, |g| g.photos) as usize),
                _ => self.fact(id),
            };
            let n = line.layout_no_wrap(fact, theme::font(11.0), theme::FADED);
            let left = egui::Rect::from_min_max(under.min, egui::pos2(under.right() - n.size().x - 8.0, under.bottom()));
            line.galley(egui::pos2(under.right() - n.size().x, under.center().y - n.size().y / 2.0), n, theme::FADED);
            line.with_clip_rect(left.intersect(ui.clip_rect())).text(left.left_center(), egui::Align2::LEFT_CENTER, self.tag.name_of(id).unwrap_or_default(), theme::font(12.5), theme::TEXT_BRIGHT);
        } else if let Some(name) = &done {
            ui::draw_icon(&line, ui::Icon::Check, egui::Rect::from_center_size(egui::pos2(under.left() + 8.0, under.center().y), egui::vec2(12.0, 12.0)), theme::TEAL);
            line.text(egui::pos2(under.left() + 20.0, under.center().y), egui::Align2::LEFT_CENTER, name, theme::font(12.0), theme::TEAL);
        } else if naming {
            self.tag_name_field(ui, under, index, id, ask);
        } else {
            line.text(under.left_center(), egui::Align2::LEFT_CENTER, self.fact(id), theme::font(10.5), theme::FADED);
        }
        if response.double_clicked() && !on_check && done.is_none() {
            *ask = Some(Ask::Open(id));
        } else if response.clicked() {
            if people || done.is_some() {
                *ask = Some(Ask::Open(id));
            } else {
                self.tag.pick(index, ui.input(|i| i.modifiers), on_check);
            }
        }
        self.tag_menu(response, face, id, ask);
    }

    /// The box for an unnamed group's name: only the one being typed in is a real text box.
    fn tag_name_field(&mut self, ui: &mut egui::Ui, rect: egui::Rect, index: usize, id: u32, ask: &mut Option<Ask>) {
        let field = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 26.0));
        if self.tag.typing == Some((id, index)) {
            let names = std::mem::take(&mut self.tag.names);
            let (text, focus) = (&mut self.tag.text, &mut self.tag.focus);
            let given = ui.allocate_ui_at_rect(field, |ui| name_box(ui, egui::Id::new(("tag-name", id, index)), text, focus, &names, field.width(), "Name")).inner;
            self.tag.names = names;
            if let Some(name) = given {
                *ask = Some(Ask::Name(vec![id], name, self.tag.next_unnamed(index).map_or(Next::Stay, Next::At)));
            }
            return;
        }
        let response = ui.interact(field, ui.id().with(("tag-field", id, index)), egui::Sense::click());
        let border = if response.hovered() { egui::Color32::from_white_alpha(90) } else { egui::Color32::from_white_alpha(28) };
        ui.painter().rect(field, 4.0, theme::WELL, egui::Stroke::new(1.0_f32, border));
        let hint = ui.painter().text(field.left_center() + egui::vec2(7.0, 0.0), egui::Align2::LEFT_CENTER, "Name", theme::font(12.0), theme::FADED);
        if self.tag.view == View::Tiles {
            let room = field.right() - 7.0 - hint.right() - 8.0;
            let galley = |text: String| ui.painter().layout_no_wrap(text, theme::font(10.5), theme::FADED);
            let mut fact = galley(self.fact(id));
            if fact.size().x > room {
                fact = galley(thousands(self.tag.group(id).map_or(0, |g| g.photos) as usize));
            }
            ui.painter().galley(egui::pos2(field.right() - 7.0 - fact.size().x, field.center().y - fact.size().y / 2.0), fact, theme::FADED);
        }
        if response.on_hover_text("Click to type who this is; Enter goes on to the next.").clicked() {
            self.tag.type_name(id, index);
        }
    }

    /// What is known of a group, for the tip when pointing at it.
    fn about_group(&self, id: u32) -> Vec<String> {
        let Some(g) = self.tag.group(id) else { return Vec::new() };
        let mut lines = vec![match g.days {
            0 => many(g.photos as usize, "photo"),
            d => format!("{} on {}", many(g.photos as usize, "photo"), many(d as usize, "day")),
        }];
        match (g.first, g.last) {
            (Some(a), Some(b)) if a != b => lines.push(format!("{} to {}", day_text(a), day_text(b))),
            (Some(a), _) => lines.push(day_text(a)),
            _ => {}
        }
        let with: Vec<&str> = g.with.iter().filter_map(|(p, _)| self.tag.group(*p)?.name.as_deref()).take(4).collect();
        if !with.is_empty() {
            lines.push(format!("Often seen with {}", with.join(", ")));
        }
        lines
    }

    fn tag_menu(&mut self, response: egui::Response, faces_at: egui::Rect, id: u32, ask: &mut Option<Ask>) {
        // The tip only for the one under the pointer: larger, with more of their faces.
        let response = if response.hover_pos().is_some_and(|p| faces_at.contains(p)) {
            let faces = self.faces_of_group(id, &response.ctx);
            response.on_hover_ui(|ui| {
                ui.set_max_width(340.0);
                if let Some(name) = self.tag.name_of(id) {
                    ui.label(egui::RichText::new(name).font(theme::bold(13.0)).color(theme::TEXT_BRIGHT));
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(164.0), egui::Sense::hover());
                    self.paint_face(ui, rect, faces.first(), false);
                    if faces.len() > 1 {
                        let (more, _) = ui.allocate_exact_size(egui::Vec2::splat(164.0), egui::Sense::hover());
                        for (i, face) in faces.iter().skip(1).take(4).enumerate() {
                            let min = more.min + egui::vec2((i % 2) as f32 * 84.0, (i / 2) as f32 * 84.0);
                            self.paint_face(ui, egui::Rect::from_min_size(min, egui::Vec2::splat(80.0)), Some(face), false);
                        }
                    }
                });
                for line in self.about_group(id) {
                    ui.label(ui::dim(line, 12.0));
                }
            })
        } else {
            response
        };
        response.context_menu(|ui| {
            ui.set_min_width(200.0);
            let several = self.tag.picked.len() > 1 && self.tag.picked.contains(&id);
            let ids: Vec<u32> = if several { self.tag.picked.iter().copied().collect() } else { vec![id] };
            if ui.button("Open").clicked() {
                *ask = Some(Ask::Open(id));
                ui.close_menu();
            }
            if ui.button("Show their photos in Choose").clicked() {
                *ask = Some(Ask::Photos(ids.clone()));
                ui.close_menu();
            }
            let (name, photos) = (self.tag.name_of(id).map(str::to_owned), self.tag.group(id).map_or(1, |g| g.photos));
            if name.is_none() {
                let (text, aside) = if self.tag.place == Place::Aside { ("Bring back", false) } else { ("Set aside", true) };
                let text = if several { format!("{text} the {} picked", ids.len()) } else { text.to_owned() };
                if ui.button(text).clicked() {
                    *ask = Some(Ask::Aside(ids, aside));
                    ui.close_menu();
                }
            }
            if let (Some(n), 0) = (name, photos) {
                if ui.button(format!("Remove {n}")).on_hover_text("No photos are left under this name").clicked() {
                    *ask = Some(Ask::Remove(id, n));
                    ui.close_menu();
                }
            }
        });
    }

    /// A line of the list.
    fn tag_line(&mut self, ui: &mut egui::Ui, rect: egui::Rect, index: usize, columns: &Columns, picks: bool, ask: &mut Option<Ask>) {
        let Some(id) = self.tag.id_at(index) else { return };
        let response = ui.interact(rect, ui.id().with(("tag-line", id, index)), egui::Sense::click());
        let picked = self.tag.picked.contains(&id);
        let done = self.tag.done.contains_key(&id);
        if picked {
            ui.painter().rect_filled(rect, 4.0, egui::Color32::from_rgb(0x16, 0x2B, 0x2A));
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 4.0, theme::PANEL);
        }
        ui.painter().hline(rect.x_range(), rect.bottom(), theme::divider());
        let mut x = rect.left() + 8.0;
        if picks {
            let check = egui::Rect::from_center_size(egui::pos2(x + 9.0, rect.center().y), egui::vec2(18.0, 18.0));
            ui.painter().rect(check, 4.0, if picked { theme::SELECTED } else { theme::WELL }, egui::Stroke::new(1.2_f32, egui::Color32::from_white_alpha(if picked { 160 } else { 70 })));
            if picked {
                ui::draw_icon(ui.painter(), ui::Icon::Check, check.shrink(3.0), theme::TEXT_BRIGHT);
            }
            x += 28.0;
        }
        let faces = self.faces_of_group(id, ui.ctx());
        let left = x;
        for face in faces.iter().take(columns.faces) {
            self.paint_face(ui, egui::Rect::from_min_size(egui::pos2(x, rect.center().y - FACE / 2.0), egui::Vec2::splat(FACE)), Some(face), done);
            x += FACE + 4.0;
        }
        // (Larger faces only from the faces: they would cover the squares of the rows below.)
        let face = egui::Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(x, rect.bottom()));
        let clip = ui.clip_rect();
        let text = |x: f32, wide: f32, text: &str, bright: egui::Color32, size: f32| {
            let at = egui::Rect::from_min_size(egui::pos2(rect.left() + x, rect.top()), egui::vec2(wide, rect.height()));
            ui.painter().with_clip_rect(at.intersect(clip)).text(at.left_center(), egui::Align2::LEFT_CENTER, text, theme::font(size), bright);
        };
        let name = self.tag.name_of(id).map(str::to_owned);
        if let Some(name) = &name {
            text(columns.name.0, columns.name.1, name, if done { theme::TEAL } else { theme::TEXT_BRIGHT }, 13.5);
        }
        // (Just named: its photos count with that person's now.)
        if let Some(g) = self.tag.group(id).filter(|_| !done) {
            text(columns.photos, 66.0, &thousands(g.photos as usize), theme::TEXT, 12.5);
            if let Some(x) = columns.days.filter(|_| g.days > 0) {
                text(x, 60.0, &thousands(g.days as usize), theme::TEXT, 12.5);
            }
            if let Some(x) = columns.seen {
                text(x, 106.0, &years_text(g), theme::TEXT_HEADER, 12.0);
            }
            if let Some((x, wide)) = columns.with {
                let with: Vec<&str> = g.with.iter().filter_map(|(p, _)| self.tag.group(*p)?.name.as_deref()).take(3).collect();
                text(x, wide, &with.join(", "), theme::TEXT_HEADER, 12.0);
            }
        }
        if name.is_none() {
            let field = egui::Rect::from_min_size(egui::pos2(rect.left() + columns.name.0, rect.center().y - 13.0), egui::vec2(columns.name.1, 26.0));
            self.tag_name_field(ui, field, index, id, ask);
            if let Some(x) = columns.like {
                let spot = egui::Rect::from_min_max(egui::pos2(rect.left() + x, rect.center().y - 14.0), egui::pos2(rect.left() + x + 206.0, rect.center().y + 14.0));
                ui.allocate_ui_at_rect(spot, |ui| ui.horizontal_centered(|ui| self.like_buttons(ui, id, Next::Stay, 90.0, ask)));
            }
        }
        if response.double_clicked() || (response.clicked() && (!picks || done)) {
            *ask = Some(Ask::Open(id));
        } else if response.clicked() {
            // (The square adds to those picked; elsewhere on the row, as on a tile.)
            let on_check = response.interact_pointer_pos().is_some_and(|p| p.x < rect.left() + 36.0);
            self.tag.pick(index, ui.input(|i| i.modifiers), on_check);
        }
        self.tag_menu(response, face, id, ask);
    }

    /// "Anna?  Yes  No", when the group looks like someone named.
    fn like_buttons(&mut self, ui: &mut egui::Ui, id: u32, next: Next, most: f32, ask: &mut Option<Ask>) {
        let Some((name, how)) = self.tag.like.get(&id).and_then(|(p, how)| Some((self.tag.group(*p)?.name.clone()?, *how))) else { return };
        let text = if how >= CLEARLY { format!("{name}?") } else { format!("Maybe {name}?") };
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.scope(|ui| {
            ui.set_max_width(most);
            ui.add(egui::Label::new(egui::RichText::new(text).font(theme::font(12.5)).color(if how >= CLEARLY { theme::TEXT } else { theme::TEXT_HEADER })).truncate(true));
        });
        if ui::button(ui, "Yes", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(format!("This is {name}: put these photos with {name}'s")).clicked() {
            *ask = Some(Ask::Name(vec![id], name.clone(), next));
        }
        if ui::button(ui, "No", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(format!("Not {name}: don't suggest it again for this group")).clicked() {
            *ask = Some(Ask::Not(id));
        }
    }

    /// Groups that may be one person: one name for all of them.
    fn tag_set(&mut self, ui: &mut egui::Ui, rect: egui::Rect, section: usize, across: usize, side: f32, ask: &mut Option<Ask>) {
        let Some(ids) = self.tag.sections.get(section).map(|s| s.ids.clone()) else { return };
        let Some(&key) = ids.first() else { return };
        let frame = egui::Rect::from_min_max(rect.min, rect.max - egui::vec2(0.0, GAP));
        ui.painter().rect(frame, 6.0, theme::PANEL, theme::hairline());
        let inside = frame.shrink(12.0);
        for (i, &id) in ids.iter().enumerate() {
            let min = inside.min + egui::vec2((i % across) as f32 * (side + GAP), (i / across) as f32 * (side + 22.0 + GAP));
            let face = egui::Rect::from_min_size(min, egui::Vec2::splat(side));
            if !face.intersects(ui.clip_rect()) {
                continue;
            }
            let response = ui.interact(face, ui.id().with(("tag-set", section, id)), egui::Sense::click());
            let out = self.tag.out.contains(&id);
            let faces = self.faces_of_group(id, ui.ctx());
            self.paint_face(ui, face, faces.first(), out || self.tag.done.contains_key(&id));
            if response.hovered() {
                ui.painter().rect_stroke(face.expand(1.0), 6.0, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(90)));
            }
            let text = if out { "taken out".to_owned() } else if self.tag.done.contains_key(&id) { String::new() } else { many(self.tag.group(id).map_or(0, |g| g.photos) as usize, "photo") };
            ui.painter().text(face.left_bottom() + egui::vec2(0.0, 12.0), egui::Align2::LEFT_CENTER, text, theme::font(10.5), theme::FADED);
            if response.double_clicked() {
                *ask = Some(Ask::Open(id));
            } else if response.clicked() && !self.tag.done.contains_key(&id) && !self.tag.out.remove(&id) {
                self.tag.out.insert(id);
            }
            self.tag_menu(response, face, id, ask);
        }
        let left: Vec<u32> = ids.iter().copied().filter(|id| !self.tag.out.contains(id) && !self.tag.done.contains_key(id)).collect();
        let named = ids.iter().find_map(|id| self.tag.done.get(id)).map(|d| d.name.clone());
        let spot = egui::Rect::from_min_max(egui::pos2(inside.right() - SET_SIDE + 12.0, inside.top()), inside.max);
        ui.allocate_ui_at_rect(spot, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if let Some(name) = named {
                ui.label(egui::RichText::new(format!("Named {name}")).font(theme::bold(13.0)).color(theme::TEAL));
                return;
            }
            let photos: usize = left.iter().filter_map(|id| self.tag.group(*id)).map(|g| g.photos as usize).sum();
            ui.label(egui::RichText::new(format!("{}, {}", many(left.len(), "group"), many(photos, "photo"))).font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
            if left.is_empty() {
                return;
            }
            // (The set after this one that still wants a name.)
            let next = (section + 1..self.tag.sections.len()).find(|&s| self.tag.sections[s].ids.first().is_some_and(|id| !self.tag.put_away.contains(id) && !self.tag.sections[s].ids.iter().any(|id| self.tag.done.contains_key(id))));
            let wide = SET_SIDE - 14.0;
            if self.tag.typing == Some((key, usize::MAX)) {
                let names = std::mem::take(&mut self.tag.names);
                let given = name_box(ui, egui::Id::new(("tag-set-name", key)), &mut self.tag.text, &mut self.tag.focus, &names, wide, "One name for all of them");
                self.tag.names = names;
                if let Some(name) = given {
                    *ask = Some(Ask::Name(left.clone(), name, next.map_or(Next::Stay, Next::Set)));
                }
            } else {
                let (field, response) = ui.allocate_exact_size(egui::vec2(wide, 26.0), egui::Sense::click());
                ui.painter().rect(field, 4.0, theme::WELL, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(if response.hovered() { 90 } else { 28 })));
                ui.painter().text(field.left_center() + egui::vec2(7.0, 0.0), egui::Align2::LEFT_CENTER, "One name for all of them", theme::font(12.0), theme::FADED);
                if response.clicked() {
                    self.tag.type_name(key, usize::MAX);
                }
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ui::button(ui, "Not the same", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Put this set away; the groups stay as they are").clicked() {
                    self.tag.put_away.insert(key);
                    self.tag.version += 1;
                }
                if ui::button(ui, "Set aside", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Nobody to name: put them under Set aside").clicked() {
                    *ask = Some(Ask::Aside(left.clone(), true));
                }
            });
        });
    }

    fn tag_one(&mut self, ui: &mut egui::Ui, ask: &mut Option<Ask>) {
        let all = self.tag.shown();
        self.tag.at = self.tag.at.min(all - 1);
        let index = self.tag.at;
        let Some(id) = self.tag.id_at(index) else { return };
        let done = self.tag.done.get(&id).map(|d| d.name.clone());
        // The next one is ready to type at once.
        if done.is_none() && self.tag.typing != Some((id, index)) {
            self.tag.type_name(id, index);
        }
        let some = self.faces_of_group(id, ui.ctx());
        let mut step = 0isize;
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            step = 1;
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            step = -1;
        }
        let room = ui.available_size();
        let big = (room.x * 0.5 - 20.0).min(room.y - 210.0).clamp(120.0, 520.0);
        let small = (big - 10.0) / 2.0;
        let full = if some.len() > 1 { big * 2.0 + 10.0 } else { big };
        let wide = full.max(280.0);
        ui.add_space(((room.y - big - 200.0) * 0.4).max(0.0));
        ui.horizontal(|ui| {
            ui.add_space(((room.x - full) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(wide);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(full, big), egui::Sense::hover());
                for (i, face) in some.iter().take(5).enumerate() {
                    let place = if i == 0 {
                        egui::Rect::from_min_size(rect.min, egui::Vec2::splat(big))
                    } else {
                        let (x, y) = ((i - 1) % 2, (i - 1) / 2);
                        egui::Rect::from_min_size(rect.min + egui::vec2(big + 10.0 + x as f32 * (small + 10.0), y as f32 * (small + 10.0)), egui::Vec2::splat(small))
                    };
                    // (The large one from the photo at full size.)
                    let sharp = if i == 0 { self.people_pictures.face(&face.photo, face.area) } else { None };
                    match sharp {
                        Some(t) => egui::Image::new(&t).rounding(5.0).paint_at(ui, place),
                        None => self.paint_face(ui, place, Some(face), false),
                    }
                }
                ui.add_space(12.0);
                if let Some(name) = &done {
                    ui.label(egui::RichText::new(format!("Named {name}")).font(theme::bold(15.0)).color(theme::TEAL));
                } else {
                    ui.label(egui::RichText::new("Who is this?").font(theme::bold(15.0)).color(theme::TEXT_BRIGHT));
                    ui.add(egui::Label::new(ui::dim(self.about_group(id).join("  \u{b7}  "), 12.0)).truncate(true));
                    ui.add_space(4.0);
                    let names = std::mem::take(&mut self.tag.names);
                    let (text, focus) = (&mut self.tag.text, &mut self.tag.focus);
                    let given = name_box(ui, egui::Id::new("tag-one-name"), text, focus, &names, wide, "Type a name, then Enter to go on");
                    self.tag.names = names;
                    let next = self.tag.next_unnamed(index);
                    let go = next.map_or(Next::Stay, Next::At);
                    if let Some(name) = given {
                        *ask = Some(Ask::Name(vec![id], name, go));
                    }
                    if self.tag.like.contains_key(&id) {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(ui::dim("Is this", 12.0));
                            self.like_buttons(ui, id, go, 200.0, ask);
                        });
                    }
                    if matches!(ask, Some(Ask::Name(..))) {
                        self.tag.at = next.unwrap_or(index);
                    }
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui.add_enabled_ui(index > 0, |ui| ui::button(ui, "\u{2039} Back", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None)).inner.on_hover_text("Up arrow").clicked() {
                        step = -1;
                    }
                    if ui.add_enabled_ui(index + 1 < all, |ui| ui::button(ui, if done.is_some() { "Next \u{203a}" } else { "Skip \u{203a}" }, egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None)).inner.on_hover_text("Down arrow").clicked() {
                        step = 1;
                    }
                    if done.is_none() {
                        let (text, hint, aside) = if self.tag.place == Place::Aside { ("Bring back", "Put them back under To go through", false) } else { ("Set aside", "Nobody to name: put them under Set aside", true) };
                        if ui::button(ui, text, egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(hint).clicked() {
                            *ask = Some(Ask::Aside(vec![id], aside));
                        }
                    }
                    if ui::button(ui, "See all their photos", egui::vec2(0.0, 26.0), ui::Look::ghost(), theme::font(12.0), None).clicked() {
                        *ask = Some(Ask::Open(id));
                    }
                    ui.label(ui::dim(format!("{} of {}", thousands(index + 1), thousands(all)), 12.0));
                });
            });
        });
        if step != 0 && ask.is_none() {
            self.tag.at = index.saturating_add_signed(step).min(all - 1);
            self.tag.typing = None;
        }
    }

    /// Faces that may be someone else's, in everyone's sets.
    fn check_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(9.0);
        let mut start = false;
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(26.0);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 5.0);
            ui.label(egui::RichText::new("To check").font(theme::bold(16.0)).color(theme::TEXT_BRIGHT));
            match &self.tag.check {
                None => start = ui::button(ui, "Look through everyone", egui::vec2(0.0, 26.0), ui::Look::teal(), theme::font(12.0), None).clicked(),
                Some(job) => {
                    let (done, all) = job.progress();
                    let text = format!("Checked {} of {}", thousands(done), if all == 1 { "1 person".to_owned() } else { format!("{} people", thousands(all)) });
                    let galley = ui.painter().layout_no_wrap(text, theme::font(12.0), theme::TEXT_HEADER);
                    let (space, _) = ui.allocate_exact_size(egui::vec2(galley.size().x, 26.0), egui::Sense::hover());
                    ui.painter().galley(space.left_center() - egui::vec2(0.0, galley.size().y / 2.0), galley, theme::TEXT_HEADER);
                    if job.over {
                        start = ui::button(ui, "Check again", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).clicked();
                    } else {
                        ui.add(egui::Spinner::new().size(12.0).color(theme::ACCENT));
                        if ui::button(ui, "Stop", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("What was found so far stays").clicked() {
                            job.stop();
                        }
                    }
                }
            }
        });
        if start {
            self.tag.to_check.clear();
            self.tag.check = Some(self.library.check_everyone(ui.ctx()));
        }
        ui.add_space(4.0);
        ui.add(egui::Label::new(ui::dim("Faces that look less like the person they are with than like someone else. Click someone to go through theirs.", 12.5)).wrap(true));
        ui.add_space(10.0);
        if self.tag.to_check.is_empty() {
            if self.tag.check.as_ref().is_some_and(|c| c.over) {
                ui.label(ui::dim("Nothing to check was found.", 13.0));
            }
            return;
        }
        let list = self.tag.to_check.clone();
        let mut ask = None;
        egui::ScrollArea::vertical().id_source("tag_check").auto_shrink([false, false]).show(ui, |ui| {
            let side = self.tag.people_size;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(GAP);
                for (id, faces) in list {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side + 40.0), egui::Sense::click());
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let best = self.faces_of_group(id, ui.ctx());
                    let face = egui::Rect::from_min_size(rect.min, egui::Vec2::splat(side));
                    self.paint_face(ui, face, best.first(), false);
                    if response.hovered() {
                        ui.painter().rect_stroke(face.expand(1.0), 6.0, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(90)));
                    }
                    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                    painter.text(face.left_bottom() + egui::vec2(0.0, 13.0), egui::Align2::LEFT_CENTER, self.tag.name_of(id).unwrap_or_default(), theme::font(12.5), theme::TEXT_BRIGHT);
                    painter.text(face.left_bottom() + egui::vec2(0.0, 30.0), egui::Align2::LEFT_CENTER, format!("{} to check", thousands(faces)), theme::font(11.0), theme::ACCENT);
                    if response.clicked() {
                        ask = Some(Ask::ToCheck(id));
                    }
                }
            });
        });
        if let Some(ask) = ask {
            self.tag_do(ask, ui.ctx());
        }
    }

    /// Tag, bottom: what can be done with the picked groups, and what was just done.
    pub fn tag_bar(&mut self, ui: &mut egui::Ui) {
        if self.sharing.is_some() {
            return;
        }
        if self.tag.place.words() {
            return self.words_bar(ui);
        }
        let mut ask = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let n = self.tag.picked.len();
            if n == 0 {
                let hint = match (self.tag.place, self.tag.view) {
                    (Place::People, _) => "Click someone to see their photos. Only people you have named are here.",
                    (Place::ToCheck, _) => "On their page, take out the wrong faces, or say that they are right.",
                    (_, View::One) => "Type who this is and press Enter: the next one comes up. Down arrow skips one.",
                    (Place::Unnamed, _) if self.tag.arrange == Arrange::Alike => "Click a face that doesn't belong to take it out before you name the rest.",
                    (Place::Aside, _) => "Someone who keeps turning up in new photos comes back by themselves.",
                    _ => "Type a name under a face and press Enter. Check several to give them one name; double-click one to see its photos.",
                };
                self.bar_hint(ui, hint);
                return;
            }
            ui.label(egui::RichText::new(format!("{} picked", thousands(n))).font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
            if ui::button(ui, "×", egui::vec2(22.0, 22.0), ui::Look::ghost(), theme::font(13.0), None).on_hover_text("Pick none  (Esc)").clicked() {
                self.tag.picked.clear();
                return;
            }
            let ids: Vec<u32> = self.tag.picked.iter().copied().collect();
            let hint = if n == 1 { "Name".to_owned() } else { format!("One name for all {}", thousands(n)) };
            let names = std::mem::take(&mut self.tag.names);
            let mut focus = false;
            if let Some(name) = name_box(ui, egui::Id::new("tag-all-name"), &mut self.tag.all_text, &mut focus, &names, 210.0, &hint) {
                ask = Some(Ask::Name(ids.clone(), name, Next::Stay));
            }
            self.tag.names = names;
            if n == 1 && ui::button(ui, "Open", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("All their photos, here").clicked() {
                ask = Some(Ask::Open(ids[0]));
            }
            let (text, hint, aside) = if self.tag.place == Place::Aside { ("Bring back", "Put them back under To go through", false) } else { ("Set aside", "Nobody to name: put them under Set aside, out of the way", true) };
            if ui::button(ui, text, egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(hint).clicked() {
                ask = Some(Ask::Aside(ids.clone(), aside));
            }
            if ui::button(ui, "Show in Choose", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Their photos, in the Choose room").clicked() {
                ask = Some(Ask::Photos(ids));
            }
            self.tag_note(ui);
        });
        if let Some(ask) = ask {
            self.tag_do(ask, ui.ctx());
        }
    }

    /// What can be done here, until something was done: then that, with Undo.
    pub fn bar_hint(&mut self, ui: &mut egui::Ui, hint: &str) {
        if self.tag.note.as_ref().is_some_and(|n| n.1.elapsed() < NOTE_STAYS) {
            self.tag_note(ui);
            return;
        }
        let wide = (ui.available_width() - 90.0).max(60.0);
        ui.scope(|ui| {
            ui.set_max_width(wide);
            ui.add(egui::Label::new(ui::dim(hint, 12.0)).truncate(true)).on_hover_text(hint);
        });
        self.tag_note(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_read_as_dates() {
        assert_eq!(day_text(20261229), "December 29, 2026");
        assert_eq!(day_text(20260000), "2026", "a date that is only a year");
    }

    #[test]
    fn the_list_leaves_columns_out_when_narrow() {
        let wide = Columns::of(1700.0, true, true);
        assert_eq!((wide.faces, wide.days.is_some(), wide.like.is_some(), wide.with.is_some()), (8, true, true, true));
        let narrow = Columns::of(480.0, true, true);
        assert!(narrow.faces >= 1 && narrow.with.is_none() && narrow.photos + 60.0 <= 480.0, "the name and the photos always fit");
        for width in 420..2000 {
            let c = Columns::of(width as f32, true, true);
            let end = c.like.map_or(c.with.map_or(c.photos + 64.0, |w| w.0 + w.1), |x| x + 206.0);
            assert!(end <= width as f32 + 1.0, "{width}: ends at {end}");
        }
    }

    #[test]
    fn rows_come_one_under_the_other() {
        let mut tag = Tag::new(&settings::TAG_FIRST);
        let part = |title: &str, ids: Vec<u32>, from| Section { title: title.into(), hint: String::new(), named: vec![], only_here: vec![], ids, from };
        tag.place = Place::Unnamed;
        tag.sections = vec![part("a", vec![1, 2, 3], 0), part("b", vec![4], 3)];
        let kinds = |r: Vec<(f32, Row)>| r.into_iter().map(|r| r.1).collect::<Vec<_>>();
        assert_eq!(kinds(rows(&tag, 220.0, 100.0, 2, 120.0, false)), [Row::Head(0), Row::Tiles(0, 2), Row::Tiles(2, 3), Row::Head(1), Row::Tiles(3, 4), Row::End]);
        assert_eq!(kinds(rows(&tag, 220.0, 100.0, 2, 120.0, true)).len(), 7);
        tag.arrange = Arrange::Alike;
        tag.put_away.insert(1);
        assert_eq!(kinds(rows(&tag, 600.0, 100.0, 2, 120.0, false)), [Row::Set(1, 3), Row::End], "a set that was put away is gone");
    }
}
