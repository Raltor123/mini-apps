//! Size Visualizer : visualiser quels dossiers et fichiers occupent de la place sur le disque.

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
            .with_title("Size Visualizer")
            .with_app_id("size_visualizer")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Size Visualizer",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial)))),
    )
}
