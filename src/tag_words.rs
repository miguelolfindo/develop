//! The keywords in the Tag room (see tag.rs): the library's words with their photos, and changing
//! a word everywhere at once.

use super::tag::*;
use super::*;
use crate::words::{WordChange, WordCounts, WordPhotos, WordsAgain, WordsJob};
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

const GAP: f32 = 10.0;
const ROW: f32 = 26.0;
/// The least width of a column of words.
const COLUMN: f32 = 170.0;

#[derive(Default)]
pub struct Words {
    /// The library's words, and a number that changes with them.
    pub counts: Option<(u64, Arc<WordCounts>)>,
    find: String,
    by_name: bool,
    /// The words picked, and the one whose photos show.
    chosen: BTreeSet<String>,
    open: Option<String>,
    /// Bring the word just opened into sight: the list has become lower.
    reveal: bool,
    photos: Vec<PathBuf>,
    /// What `photos` are for.
    photos_for: Option<(Place, Option<String>, u64)>,
    photos_job: Option<Receiver<Vec<PathBuf>>>,
    pub picked: BTreeSet<PathBuf>,
    anchor: Option<PathBuf>,
    /// A change on its way: what it is, and what is done with the words once it is done.
    pub job: Option<(WordsJob, String, After)>,
    /// Photos that could not be reached: how to try them again, and what with.
    missed: Option<(WordsAgain, After)>,
    take_off: Option<(String, Receiver<Vec<PathBuf>>)>,
}

/// What a change does to words, for telling how it went.
#[derive(Clone)]
pub enum After {
    /// These words, now that one (or none).
    Change(Vec<String>, Option<String>),
    Mine(String),
    Undo,
}

impl Words {
    /// The words of a place that fit what is typed, in the order to show them.
    fn list(&self, place: Place) -> Vec<(String, usize)> {
        let Some((_, counts)) = &self.counts else { return Vec::new() };
        fitting_words(if place == Place::Automatic { &counts.automatic } else { &counts.own }, &self.find, self.by_name)
    }

    /// How many words a place has.
    fn all(&self, place: Place) -> usize {
        self.counts.as_ref().map_or(0, |(_, c)| if place == Place::Automatic { c.automatic.len() } else { c.own.len() })
    }

    /// Show another place's words.
    pub fn leave(&mut self) {
        self.chosen.clear();
        self.open = None;
        self.find.clear();
        self.picked.clear();
        self.anchor = None;
    }

    /// Close the word shown, and see all the words again.
    fn close(&mut self) {
        self.chosen.clear();
        self.open = None;
        self.picked.clear();
        self.anchor = None;
    }

    fn choose(&mut self, word: &str, add: bool) {
        self.reveal |= self.open.is_none();
        if !add {
            self.chosen.clear();
        } else if self.chosen.len() > 1 && self.chosen.remove(word) {
            self.open = self.chosen.iter().next().cloned();
            self.picked.clear();
            return;
        }
        self.chosen.insert(word.to_owned());
        self.open = Some(word.to_owned());
        self.picked.clear();
        self.anchor = None;
    }
}

/// How many columns of words fit in a width.
fn columns(width: f32) -> usize {
    (((width - 4.0 + GAP) / (COLUMN + GAP)).floor() as usize).max(1)
}

fn fitting_words(all: &[(String, usize)], find: &str, by_name: bool) -> Vec<(String, usize)> {
    let find = find.trim().to_lowercase();
    let mut list: Vec<(String, usize)> = all.iter().filter(|w| find.is_empty() || w.0.to_lowercase().contains(&find)).cloned().collect();
    if by_name {
        list.sort_by_cached_key(|w| w.0.to_lowercase());
    }
    list
}

/// How a change to the words went, in a sentence or two.
fn went(after: &After, changed: usize, missed: usize, left: usize) -> String {
    let photos = |n: usize| many(n, "photo");
    let mut text = match after {
        After::Undo => format!("Put back on {}.", photos(changed)),
        After::Mine(word) => format!("\u{201c}{word}\u{201d} is now your own keyword on {}.", photos(changed)),
        After::Change(..) => format!("Changed on {}.", photos(changed)),
    };
    if left > 0 {
        text += &if left == 1 { " 1 was changed since, and stays as it is.".to_owned() } else { format!(" {} were changed since, and stay as they are.", thousands(left)) };
    }
    if missed > 0 {
        let (are, have) = if missed == 1 { ("is", "has") } else { ("are", "have") };
        text += &format!(" {} {are} in a folder that can't be reached", thousands(missed));
        text += &match after {
            After::Change(words, _) if words.len() == 1 => format!(" and still {have} the word {}.", words[0]),
            After::Change(..) => format!(" and still {have} the old words."),
            _ => format!(" and {} as before.", if missed == 1 { "is" } else { "are" }),
        };
    }
    text
}

impl App {
    /// Keep the counts and the photos of the word shown up to date.
    pub fn words_update(&mut self, ctx: &egui::Context) {
        if let Some(counts) = self.library.word_counts(ctx) {
            self.tag.words.counts = Some(counts);
        }
        let place = self.tag.place;
        let words = &mut self.tag.words;
        match words.photos_job.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(photos)) => {
                let there: std::collections::HashSet<&PathBuf> = photos.iter().collect();
                words.picked.retain(|p| there.contains(p));
                words.photos = photos;
                words.photos_job = None;
                // The word shown is gone (renamed, made yours, or taken back): don't stay on it.
                let gone = |w: &String| words.counts.as_ref().is_some_and(|(_, c)| !(if place == Place::Automatic { &c.automatic } else { &c.own }).iter().any(|(x, _)| x == w));
                if place != Place::Without && words.photos.is_empty() && words.job.is_none() && words.open.as_ref().is_some_and(gone) {
                    words.chosen.clear();
                    words.open = None;
                }
            }
            Some(Err(TryRecvError::Disconnected)) => words.photos_job = None,
            _ => {}
        }
        // ("christmas" typed for a word that is there as "Christmas": the two are one, written as in the list.)
        let as_written = |w: &String| {
            let (_, c) = words.counts.as_ref()?;
            let list = if place == Place::Automatic { &c.automatic } else { &c.own };
            let same = list.iter().find(|(x, _)| x.to_lowercase() == w.to_lowercase())?;
            (same.0 != *w && !list.iter().any(|(x, _)| x == w)).then(|| same.0.clone())
        };
        if let Some(word) = words.open.as_ref().and_then(as_written) {
            words.chosen = [word.clone()].into();
            words.open = Some(word);
        }
        let Some((number, _)) = words.counts.as_ref().filter(|_| place.words()) else { return };
        let wanted = (place, words.open.clone().filter(|_| place != Place::Without), *number);
        let same = words.photos_for.as_ref().is_some_and(|f| (f.0, &f.1) == (wanted.0, &wanted.1));
        // (While photos are picked the page stays as it is: they may just have got their word.)
        if words.photos_for.as_ref() == Some(&wanted) || words.photos_job.is_some() || (same && !words.picked.is_empty()) {
            return;
        }
        let which = match (&wanted.1, place) {
            (_, Place::Without) => Some(WordPhotos::Without),
            (Some(w), Place::Automatic) => Some(WordPhotos::Automatic(w.clone())),
            (Some(w), _) => Some(WordPhotos::Own(w.clone())),
            _ => None,
        };
        if !same {
            words.photos.clear();
        }
        words.photos_job = which.map(|w| self.library.word_photos(w, ctx));
        words.photos_for = Some(wanted);
    }

    /// Follow a change on its way, whichever room shows.
    pub fn words_background(&mut self) {
        if let Some((job, doing, after)) = &mut self.tag.words.job {
            let _ = doing;
            if let Some(done) = job.poll(&mut self.store, &self.library) {
                let after = after.clone();
                self.tag.words.job = None;
                let missed = done.missed.iter().map(|m| m.1).sum();
                let text = went(&after, done.changed, missed, done.left);
                if let After::Change(_, Some(to)) = &after {
                    self.tag.words.choose(to, false);
                } else if matches!(after, After::Change(..)) {
                    self.tag.words.leave();
                }
                self.tag.words.missed = done.again.map(|a| (a, after.clone()));
                match done.undo.filter(|_| !matches!(after, After::Undo)) {
                    Some(undo) => self.tag.undo_words(text, undo),
                    None => self.tag.say(text),
                }
            }
        }
        match self.tag.words.take_off.as_ref().map(|(_, rx)| rx.try_recv()) {
            Some(Ok(photos)) => {
                if let Some((word, _)) = self.tag.words.take_off.take() {
                    self.library.refuse(&photos, &word);
                    self.tag.words.leave();
                    self.tag.say(format!("Took \u{201c}{word}\u{201d} off {}.", many(photos.len(), "photo")));
                }
            }
            Some(Err(TryRecvError::Disconnected)) => self.tag.words.take_off = None,
            _ => {}
        }
    }

    pub fn start_words(&mut self, job: WordsJob, doing: String, after: After) {
        self.tag.words.missed = None;
        self.tag.words.job = Some((job, doing, after));
    }

    /// Rename a word, join several into one, or take them off (`typed` is None), everywhere.
    pub fn change_words(&mut self, words: Vec<String>, typed: Option<String>, ctx: &egui::Context) {
        if self.tag.words.job.is_some() {
            self.tag.say("Another change is still on its way. Try again when it is done.".to_owned());
            return;
        }
        let Some(change) = WordChange::new(words.clone(), typed.as_deref()) else { return };
        let to = change.put.clone();
        let doing = if to.is_some() { "Changing the word" } else { "Taking the word off" };
        let job = self.library.change_words(change, &self.store, ctx);
        self.start_words(job, doing.to_owned(), After::Change(words, to));
    }

    /// Take an automatic word off every photo it was found on, for good.
    pub fn take_off_everywhere(&mut self, word: &str, ctx: &egui::Context) {
        self.tag.words.take_off = Some((word.to_owned(), self.library.word_photos(WordPhotos::Automatic(word.to_owned()), ctx)));
    }

    /// Tag, middle: the words, and the photos of the one clicked.
    pub fn words_page(&mut self, ui: &mut egui::Ui) {
        let place = self.tag.place;
        let mut open = None;
        // The words fill the page. With one open they are above its photos, as high as you like.
        if place != Place::Without && self.tag.words.open.is_some() {
            let high = ui.available_height();
            // (No higher than all its words need; the same while some are looked for.)
            let rows = self.tag.words.all(place).div_ceil(columns(ui.available_width()));
            let least = ROW * 3.0 + 40.0;
            let most = (high * 0.7).min(rows as f32 * ROW + 50.0).max(least + 1.0);
            let frame = egui::Frame::none().inner_margin(egui::Margin { bottom: 8.0, ..Default::default() });
            egui::TopBottomPanel::top("tag_words").resizable(true).default_height(high * 0.35).height_range(least..=most).frame(frame).show_inside(ui, |ui| self.word_list(ui));
        }
        let title = match place {
            Place::Without => "Photos without keywords".to_owned(),
            _ => self.tag.words.open.clone().unwrap_or_default(),
        };
        if title.is_empty() {
            let text = match (self.tag.words.counts.as_ref().map(|c| &c.1), place) {
                (None, _) => "Counting the keywords\u{2026}",
                (Some(c), Place::Words) if c.own.is_empty() => "No photo has a keyword of yours yet. Pick photos in Choose and type words under Details, or start with Photos without any.",
                (Some(c), Place::Automatic) if c.automatic.is_empty() => "No words were found by looking at the photos. The guide says how automatic keywords are set up.",
                _ => return self.word_list(ui),
            };
            ui.add_space(20.0);
            ui.add(egui::Label::new(ui::dim(text, 13.0)).wrap(true));
            return;
        }
        if !ui.ctx().wants_keyboard_input() && self.tag.question.is_none() && !self.export_open && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.tag.words.picked.is_empty() {
                self.tag.words.close();
            }
            self.tag.words.picked.clear();
        }
        self.word_head(ui, &title);
        let looking = self.tag.words.photos_job.is_some();
        if self.tag.words.photos.is_empty() {
            ui.add_space(12.0);
            ui.label(ui::dim(if looking { "Looking for the photos\u{2026}" } else { "No photos." }, 13.0));
            return;
        }
        if !ui.ctx().wants_keyboard_input() && self.tag.question.is_none() && !self.export_open {
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) {
                self.tag.words.picked = self.tag.words.photos.iter().cloned().collect();
            }
        }
        let mut click = None;
        egui::ScrollArea::vertical().id_source(("tag_word_photos", &title)).auto_shrink([false, false]).show(ui, |ui| {
            let width = ui.available_width() - 4.0;
            let count = self.tag.words.photos.len();
            let card = justified(width, count, ((width - GAP) / 2.0).clamp(120.0, 200.0), GAP);
            let across = (((width + GAP) / (card + GAP)).floor() as usize).max(1);
            let pitch = egui::vec2(card + GAP, card * 0.72 + 18.0 + GAP);
            let (all, _) = ui.allocate_exact_size(egui::vec2(width, count.div_ceil(across) as f32 * pitch.y), egui::Sense::hover());
            let clip = ui.clip_rect();
            let first = ((clip.top() - all.top()) / pitch.y).floor().max(0.0) as usize * across;
            let last = (((clip.bottom() - all.top()) / pitch.y).ceil().max(0.0) as usize * across).min(count);
            for index in first..last {
                let photo = self.tag.words.photos[index].clone();
                let min = all.min + egui::vec2((index % across) as f32 * pitch.x, (index / across) as f32 * pitch.y);
                let rect = egui::Rect::from_min_size(min, egui::vec2(card, card * 0.72));
                let response = ui.interact(rect, ui.id().with(("tag-word-photo", index)), egui::Sense::click());
                let picked = self.tag.words.picked.contains(&photo);
                ui.painter().rect_filled(rect, 4.0, theme::WELL);
                if let Some(t) = self.people_pictures.thumb(&photo) {
                    let size = t.size_vec2();
                    let size = size * (rect.width() / size.x).min(rect.height() / size.y);
                    egui::Image::new(&t).rounding(3.0).paint_at(ui, egui::Rect::from_center_size(rect.center(), size));
                }
                if picked {
                    ui.painter().rect_stroke(rect.expand(1.0), 5.0, egui::Stroke::new(2.0_f32, theme::TEAL));
                } else if response.hovered() {
                    ui.painter().rect_stroke(rect.expand(1.0), 5.0, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(90)));
                }
                let caption = photo.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let under = egui::Rect::from_min_size(rect.left_bottom(), egui::vec2(card, 18.0));
                ui.painter().with_clip_rect(under.intersect(clip)).text(under.left_center(), egui::Align2::LEFT_CENTER, caption, theme::font(10.5), theme::FADED);
                if response.double_clicked() {
                    open = Some(photo.clone());
                } else if response.clicked() {
                    click = Some((index, ui.input(|i| i.modifiers)));
                }
                let response = if response.hovered() { response.on_hover_text(format!("{}\nClick to pick, Ctrl or Shift for several; double-click to edit", photo.display())) } else { response };
                response.context_menu(|ui| {
                    if ui.button(filmstrip::REVEAL).clicked() {
                        reveal_in_folder(&photo);
                        ui.close_menu();
                    }
                });
            }
        });
        if let Some((index, m)) = click {
            let words = &mut self.tag.words;
            pick(&mut words.picked, &mut words.anchor, &words.photos, index, m);
        }
        if let Some(photo) = open {
            // The filmstrip shows this word's photos, with the one opened.
            self.filmstrip.show_results(self.tag.words.photos.clone(), title);
            self.go_to(rooms::Room::Edit);
            self.start_loading(photo, &ui.ctx().clone());
        }
    }

    fn word_list(&mut self, ui: &mut egui::Ui) {
        let place = self.tag.place;
        ui.add_space(9.0);
        ui.horizontal(|ui| {
            let words = &mut self.tag.words;
            let wide = (ui.available_width() - 62.0).clamp(60.0, 300.0);
            ui::search_bar(ui, "tag_find_word", &mut words.find, "Type to find a word", wide);
            let (text, hint) = if words.by_name { ("A \u{2013} Z", "By name. Click for those on the most photos first.") } else { ("Most", "On the most photos first. Click for A to Z.") };
            if ui::button(ui, text, egui::vec2(46.0, 24.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text(hint).clicked() {
                words.by_name = !words.by_name;
            }
            if !words.find.trim().is_empty() {
                let all = words.all(place);
                ui.add_space(8.0);
                ui.label(ui::dim(format!("{} of {}", thousands(words.list(place).len()), many(all, "word")), 12.0));
            } else if words.open.is_none() && ui.available_width() > 420.0 {
                let text = match place {
                    Place::Words if cfg!(target_os = "macos") => "Click a word to see its photos. Cmd-click several to join them into one.",
                    Place::Words => "Click a word to see its photos. Ctrl-click several to join them into one.",
                    _ => "Click a word to see its photos.",
                };
                ui.add_space(8.0);
                ui.label(ui::dim(text, 12.0));
            }
        });
        ui.add_space(6.0);
        let list = self.tag.words.list(place);
        if list.is_empty() && !self.tag.words.find.trim().is_empty() {
            ui.label(ui::dim("No such word.", 12.0));
        }
        let across = columns(ui.available_width());
        let mut area = egui::ScrollArea::vertical().id_source(("tag_word_list", place == Place::Automatic)).auto_shrink([false, false]);
        if std::mem::take(&mut self.tag.words.reveal) {
            let at = self.tag.words.open.as_ref().and_then(|w| list.iter().position(|(x, _)| x == w)).unwrap_or(0);
            area = area.vertical_scroll_offset(((at / across) as f32 - 1.0).max(0.0) * ROW);
        }
        area.show_rows(ui, ROW - ui.spacing().item_spacing.y, list.len().div_ceil(across), |ui, rows| {
            let wide = (ui.available_width() - 4.0 + GAP) / across as f32 - GAP;
            for row in rows {
                let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW - ui.spacing().item_spacing.y), egui::Sense::hover());
                for (column, (word, count)) in list.iter().skip(row * across).take(across).enumerate() {
                    let rect = egui::Rect::from_min_size(line.min + egui::vec2(column as f32 * (wide + GAP), 0.0), egui::vec2(wide, line.height()));
                    if self.word_cell(ui, rect, word, *count).clicked() {
                        // (Only your own words are joined.)
                        let add = place == Place::Words && ui.input(|i| i.modifiers.command);
                        self.tag.words.choose(word, add);
                    }
                }
            }
        });
    }

    /// One word in the list, with its number right after it: the columns stand close together.
    fn word_cell(&self, ui: &mut egui::Ui, rect: egui::Rect, word: &str, count: usize) -> egui::Response {
        let response = ui.interact(rect, ui.id().with(("tag-word", word)), egui::Sense::click());
        let on = self.tag.words.chosen.contains(word);
        if on || response.hovered() {
            ui.painter().rect_filled(rect, 4.0, if on { theme::SELECTED } else { theme::ELEVATED });
        }
        let count = ui.painter().layout_no_wrap(thousands(count), theme::font(11.5), theme::TEXT_HEADER);
        let color = if on { theme::TEXT_BRIGHT } else { theme::TEXT };
        let mut job = egui::text::LayoutJob::simple_singleline(word.to_owned(), theme::font(12.5), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - count.size().x - 23.0);
        let text = ui.fonts(|f| f.layout_job(job));
        let (cut, end) = (text.elided, rect.left() + 8.0 + text.size().x);
        ui.painter().galley(egui::pos2(rect.left() + 8.0, rect.center().y - text.size().y / 2.0), text, color);
        ui.painter().galley(egui::pos2(end + 7.0, rect.center().y - count.size().y / 2.0), count, theme::TEXT_HEADER);
        if cut { response.on_hover_text(word) } else { response }
    }

    /// The word shown, and what can be done with it everywhere.
    fn word_head(&mut self, ui: &mut egui::Ui, title: &str) {
        let place = self.tag.place;
        let chosen: Vec<String> = self.tag.words.chosen.iter().cloned().collect();
        let several = chosen.len() > 1;
        let free = self.tag.words.job.is_none() && self.tag.words.take_off.is_none();
        let (mut ask, mut close) = (None, false);
        ui.add_space(9.0);
        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(26.0);
            ui.spacing_mut().item_spacing = egui::vec2(7.0, 5.0);
            if place != Place::Without && ui::button(ui, "\u{2039} All words", egui::vec2(0.0, 26.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Close this word (Esc)").clicked() {
                close = true;
            }
            let heading = if several { format!("{} words", chosen.len()) } else { title.to_owned() };
            ui.label(egui::RichText::new(heading).font(theme::bold(16.0)).color(theme::TEXT_BRIGHT)).on_hover_text(chosen.join(", "));
            let photos = many(self.tag.words.photos.len(), "photo");
            if self.tag.words.photos_job.is_none() || !self.tag.words.photos.is_empty() {
                let text = if several { format!("Below: {photos} with \u{201c}{title}\u{201d}") } else { photos };
                let galley = ui.painter().layout_no_wrap(text, theme::font(12.0), theme::TEXT_HEADER);
                let (space, _) = ui.allocate_exact_size(egui::vec2(galley.size().x, 26.0), egui::Sense::hover());
                ui.painter().galley(space.left_center() - egui::vec2(0.0, galley.size().y / 2.0), galley, theme::TEXT_HEADER);
            }
            let button = |ui: &mut egui::Ui, text: &str, hint: &str| ui.add_enabled_ui(free, |ui| ui::button(ui, text, egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None)).inner.on_hover_text(hint).clicked() && free;
            match place {
                Place::Words if several => {
                    if button(ui, "Join into one word\u{2026}", "One word in place of these, on all their photos") {
                        ask = Some(Ask::Question(Question::Join(chosen.clone())));
                    }
                }
                Place::Words => {
                    if button(ui, "Rename\u{2026}", "Another word in its place, on every photo. If you already use the new word, the two become one.") {
                        ask = Some(Ask::Question(Question::Rename(title.to_owned())));
                    }
                }
                Place::Automatic => {
                    if button(ui, "Make it mine", "Put this word on these photos as your own keyword") {
                        let job = self.library.make_word_mine(title, &self.store, ui.ctx());
                        self.start_words(job, "Making the word yours".to_owned(), After::Mine(title.to_owned()));
                    }
                    if button(ui, "Take off everywhere\u{2026}", "Wrong: off all its photos, for good") {
                        ask = Some(Ask::Question(Question::TakeOff(title.to_owned())));
                    }
                }
                _ => {}
            }
            if place == Place::Words && button(ui, "Remove everywhere\u{2026}", "Take it off every photo") {
                ask = Some(Ask::Question(Question::Remove(chosen.clone())));
            }
            if ui::button(ui, "Show in Choose", egui::vec2(0.0, 26.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("These photos, in the Choose room").clicked() {
                self.filmstrip.show_results(self.tag.words.photos.clone(), title.to_owned());
                self.go_to(rooms::Room::Choose);
            }
        });
        ui.add_space(8.0);
        if close {
            self.tag.words.close();
        }
        if let Some(ask) = ask {
            self.tag_do(ask, ui.ctx());
        }
    }

    /// Tag, bottom, with keywords: a change on its way, how it went, and the photos picked.
    pub fn words_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            if let Some((job, doing, _)) = &self.tag.words.job {
                ui.add(egui::Spinner::new().size(13.0).color(theme::ACCENT));
                let (done, all) = job.progress();
                let text = if all == 0 { format!("{doing}\u{2026}") } else { format!("{doing}: {} of {}", thousands(done), many(all, "photo")) };
                ui.label(egui::RichText::new(text).font(theme::font(12.5)).color(theme::TEXT));
                return;
            }
            // (Stays until tried again or put away: these photos still have the old word.)
            if let Some((again, after)) = self.tag.words.missed.take() {
                if ui::button(ui, "Try again", egui::vec2(0.0, 26.0), ui::Look::teal(), theme::font(12.0), None).on_hover_text("Once their folder can be reached again").clicked() {
                    let job = self.library.words_again(again, &self.store, ui.ctx());
                    self.start_words(job, "Trying the rest again".to_owned(), after);
                } else if !ui::button(ui, "×", egui::vec2(22.0, 22.0), ui::Look::ghost(), theme::font(13.0), None).on_hover_text("Leave them as they are").clicked() {
                    self.tag.words.missed = Some((again, after));
                    if let Some(n) = &mut self.tag.note {
                        n.1 = std::time::Instant::now();
                    }
                }
                self.tag_note(ui);
                return;
            }
            let n = self.tag.words.picked.len();
            if n == 0 {
                self.bar_hint(ui, "Pick photos to change their keywords under Details at the right.");
                return;
            }
            ui.label(egui::RichText::new(format!("{} picked", thousands(n))).font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
            if ui::button(ui, "×", egui::vec2(22.0, 22.0), ui::Look::ghost(), theme::font(13.0), None).on_hover_text("Pick none  (Esc)").clicked() {
                self.tag.words.picked.clear();
                return;
            }
            if ui::button(ui, "Export\u{2026}", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).clicked() {
                let targets = self.tag.words.picked.iter().cloned().collect();
                self.apply_action(filmstrip::Action::Export(targets), &ui.ctx().clone());
            }
            self.tag_note(ui);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_and_sorted() {
        let all = [("snow".to_owned(), 9), ("Xmas".to_owned(), 5), ("beach".to_owned(), 2)];
        let names = |find: &str, by_name| fitting_words(&all, find, by_name).into_iter().map(|w| w.0).collect::<Vec<_>>();
        assert_eq!(names("", false), ["snow", "Xmas", "beach"]);
        assert_eq!(names("", true), ["beach", "snow", "Xmas"], "capitals make no difference");
        assert_eq!(names("XM", false), ["Xmas"]);
    }

    #[test]
    fn words_stand_in_as_many_columns_as_fit() {
        assert_eq!([90.0, 183.0, 354.0, 1080.0].map(columns), [1, 1, 2, 6]);
    }

    #[test]
    fn says_how_a_change_went() {
        let change = After::Change(vec!["xmas".into()], Some("Christmas".into()));
        assert_eq!(went(&change, 1912, 0, 0), "Changed on 1,912 photos.");
        assert_eq!(went(&change, 1912, 63, 0), "Changed on 1,912 photos. 63 are in a folder that can't be reached and still have the word xmas.");
        assert_eq!(went(&After::Undo, 1900, 0, 12), "Put back on 1,900 photos. 12 were changed since, and stay as they are.");
        assert_eq!(went(&After::Undo, 1, 0, 1), "Put back on 1 photo. 1 was changed since, and stays as it is.");
    }

    #[test]
    fn several_words_are_picked_one_by_one() {
        let mut w = Words::default();
        w.choose("a", false);
        w.choose("b", true);
        assert_eq!((w.chosen.len(), w.open.as_deref()), (2, Some("b")));
        w.choose("b", true);
        assert_eq!((w.chosen.len(), w.open.as_deref()), (1, Some("a")), "the photos are those of a word still picked");
        w.choose("c", false);
        assert_eq!(w.chosen.iter().collect::<Vec<_>>(), ["c"]);
    }
}
