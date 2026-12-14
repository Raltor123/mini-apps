//! Grain : éditeur d'images pour Linux.
//!
//! Un seul binaire : `grain [FICHIER]` ouvre la fenêtre, `grain <commande> …` lance la ligne de commande.

mod cli;
mod dialog;
mod files;
mod jobs;
mod state;
mod ui;
mod view;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    grain_core::i18n::init();
    let first = std::env::args_os().nth(1);
    if first.as_deref().is_some_and(cli::is_command_line) {
        return match cli::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}: {e:?}", grain_core::tr!("Error", "Erreur"));
                ExitCode::FAILURE
            }
        };
    }
    match window(first.map(PathBuf::from)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("grain: {e}");
            ExitCode::FAILURE
        }
    }
}

fn window(file: Option<PathBuf>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0])
            .with_title("Grain")
            // Sway retrouve la fenêtre et son icône par cet identifiant (voir grain.desktop).
            .with_app_id("grain"),
        // Grain lit et écrit le presse-papiers lui-même (wl-paste / xclip, images comprises) :
        // Ctrl+C / Ctrl+V / Maj+Inser doivent lui arriver comme des touches, et non être
        // convertis par egui en événements texte (avalés quand le presse-papiers ne contient qu'une image).
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native("Grain", options, Box::new(move |_cc| Ok(Box::new(ui::GrainApp::with_file(file.as_deref())))))
}
