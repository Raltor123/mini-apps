//! Fenêtre des réglages : version par défaut, dossier des jeux, variables globales.

use eframe::egui::{self, RichText};

use super::widgets::{self, Pick};
use crate::gpu::{self, Gpu};
use crate::i18n::tr;
use crate::paths;
use crate::runner::Runner;
use crate::settings::Settings;

/// Affiche la fenêtre tant que `open` est vrai ; renvoie vrai si un réglage a changé.
pub fn window(
    ctx: &egui::Context,
    frame: &eframe::Frame,
    open: &mut bool,
    s: &mut Settings,
    runners: &[Runner],
    gpus: &[Gpu],
) -> bool {
    let before = s.clone();
    egui::Window::new(tr!("Settings", "Réglages"))
        .id(egui::Id::unique("settings_window"))
        .open(open)
        .collapsible(false)
        .default_size([700.0, 520.0])
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("settings_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(tr!("Default Proton / Wine", "Proton / Wine par défaut"));
                    let mut name = s.default_runner.clone();
                    egui::ComboBox::from_id_salt("default_runner")
                        .selected_text(if name.is_empty() { "—".to_string() } else { name.clone() })
                        .width(320.0)
                        .show_ui(ui, |ui| {
                            for r in runners {
                                ui.selectable_value(&mut name, r.name.clone(), format!("{} — {}", r.label(), r.source));
                            }
                        });
                    s.default_runner = name;
                    ui.end_row();

                    ui.label(tr!("Graphics card", "Carte graphique"));
                    ui.vertical(|ui| {
                        widgets::gpu_combo(ui, "default_gpu", &mut s.gpu, gpus, None);
                        ui.weak(if gpus.is_empty() {
                            gpu::none_found()
                        } else {
                            tr!(
                                "For games that don't pick their own. Automatic: the system decides.",
                                "Pour les jeux qui n'ont pas choisi la leur. Automatique : le système décide."
                            )
                        });
                    });
                    ui.end_row();

                    ui.label(tr!("Games folder", "Dossier des jeux"));
                    ui.vertical(|ui| {
                        widgets::path_field(ui, frame, &mut s.games_dir, Pick::Folder, &[]);
                        ui.weak(tr!(
                            "New games get their prefix here, in a folder named after them.",
                            "Les nouveaux jeux y ont leur préfixe, dans un dossier à leur nom."
                        ));
                    });
                    ui.end_row();

                    ui.label("umu-run");
                    ui.vertical(|ui| {
                        let mut umu = s.umu.clone().unwrap_or_default();
                        if widgets::path_field(ui, frame, &mut umu, Pick::File, &[]) {
                            s.umu = Some(umu).filter(|p| !p.as_os_str().is_empty());
                        }
                        match crate::runner::find_umu() {
                            Some(p) => ui.weak(format!("{} {}", tr!("Found:", "Trouvé :"), paths::display(&p))),
                            None => ui.label(
                                RichText::new(tr!(
                                    "umu-run not found: Proton will be run without it (install umu-launcher).",
                                    "umu-run introuvable : Proton sera lancé sans lui (installer umu-launcher)."
                                ))
                                .color(widgets::warn_color()),
                            ),
                        };
                    });
                    ui.end_row();

                    ui.label(tr!("SteamGridDB key", "Clé SteamGridDB"));
                    ui.vertical(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut s.steamgriddb_key)
                                .desired_width(320.0)
                                .password(true)
                                .hint_text(tr!("API key", "Clé d'API")),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(tr!(
                                "To find game images there too (free, with an account).",
                                "Pour y chercher aussi les images des jeux (gratuite, avec un compte)."
                            ));
                            ui.hyperlink_to(tr!("Get a key", "Obtenir une clé"), crate::artwork::SGDB_KEY_PAGE);
                        });
                    });
                    ui.end_row();

                    ui.label(tr!("Downloads", "Téléchargements"));
                    ui.checkbox(
                        &mut s.clean_downloads,
                        tr!(
                            "Delete installer downloads once a game is installed",
                            "Supprimer les fichiers téléchargés une fois le jeu installé"
                        ),
                    );
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr!(
                        "Environment variables for every game",
                        "Variables d'environnement de tous les jeux"
                    ))
                    .strong(),
                );
                widgets::env_table(ui, "global_env", &mut s.env);
                ui.add_space(8.0);
                ui.label(RichText::new(tr!("Options for new games", "Options des nouveaux jeux")).strong());
                let o = &mut s.new_game;
                ui.checkbox(&mut o.wayland, tr!("Wayland driver", "Pilote Wayland"));
                ui.checkbox(&mut o.dxvk, "DXVK / VKD3D");
                ui.checkbox(&mut o.esync, "Esync");
                ui.checkbox(&mut o.fsync, "Fsync");
            });
        });
    *s != before
}
