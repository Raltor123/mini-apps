//! Fenêtre d'une installation. La fermer n'annule rien : l'installation
//! continue (ou attend) et se rouvre depuis la bibliothèque.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText, Ui};

use super::Tool;
use super::dialog::Dialog;
use super::widgets::{self, Pick};
use crate::game::{Game, Platform};
use crate::i18n::{tr, trf};
use crate::installer::exe::{Candidate, Source};
use crate::installer::script::describe;
use crate::installer::{Phase, Session, StepState};
use crate::paths;
use crate::runner::{Kind, Program, Runner};
use crate::settings::Settings;

/// État d'affichage d'une fenêtre d'installation (non enregistré).
#[derive(Default)]
pub struct InstallUi {
    pub open: bool,
    candidates: Option<Vec<Candidate>>,
    chosen: Option<usize>,
    custom_exe: PathBuf,
    args: String,
    input_choice: String,
    confirm_cancel: bool,
    delete_files: bool,
    message: Option<String>,
}

pub enum Outcome {
    None,
    /// L'installation est terminée : le jeu à ajouter.
    Done(Box<Game>),
    Cancelled,
}

pub fn window(
    ctx: &egui::Context,
    frame: &eframe::Frame,
    s: &mut Session,
    ui_state: &mut InstallUi,
    settings: &Settings,
    runners: &[Runner],
    library: &[crate::game::Game],
) -> Outcome {
    let mut outcome = Outcome::None;
    let mut open = ui_state.open;
    let title = trf!("Installing {}", "Installation de {}", s.inst.game.name);
    Dialog::new(title)
        .id(egui::Id::unique(("install", s.inst.id.as_str())))
        .open(&mut open)
        .default_size([860.0, 660.0])
        .show(ctx, |ui| {
            header(ui, s);
            ui.separator();
            if let Some(m) = &ui_state.message {
                ui.label(RichText::new(m).color(widgets::error_color()));
            }
            if let Some(e) = s.tool_error.clone() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(e).color(widgets::warn_color()));
                    if ui.small_button("✖").clicked() {
                        s.tool_error = None;
                    }
                });
            }
            match s.inst.phase.clone() {
                Phase::Setup => setup_page(ui, frame, s, settings, runners),
                Phase::Finish => {
                    if let Some(g) = finish_page(ui, frame, s, ui_state, settings, runners) {
                        outcome = Outcome::Done(Box::new(g));
                    }
                }
                phase => steps_page(ui, frame, s, ui_state, &phase, settings, runners),
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr!("Close (the install is kept)", "Fermer (l'installation est gardée)")).clicked() {
                    ui_state.open = false;
                }
                if ui
                    .button(
                        RichText::new(tr!("Cancel the install…", "Annuler l'installation…"))
                            .color(widgets::error_color()),
                    )
                    .clicked()
                {
                    ui_state.confirm_cancel = true;
                    ui_state.delete_files = false;
                }
                if s.inst.phase == Phase::Setup {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        install_button(ui, s, settings, runners);
                    });
                }
            });
            // Dans la fenêtre de l'installation, par-dessus.
            if ui_state.confirm_cancel && cancel_dialog(ui.ctx(), s, ui_state, settings, library) {
                outcome = Outcome::Cancelled;
            }
        });
    if !open {
        ui_state.open = false;
    }
    outcome
}

fn header(ui: &mut Ui, s: &Session) {
    ui.horizontal(|ui| {
        ui.heading(&s.inst.game.name);
        if !s.inst.version.is_empty() {
            ui.weak(&s.inst.version);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak(s.inst.status());
        });
    });
}

fn setup_page(ui: &mut Ui, frame: &eframe::Frame, s: &mut Session, settings: &Settings, runners: &[Runner]) {
    let windows = s.inst.game.platform == Platform::Windows;
    egui::ScrollArea::vertical().max_height(ui.available_height() - 50.0).show(ui, |ui| {
        egui::Grid::new("install_setup").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            ui.label(tr!("Name", "Nom"));
            ui.add(egui::TextEdit::singleline(&mut s.inst.game.name).desired_width(f32::INFINITY));
            ui.end_row();

            ui.label(if windows { tr!("Folder (prefix)", "Dossier (préfixe)") } else { tr!("Folder", "Dossier") });
            ui.vertical(|ui| {
                widgets::path_field(ui, frame, &mut s.inst.target, Pick::Folder, &[]);
                if s.inst.target.join("drive_c").is_dir() {
                    ui.label(
                        RichText::new(tr!(
                            "A prefix is already there: the game is installed into it.",
                            "Un préfixe est déjà là : le jeu y sera installé."
                        ))
                        .small()
                        .color(widgets::warn_color()),
                    );
                }
            });
            ui.end_row();

            if windows {
                ui.label("Proton / Wine");
                ui.vertical(|ui| {
                    widgets::runner_combo(
                        ui,
                        "install_runner",
                        &mut s.inst.game.runner,
                        runners,
                        settings.default_runner(runners),
                    );
                    if !s.inst.script_wine.is_empty() {
                        ui.weak(trf!(
                            "The script asks for “{}”: the version chosen here is used instead.",
                            "Le script demande « {} » : c'est la version choisie ici qui sert.",
                            s.inst.script_wine
                        ));
                    }
                });
                ui.end_row();
                let kind = crate::launch::runner_for(&s.inst.game.runner, settings, runners).map(|r| r.kind);
                if kind == Ok(Kind::Proton) {
                    ui.label("");
                    ui.checkbox(&mut s.inst.game.options.wayland, tr!("Wayland driver", "Pilote Wayland"));
                    ui.end_row();
                }
            }
        });
        if !s.inst.description.trim().is_empty() || !s.inst.notes.trim().is_empty() {
            ui.add_space(6.0);
            egui::CollapsingHeader::new(tr!("About this script", "À propos de ce script")).default_open(true).show(
                ui,
                |ui| {
                    ui.label(s.inst.description.trim());
                    if !s.inst.notes.trim().is_empty() {
                        ui.label(RichText::new(s.inst.notes.trim()).small());
                    }
                },
            );
        }
        if !s.inst.files.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(tr!("Files", "Fichiers")).strong());
            for f in &mut s.inst.files {
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    if f.is_download() {
                        ui.label(trf!("{} — downloaded automatically", "{} — téléchargé automatiquement", f.filename));
                    } else {
                        ui.label(f.prompt());
                        let mut p = f.path.clone().unwrap_or_default();
                        if p.as_os_str().is_empty() {
                            p = paths::home().join("Downloads");
                        }
                        ui.horizontal(|ui| {
                            let mut text =
                                f.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                            let w = (ui.available_width() - 200.0).max(120.0);
                            if ui.add(egui::TextEdit::singleline(&mut text).desired_width(w)).changed() {
                                f.path = Some(PathBuf::from(text)).filter(|p| !p.as_os_str().is_empty());
                            }
                            if ui.button(tr!("File…", "Fichier…")).clicked()
                                && let Some(file) = widgets::pick(frame, Pick::File, &p, &[])
                            {
                                f.path = Some(file);
                            }
                            if ui.button(tr!("Folder…", "Dossier…")).clicked()
                                && let Some(dir) = widgets::pick(frame, Pick::Folder, &p, &[])
                            {
                                f.path = Some(dir);
                            }
                        });
                    }
                });
            }
        }
    });
}

/// Bouton « Installer », en bas à droite de la fenêtre (de droite à gauche :
/// le bouton, puis les fichiers qui manquent encore).
fn install_button(ui: &mut Ui, s: &mut Session, settings: &Settings, runners: &[Runner]) {
    let missing = s.missing_files().len();
    let ok = missing == 0 && !s.inst.target.as_os_str().is_empty() && !s.inst.game.name.trim().is_empty();
    let button = egui::Button::new(RichText::new(tr!("Install", "Installer")).strong().color(Color32::WHITE))
        .fill(Color32::from_rgb(40, 130, 70))
        .min_size(egui::vec2(120.0, 0.0));
    if ui.add_enabled(ok, button).clicked() {
        s.begin(settings, runners);
    }
    if missing > 0 {
        ui.label(
            RichText::new(trf!("{missing} file(s) to provide", "{missing} fichier(s) à fournir"))
                .color(widgets::warn_color()),
        );
    }
}

fn step_icon(s: &Session, i: usize) -> (&'static str, Color32) {
    if s.step_running() == Some(i) {
        return ("▶", Color32::from_rgb(90, 170, 255));
    }
    match s.inst.states.get(i) {
        Some(StepState::Done) => ("✔", Color32::from_rgb(90, 200, 120)),
        Some(StepState::Skipped) => ("–", Color32::GRAY),
        _ if i == s.inst.step && matches!(s.inst.phase, Phase::Failed { .. }) => ("✖", widgets::error_color()),
        _ if i == s.inst.step && s.inst.phase == Phase::Interrupted => ("⚠", widgets::warn_color()),
        _ => ("•", Color32::GRAY),
    }
}

#[allow(clippy::too_many_arguments)]
fn steps_page(
    ui: &mut Ui,
    frame: &eframe::Frame,
    s: &mut Session,
    st: &mut InstallUi,
    phase: &Phase,
    settings: &Settings,
    runners: &[Runner],
) {
    // Ce qu'on attend de l'utilisateur, en premier.
    match phase {
        Phase::Failed { error } => {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let what = s.inst.steps.get(s.inst.step).map(describe).unwrap_or_else(|| tr!("Download", "Téléchargement").into());
                ui.label(RichText::new(trf!("✖ “{what}” failed", "✖ « {what} » a échoué")).strong().color(widgets::error_color()));
                ui.label(error);
                ui.weak(tr!(
                    "Nothing is lost: fix the problem (Wine tools below) then try again, skip this step, or finish now and choose the executable.",
                    "Rien n'est perdu : corrigez le problème (outils Wine ci-dessous) puis réessayez, passez cette étape, ou terminez maintenant en choisissant l'exécutable."
                ));
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(tr!("Try again", "Réessayer")).strong()).clicked() {
                        s.retry(settings, runners);
                    }
                    if s.inst.step < s.inst.steps.len() && ui.button(tr!("Skip this step", "Passer cette étape")).clicked() {
                        s.skip();
                    }
                    if ui.button(tr!("Finish now…", "Terminer maintenant…")).clicked() {
                        s.finish_now();
                    }
                });
            });
        }
        Phase::Interrupted => {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let what = s.inst.steps.get(s.inst.step).map(describe).unwrap_or_default();
                ui.label(
                    RichText::new(trf!(
                        "⚠ “{what}” was running when cellier was closed.",
                        "⚠ « {what} » était en cours quand cellier a été fermé."
                    ))
                    .color(widgets::warn_color()),
                );
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(tr!("Run it again", "La refaire")).strong()).clicked() {
                        s.retry(settings, runners);
                    }
                    if ui.button(tr!("✔ It had finished", "✔ Elle s'était terminée")).clicked() {
                        s.mark_done();
                    }
                    if ui.button(tr!("Skip it", "La passer")).clicked() {
                        s.skip();
                    }
                });
            });
        }
        Phase::Input { description, options, preselect, .. } => {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(if description.is_empty() { tr!("Choose:", "Choisissez :") } else { description })
                        .strong(),
                );
                if st.input_choice.is_empty() || !options.iter().any(|(v, _)| *v == st.input_choice) {
                    st.input_choice = if options.iter().any(|(v, _)| v == preselect) {
                        preselect.clone()
                    } else {
                        options.first().map(|(v, _)| v.clone()).unwrap_or_default()
                    };
                }
                for (value, label) in options {
                    ui.radio_value(&mut st.input_choice, value.clone(), label);
                }
                if ui.button(RichText::new(tr!("Continue", "Continuer")).strong()).clicked() {
                    s.answer(std::mem::take(&mut st.input_choice));
                }
            });
        }
        Phase::Disc { requires, message } => {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !message.is_empty() {
                    ui.label(message);
                }
                ui.label(trf!(
                    "Insert or mount the disc, then choose its folder. It must contain “{requires}”.",
                    "Insérez ou montez le disque, puis choisissez son dossier. Il doit contenir « {requires} »."
                ));
                if ui.button(tr!("Choose the disc's folder…", "Choisir le dossier du disque…")).clicked()
                    && let Some(dir) = widgets::pick(frame, Pick::Folder, std::path::Path::new("/run/media"), &[])
                {
                    st.message = s.disc(dir).err();
                }
            });
        }
        _ => {}
    }

    ui.add_space(4.0);
    // Contrôles de l'étape en cours.
    ui.horizontal(|ui| {
        if s.downloading() || s.step_running().is_some() {
            ui.spinner();
            if ui.button(tr!("■ Stop this step", "■ Arrêter cette étape")).clicked() {
                s.kill();
            }
        }
        if s.inst.phase == Phase::Steps {
            if s.inst.paused {
                if ui.button(RichText::new(tr!("▶ Continue", "▶ Continuer")).strong()).clicked() {
                    s.set_paused(false);
                }
                ui.weak(tr!("Paused: the next step waits.", "En pause : l'étape suivante attend."));
            } else if ui.button(tr!("Pause after this step", "Pause après cette étape")).clicked() {
                s.set_paused(true);
            }
        }
        if s.inst.game.platform == Platform::Windows {
            ui.menu_button(tr!("Wine tools ▾", "Outils Wine ▾"), |ui| {
                tools_menu(ui, frame, s, st, settings, runners)
            });
        }
        if ui.button(tr!("Folder", "Dossier")).clicked() {
            widgets::open_path(&s.inst.target);
        }
    });
    if let Some((frac, text)) = &s.progress {
        match frac {
            Some(f) => ui.add(egui::ProgressBar::new(*f).text(text.as_str())),
            None => ui.label(text),
        };
    }
    ui.add_space(4.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        ui.label(RichText::new(tr!("Steps", "Étapes")).strong());
        egui::ScrollArea::vertical().id_salt("steps").max_height(ui.available_height().max(260.0)).show(ui, |ui| {
            for i in 0..s.inst.steps.len() {
                let (icon, color) = step_icon(s, i);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon).color(color));
                    let text = describe(&s.inst.steps[i]);
                    let label = if i == s.inst.step { RichText::new(text).strong() } else { RichText::new(text) };
                    ui.add(egui::Label::new(label).truncate());
                });
            }
        });
        let ui = &mut cols[1];
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Log", "Journal")).strong());
            if ui.small_button(tr!("Open the full log", "Ouvrir le journal complet")).clicked() {
                widgets::open_path(&s.inst.log_path());
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("log")
            .stick_to_bottom(true)
            .auto_shrink(false)
            .max_height(ui.available_height().max(260.0))
            .show(ui, |ui| {
                for line in &s.log {
                    ui.add(egui::Label::new(RichText::new(line).monospace().small()).wrap());
                }
            });
    });
}

fn tools_menu(
    ui: &mut Ui,
    frame: &eframe::Frame,
    s: &mut Session,
    st: &mut InstallUi,
    settings: &Settings,
    runners: &[Runner],
) {
    for tool in Tool::MENU {
        if ui.button(tool.label()).clicked() {
            st.message = s.tool(tool.program(), settings, runners).err();
            ui.close();
        }
    }
    if ui.button(tr!("Run an .exe in this prefix…", "Lancer un .exe dans ce préfixe…")).clicked() {
        ui.close();
        let start = s.inst.game.prefix.join("drive_c");
        if let Some(exe) = widgets::pick(frame, Pick::File, &start, &[super::editor::EXE_FILTER]) {
            st.message = s.tool(Program::File(exe, Vec::new()), settings, runners).err();
        }
    }
    ui.separator();
    if ui.button(Tool::Kill.label()).clicked() {
        ui.close();
        if let Ok(ctx) = crate::launch::wine_context(&s.inst.game, settings, runners, true) {
            let _ = ctx.kill_command().status();
        }
    }
}

fn source_label(src: Source) -> &'static str {
    match src {
        Source::Script => tr!("from the script", "d'après le script"),
        Source::Shortcut => tr!("shortcut made by the installer", "raccourci créé par l'installateur"),
        Source::Found => tr!("found in the folder", "trouvé dans le dossier"),
    }
}

fn finish_page(
    ui: &mut Ui,
    frame: &eframe::Frame,
    s: &mut Session,
    st: &mut InstallUi,
    settings: &Settings,
    runners: &[Runner],
) -> Option<Game> {
    if st.candidates.is_none() {
        let c = s.candidates(settings, runners);
        st.chosen = if c.is_empty() { None } else { Some(0) };
        st.args = c.first().map(|c| c.args.clone()).unwrap_or_default();
        if !s.inst.game.args.is_empty() && st.args.is_empty() {
            st.args = s.inst.game.args.clone();
        }
        st.candidates = Some(c);
    }
    let candidates = st.candidates.clone().unwrap_or_default();
    let mut done = None;
    ui.label(RichText::new(tr!("Which program starts the game?", "Quel programme lance le jeu ?")).strong());
    ui.weak(tr!(
        "Before finishing you can still install a patch or a DLC in the prefix (Wine tools).",
        "Avant de terminer, on peut encore installer un patch ou un DLC dans le préfixe (outils Wine)."
    ));
    ui.add_space(4.0);
    egui::ScrollArea::vertical().max_height((ui.available_height() - 120.0).max(160.0)).show(ui, |ui| {
        if candidates.is_empty() {
            ui.label(
                RichText::new(tr!(
                    "No executable found: choose it below.",
                    "Aucun exécutable trouvé : choisissez-le ci-dessous."
                ))
                .color(widgets::warn_color()),
            );
        }
        for (i, c) in candidates.iter().enumerate() {
            ui.horizontal(|ui| {
                let shown = c
                    .path
                    .strip_prefix(&s.inst.target)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| c.path.display().to_string());
                if ui.radio(st.chosen == Some(i), RichText::new(shown).monospace()).clicked() {
                    st.chosen = Some(i);
                    st.custom_exe = PathBuf::new();
                    st.args = c.args.clone();
                }
                ui.weak(source_label(c.source));
            });
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr!("Other:", "Autre :"));
        let start = if st.custom_exe.as_os_str().is_empty() { s.inst.target.clone() } else { st.custom_exe.clone() };
        let mut p = st.custom_exe.clone();
        if p.as_os_str().is_empty() {
            p = start;
        }
        if widgets::path_field(ui, frame, &mut p, Pick::File, &[]) && p.is_file() {
            st.custom_exe = p;
            st.chosen = None;
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr!("Arguments", "Arguments"));
        ui.add(egui::TextEdit::singleline(&mut st.args).desired_width(360.0).font(egui::TextStyle::Monospace));
    });
    ui.add_space(4.0);
    let exe = match st.chosen {
        Some(i) => candidates.get(i).map(|c| c.path.clone()),
        None => Some(st.custom_exe.clone()).filter(|p| p.is_file()),
    };
    ui.horizontal(|ui| {
        if ui
            .add_enabled(exe.is_some(), egui::Button::new(RichText::new(tr!("✔ Finish", "✔ Terminer")).strong()))
            .clicked()
            && let Some(exe) = exe.clone()
        {
            done = Some(s.complete(exe, st.args.clone(), settings.clean_downloads));
        }
        if s.inst.game.platform == Platform::Windows {
            ui.menu_button(tr!("Wine tools ▾", "Outils Wine ▾"), |ui| {
                tools_menu(ui, frame, s, st, settings, runners)
            });
        }
        if ui.button(tr!("Look again", "Chercher à nouveau")).clicked() {
            st.candidates = None;
        }
        if !s.inst.steps.is_empty() && ui.button(tr!("Back to the steps", "Revenir aux étapes")).clicked() {
            let last = s.inst.steps.len() - 1;
            s.back_to_steps(last);
            st.candidates = None;
        }
        if s.busy() {
            ui.spinner();
        }
    });
    done
}

/// Confirmation de l'abandon. Renvoie vrai si l'installation est annulée.
fn cancel_dialog(
    ctx: &egui::Context,
    s: &mut Session,
    st: &mut InstallUi,
    settings: &Settings,
    library: &[crate::game::Game],
) -> bool {
    let mut cancelled = false;
    // Jamais le dossier d'un jeu de la bibliothèque (une dépendance comme
    // Battle.net prête son préfixe) ni un dossier général.
    let target = crate::game::Game { prefix: s.inst.target.clone(), ..Default::default() };
    let refused = s.inst.target.is_dir().then(|| super::forget::refusal(&target, library, settings, false)).flatten();
    if refused.is_some() {
        st.delete_files = false;
    }
    egui::Modal::new(egui::Id::unique(("cancel_install", s.inst.id.as_str()))).show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.heading(trf!("Cancel the install of {}?", "Annuler l'installation de {} ?", s.inst.game.name));
        ui.add_space(6.0);
        ui.label(tr!(
            "To stop for now and resume later, just close the window instead.",
            "Pour s'arrêter maintenant et reprendre plus tard, il suffit de fermer la fenêtre."
        ));
        ui.add_enabled(
            refused.is_none(),
            egui::Checkbox::new(
                &mut st.delete_files,
                trf!("Also delete {}", "Supprimer aussi {}", paths::display(&s.inst.target)),
            ),
        );
        if let Some(r) = &refused {
            ui.label(RichText::new(r).color(widgets::warn_color()));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .button(
                    RichText::new(tr!("Cancel the install", "Annuler l'installation")).color(widgets::error_color()),
                )
                .clicked()
            {
                match s.cancel(st.delete_files) {
                    Ok(()) => cancelled = true,
                    Err(e) => st.message = Some(e.to_string()),
                }
                st.confirm_cancel = false;
            }
            if ui.button(tr!("Keep it", "La garder")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                st.confirm_cancel = false;
            }
        });
    });
    cancelled
}
