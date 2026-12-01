//! Aperçu de l'interface du téléphone sur l'ordinateur, dans une fenêtre au
//! format d'un téléphone.
//!
//!     cargo run -p lens-android --example preview
//!
//! Les réglages sont lus et enregistrés dans le dossier donné en argument
//! (par défaut, aucun : rien n'est retenu). `PREVIEW_NAME` donne le nom du
//! « téléphone », `PREVIEW_SETTINGS=1` ouvre directement les réglages.

use std::path::PathBuf;

use eframe::egui;
use lens_android::{PhoneApp, Platform};
use lens_ui::i18n::{self, Lang};

fn main() -> eframe::Result {
    let lang = std::env::var("LANG").ok().as_deref().and_then(Lang::parse).unwrap_or(Lang::En);
    i18n::set(lang);
    let lang_file = std::env::args_os().nth(1).map(|d| PathBuf::from(d).join("language"));
    if let Some(l) = lang_file.as_deref().and_then(i18n::load) {
        i18n::set(l);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Distantlens (aperçu téléphone)")
            .with_app_id("distantlens-preview")
            .with_inner_size([400.0, 850.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Distantlens preview",
        options,
        Box::new(move |cc| {
            let platform = Platform {
                device_name: Some(std::env::var("PREVIEW_NAME").unwrap_or_else(|_| "Aperçu".to_owned())),
                ..Default::default()
            };
            let mut app = PhoneApp::new(cc, lang_file, platform);
            if std::env::var("PREVIEW_SETTINGS").as_deref() == Ok("1") {
                app.show_settings();
            }
            Ok(Box::new(app))
        }),
    )
}
