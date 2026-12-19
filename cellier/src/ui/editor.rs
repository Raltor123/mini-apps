//! Fenêtre de configuration d'un jeu : exécutable, préfixe, version de
//! Proton/Wine, options, variables d'environnement, images.

use std::path::PathBuf;

use eframe::egui::{self, RichText, Ui};

use super::media::{self, Images};
use super::widgets::{self, Pick};
use crate::game::{Game, Platform};
use crate::gpu::{self, Gpu};
use crate::i18n::{tr, trf};
use crate::runner::{Kind, Runner};
use crate::settings::Settings;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Game,
    Runner,
    System,
    Images,
}

pub struct Editor {
    pub game: Game,
    pub is_new: bool,
    tab: Tab,
    pub images: Images,
}

pub enum Outcome {
    Open,
    /// Le jeu, et ses images changées.
    Save(Box<Game>, media::Changes),
    Close,
}

pub const EXE_FILTER: (&str, &[&str]) = ("Windows", &["exe", "EXE", "msi", "MSI", "bat", "lnk"]);

impl Editor {
    pub fn new(game: Game, is_new: bool, tab: Tab) -> Self {
        let images = Images::new(&game);
        Editor { game, is_new, tab, images }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        runners: &[Runner],
        gpus: &[Gpu],
        settings: &mut Settings,
    ) -> Outcome {
        let mut outcome = Outcome::Open;
        let mut open = true;
        let title = if self.is_new {
            tr!("Add an installed game", "Ajouter un jeu installé").to_string()
        } else {
            trf!("Configure — {}", "Configurer — {}", self.game.name)
        };
        egui::Window::new(title)
            .id(egui::Id::unique("game_editor"))
            .open(&mut open)
            .collapsible(false)
            .default_size([760.0, 580.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, Tab::Game, tr!("Game", "Jeu"));
                    if self.game.platform == Platform::Windows {
                        ui.selectable_value(&mut self.tab, Tab::Runner, "Proton / Wine");
                    }
                    ui.selectable_value(&mut self.tab, Tab::System, tr!("System", "Système"));
                    ui.selectable_value(&mut self.tab, Tab::Images, tr!("Images", "Images"));
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(ui.available_height() - 40.0).show(ui, |ui| match self.tab {
                    Tab::Game => self.game_tab(ui, frame),
                    Tab::Runner => self.runner_tab(ui, runners, settings),
                    Tab::System => self.system_tab(ui, gpus, settings),
                    Tab::Images => self.images.ui(ui, frame, &mut self.game, settings),
                });
                ui.separator();
                ui.horizontal(|ui| {
                    let can_save = !self.game.name.trim().is_empty();
                    if ui
                        .add_enabled(can_save, egui::Button::new(RichText::new(tr!("Save", "Enregistrer")).strong()))
                        .clicked()
                    {
                        outcome = Outcome::Save(Box::new(self.game.clone()), self.images.changes());
                    }
                    if ui.button(tr!("Cancel", "Annuler")).clicked() {
                        outcome = Outcome::Close;
                    }
                });
            });
        if !open {
            outcome = Outcome::Close;
        }
        outcome
    }

    fn game_tab(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let g = &mut self.game;
        egui::Grid::new("editor_game").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            ui.label(tr!("Name", "Nom"));
            ui.add(egui::TextEdit::singleline(&mut g.name).desired_width(f32::INFINITY));
            ui.end_row();

            ui.label(tr!("Platform", "Plateforme"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut g.platform, Platform::Windows, "Windows (Proton / Wine)");
                ui.radio_value(&mut g.platform, Platform::Linux, "Linux");
            });
            ui.end_row();

            if g.platform == Platform::Windows {
                ui.label(tr!("Wine prefix", "Préfixe Wine"));
                ui.vertical(|ui| {
                    widgets::path_field(ui, frame, &mut g.prefix, Pick::Folder, &[]);
                    if !g.prefix.as_os_str().is_empty() && !crate::runner::prefix_exists(&g.prefix) {
                        ui.label(
                            RichText::new(tr!(
                                "No prefix there yet: it is created on first launch.",
                                "Pas encore de préfixe ici : il sera créé au premier lancement."
                            ))
                            .small()
                            .color(widgets::warn_color()),
                        );
                    }
                });
                ui.end_row();
            } else {
                ui.label(tr!("Game folder", "Dossier du jeu"));
                let mut dir = g.directory.clone().unwrap_or_default();
                if widgets::path_field(ui, frame, &mut dir, Pick::Folder, &[]) {
                    g.directory = Some(dir).filter(|d| !d.as_os_str().is_empty());
                }
                ui.end_row();
            }

            ui.label(tr!("Executable", "Exécutable"));
            ui.vertical(|ui| {
                let mut exe = g.exe_path();
                if exe.as_os_str().is_empty() && g.platform == Platform::Windows {
                    exe = g.prefix.join("drive_c");
                }
                let filters: &[(&str, &[&str])] = if g.platform == Platform::Windows { &[EXE_FILTER] } else { &[] };
                if widgets::path_field(ui, frame, &mut exe, Pick::File, filters) {
                    g.exe = exe;
                }
                widgets::missing_hint(ui, &g.exe_path());
            });
            ui.end_row();

            ui.label(tr!("Arguments", "Arguments"));
            ui.add(
                egui::TextEdit::singleline(&mut g.args).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace),
            );
            ui.end_row();

            ui.label(tr!("Working folder", "Dossier de travail"));
            ui.vertical(|ui| {
                let mut wd = g.working_dir.clone().unwrap_or_default();
                if widgets::path_field(ui, frame, &mut wd, Pick::Folder, &[]) {
                    g.working_dir = Some(wd).filter(|d: &PathBuf| !d.as_os_str().is_empty());
                }
                ui.weak(tr!("Empty: the executable's folder.", "Vide : le dossier de l'exécutable."));
            });
            ui.end_row();

            ui.label(tr!("lutris.net id", "Identifiant lutris.net"));
            ui.add(egui::TextEdit::singleline(&mut g.slug).desired_width(260.0).hint_text("baldurs-gate-3"));
            ui.end_row();
        });
    }

    fn runner_tab(&mut self, ui: &mut Ui, runners: &[Runner], settings: &Settings) {
        let g = &mut self.game;
        let default = settings.default_runner(runners);
        egui::Grid::new("editor_runner").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            ui.label(tr!("Version", "Version"));
            widgets::runner_combo(ui, "game_runner", &mut g.runner, runners, default);
            ui.end_row();
        });
        let kind = crate::launch::runner_for(&g.runner, settings, runners).map(|r| r.kind).unwrap_or(Kind::Proton);
        ui.add_space(6.0);
        let o = &mut g.options;
        if kind == Kind::Proton {
            ui.checkbox(
                &mut o.wayland,
                tr!("Wayland driver (PROTON_ENABLE_WAYLAND)", "Pilote Wayland (PROTON_ENABLE_WAYLAND)"),
            );
            ui.add_enabled(
                o.wayland,
                egui::Checkbox::new(&mut o.hdr, tr!("HDR (with the Wayland driver)", "HDR (avec le pilote Wayland)")),
            );
        }
        ui.checkbox(&mut o.dxvk, tr!("DXVK / VKD3D (otherwise WineD3D)", "DXVK / VKD3D (sinon WineD3D)"));
        ui.checkbox(&mut o.nvapi, tr!("NVAPI (NVIDIA: DLSS…)", "NVAPI (NVIDIA : DLSS…)"));
        ui.checkbox(&mut o.esync, "Esync");
        ui.checkbox(&mut o.fsync, "Fsync");
        ui.add_space(8.0);
        ui.label(RichText::new(tr!("DLL overrides", "Remplacements de DLL")).strong());
        widgets::overrides_table(ui, "game_overrides", &mut g.dll_overrides);
        ui.add_space(8.0);
        egui::CollapsingHeader::new(tr!("umu (protonfixes)", "umu (protonfixes)")).show(ui, |ui| {
            egui::Grid::new("editor_umu").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label(tr!("Store", "Boutique"));
                ui.add(egui::TextEdit::singleline(&mut g.service).desired_width(120.0).hint_text("gog"));
                ui.end_row();
                ui.label(tr!("Store id", "Identifiant boutique"));
                ui.add(egui::TextEdit::singleline(&mut g.service_id).desired_width(160.0));
                ui.end_row();
                ui.label("GAMEID");
                ui.add(
                    egui::TextEdit::singleline(&mut g.umu_id)
                        .desired_width(160.0)
                        .hint_text(tr!("automatic", "automatique")),
                );
                ui.end_row();
            });
        });
    }

    fn system_tab(&mut self, ui: &mut Ui, gpus: &[Gpu], settings: &Settings) {
        let g = &mut self.game;
        ui.horizontal(|ui| {
            ui.label(tr!("Graphics card", "Carte graphique"));
            let inherited = widgets::gpu_name(&settings.gpu, gpus);
            widgets::gpu_combo(ui, "game_gpu", &mut g.gpu, gpus, Some(&inherited));
        });
        ui.weak(if gpus.is_empty() {
            gpu::none_found()
        } else {
            tr!(
                "Sets DRI_PRIME and the NVIDIA offload variables. The variables below take precedence.",
                "Règle DRI_PRIME et les variables d'offload NVIDIA. Les variables ci-dessous passent après."
            )
        });
        ui.add_space(8.0);
        ui.label(RichText::new(tr!("Environment variables", "Variables d'environnement")).strong());
        widgets::env_table(ui, "game_env", &mut g.env);
        ui.add_space(8.0);
        let o = &mut g.options;
        ui.checkbox(&mut o.mangohud, "MangoHud");
        ui.checkbox(&mut o.gamemode, tr!("GameMode (gamemoderun)", "GameMode (gamemoderun)"));
        ui.checkbox(&mut o.gamescope, "Gamescope");
        ui.add_enabled_ui(o.gamescope, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr!("Arguments", "Arguments"));
                ui.add(
                    egui::TextEdit::singleline(&mut o.gamescope_args)
                        .desired_width(320.0)
                        .hint_text("-W 2560 -H 1440 -f")
                        .font(egui::TextStyle::Monospace),
                );
            });
        });
    }
}
