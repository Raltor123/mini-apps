//! Cartoctet : visualiser quels dossiers et fichiers occupent de la place sur le disque.

mod app;
mod mounts;
mod scan;
mod tree;
mod treemap;
mod util;

use std::path::PathBuf;

fn main() -> eframe::Result {
    let initial = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Cartoctet")
            .with_app_id("cartoctet")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Cartoctet",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial)))),
    )
}
