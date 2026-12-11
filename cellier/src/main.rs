//! Cellier : bibliothèque de jeux Windows lancés avec Proton ou Wine, un
//! préfixe par jeu, installés depuis un setup.exe ou un script Lutris.

mod app;
mod i18n;

fn main() -> eframe::Result {
    i18n::init();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Cellier")
            .with_app_id("cellier")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native("Cellier", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
