//! Fenêtre « Importer depuis Lutris ».

use eframe::egui::{self, RichText};

use super::widgets;
use crate::game::{Game, Platform};
use crate::i18n::{tr, trf};
use crate::lutris::{self, Found};
use crate::paths;

pub struct Import {
    found: Result<Vec<(Found, bool)>, String>,
}

pub enum Outcome {
    Open,
    Import(Vec<Found>),
    Close,
}

impl Import {
    pub fn new(library: &[Game]) -> Self {
        let found = lutris::scan().map(|list| {
            list.into_iter()
                .map(|f| {
                    let already = library.iter().any(|g| g.lutris_id.is_some() && g.lutris_id == f.game.lutris_id);
                    let wanted = !already && f.problem.is_none();
                    (f, wanted)
                })
                .collect()
        });
        Import { found }
    }

    fn already(f: &Found, library: &[Game]) -> bool {
        library.iter().any(|g| g.lutris_id.is_some() && g.lutris_id == f.game.lutris_id)
    }

    pub fn show(&mut self, ctx: &egui::Context, library: &[Game]) -> Outcome {
        let mut outcome = Outcome::Open;
        let mut open = true;
        egui::Window::new(tr!("Import from Lutris", "Importer depuis Lutris"))
            .id(egui::Id::unique("lutris_import"))
            .open(&mut open)
            .collapsible(false)
            .default_size([640.0, 420.0])
            .show(ctx, |ui| {
                let list = match &mut self.found {
                    Ok(list) => list,
                    Err(e) => {
                        ui.label(
                            RichText::new(trf!("Lutris was not found: {e}", "Lutris est introuvable : {e}"))
                                .color(widgets::error_color()),
                        );
                        return;
                    }
                };
                ui.label(tr!(
                    "The games keep their prefix, files and settings. Lutris is not changed.",
                    "Les jeux gardent leur préfixe, leurs fichiers et leurs réglages. Lutris n'est pas modifié."
                ));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(ui.available_height() - 40.0).show(ui, |ui| {
                    egui::Grid::new("import_list").num_columns(3).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
                        for (f, wanted) in list.iter_mut() {
                            let already = Self::already(f, library);
                            let enabled = !already && f.problem.is_none();
                            ui.add_enabled(enabled, egui::Checkbox::new(wanted, RichText::new(&f.game.name).strong()));
                            let place = match f.game.platform {
                                Platform::Windows => paths::display(&f.game.prefix),
                                Platform::Linux => f.game.directory.as_deref().map(paths::display).unwrap_or_default(),
                            };
                            ui.weak(place);
                            if already {
                                ui.weak(tr!("already imported", "déjà importé"));
                            } else if let Some(p) = &f.problem {
                                ui.label(
                                    RichText::new(trf!("not supported: {p}", "non géré : {p}"))
                                        .color(widgets::warn_color()),
                                );
                            } else {
                                ui.label(if f.game.runner.is_empty() { "" } else { f.game.runner.as_str() });
                            }
                            ui.end_row();
                        }
                    });
                });
                ui.separator();
                let count = list.iter().filter(|(_, w)| *w).count();
                ui.horizontal(|ui| {
                    let label = trf!("Import {count} game(s)", "Importer {count} jeu(x)");
                    if ui.add_enabled(count > 0, egui::Button::new(RichText::new(label).strong())).clicked()
                        && let Ok(list) = std::mem::replace(&mut self.found, Ok(Vec::new()))
                    {
                        outcome = Outcome::Import(list.into_iter().filter(|(_, w)| *w).map(|(f, _)| f).collect());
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
}
