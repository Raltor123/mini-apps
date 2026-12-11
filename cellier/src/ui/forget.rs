//! Retirer un jeu : seulement sa fiche, ou aussi son préfixe (ou le
//! dossier d'un jeu Linux). La suppression est définitive : elle est
//! refusée pour un dossier partagé avec un autre jeu ou trop général.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText};

use super::task::Task;
use super::widgets;
use crate::game::{Game, Platform};
use crate::i18n::{tr, trf};
use crate::paths;
use crate::settings::Settings;
use crate::util::{dir_size, format_size};

pub struct Forget {
    pub id: String,
    delete: bool,
    size: Option<Task<u64>>,
    bytes: Option<u64>,
}

pub enum Outcome {
    Open,
    Close,
    /// Retirer la fiche, et supprimer ce dossier s'il y en a un.
    Remove(Option<PathBuf>),
}

/// Dossier qui partirait avec le jeu : son préfixe, ou le dossier d'un jeu Linux.
pub fn folder(g: &Game) -> PathBuf {
    match g.platform {
        Platform::Windows => g.prefix.clone(),
        Platform::Linux => g.directory.clone().unwrap_or_default(),
    }
}

/// Pourquoi ce dossier ne doit pas être supprimé, s'il y a une raison.
pub fn refusal(g: &Game, library: &[Game], settings: &Settings, running: bool) -> Option<String> {
    let dir = folder(g);
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return Some(tr!("This game has no folder of its own.", "Ce jeu n'a pas de dossier à lui.").into());
    }
    if !dir.is_dir() {
        return Some(trf!("{} does not exist.", "{} n'existe pas.", paths::display(&dir)));
    }
    if running {
        return Some(tr!("The game is running: stop it first.", "Le jeu tourne : arrêtez-le d'abord.").into());
    }
    let dir = dir.canonicalize().unwrap_or(dir);
    // Jamais un dossier général : la racine, le dossier personnel, celui des jeux…
    let general = [
        PathBuf::from("/"),
        paths::home(),
        paths::data_home(),
        settings.games_dir.clone(),
        paths::home().join("Games"),
    ];
    let too_general = dir.components().count() < 4
        || general.iter().any(|p| {
            let p = p.canonicalize().unwrap_or_else(|_| p.clone());
            p.starts_with(&dir)
        });
    if too_general {
        return Some(trf!(
            "{} is too general a folder to be deleted from here.",
            "{} est un dossier trop général pour être supprimé d'ici.",
            paths::display(&dir)
        ));
    }
    let shared: Vec<&str> = library
        .iter()
        .filter(|o| o.id != g.id)
        .filter(|o| {
            let other = folder(o);
            let other = other.canonicalize().unwrap_or(other);
            !other.as_os_str().is_empty() && (other.starts_with(&dir) || dir.starts_with(&other))
        })
        .map(|o| o.name.as_str())
        .collect();
    if !shared.is_empty() {
        return Some(trf!("This folder is shared with: {}.", "Ce dossier est partagé avec : {}.", shared.join(", ")));
    }
    None
}

impl Forget {
    pub fn new(id: String) -> Self {
        Forget { id, delete: false, size: None, bytes: None }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        g: &Game,
        library: &[Game],
        settings: &Settings,
        running: bool,
    ) -> Outcome {
        if let Some(b) = self.size.as_ref().and_then(Task::poll) {
            self.bytes = Some(b);
            self.size = None;
        }
        let dir = folder(g);
        let refused = refusal(g, library, settings, running);
        if refused.is_some() {
            self.delete = false;
        } else if self.size.is_none() && self.bytes.is_none() {
            let d = dir.clone();
            self.size = Some(Task::spawn(ctx, move || dir_size(&d)));
        }
        let mut outcome = Outcome::Open;
        egui::Modal::new(egui::Id::unique("confirm_forget")).show(ctx, |ui| {
            ui.set_max_width(560.0);
            ui.heading(trf!("Remove {}?", "Retirer {} ?", g.name));
            ui.add_space(6.0);
            ui.radio_value(
                &mut self.delete,
                false,
                tr!(
                    "Only remove it from the library (files stay on the disk)",
                    "Retirer seulement la fiche (les fichiers restent sur le disque)"
                ),
            );
            let what = match g.platform {
                Platform::Windows => tr!("Also delete its prefix", "Supprimer aussi son préfixe"),
                Platform::Linux => tr!("Also delete its folder", "Supprimer aussi son dossier"),
            };
            let size = match (&self.bytes, &self.size) {
                (Some(b), _) => format!(" — {}", format_size(*b)),
                (None, Some(_)) => tr!(" — measuring…", " — calcul…").into(),
                _ => String::new(),
            };
            ui.add_enabled(refused.is_none(), egui::RadioButton::new(self.delete, format!("{what}{size}")))
                .clicked()
                .then(|| self.delete = true);
            ui.indent("forget_folder", |ui| {
                ui.weak(paths::display(&dir));
                if let Some(r) = &refused {
                    ui.label(RichText::new(r).small().color(widgets::warn_color()));
                } else if self.delete {
                    if g.platform == Platform::Windows {
                        ui.label(
                            RichText::new(tr!(
                                "The installed game, its saves kept in the prefix and its settings go with it.",
                                "Le jeu installé, ses sauvegardes gardées dans le préfixe et ses réglages partent avec."
                            ))
                            .small(),
                        );
                        let exe = g.exe_path();
                        if !exe.as_os_str().is_empty() && !exe.starts_with(&dir) {
                            ui.label(
                                RichText::new(trf!(
                                    "The executable is outside the prefix and stays: {}",
                                    "L'exécutable est hors du préfixe et reste : {}",
                                    paths::display(&exe)
                                ))
                                .small(),
                            );
                        }
                    }
                    if g.lutris_id.is_some() {
                        ui.label(
                            RichText::new(tr!(
                                "Imported from Lutris: the game will no longer work in Lutris either.",
                                "Importé de Lutris : le jeu ne marchera plus non plus dans Lutris."
                            ))
                            .small()
                            .color(widgets::warn_color()),
                        );
                    }
                    ui.label(
                        RichText::new(tr!("⚠ This cannot be undone.", "⚠ C'est irréversible."))
                            .small()
                            .color(widgets::error_color()),
                    );
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let button = if self.delete {
                    egui::Button::new(
                        RichText::new(tr!("Delete permanently", "Supprimer définitivement"))
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(150, 35, 30))
                } else {
                    egui::Button::new(RichText::new(tr!("Remove", "Retirer")).strong())
                };
                if ui.add(button).clicked() {
                    outcome = Outcome::Remove(self.delete.then(|| dir.clone()));
                }
                if ui.button(tr!("Cancel", "Annuler")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    outcome = Outcome::Close;
                }
            });
        });
        outcome
    }
}

/// Supprime le dossier sans suivre les liens (`dosdevices/z: -> /`).
pub fn delete(dir: &Path) -> Result<(), String> {
    std::fs::remove_dir_all(dir).map_err(|e| format!("{} : {e}", paths::display(dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, prefix: &Path) -> Game {
        Game { id: id.into(), name: id.into(), prefix: prefix.into(), ..Default::default() }
    }

    #[test]
    fn refuses_shared_and_general_folders() {
        let base = std::env::temp_dir().join(format!("cellier-forget-{}", std::process::id()));
        let a = base.join("games/a");
        std::fs::create_dir_all(a.join("drive_c/sub")).unwrap();
        let settings = Settings { games_dir: base.join("games"), ..Default::default() };
        let ga = game("a", &a);
        assert!(refusal(&ga, std::slice::from_ref(&ga), &settings, false).is_none());
        assert!(refusal(&ga, std::slice::from_ref(&ga), &settings, true).is_some());
        let inside = game("b", &a.join("drive_c/sub"));
        assert!(refusal(&ga, &[ga.clone(), inside], &settings, false).unwrap().contains('b'));
        let all = game("c", &base.join("games"));
        assert!(refusal(&all, std::slice::from_ref(&all), &settings, false).is_some());
        // Le lien vers / d'un préfixe n'est pas suivi.
        std::os::unix::fs::symlink("/", a.join("z:")).unwrap();
        delete(&a).unwrap();
        assert!(!a.exists() && Path::new("/etc").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
