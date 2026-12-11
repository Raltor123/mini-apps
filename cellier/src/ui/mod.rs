//! Fenêtre principale : la bibliothèque, le jeu choisi, les fenêtres annexes.

mod editor;
mod import;
mod library;
mod media;
mod settings;
mod task;
mod widgets;

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::game::{self, Game, Platform};
use crate::i18n::{self, tr, trf};
use crate::launch::{self, Ended, Running};
use crate::runner::{self, Program, Runner};
use crate::settings::Settings;

/// Outils Wine proposés pour un jeu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Winecfg,
    Regedit,
    Winetricks,
    Explorer,
    Taskmgr,
    Uninstaller,
    Kill,
}

impl Tool {
    pub const MENU: [Tool; 6] =
        [Tool::Winecfg, Tool::Winetricks, Tool::Regedit, Tool::Explorer, Tool::Taskmgr, Tool::Uninstaller];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Winecfg => tr!("Wine configuration (winecfg)", "Configuration de Wine (winecfg)"),
            Tool::Regedit => tr!("Registry editor (regedit)", "Éditeur du registre (regedit)"),
            Tool::Winetricks => "Winetricks",
            Tool::Explorer => tr!("File explorer", "Explorateur de fichiers"),
            Tool::Taskmgr => tr!("Task manager", "Gestionnaire des tâches"),
            Tool::Uninstaller => tr!("Uninstall programs", "Désinstaller des programmes"),
            Tool::Kill => tr!("Stop everything in the prefix", "Arrêter tout dans le préfixe"),
        }
    }

    pub fn program(self) -> Program {
        let builtin = |name: &str| Program::Builtin(name.into(), Vec::new());
        match self {
            Tool::Winecfg => builtin("winecfg"),
            Tool::Regedit => builtin("regedit"),
            Tool::Winetricks => Program::Winetricks(vec!["--gui".into()]),
            Tool::Explorer => builtin("explorer"),
            Tool::Taskmgr => builtin("taskmgr"),
            Tool::Uninstaller => builtin("uninstaller"),
            Tool::Kill => Program::Builtin("wineboot".into(), vec!["-k".into()]),
        }
    }
}

/// Ce que l'utilisateur a demandé pendant l'affichage, appliqué ensuite.
pub enum Action {
    Select(String),
    Play(String),
    Stop(String),
    Configure(String),
    Tool(String, Tool),
    /// Lance un .exe choisi dans le préfixe du jeu.
    RunExe(String),
    Open(PathBuf),
    ShowLog(String),
    AskForget(String),
    /// Chercher la fiche officielle (bannière, jaquette) sur lutris.net.
    FindOfficial(String),
    AddInstalled,
    ImportLutris,
}

struct Message {
    text: String,
    error: bool,
}

pub struct App {
    settings: Settings,
    runners: Vec<Runner>,
    games: Vec<Game>,
    selected: Option<String>,
    filter: String,
    running: Running,
    ended_tx: Sender<Ended>,
    ended_rx: Receiver<Ended>,
    message: Option<Message>,
    editor: Option<editor::Editor>,
    import: Option<import::Import>,
    media: Option<media::MediaSearch>,
    settings_open: bool,
    confirm_forget: Option<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let (ended_tx, ended_rx) = channel();
        let games = game::load_all();
        App {
            settings: Settings::load(),
            runners: runner::detect(),
            selected: games.first().map(|g| g.id.clone()),
            games,
            filter: String::new(),
            running: Running::default(),
            ended_tx,
            ended_rx,
            message: None,
            editor: None,
            import: None,
            media: None,
            settings_open: false,
            confirm_forget: None,
        }
    }

    fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), error: false });
    }

    fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), error: true });
    }

    fn game(&self, id: &str) -> Option<&Game> {
        self.games.iter().find(|g| g.id == id)
    }

    /// Enregistre le jeu et le met à jour (ou l'ajoute) dans la liste.
    fn store(&mut self, game: Game) {
        if let Err(e) = game.save() {
            self.error(trf!("Could not save {}: {e}", "Impossible d'enregistrer {} : {e}", game.name));
        }
        match self.games.iter_mut().find(|g| g.id == game.id) {
            Some(slot) => *slot = game,
            None => {
                self.selected = Some(game.id.clone());
                self.games.push(game);
                game::sort(&mut self.games);
            }
        }
    }

    fn poll_ended(&mut self) {
        while let Ok(ended) = self.ended_rx.try_recv() {
            self.running.finished(&ended.game_id);
            if let Some(mut g) = self.game(&ended.game_id).cloned() {
                g.playtime_secs += ended.seconds;
                g.last_played = game::now();
                let name = g.name.clone();
                self.store(g);
                // Une sortie en erreur dans les premières secondes : le jeu n'a sans doute pas démarré.
                if ended.seconds < 10.0 && ended.status.is_some_and(|c| c != 0) {
                    self.error(trf!(
                        "{name} stopped right away (code {}). See its log.",
                        "{name} s'est arrêté aussitôt (code {}). Voir son journal.",
                        ended.status.unwrap_or_default()
                    ));
                }
            }
        }
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context, frame: &eframe::Frame) {
        match action {
            Action::Select(id) => self.selected = Some(id),
            Action::Play(id) => {
                let Some(g) = self.game(&id).cloned() else { return };
                let wake = {
                    let ctx = ctx.clone();
                    move || ctx.request_repaint()
                };
                match self.running.start(&g, &self.settings, &self.runners, self.ended_tx.clone(), wake) {
                    Ok(()) => self.info(trf!("{} is starting…", "{} démarre…", g.name)),
                    Err(e) => self.error(trf!("Cannot start {}: {e}", "Impossible de lancer {} : {e}", g.name)),
                }
            }
            Action::Stop(id) => {
                if let Some(g) = self.game(&id) {
                    self.running.stop(g, &self.settings, &self.runners);
                }
            }
            Action::Configure(id) => {
                if let Some(g) = self.game(&id) {
                    self.editor = Some(editor::Editor::new(g.clone(), false));
                }
            }
            Action::Tool(id, tool) => self.run_tool(&id, tool),
            Action::RunExe(id) => {
                let Some(g) = self.game(&id) else { return };
                let start = g.prefix.join("drive_c");
                if let Some(exe) = widgets::pick(frame, widgets::Pick::File, &start, &[editor::EXE_FILTER]) {
                    self.run_program(&id, &Program::File(exe, Vec::new()));
                }
            }
            Action::Open(path) => widgets::open_path(&path),
            Action::ShowLog(id) => {
                let log = launch::log_path(&id);
                if log.exists() {
                    widgets::open_path(&log);
                } else {
                    self.info(tr!(
                        "No log yet: the game has not been started.",
                        "Pas encore de journal : le jeu n'a pas été lancé."
                    ));
                }
            }
            Action::AskForget(id) => self.confirm_forget = Some(id),
            Action::FindOfficial(id) => {
                if let Some(g) = self.game(&id) {
                    self.media = Some(media::MediaSearch::new(ctx, g));
                }
            }
            Action::AddInstalled => {
                let mut g = Game { options: self.settings.new_game.clone(), ..Default::default() };
                g.platform = Platform::Windows;
                self.editor = Some(editor::Editor::new(g, true));
            }
            Action::ImportLutris => self.import = Some(import::Import::new(&self.games)),
        }
    }

    fn run_tool(&mut self, id: &str, tool: Tool) {
        let Some(g) = self.game(id) else { return };
        if tool == Tool::Kill {
            match launch::wine_context(g, &self.settings, &self.runners, true) {
                Ok(ctx) => {
                    let _ = ctx.kill_command().status();
                    self.info(tr!(
                        "Everything in the prefix was stopped.",
                        "Tout ce qui tournait dans le préfixe est arrêté."
                    ));
                }
                Err(e) => self.error(e),
            }
            return;
        }
        self.run_program(id, &tool.program());
    }

    fn run_program(&mut self, id: &str, program: &Program) {
        let Some(g) = self.game(id) else { return };
        let busy = self.running.prefix_busy(&g.prefix);
        let result = launch::wine_context(g, &self.settings, &self.runners, busy)
            .and_then(|ctx| launch::run_tool(&ctx, program, &format!("{id}.tool")));
        if let Err(e) = result {
            self.error(e);
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.heading("Cellier");
            ui.add_space(12.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .desired_width(240.0)
                    .hint_text(tr!("🔍 Filter the library", "🔍 Filtrer la bibliothèque")),
            );
            ui.menu_button(RichText::new(tr!("➕ Add a game", "➕ Ajouter un jeu")).strong(), |ui| {
                if ui.button(tr!("Add an already installed game…", "Ajouter un jeu déjà installé…")).clicked() {
                    actions.push(Action::AddInstalled);
                    ui.close();
                }
                if ui.button(tr!("Import games from Lutris…", "Importer les jeux de Lutris…")).clicked() {
                    actions.push(Action::ImportLutris);
                    ui.close();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let open_settings = &mut self.settings_open;
                widgets::settings_menu(ui, |ui| {
                    i18n::menu(ui);
                    ui.separator();
                    if ui.button(tr!("Settings…", "Réglages…")).clicked() {
                        *open_settings = true;
                        ui.close();
                    }
                });
            });
        });
    }

    fn message_bar(&mut self, ui: &mut Ui) {
        let Some(m) = &self.message else { return };
        let color = if m.error { widgets::error_color() } else { ui.visuals().text_color() };
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(&m.text).color(color));
            close = ui.small_button("✖").clicked();
        });
        if close {
            self.message = None;
        }
    }

    fn windows(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(ed) = &mut self.editor {
            match ed.show(ctx, frame, &self.runners, &self.settings) {
                editor::Outcome::Open => {}
                editor::Outcome::Close => self.editor = None,
                editor::Outcome::Save(g) => {
                    let mut g = *g;
                    let is_new = ed.is_new;
                    self.editor = None;
                    if is_new {
                        g.id = game::new_id(&g.name, &self.games);
                        g.installed_at = game::now();
                    }
                    self.store(g);
                }
            }
        }
        if let Some(imp) = &mut self.import {
            match imp.show(ctx, &self.games) {
                import::Outcome::Open => {}
                import::Outcome::Close => self.import = None,
                import::Outcome::Import(list) => {
                    self.import = None;
                    let mut done = 0;
                    for f in list {
                        match crate::lutris::import(&f, &self.games) {
                            Ok(g) => {
                                self.store(g);
                                done += 1;
                            }
                            Err(e) => self.error(format!("{} : {e}", f.game.name)),
                        }
                    }
                    if done > 0 {
                        self.info(trf!(
                            "{done} game(s) imported from Lutris.",
                            "{done} jeu(x) importé(s) depuis Lutris."
                        ));
                    }
                }
            }
        }
        self.media_window(ctx);
        if self.settings_open
            && settings::window(ctx, frame, &mut self.settings_open, &mut self.settings, &self.runners)
        {
            self.settings.save();
        }
        self.forget_dialog(ctx);
    }

    fn media_window(&mut self, ctx: &egui::Context) {
        let Some(m) = &mut self.media else { return };
        let Some(g) = self.games.iter().find(|g| g.id == m.game_id).cloned() else {
            self.media = None;
            return;
        };
        match m.show(ctx, &g) {
            media::Outcome::Open => {}
            media::Outcome::Close => self.media = None,
            media::Outcome::Chosen(api, rename) => {
                self.media = None;
                for kind in [game::Media::Banner, game::Media::Cover] {
                    ctx.forget_image(&format!("file://{}", g.media_path(kind).display()));
                }
                let mut g = g;
                g.slug = api.slug.clone();
                if api.year.is_some() {
                    g.year = api.year;
                }
                if rename && !api.name.is_empty() {
                    g.name = api.name.clone();
                }
                self.store(g);
                game::sort(&mut self.games);
            }
        }
    }

    fn forget_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.confirm_forget.clone() else { return };
        let Some(g) = self.game(&id).cloned() else {
            self.confirm_forget = None;
            return;
        };
        let mut decision = None;
        egui::Modal::new(egui::Id::unique("confirm_forget")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading(trf!("Remove {} from the library?", "Retirer {} de la bibliothèque ?", g.name));
            ui.add_space(6.0);
            ui.label(tr!(
                "Only cellier's entry is removed: the game files and its prefix stay on the disk.",
                "Seule la fiche de cellier est retirée : les fichiers du jeu et son préfixe restent sur le disque."
            ));
            if g.platform == Platform::Windows {
                ui.weak(crate::paths::display(&g.prefix));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(tr!("Remove", "Retirer")).strong()).clicked() {
                    decision = Some(true);
                }
                if ui.button(tr!("Cancel", "Annuler")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(true) => {
                self.confirm_forget = None;
                if let Err(e) = g.forget() {
                    self.error(e.to_string());
                }
                self.games.retain(|x| x.id != id);
                if self.selected.as_deref() == Some(&id) {
                    self.selected = self.games.first().map(|g| g.id.clone());
                }
            }
            Some(false) => self.confirm_forget = None,
            None => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_ended();
        let mut actions = Vec::new();
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui, &mut actions);
            ui.add_space(2.0);
        });
        if self.message.is_some() {
            egui::Panel::bottom("message").show(ui, |ui| self.message_bar(ui));
        }
        if let Some(id) = self.selected.clone()
            && let Some(g) = self.game(&id).cloned()
        {
            egui::Panel::right("details")
                .resizable(true)
                .default_size(330.0)
                .size_range(280.0..=520.0)
                .show(ui, |ui| self.details(ui, &g, &mut actions));
        }
        egui::CentralPanel::default().show(ui, |ui| self.library(ui, &mut actions));
        self.windows(&ctx, frame);
        for action in actions {
            self.apply(action, &ctx, frame);
        }
        if !self.running.games.is_empty() {
            // Le temps de jeu affiché avance.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }
}
