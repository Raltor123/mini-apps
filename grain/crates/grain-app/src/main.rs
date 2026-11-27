//! Grain : éditeur d'images pour Linux.

mod files;
mod jobs;
mod state;
mod ui;
mod view;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0])
            .with_title("Grain")
            // Sway retrouve la fenêtre et son icône par cet identifiant (voir grain.desktop).
            .with_app_id("grain"),
        ..Default::default()
    };
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    eframe::run_native(
        "Grain",
        options,
        Box::new(move |_cc| Ok(Box::new(ui::GrainApp::with_file(file.as_deref())))),
    )
}
