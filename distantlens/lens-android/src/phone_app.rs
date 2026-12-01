//! Interface du téléphone : écran principal et réglages (langue, caméra,
//! définition, images par seconde, débit).
//!
//! Indépendante d'Android : elle tourne aussi sur ordinateur (aperçu).

use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui;
use lens_core::settings::{FRAME_RATES, RESOLUTIONS};
use lens_core::{Facing, StreamSettings};
use lens_ui::i18n::{self, Lang};
use lens_ui::{tr, trf};

/// Débits proposés, en kbit/s.
const BITRATES_KBPS: &[u32] = &[2000, 4000, 8000, 16_000];

/// Hauteur des boutons, assez grande pour le doigt.
const TOUCH: f32 = 44.0;

/// Ce que la plateforme fournit à l'interface (rien dans l'aperçu).
#[derive(Default)]
pub struct Platform {
    /// Zone de la fenêtre hors barres système, en pixels : gauche, haut,
    /// droite, bas.
    pub content_rect: Option<Box<dyn Fn() -> [i32; 4]>>,
    /// Met l'appli en arrière-plan (bouton retour sur l'écran principal).
    pub leave: Option<Box<dyn Fn()>>,
    /// Nom de l'appareil, tel que choisi dans les paramètres d'Android.
    pub device_name: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Settings,
}

pub struct PhoneApp {
    screen: Screen,
    platform: Platform,
    lang_file: Option<PathBuf>,
    stream: StreamSettings,
    /// Fichier des réglages du flux (à côté de celui de la langue).
    stream_file: Option<PathBuf>,
    /// Nom sous lequel le téléphone s'annonce à l'ordinateur.
    device_name: String,
}

impl PhoneApp {
    pub fn new(cc: &eframe::CreationContext<'_>, lang_file: Option<PathBuf>, platform: Platform) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let stream_file = lang_file.as_deref().and_then(Path::parent).map(|d| d.join("stream"));
        let stream = stream_file
            .as_deref()
            .and_then(|f| fs::read_to_string(f).ok())
            .map(|t| StreamSettings::parse(&t))
            .unwrap_or_default();
        let device_name = platform.device_name.clone().unwrap_or_else(|| "Distantlens".to_owned());
        PhoneApp { screen: Screen::Home, platform, lang_file, stream, stream_file, device_name }
    }

    fn save_stream(&self) {
        if let Some(f) = &self.stream_file {
            if let Some(dir) = f.parent() {
                let _ = fs::create_dir_all(dir);
            }
            if let Err(e) = fs::write(f, self.stream.to_text()) {
                log::warn!("{}: {e}", f.display());
            }
        }
    }

    /// Hauteur des barres système en haut et en bas, en points : l'appli
    /// dessine sur toute la fenêtre, on leur réserve leur place.
    fn system_bars(&self, ctx: &egui::Context) -> (f32, f32) {
        let Some(content_rect) = &self.platform.content_rect else { return (0.0, 0.0) };
        let [_, top, _, bottom] = content_rect();
        let ppp = ctx.pixels_per_point();
        let height_px = ctx.viewport_rect().height() * ppp;
        if bottom <= top {
            return (0.0, 0.0); // pas encore connue
        }
        ((top as f32 / ppp).max(0.0), ((height_px - bottom as f32) / ppp).max(0.0))
    }

    fn back(&mut self, ctx: &egui::Context) {
        match self.screen {
            Screen::Settings => self.screen = Screen::Home,
            Screen::Home => match &self.platform.leave {
                Some(leave) => leave(),
                None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            },
        }
    }

    /// Ouvre les réglages (aperçu).
    pub fn show_settings(&mut self) {
        self.screen = Screen::Settings;
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        let row = egui::vec2(ui.available_width(), TOUCH);
        ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.heading("Distantlens");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if gear_button(ui).on_hover_text(tr!("Settings", "Réglages")).clicked() {
                    self.screen = Screen::Settings;
                }
            });
        });
        ui.separator();
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(trf!("This phone: {}", "Ce téléphone : {}", self.device_name));
            ui.add_space(8.0);
            let s = &self.stream;
            ui.weak(format!(
                "{} · {}×{} · {} {} · {} Mbit/s",
                facing_label(s.facing),
                s.width,
                s.height,
                s.fps,
                tr!("fps", "im/s"),
                s.bitrate_kbps as f32 / 1000.0
            ));
            ui.add_space(24.0);
            ui.label(tr!(
                "The camera and sending to the computer are coming next.",
                "La caméra et l'envoi à l'ordinateur arrivent à l'étape suivante."
            ));
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Back", "Retour")).clicked() {
                self.screen = Screen::Home;
            }
            ui.heading(tr!("Settings", "Réglages"));
        });
        ui.add_space(16.0);

        section(ui, tr!("Language", "Langue"));
        let current = i18n::current();
        for lang in Lang::ALL {
            if choice(ui, lang == current, lang.native_name()) {
                i18n::choose(lang, self.lang_file.as_deref());
            }
        }

        let before = self.stream.clone();
        section(ui, tr!("Camera", "Caméra"));
        for facing in [Facing::Back, Facing::Front] {
            if choice(ui, self.stream.facing == facing, facing_label(facing)) {
                self.stream.facing = facing;
            }
        }

        section(ui, tr!("Resolution", "Définition"));
        for &(w, h, name) in RESOLUTIONS {
            let selected = (self.stream.width, self.stream.height) == (w, h);
            if choice(ui, selected, &format!("{name} — {w}×{h}")) {
                (self.stream.width, self.stream.height) = (w, h);
            }
        }

        section(ui, tr!("Frames per second", "Images par seconde"));
        ui.horizontal_wrapped(|ui| {
            for &fps in FRAME_RATES {
                if small_choice(ui, self.stream.fps == fps, &fps.to_string()) {
                    self.stream.fps = fps;
                }
            }
        });

        section(ui, tr!("Bitrate (quality)", "Débit (qualité)"));
        ui.horizontal_wrapped(|ui| {
            for &kbps in BITRATES_KBPS {
                if small_choice(ui, self.stream.bitrate_kbps == kbps, &format!("{} Mbit/s", kbps / 1000)) {
                    self.stream.bitrate_kbps = kbps;
                }
            }
        });
        ui.weak(tr!(
            "Higher is sharper, but needs a good Wi-Fi.",
            "Plus élevé : image plus nette, mais il faut un bon Wi-Fi."
        ));

        if self.stream != before {
            self.save_stream();
        }
    }
}

fn facing_label(facing: Facing) -> &'static str {
    match facing {
        Facing::Back => tr!("Back camera", "Caméra arrière"),
        Facing::Front => tr!("Front camera", "Caméra avant"),
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(16.0);
    ui.label(egui::RichText::new(title).strong());
}

/// Choix sur toute la largeur ; `true` si on vient de le toucher.
fn choice(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let button = egui::Button::selectable(selected, label).min_size(egui::vec2(ui.available_width(), TOUCH));
    ui.add(button).clicked()
}

/// Petit choix, plusieurs par ligne.
fn small_choice(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    ui.add(egui::Button::selectable(selected, label).min_size(egui::vec2(TOUCH * 1.6, TOUCH))).clicked()
}

/// Bouton engrenage, à la taille du doigt.
fn gear_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(TOUCH, TOUCH), egui::Sense::click());
    let visuals = ui.style().interact(&resp);
    ui.painter().rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
    lens_ui::paint_gear(ui.painter(), rect.center(), TOUCH * 0.3, visuals.fg_stroke.color);
    resp
}

impl eframe::App for PhoneApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (top, bottom) = self.system_bars(&ctx);
        for (id, size, at_top) in [("status_bar", top, true), ("nav_bar", bottom, false)] {
            if size > 0.0 {
                let panel = if at_top { egui::Panel::top(id) } else { egui::Panel::bottom(id) };
                panel.exact_size(size).frame(egui::Frame::NONE).show_separator_line(false).show(ui, |_| {});
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack)) {
            self.back(&ctx);
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.screen {
                Screen::Home => self.home(ui),
                Screen::Settings => self.settings(ui),
            })
        });
    }
}
