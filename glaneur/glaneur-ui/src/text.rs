//! Champs de texte : un `TextEdit` d'egui sur l'ordinateur ; sur le
//! téléphone, une boîte de saisie Android (vrai clavier, accents, dictée,
//! coller un lien), ouverte d'un toucher sur le champ.

use std::sync::OnceLock;

use egui::{Align, Layout, RichText, Sense, vec2};

/// Saisie de texte par la plateforme (Android).
pub trait NativeInput: Send + Sync {
    /// Ouvre la boîte de saisie ; la réponse arrive par [`NativeInput::poll`]
    /// avec la même étiquette.
    fn edit(&self, tag: &str, title: &str, initial: &str);
    /// Prochaine réponse : (étiquette, texte saisi ou `None` si annulé).
    fn poll(&self) -> Option<(String, Option<String>)>;
}

static NATIVE: OnceLock<Box<dyn NativeInput>> = OnceLock::new();

/// À appeler une fois, au démarrage, sur une plateforme qui saisit le texte
/// elle-même.
pub fn set_native(input: Box<dyn NativeInput>) {
    let _ = NATIVE.set(input);
}

pub fn is_native() -> bool {
    NATIVE.get().is_some()
}

fn result_id(tag: &str) -> egui::Id {
    egui::Id::unique(("glaneur-native-text", tag))
}

/// Relève les réponses de la plateforme (une fois par image).
pub fn poll(ctx: &egui::Context) {
    let Some(native) = NATIVE.get() else { return };
    while let Some((tag, text)) = native.poll() {
        if let Some(text) = text {
            ctx.data_mut(|d| d.insert_temp(result_id(&tag), text));
            ctx.request_repaint();
        }
    }
}

pub struct Field {
    pub response: egui::Response,
    /// Le texte a changé.
    pub changed: bool,
    /// Validé (Entrée, ou « OK » de la boîte de saisie).
    pub submitted: bool,
}

/// Un champ d'une ligne. `id_salt` le distingue des autres champs du même
/// endroit ; `title` est le titre de la boîte de saisie sur le téléphone.
pub fn field(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut String,
    title: &str,
    hint: &str,
    width: f32,
) -> Field {
    let Some(native) = NATIVE.get() else {
        let response = ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(width));
        let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        return Field { changed: response.changed(), submitted, response };
    };
    let id = ui.make_persistent_id(id_salt);
    let tag = id.value().to_string();
    let (mut changed, mut submitted) = (false, false);
    if let Some(text) = ui.ctx().data_mut(|d| d.remove_temp::<String>(result_id(&tag))) {
        changed = text != *value;
        submitted = true;
        *value = text;
    }
    // Comme un champ : fond de saisie, texte (ou indice) à gauche.
    let height = ui.spacing().interact_size.y.max(30.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let visuals = ui.style().interact(&response);
    ui.painter().rect(
        rect,
        visuals.corner_radius,
        ui.visuals().extreme_bg_color,
        visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(rect.shrink2(vec2(6.0, 0.0))).layout(Layout::left_to_right(Align::Center)),
    );
    let text = if value.is_empty() { RichText::new(hint).weak() } else { RichText::new(value.as_str()) };
    child.add(egui::Label::new(text).truncate().selectable(false));
    if response.clicked() {
        native.edit(&tag, title, value);
    }
    Field { response, changed, submitted }
}
