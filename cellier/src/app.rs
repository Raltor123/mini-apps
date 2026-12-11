//! Fenêtre principale.

use crate::i18n::{self, tr, trf};
use eframe::egui::{self, Align, Layout, Ui};

pub struct App {}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        App {}
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Cellier");
            ui.with_layout(Layout::right_to_left(Align::Center), settings_menu);
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(2.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let count = 0;
            ui.weak(trf!("{count} games", "{count} jeux"));
        });
    }
}

/// Bouton ⚙ des réglages, avec son menu. L'engrenage est dessiné : les
/// polices embarquées d'egui n'ont pas ce symbole.
fn settings_menu(ui: &mut Ui) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(egui::vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, i18n::menu);
    let color = ui.style().interact(&response).fg_stroke.color;
    paint_gear(ui.painter(), response.rect.center(), h * 0.36, color);
    response.on_hover_text(tr!("Settings", "Réglages"));
}

/// Engrenage à huit dents de rayon `r`.
fn paint_gear(painter: &egui::Painter, center: egui::Pos2, r: f32, color: egui::Color32) {
    const TEETH: usize = 8;
    let step = std::f32::consts::TAU / TEETH as f32;
    let points = (0..TEETH)
        .flat_map(|i| {
            [(0.0, 0.72), (0.18, 1.0), (0.5, 1.0), (0.68, 0.72)].map(|(frac, radius)| {
                let a = (i as f32 + frac) * step;
                center + egui::vec2(a.cos(), a.sin()) * r * radius
            })
        })
        .collect();
    let stroke = egui::Stroke::new(r * 0.2, color);
    painter.add(egui::Shape::closed_line(points, stroke));
    painter.circle_stroke(center, r * 0.3, stroke);
}
