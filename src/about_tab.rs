//! Settings > About: the version, the licence, and whose work is in Develop (the list every
//! device shares: core's credits.rs).

use crate::{theme, ui};
use develop_engine::credits::{self, Credit, Device};
use eframe::egui;

/// Someone's work: what it does here, whose it is with a link to their page, and its licence.
fn line(ui: &mut egui::Ui, c: &Credit) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if !c.what.is_empty() {
            ui.label(egui::RichText::new(format!("{}:", c.what)).font(theme::font(12.0)).color(theme::TEXT));
        }
        ui.hyperlink_to(egui::RichText::new(&c.name).font(theme::font(12.0)), &c.link).on_hover_text(&c.link);
        ui.label(ui::dim(&c.license, 11.0));
    });
}

pub fn show(ui: &mut egui::Ui) {
    ui.label(egui::RichText::new(format!("Develop {}", env!("CARGO_PKG_VERSION"))).font(theme::font(15.0)).color(theme::TEXT_BRIGHT));
    ui.label(ui::dim(credits::COPYRIGHT, 11.5));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(ui::dim("Free and open source, under the", 11.5));
        ui.hyperlink_to(egui::RichText::new("GNU General Public License, version 3 or later").font(theme::font(11.5)), "https://www.gnu.org/licenses/gpl-3.0.html");
        ui.label(ui::dim("and without any warranty.", 11.5));
        ui.hyperlink_to(egui::RichText::new("Develop's page").font(theme::font(11.5)), credits::HOME);
    });
    ui.add_space(8.0);
    egui::ScrollArea::vertical().id_source("credits").max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.label(egui::RichText::new("With the work of").font(theme::font(13.0)).color(theme::TEXT_BRIGHT));
        for c in credits::credits(Device::Computer) {
            line(ui, &c);
        }
        ui.add_space(6.0);
        for n in credits::notices(Device::Computer) {
            ui.label(ui::dim(n, 11.5));
        }
        ui.add_space(6.0);
        egui::CollapsingHeader::new(egui::RichText::new("All other open-source software inside").font(theme::font(12.0))).show(ui, |ui| {
            for c in credits::parts(Device::Computer) {
                line(ui, &c);
            }
        });
    });
}
