//! The right side of the Edit room: the tools at the edge, and the panel of the open tool under
//! the histogram. Which tool is open follows from the tools themselves (a mask being painted,
//! the crop frame showing), so a key, a click and Esc all come to the same.

use super::*;

/// What the edit panel shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Adjust,
    Crop,
    Heal,
    Remove,
    Masks,
    Looks,
    Versions,
}

/// The tools in order: their names, icons, keys and what they are for.
const PAGES: [(Page, &str, ui::Icon, &str, &str); 7] = [
    (Page::Adjust, "Adjust", ui::Icon::Sliders, "", "Light, color, detail, effects and optics"),
    (Page::Crop, "Crop", ui::Icon::Crop, "R", "Crop, straighten and turn the photo"),
    (Page::Heal, "Heal", ui::Icon::Plaster, "Q", "Take away dust spots and blemishes"),
    (Page::Remove, "Remove", ui::Icon::Eraser, "E", "Paint over something to take it out of the photo"),
    (Page::Masks, "Masks", ui::Icon::HalfCircle, "K", "Change only the parts of the photo you paint or draw"),
    (Page::Looks, "Looks", ui::Icon::Sparkle, "L", "One-click looks, and your presets"),
    (Page::Versions, "Versions", ui::Icon::Stack, "V", "Several edits of the same photo, side by side"),
];

/// Width of the column of tools.
pub const WIDTH: f32 = 66.0;

impl App {
    /// The tool that is open.
    pub fn page(&self) -> Page {
        if self.crop_mode {
            Page::Crop
        } else if self.spot_tool {
            Page::Heal
        } else if self.remove.on {
            Page::Remove
        } else if self.mask_tool {
            Page::Masks
        } else {
            self.side_page
        }
    }

    /// Open `page`; the tool that was open is left as Done leaves it.
    pub fn set_page(&mut self, page: Page) {
        if self.page() == page {
            self.show_right = true;
            return;
        }
        if self.spot_tool {
            self.set_spot_tool(false);
        }
        if self.mask_tool {
            self.set_mask_tool(false);
        }
        if self.remove.on {
            self.set_remove_tool(false);
        }
        self.crop_mode = false;
        self.crop_drag = None;
        self.side_page = if matches!(page, Page::Looks | Page::Versions) { page } else { Page::Adjust };
        self.show_right = true;
        if page != Page::Adjust {
            self.wb_pick = false;
            self.guide_tool = false;
            self.guide_drag = None;
        }
        match page {
            Page::Crop => {
                self.crop_mode = true;
                self.crop_wish = self.crop;
                self.zoom = None;
            }
            Page::Heal => self.set_spot_tool(true),
            Page::Remove => self.set_remove_tool(true),
            Page::Masks => self.set_mask_tool(true),
            Page::Adjust | Page::Looks | Page::Versions => {}
        }
    }

    /// Open `page`, or go back to Adjust when it is open already.
    pub fn toggle_page(&mut self, page: Page) {
        self.set_page(if self.page() == page { Page::Adjust } else { page });
    }

    /// The column of tools at the right edge.
    pub fn tools_column(&mut self, ui: &mut egui::Ui) {
        let now = self.page();
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        let used = |page: Page| match page {
            Page::Crop => self.crop != crop::FULL || self.angle != 0.0,
            Page::Heal => !self.spots.is_empty(),
            Page::Remove => !self.remove.list.is_empty(),
            Page::Masks => !self.masks.is_empty(),
            Page::Looks => self.look.is_some(),
            Page::Versions => open.as_ref().is_some_and(|p| !self.store.versions(p).is_empty()),
            Page::Adjust => false,
        };
        let mut pick = None;
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_enabled_ui(self.loaded.is_some(), |ui| {
            for (page, name, icon, key, hint) in PAGES {
                let on = page == now && self.show_right;
                let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), egui::Sense::click());
                let color = if !ui.is_enabled() {
                    theme::FADED
                } else if on || response.hovered() {
                    theme::TEXT_BRIGHT
                } else {
                    theme::TEXT
                };
                if on {
                    ui.painter().rect(rect, 5.0, theme::SELECTED, egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.45)));
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, 5.0, theme::ELEVATED);
                }
                ui::draw_icon(ui.painter(), icon, egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 8.0), egui::Vec2::splat(15.0)), color);
                ui.painter().text(rect.center() + egui::vec2(0.0, 13.0), egui::Align2::CENTER_CENTER, name, theme::font(11.5), color);
                let used = used(page);
                if used {
                    ui::dot(ui.painter(), rect.right_top() + egui::vec2(-9.0, 9.0), theme::TEAL);
                }
                let key = if key.is_empty() { String::new() } else { format!("  ({key})") };
                let has = if used { "\nThis photo has some" } else { "" };
                if response.on_hover_text(format!("{hint}{key}{has}")).clicked() {
                    pick = Some(page);
                }
            }
        });
        if let Some(page) = pick {
            // The open tool's own button closes it again, like its key.
            if page == now && self.show_right {
                self.set_page(Page::Adjust);
            } else {
                self.set_page(page);
            }
        }
    }

    /// The edit panel: the histogram, which edit is being changed, then the open tool.
    pub fn edit_panel(&mut self, ui: &mut egui::Ui) {
        freeze::step("edit panel");
        let side = egui::Margin { left: 12.0, right: 12.0, top: 0.0, bottom: 0.0 };
        let page = self.page();
        let low = ui.available_height() < 640.0;
        egui::TopBottomPanel::top("edit_panel_top").frame(egui::Frame::none().inner_margin(egui::Margin { top: 10.0, bottom: 6.0, ..side })).show_separator_line(false).show_inside(ui, |ui| {
            self.scope_box(ui, low);
            self.version_line(ui);
            if page != Page::Adjust {
                self.tool_head(ui, page);
            }
        });
        egui::CentralPanel::default().frame(egui::Frame::none().inner_margin(side)).show_inside(ui, |ui| {
            // The sliders stay inside the scrolling area, never drawn over the histogram.
            ui.visuals_mut().clip_rect_margin = 0.0;
            egui::ScrollArea::vertical().id_source(("edit_panel", page as u8)).auto_shrink([false, false]).show(ui, |ui| {
                match page {
                    Page::Adjust => self.pane_adjustments(ui),
                    Page::Crop => self.crop_panel(ui),
                    Page::Heal => self.spot_panel(ui),
                    Page::Remove => self.remove_panel(ui),
                    Page::Masks => self.mask_panel(ui),
                    Page::Looks => {
                        Self::sub_heading(ui, "Auto");
                        self.auto_panel(ui);
                        ui.add_space(8.0);
                        Self::sub_heading(ui, "Presets");
                        self.presets_panel(ui);
                    }
                    Page::Versions => self.versions_panel(ui),
                }
                ui.add_space(12.0);
            });
        });
    }

    /// The histogram or the vectorscope, with the name of the other to switch to it.
    fn scope_box(&mut self, ui: &mut egui::Ui, low: bool) {
        let color = prefs::flag("vectorscope", false);
        let (kind, height) = match (color, low) {
            (false, false) => (scopes::Kind::Histogram, 88.0),
            (false, true) => (scopes::Kind::Histogram, 60.0),
            (true, false) => (scopes::Kind::Vectorscope, 128.0),
            (true, true) => (scopes::Kind::Vectorscope, 100.0),
        };
        let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
        self.scope(ui, kind, height);
        let (other, hint) = if color {
            ("Histogram", "How much of the photo is dark, medium and bright: red, green and blue, white where all three overlap")
        } else {
            ("Vectorscope", "The photo's colors by hue (angle) and strength (distance from the center); the amber line is skin tone")
        };
        let galley = ui.painter().layout_no_wrap(other.to_owned(), theme::font(10.5), theme::TEXT_HEADER);
        let size = galley.size() + egui::vec2(10.0, 5.0);
        let at = egui::Rect::from_min_size(rect.right_top() + egui::vec2(-size.x - 4.0, 4.0), size);
        let response = ui.interact(at, ui.id().with("scope_switch"), egui::Sense::click()).on_hover_text(hint);
        let fill = if response.hovered() { theme::ELEVATED } else { egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xB0) };
        ui.painter().rect_filled(at, 3.0, fill);
        ui.painter().galley(at.min + egui::vec2(5.0, 2.5), galley, theme::TEXT_HEADER);
        if response.clicked() {
            prefs::set_flag("vectorscope", !color);
        }
    }

    /// While a version is edited: which one, and the way back. It shows with every tool, so
    /// nobody changes a version without knowing.
    fn version_line(&mut self, ui: &mut egui::Ui) {
        let Some((_, name)) = self.editing_version.clone() else { return };
        ui.add_space(8.0);
        let mut back = false;
        ui::pill(ui, theme::SELECTED, egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.55)), 6.0, egui::Margin::symmetric(10.0, 6.0), |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    back = ui::button(ui, "Main edit", egui::vec2(78.0, 24.0), ui::Look::bordered(), theme::font(11.5), None)
                        .on_hover_text("Back to the photo's own edit (or click the photo's card in the filmstrip)")
                        .clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(format!("Editing {name}")).font(theme::bold(12.0)).color(theme::TEAL)).truncate(true))
                            .on_hover_text("Changes save to this version");
                    });
                });
            });
        });
        if back {
            self.edit_main();
        }
    }

    /// The open tool's name, and Done: the same for every tool.
    fn tool_head(&mut self, ui: &mut egui::Ui, page: Page) {
        let Some((_, name, _, key, _)) = PAGES.iter().find(|p| p.0 == page) else { return };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.label(egui::RichText::new(*name).font(theme::bold(15.0)).color(theme::TEXT_BRIGHT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::button(ui, "Done", egui::vec2(62.0, 26.0), ui::Look::raised(), theme::font(12.5), None).on_hover_text(format!("Back to Adjust  ({key} or Esc)")).clicked() {
                    self.set_page(Page::Adjust);
                }
            });
        });
    }
}
