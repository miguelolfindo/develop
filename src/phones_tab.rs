//! Settings > Phones: Develop server on this computer, and what stays when the window is closed
//! (see background.rs). Everything here is off until it is turned on.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::{background, prefs, theme, ui};
use eframe::egui;

/// How the server on this computer is, as it said last.
#[derive(Clone, Default, PartialEq)]
struct Now {
    running: bool,
    phones: usize,
}

#[derive(Default)]
pub struct Tab {
    /// Looking for another server, before turning this one on.
    looking: Option<Receiver<Vec<String>>>,
    /// Those found: the question is up.
    others: Option<Vec<String>>,
    now: Arc<Mutex<Now>>,
    asked: Option<Instant>,
}

/// The servers on the network that look after another library than this computer's own.
fn others() -> Vec<String> {
    use develop_engine::helper;
    let own = background::own_id();
    helper::discover(Duration::from_secs(2)).into_iter().filter(|s| own.is_none() || helper::library_of(s) != own).collect()
}

fn turn_on() {
    prefs::set_flag(background::SERVER, true);
    background::start();
}

impl Tab {
    /// Returns something to say at the bottom of the window.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut note = None;
        // The icon's menu can turn the server off too.
        if self.asked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.asked = Some(Instant::now());
            prefs::read_again();
            let now = self.now.clone();
            std::thread::spawn(move || {
                let phones = background::here().and_then(|h| {
                    let mut r = ureq::get(format!("{}/admin/status", h.address)).call().ok()?;
                    let v: serde_json::Value = serde_json::from_str(&r.body_mut().read_to_string().ok()?).ok()?;
                    v["phones"].as_array().map(Vec::len)
                });
                *now.lock().unwrap() = Now { running: phones.is_some(), phones: phones.unwrap_or(0) };
            });
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        if let Some(found) = self.looking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.looking = None;
            match found.is_empty() {
                true => turn_on(),
                false => self.others = Some(found),
            }
        }

        let on = prefs::flag(background::SERVER, false);
        ui.label(egui::RichText::new("Your photos in Develop on your phone").font(theme::font(13.0)).color(theme::TEXT_BRIGHT));
        ui.label(ui::dim("Develop on a phone reaches your library through Develop server. Have a file server (NAS)? Run it there, and it works while this computer is off. No file server? Run it on this computer.", 11.0));
        ui.add_space(6.0);
        let mut tick = on;
        if ui.add_enabled(self.looking.is_none() && self.others.is_none() && (on || background::has_server()), egui::Checkbox::new(&mut tick, "Run Develop server on this computer")).changed() {
            if tick {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(others());
                });
                self.looking = Some(rx);
            } else {
                prefs::set_flag(background::SERVER, false);
            }
        }
        if !background::has_server() {
            ui.label(ui::dim("The server isn't installed with this copy of Develop. Installing Develop again from its download page brings it.", 11.0));
        }
        if self.looking.is_some() {
            ui.label(ui::dim("Looking for a server you may already have…", 11.0));
        }
        if let Some(found) = self.others.clone() {
            egui::Frame::none().stroke(egui::Stroke::new(1.0_f32, theme::TEAL)).rounding(6.0).inner_margin(10.0).show(ui, |ui| {
                ui.label(format!("There is a Develop server on your network already, at {}.", found.iter().map(|s| s.trim_start_matches("http://")).collect::<Vec<_>>().join(" and ")));
                ui.label(ui::dim("You don't need a second one for the same photos. Two servers each keep their own copies and their own paired phones. A second one makes sense for photos that are only on this computer.", 11.0));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui::button(ui, "Leave it off", egui::vec2(0.0, 24.0), ui::Look::primary(), theme::font(12.0), None).clicked() {
                        self.others = None;
                    }
                    if ui::button(ui, "Turn it on anyway", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).clicked() {
                        self.others = None;
                        turn_on();
                    }
                });
            });
        }
        if on {
            let now = self.now.lock().unwrap().clone();
            let text = match (now.running, now.phones) {
                _ if crate::library::folder_list().is_empty() => "Add the folders with your photos to the library first: phones see those.".to_owned(),
                (false, _) => "Starting…".into(),
                (true, 0) => "Running. No phone is paired yet.".into(),
                (true, 1) => "Running. One phone is paired.".into(),
                (true, n) => format!("Running. {n} phones are paired."),
            };
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(text).font(theme::font(12.0)).color(theme::TEAL));
                if now.running {
                    if ui::button(ui, "Pair a phone", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Opens the server's page, where you make a code to type on the phone").clicked() {
                        background::open_page("#devices");
                    }
                    if ui::button(ui, "Server page", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).clicked() {
                        background::open_page("");
                    }
                }
            });
            if cfg!(windows) {
                ui.label(ui::dim("If Windows asks whether Develop may use your network, allow private networks: phones can't reach it otherwise.", 11.0));
            } else if cfg!(target_os = "macos") {
                ui.label(ui::dim("If your Mac asks whether Develop may accept connections, allow it: phones can't reach it otherwise.", 11.0));
            }
            ui.add_space(6.0);
            let mut awake = prefs::flag(background::AWAKE, false);
            if ui.checkbox(&mut awake, "Keep this computer awake while the server is on").changed() {
                prefs::set_flag(background::AWAKE, awake);
            }
            ui.label(ui::dim("Phones can't connect while the computer sleeps. Staying awake uses more power, on a laptop's battery too. The screen may still go off, and closing a laptop's lid still puts it to sleep.", 11.0));
        }

        ui.add_space(10.0);
        ui.label(egui::RichText::new("When Develop is closed").font(theme::font(13.0)).color(theme::TEXT_BRIGHT));
        let mut help = prefs::flag(background::HELP, false);
        if ui.checkbox(&mut help, "Keep helping my file server").changed() {
            prefs::set_flag(background::HELP, help);
            background::start();
        }
        ui.label(ui::dim("For a Develop server on a file server: this computer goes on making phone copies and doing the Quick ratings phones ask for.", 11.0));
        if background::wanted() {
            ui.add_space(6.0);
            let mut all = prefs::get(background::CLOSING).as_deref() == Some("all");
            let before = all;
            let icon = if cfg!(target_os = "macos") { "the menu bar" } else { "the taskbar, by the clock" };
            ui.label(ui::dim(format!("Develop's icon stays in {icon}. Closing the window:"), 11.5));
            ui.radio_value(&mut all, false, "Closes it, and keeps only what your phones need (recommended)");
            ui.label(ui::dim("    Frees the memory and graphics card for other programs. Opening Develop again reads the library anew.", 11.0));
            ui.radio_value(&mut all, true, "Hides it, and keeps all of Develop open");
            ui.label(ui::dim("    Opens again at once, but keeps using as much memory as the open window, which can be several GB for a big library.", 11.0));
            if all != before {
                prefs::set(background::CLOSING, if all { "all" } else { "server" });
            }
            ui.add_space(6.0);
            let mut login = prefs::flag(background::LOGIN, false);
            if ui.checkbox(&mut login, "Start this when I sign in to the computer").on_hover_text("Only the icon and what your phones need, not Develop's window").changed() {
                match background::set_login(login) {
                    Ok(()) => prefs::set_flag(background::LOGIN, login),
                    Err(e) => note = Some(format!("That couldn't be changed: {e}")),
                }
            }
        } else if prefs::flag(background::LOGIN, false) && background::set_login(false).is_ok() {
            // Nothing left to start.
            prefs::set_flag(background::LOGIN, false);
        }
        note
    }
}
