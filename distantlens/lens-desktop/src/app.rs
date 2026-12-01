//! Fenêtre de bureau : barre du haut (téléphone, réglages ⚙) et, au centre,
//! l'image reçue du téléphone.

use std::path::PathBuf;

use eframe::egui;
use lens_ui::{tr, trf};

pub struct App {
    lang_file: Option<PathBuf>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, lang_file: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        App { lang_file }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Distantlens");
            ui.separator();
            ui.label(tr!("No phone connected", "Aucun téléphone connecté"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                lens_ui::settings_button(ui, |ui| lens_ui::language_choice(ui, self.lang_file.as_deref()));
            });
        });
    }

    fn empty_view(&mut self, ui: &mut egui::Ui) {
        ui.centered_and_justified(|ui| {
            ui.label(trf!(
                "Open Distantlens on the phone and turn on “Visible on the network” (port {}).",
                "Ouvrez Distantlens sur le téléphone et activez « Visible sur le réseau » (port {}).",
                lens_core::PORT
            ));
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(ui, |ui| self.empty_view(ui));
    }
}
