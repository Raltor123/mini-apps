//! Distantlens : ce que partagent les interfaces du bureau et du téléphone —
//! la langue ([`i18n`], macros [`tr!`] et [`trf!`]) et quelques éléments egui.

pub mod i18n;

use egui::{Color32, Painter, Pos2, Stroke, Ui, vec2};

/// Bouton ⚙ des réglages, avec son menu. L'engrenage est dessiné : les
/// polices embarquées d'egui n'ont pas ce symbole.
pub fn settings_button(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, add_contents);
    let color = ui.style().interact(&response).fg_stroke.color;
    paint_gear(ui.painter(), response.rect.center(), h * 0.36, color);
    response.on_hover_text(tr!("Settings", "Réglages"));
}

/// Engrenage à huit dents de rayon `r`.
pub fn paint_gear(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    const TEETH: usize = 8;
    let step = std::f32::consts::TAU / TEETH as f32;
    let points = (0..TEETH)
        .flat_map(|i| {
            [(0.0, 0.72), (0.18, 1.0), (0.5, 1.0), (0.68, 0.72)].map(|(frac, radius)| {
                let a = (i as f32 + frac) * step;
                center + vec2(a.cos(), a.sin()) * r * radius
            })
        })
        .collect();
    let stroke = Stroke::new(r * 0.2, color);
    painter.add(egui::Shape::closed_line(points, stroke));
    painter.circle_stroke(center, r * 0.3, stroke);
}

/// Choix de la langue, dans les réglages ; le choix est retenu dans
/// `lang_file`.
pub fn language_choice(ui: &mut Ui, lang_file: Option<&std::path::Path>) {
    ui.label(egui::RichText::new(tr!("Language", "Langue")).strong());
    let current = i18n::current();
    for lang in i18n::Lang::ALL {
        if ui.radio(lang == current, lang.native_name()).clicked() && lang != current {
            i18n::choose(lang, lang_file);
        }
    }
}
