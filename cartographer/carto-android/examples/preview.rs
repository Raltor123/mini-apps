//! Aperçu de l'interface du téléphone sur l'ordinateur, dans une fenêtre au
//! format d'un téléphone. Les plans sont lus dans le dossier donné en
//! argument (par défaut `./plans`).
//!
//!     cargo run -p carto-android --example preview -- ~/mes-plans
//!
//! Boussole simulée : ← / → tournent le « téléphone » de 5° (Maj : 30°).
//! Variables d'environnement : `PREVIEW_HEADING` (cap de départ, en degrés),
//! `PREVIEW_FOLLOW=1` (démarrer avec la carte orientée selon la boussole),
//! `PREVIEW_SEARCH="340/70,250"` (recherche : carrefours séparés par `/`),
//! `PREVIEW_IMPORT=carte.png` (ouvre l'image comme une carte choisie sur le
//! téléphone : découpage puis plan vide).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use carto_android::{Heading, HeadingSource, PhoneApp, Platform};
use carto_ui::i18n::{self, Lang};
use eframe::egui;

struct SimulatedCompass(Mutex<f32>);

impl HeadingSource for SimulatedCompass {
    fn heading(&self) -> Option<Heading> {
        Some(Heading { deg: *self.0.lock().unwrap(), accuracy_deg: Some(10.0) })
    }

    fn available(&self) -> Option<bool> {
        Some(true)
    }
}

struct Preview {
    app: PhoneApp,
    compass: Arc<SimulatedCompass>,
}

impl eframe::App for Preview {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let (left, right, shift) = ui
            .input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.modifiers.shift));
        let step = if shift { 30.0 } else { 5.0 };
        let delta = if left {
            -step
        } else if right {
            step
        } else {
            0.0
        };
        if delta != 0.0 {
            let mut h = self.compass.0.lock().unwrap();
            *h = carto_core::geom::normalize_deg(*h + delta);
        }
        self.app.ui(ui, frame);
    }
}

fn main() -> eframe::Result {
    let lang = std::env::var("LANG").ok().as_deref().and_then(Lang::parse).unwrap_or(Lang::En);
    i18n::set(lang);
    let dir = std::env::args_os().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("plans"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cartographer (aperçu téléphone)")
            .with_app_id("cartographer-preview")
            .with_inner_size([400.0, 850.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Cartographer preview",
        options,
        Box::new(move |cc| {
            let env = |k: &str| std::env::var(k).ok();
            let start = env("PREVIEW_HEADING").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let compass = Arc::new(SimulatedCompass(Mutex::new(start)));
            let platform = Platform { compass: Some(compass.clone()), ..Default::default() };
            let mut app = PhoneApp::new(cc, dir, None, platform);
            app.set_follow_compass(env("PREVIEW_FOLLOW").as_deref() == Some("1"));
            // PREVIEW_NOTE="texte" (ouvre la note) ou PREVIEW_NOTE_MAP="texte" (reste sur la carte).
            if let Some(t) = env("PREVIEW_NOTE") {
                app.demo_note(&t, true);
            }
            if let Some(t) = env("PREVIEW_NOTE_MAP") {
                app.demo_note(&t, false);
            }
            // PREVIEW_SEARCH="340/70,250" : recherche, carrefours séparés par « / ».
            if let Some(v) = env("PREVIEW_SEARCH") {
                let crossings: Vec<Vec<f32>> =
                    v.split('/').map(|c| c.split(',').filter_map(|a| a.trim().parse().ok()).collect()).collect();
                app.demo_search(&crossings);
            }
            // PREVIEW_VISIBLE="Nom" : visible sur le réseau sous ce nom (réception Wi-Fi).
            if let Some(name) = env("PREVIEW_VISIBLE") {
                app.demo_visible(&name);
            }
            // PREVIEW_IMPORT=carte.png : ouvre cette image comme une carte choisie sur le téléphone.
            if let Some(v) = env("PREVIEW_IMPORT") {
                app.demo_import(std::path::Path::new(&v));
            }
            Ok(Box::new(Preview { app, compass }))
        }),
    )
}
