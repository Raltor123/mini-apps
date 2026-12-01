//! Distantlens (bureau) : la caméra du téléphone comme webcam de
//! l'ordinateur, par le Wi-Fi ou par adb.

mod app;

use std::env;
use std::path::PathBuf;

use eframe::egui;
use lens_ui::i18n::{self, Lang};

/// `$XDG_CONFIG_HOME/distantlens`.
fn config_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("distantlens"))
}

/// Langue de la locale du système (`LANGUAGE`, puis `LC_ALL`,
/// `LC_MESSAGES`, `LANG`) ; anglais si elle n'est ni anglaise ni française.
fn system_lang() -> Lang {
    let var = |k: &str| env::var(k).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
    let languages = var("LANGUAGE").unwrap_or_default();
    languages.split(':').chain([locale.as_str()]).find_map(Lang::parse).unwrap_or(Lang::En)
}

fn main() -> eframe::Result {
    let lang_file = config_dir().map(|d| d.join("language"));
    i18n::set(lang_file.as_deref().and_then(i18n::load).unwrap_or_else(system_lang));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Distantlens")
            .with_app_id("distantlens")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native("Distantlens", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, lang_file)))))
}
