//! Morceaux d'interface réutilisés : engrenage, champs de chemin, tables.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText, Ui};

use crate::game::EnvVar;
use crate::gpu::{self, Gpu};
use crate::i18n::{tr, trf};
use crate::runner::Runner;

/// Bouton ⚙ des réglages et son menu. L'engrenage est dessiné : les
/// polices embarquées d'egui n'ont pas ce symbole.
pub fn settings_menu(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(egui::vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, contents);
    let color = ui.style().interact(&response).fg_stroke.color;
    paint_gear(ui.painter(), response.rect.center(), h * 0.36, color);
    response.on_hover_text(tr!("Settings", "Réglages"));
}

/// Engrenage à huit dents de rayon `r`.
fn paint_gear(painter: &egui::Painter, center: egui::Pos2, r: f32, color: egui::Color32) {
    const TEETH: usize = 8;
    let step = std::f32::consts::TAU / TEETH as f32;
    let points = (0..TEETH)
        .flat_map(|i| {
            [(0.0, 0.72), (0.18, 1.0), (0.5, 1.0), (0.68, 0.72)].map(|(frac, radius)| {
                let a = (i as f32 + frac) * step;
                center + egui::vec2(a.cos(), a.sin()) * r * radius
            })
        })
        .collect();
    let stroke = egui::Stroke::new(r * 0.2, color);
    painter.add(egui::Shape::closed_line(points, stroke));
    painter.circle_stroke(center, r * 0.3, stroke);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    File,
    Folder,
}

/// Ouvre le sélecteur de fichiers, en partant de `start` s'il existe.
pub fn pick(frame: &eframe::Frame, kind: Pick, start: &Path, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_parent(frame);
    let mut dir = start.to_path_buf();
    while !dir.as_os_str().is_empty() && !dir.is_dir() {
        dir = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    if dir.is_dir() {
        dialog = dialog.set_directory(dir);
    }
    for (name, exts) in filters {
        dialog = dialog.add_filter(*name, exts);
    }
    match kind {
        Pick::File => dialog.pick_file(),
        Pick::Folder => dialog.pick_folder(),
    }
}

/// Champ de chemin avec un bouton « Parcourir… ». Renvoie vrai s'il a changé.
pub fn path_field(
    ui: &mut Ui,
    frame: &eframe::Frame,
    path: &mut PathBuf,
    kind: Pick,
    filters: &[(&str, &[&str])],
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut text = path.to_string_lossy().into_owned();
        let width = (ui.available_width() - 110.0).max(120.0);
        if ui.add(egui::TextEdit::singleline(&mut text).desired_width(width)).changed() {
            *path = PathBuf::from(text);
            changed = true;
        }
        if ui.button(tr!("Browse…", "Parcourir…")).clicked()
            && let Some(p) = pick(frame, kind, path, filters)
        {
            *path = p;
            changed = true;
        }
    });
    changed
}

/// Signale sous un champ un chemin qui n'existe pas.
pub fn missing_hint(ui: &mut Ui, path: &Path) {
    if !path.as_os_str().is_empty() && !path.exists() {
        ui.label(RichText::new(tr!("⚠ Does not exist", "⚠ N'existe pas")).small().color(warn_color()));
    }
}

pub fn warn_color() -> egui::Color32 {
    egui::Color32::from_rgb(240, 180, 70)
}

pub fn error_color() -> egui::Color32 {
    egui::Color32::from_rgb(255, 110, 90)
}

/// Liste des versions de Proton/Wine ; `""` veut dire « celle par défaut ».
pub fn runner_combo(ui: &mut Ui, id: &str, value: &mut String, runners: &[Runner], default: Option<&Runner>) {
    let default_label = match default {
        Some(r) => trf!("Default ({})", "Par défaut ({})", r.name),
        None => tr!("Default", "Par défaut").to_string(),
    };
    let shown = if value.is_empty() {
        default_label.clone()
    } else if runners.iter().any(|r| &r.name == value) {
        value.clone()
    } else {
        trf!("{} (not installed)", "{} (non installé)", value)
    };
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(320.0).show_ui(ui, |ui| {
        ui.selectable_value(value, String::new(), default_label);
        for r in runners {
            let label = format!("{} — {}", r.label(), r.source);
            ui.selectable_value(value, r.name.clone(), label);
        }
    });
}

/// Nom d'une carte choisie : « Automatique » si vide, « (introuvable) » si elle n'est plus là.
pub fn gpu_name(slot: &str, gpus: &[Gpu]) -> String {
    if slot.is_empty() || slot == gpu::AUTO {
        return tr!("Automatic", "Automatique").to_string();
    }
    match gpus.iter().find(|g| g.slot == slot) {
        Some(g) => g.label(),
        None => trf!("{} (not found)", "{} (introuvable)", slot),
    }
}

/// Choix de la carte graphique. Pour un jeu, `inherit` est le nom de la carte
/// des réglages (vide = « comme les réglages ») ; dans les réglages, `None`
/// et vide veut dire « Automatique ».
pub fn gpu_combo(ui: &mut Ui, id: &str, value: &mut String, gpus: &[Gpu], inherit: Option<&str>) {
    let auto = tr!("Automatic", "Automatique").to_string();
    let inherit = inherit.map(|name| trf!("Same as settings ({})", "Comme les réglages ({})", name));
    let shown = match (value.as_str(), &inherit) {
        ("", Some(inherited)) => inherited.clone(),
        (slot, _) => gpu_name(slot, gpus),
    };
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(420.0).show_ui(ui, |ui| {
        match &inherit {
            Some(inherited) => {
                ui.selectable_value(value, String::new(), inherited.clone());
                ui.selectable_value(value, gpu::AUTO.to_string(), auto);
            }
            None => {
                ui.selectable_value(value, String::new(), auto);
            }
        }
        for g in gpus {
            ui.selectable_value(value, g.slot.clone(), g.label());
        }
    });
}

/// Champ de largeur fixe dans une grille. Sans ça, au premier affichage,
/// une colonne qui n'est pas la dernière n'offre que la largeur minimale
/// d'une case : le champ s'y réduit et la colonne garde cette largeur.
fn sized(ui: &mut Ui, width: f32, edit: egui::TextEdit) -> egui::Response {
    let height = ui.spacing().interact_size.y;
    ui.add_sized([width, height], edit)
}

/// Table des variables d'environnement, modifiable.
pub fn env_table(ui: &mut Ui, id: &str, vars: &mut Vec<EnvVar>) {
    let mut remove = None;
    egui::Grid::new(id).num_columns(4).spacing([6.0, 4.0]).show(ui, |ui| {
        for (i, v) in vars.iter_mut().enumerate() {
            ui.checkbox(&mut v.enabled, "").on_hover_text(tr!("Active", "Active"));
            sized(
                ui,
                220.0,
                egui::TextEdit::singleline(&mut v.key).hint_text("NOM").font(egui::TextStyle::Monospace),
            );
            sized(ui, 260.0, egui::TextEdit::singleline(&mut v.value).hint_text(tr!("value", "valeur")));
            if ui.small_button("✖").on_hover_text(tr!("Remove", "Retirer")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        vars.remove(i);
    }
    if ui.button(tr!("+ Add a variable", "+ Ajouter une variable")).clicked() {
        vars.push(EnvVar { enabled: true, ..Default::default() });
    }
}

/// Table des remplacements de DLL (`xaudio2_7` → `native`).
pub fn overrides_table(ui: &mut Ui, id: &str, overrides: &mut Vec<(String, String)>) {
    const MODES: [&str; 5] = ["native,builtin", "native", "builtin", "builtin,native", "disabled"];
    let mut remove = None;
    egui::Grid::new(id).num_columns(3).spacing([6.0, 4.0]).show(ui, |ui| {
        for (i, (dll, mode)) in overrides.iter_mut().enumerate() {
            sized(ui, 180.0, egui::TextEdit::singleline(dll).hint_text("dxgi").font(egui::TextStyle::Monospace));
            egui::ComboBox::from_id_salt((id, i)).selected_text(mode.as_str()).width(150.0).show_ui(ui, |ui| {
                for m in MODES {
                    ui.selectable_value(mode, m.to_string(), m);
                }
            });
            if ui.small_button("✖").on_hover_text(tr!("Remove", "Retirer")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        overrides.remove(i);
    }
    if ui.button(tr!("+ Add a DLL", "+ Ajouter une DLL")).clicked() {
        overrides.push((String::new(), "native,builtin".into()));
    }
}

/// Ouvre un fichier ou un dossier avec l'application par défaut.
pub fn open_path(path: &Path) {
    let _ = std::process::Command::new("xdg-open")
        .arg(path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}
