//! Fenêtres pour commencer une installation : chercher un jeu sur
//! lutris.net et choisir un de ses scripts, ou partir d'un setup.exe.

use std::path::PathBuf;

use eframe::egui::{self, RichText, vec2};

use super::task::Task;
use super::widgets::{self, Pick};
use crate::api::{self, ApiGame, Installer};
use crate::i18n::{tr, trf};
use crate::installer::supported_runner;

pub struct Search {
    query: String,
    searching: Option<Task<Result<Vec<ApiGame>, String>>>,
    results: Result<Vec<ApiGame>, String>,
    game: Option<ApiGame>,
    loading: Option<Task<Result<Vec<Installer>, String>>>,
    installers: Result<Vec<Installer>, String>,
}

pub enum Outcome {
    Open,
    Close,
    Install(Box<Installer>),
}

impl Search {
    pub fn new() -> Self {
        Search {
            query: String::new(),
            searching: None,
            results: Ok(Vec::new()),
            game: None,
            loading: None,
            installers: Ok(Vec::new()),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        if let Some(r) = self.searching.as_ref().and_then(Task::poll) {
            self.results = r;
            self.searching = None;
        }
        if let Some(r) = self.loading.as_ref().and_then(Task::poll) {
            self.installers = r;
            self.loading = None;
        }
        let mut outcome = Outcome::Open;
        let mut open = true;
        egui::Window::new(tr!("Install a game from lutris.net", "Installer un jeu depuis lutris.net"))
            .id(egui::Id::unique("install_search"))
            .open(&mut open)
            .collapsible(false)
            .default_size([780.0, 600.0])
            .show(ctx, |ui| {
                if let Some(game) = self.game.clone() {
                    self.installers_page(ui, &game, &mut outcome);
                } else {
                    self.search_page(ui);
                }
            });
        if !open {
            outcome = Outcome::Close;
        }
        outcome
    }

    fn search_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(380.0)
                    .hint_text(tr!("Game name", "Nom du jeu")),
            );
            if self.query.is_empty() && self.searching.is_none() {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button(tr!("🔍 Search", "🔍 Chercher")).clicked() || enter) && !self.query.trim().is_empty() {
                let q = self.query.clone();
                self.searching = Some(Task::spawn(ui.ctx(), move || api::search(&q, true)));
            }
            if self.searching.is_some() {
                ui.spinner();
            }
        });
        ui.weak(tr!(
            "Lutris scripts know what each game needs (files, Wine settings, fixes). No account is used.",
            "Les scripts Lutris savent ce qu'il faut à chaque jeu (fichiers, réglages Wine, correctifs). Aucun compte n'est utilisé."
        ));
        ui.separator();
        let results = match &self.results {
            Ok(r) => r.clone(),
            Err(e) => {
                ui.label(RichText::new(trf!("lutris.net: {e}", "lutris.net : {e}")).color(widgets::error_color()));
                return;
            }
        };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for r in results {
                let row = ui.horizontal(|ui| {
                    match &r.banner_url {
                        Some(url) => ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(138.0, 52.0))),
                        None => ui.allocate_exact_size(vec2(138.0, 52.0), egui::Sense::hover()).1,
                    };
                    ui.vertical(|ui| {
                        ui.strong(&r.name);
                        let year = r.year.map(|y| format!("{y} · ")).unwrap_or_default();
                        ui.weak(format!("{year}{}", r.platforms()));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.button(tr!("Installers…", "Scripts…")).clicked()
                    })
                    .inner
                });
                if row.inner {
                    let slug = r.slug.clone();
                    self.loading = Some(Task::spawn(ui.ctx(), move || api::installers_with_dependencies(&slug)));
                    self.installers = Ok(Vec::new());
                    self.game = Some(r.clone());
                }
                ui.separator();
            }
        });
    }

    fn installers_page(&mut self, ui: &mut egui::Ui, game: &ApiGame, outcome: &mut Outcome) {
        ui.horizontal(|ui| {
            if ui.button(tr!("← Back", "← Retour")).clicked() {
                self.game = None;
            }
            ui.heading(&game.name);
            if self.loading.is_some() {
                ui.spinner();
            }
        });
        ui.separator();
        let list = match &self.installers {
            Ok(l) => l.clone(),
            Err(e) => {
                ui.label(RichText::new(trf!("lutris.net: {e}", "lutris.net : {e}")).color(widgets::error_color()));
                return;
            }
        };
        if list.is_empty() && self.loading.is_none() {
            ui.label(tr!(
                "No install script for this game. You can still install it from its setup.exe.",
                "Aucun script d'installation pour ce jeu. On peut quand même l'installer depuis son setup.exe."
            ));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for inst in list {
                let ok = supported_runner(&inst.runner);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.strong(&inst.version);
                        ui.weak(format!("· {}", inst.runner));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let button = egui::Button::new(RichText::new(tr!("Install", "Installer")).strong());
                            let r = ui.add_enabled(ok, button);
                            let r = if ok {
                                r
                            } else {
                                r.on_disabled_hover_text(tr!(
                                    "cellier runs Wine and Linux scripts only",
                                    "cellier ne déroule que les scripts Wine et Linux"
                                ))
                            };
                            if r.clicked() {
                                let mut i = inst.clone();
                                if i.name.is_empty() {
                                    i.name = game.name.clone();
                                }
                                if i.year.is_none() {
                                    i.year = game.year;
                                }
                                *outcome = Outcome::Install(Box::new(i));
                            }
                        });
                    });
                    if !inst.description.trim().is_empty() {
                        ui.label(inst.description.trim());
                    }
                    if !inst.notes.trim().is_empty() {
                        egui::CollapsingHeader::new(tr!("Notes", "Notes")).id_salt(&inst.slug).show(ui, |ui| {
                            ui.label(inst.notes.trim());
                        });
                    }
                    let files = crate::installer::script::files(&inst.script);
                    let asked: Vec<String> =
                        files.iter().filter(|f| f.is_user_provided()).map(|f| f.prompt()).collect();
                    if !asked.is_empty() {
                        ui.label(
                            RichText::new(trf!("You provide: {}", "À fournir : {}", asked.join(" ; ")))
                                .small()
                                .color(widgets::warn_color()),
                        );
                    }
                });
            }
        });
    }
}

/// Petite fenêtre « Installer depuis un .exe ».
pub struct FromSetup {
    pub name: String,
    pub setup: PathBuf,
}

pub enum SetupOutcome {
    Open,
    Close,
    Start,
}

impl FromSetup {
    pub fn show(&mut self, ctx: &egui::Context, frame: &eframe::Frame) -> SetupOutcome {
        let mut outcome = SetupOutcome::Open;
        let mut open = true;
        egui::Window::new(tr!("Install from a setup program", "Installer depuis un programme d'installation"))
            .id(egui::Id::unique("from_setup"))
            .open(&mut open)
            .collapsible(false)
            .default_size([640.0, 230.0])
            .show(ctx, |ui| {
                ui.label(tr!(
                    "The setup runs in a new prefix of its own; you choose the folder and Proton on the next page.",
                    "Le programme d'installation tourne dans un nouveau préfixe à lui ; dossier et Proton se choisissent à la page suivante."
                ));
                ui.add_space(6.0);
                egui::Grid::new("from_setup_grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(tr!("Setup program", "Programme d'installation"));
                    let before = self.setup.clone();
                    widgets::path_field(ui, frame, &mut self.setup, Pick::File, &[super::editor::EXE_FILTER]);
                    if self.setup != before && self.name.is_empty() {
                        self.name = guess_name(&self.setup);
                    }
                    ui.end_row();
                    ui.label(tr!("Game name", "Nom du jeu"));
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY));
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let ok = self.setup.is_file() && !self.name.trim().is_empty();
                    if ui.add_enabled(ok, egui::Button::new(RichText::new(tr!("Next", "Suivant")).strong())).clicked() {
                        outcome = SetupOutcome::Start;
                    }
                    if ui.button(tr!("Cancel", "Annuler")).clicked() {
                        outcome = SetupOutcome::Close;
                    }
                });
            });
        if !open {
            outcome = SetupOutcome::Close;
        }
        outcome
    }
}

/// `setup_baldurs_gate_3_4.1.1.exe` → `Baldurs Gate 3`.
pub fn guess_name(setup: &std::path::Path) -> String {
    let stem = setup.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let stem = stem.strip_prefix("setup_").or_else(|| stem.strip_prefix("setup-")).unwrap_or(&stem).to_string();
    let words: Vec<String> = stem
        .split(['_', '-', ' ', '(', ')'])
        .filter(|w| !w.is_empty())
        // On s'arrête au numéro de version (`4.1.1`, `v2`, `64bit`).
        .take_while(|w| {
            !(w.contains('.')
                || w.starts_with('v') && w[1..].chars().all(|c| c.is_ascii_digit()) && w.len() > 1
                || w.ends_with("bit"))
        })
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect();
    if words.is_empty() || words.iter().all(|w| w.eq_ignore_ascii_case("setup")) {
        String::new()
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::guess_name;
    use std::path::Path;

    #[test]
    fn names_from_setups() {
        assert_eq!(
            guess_name(Path::new("/d/setup_baldurs_gate_3_4.1.1.6848561_(64bit)_(78035).exe")),
            "Baldurs Gate 3"
        );
        assert_eq!(guess_name(Path::new("setup_cyberpunk_2077_2.5_redmodfix_(64bit)_(94742).exe")), "Cyberpunk 2077");
        assert_eq!(guess_name(Path::new("Setup.exe")), "");
    }
}
