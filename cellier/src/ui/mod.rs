//! Fenêtre principale : la bibliothèque, le jeu choisi, les fenêtres annexes.

mod editor;
mod forget;
mod import;
mod install;
mod library;
mod media;
mod search;
mod settings;
mod task;
mod widgets;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::game::{self, Game, Platform};
use crate::i18n::{self, tr, trf};
use crate::installer::{self, Install, Session};
use crate::launch::{self, Ended, Running};
use crate::runner::{self, Program, Runner};
use crate::settings::Settings;
use crate::util::format_playtime;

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
    /// Chercher un jeu et son script d'installation sur lutris.net.
    InstallSearch,
    /// Installer depuis un setup.exe.
    InstallSetup,
    OpenInstall(String),
}

/// Recherche des images officielles d'un jeu : (jeu trouvé ou non) ou erreur.
type MediaTask = task::Task<Result<Option<crate::api::ApiGame>, String>>;

struct Message {
    text: String,
    error: bool,
    /// Un message d'information s'efface tout seul ; une erreur reste.
    until: Option<std::time::Instant>,
}

/// Durée d'affichage d'un message d'information.
const INFO_DELAY: std::time::Duration = std::time::Duration::from_secs(10);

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
    forget: Option<forget::Forget>,
    /// Suppressions de dossiers en cours : (nom du jeu, résultat).
    deleting: Vec<(String, task::Task<Result<(), String>>)>,
    sessions: Vec<Session>,
    install_ui: HashMap<String, install::InstallUi>,
    search: Option<search::Search>,
    from_setup: Option<search::FromSetup>,
    /// Recherche des images officielles d'un jeu tout juste installé.
    media_tasks: Vec<(String, MediaTask)>,
    confirm_quit: bool,
    quitting: bool,
}

impl App {
    /// `setup` : programme d'installation donné en argument, ouvert tout de suite.
    pub fn new(cc: &eframe::CreationContext<'_>, setup: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.all_styles_mut(readable_text);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let (ended_tx, ended_rx) = channel();
        let games = game::load_all();
        let wake: installer::Waker = {
            let ctx = cc.egui_ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let sessions = installer::load_all().into_iter().map(|i| Session::new(i, wake.clone())).collect();
        let mut app = App {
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
            forget: None,
            deleting: Vec::new(),
            sessions,
            install_ui: HashMap::new(),
            search: None,
            from_setup: None,
            media_tasks: Vec::new(),
            confirm_quit: false,
            quitting: false,
        };
        if let Some(setup) = setup {
            let name = search::guess_name(&setup);
            let name = if name.is_empty() {
                setup.file_stem().unwrap_or_default().to_string_lossy().into_owned()
            } else {
                name
            };
            let inst = Install::from_setup(&name, &setup, &app.settings, &app.games);
            app.add_session(inst, &cc.egui_ctx);
        }
        app
    }

    fn info(&mut self, text: impl Into<String>) {
        self.message =
            Some(Message { text: text.into(), error: false, until: Some(std::time::Instant::now() + INFO_DELAY) });
    }

    fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), error: true, until: None });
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
                let total = format_playtime(g.playtime_secs);
                self.store(g);
                // Une sortie en erreur dans les premières secondes : le jeu n'a sans doute pas démarré.
                if ended.seconds < 10.0 && ended.status.is_some_and(|c| c != 0) {
                    self.error(trf!(
                        "{name} stopped right away (code {}). See its log.",
                        "{name} s'est arrêté aussitôt (code {}). Voir son journal.",
                        ended.status.unwrap_or_default()
                    ));
                } else {
                    let session = format_playtime(ended.seconds);
                    self.info(trf!(
                        "{name} closed — played {session} (total {total}).",
                        "{name} est fermé — {session} de jeu (total {total})."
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
            Action::AskForget(id) => self.forget = Some(forget::Forget::new(id)),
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
            Action::InstallSearch => self.search = Some(search::Search::new()),
            Action::InstallSetup => {
                self.from_setup = Some(search::FromSetup { name: String::new(), setup: PathBuf::new() })
            }
            Action::OpenInstall(id) => self.install_ui.entry(id).or_default().open = true,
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
            ui.menu_button(RichText::new(tr!("+ Add a game", "+ Ajouter un jeu")).strong(), |ui| {
                if ui.button(tr!("Install from lutris.net…", "Installer depuis lutris.net…")).clicked() {
                    actions.push(Action::InstallSearch);
                    ui.close();
                }
                if ui.button(tr!("Install from a setup .exe…", "Installer depuis un .exe d'installation…")).clicked()
                {
                    actions.push(Action::InstallSetup);
                    ui.close();
                }
                ui.separator();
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
        if let Some(until) = m.until {
            let now = std::time::Instant::now();
            if now >= until {
                self.message = None;
                return;
            }
            ui.ctx().request_repaint_after(until - now);
        }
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

    /// Nouvelle installation : fenêtre ouverte sur sa première page.
    fn add_session(&mut self, inst: Install, ctx: &egui::Context) {
        let wake: installer::Waker = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let id = inst.id.clone();
        let _ = inst.save();
        self.sessions.push(Session::new(inst, wake));
        self.install_ui.entry(id).or_default().open = true;
    }

    fn install_windows(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(search) = &mut self.search {
            match search.show(ctx) {
                search::Outcome::Open => {}
                search::Outcome::Close => self.search = None,
                search::Outcome::Install(inst) => match Install::from_installer(&inst, &self.settings, &self.games) {
                    Ok(i) => {
                        self.search = None;
                        self.add_session(i, ctx);
                    }
                    Err(e) => self.error(e),
                },
            }
        }
        if let Some(fs) = &mut self.from_setup {
            match fs.show(ctx, frame) {
                search::SetupOutcome::Open => {}
                search::SetupOutcome::Close => self.from_setup = None,
                search::SetupOutcome::Start => {
                    let i = Install::from_setup(fs.name.trim(), &fs.setup, &self.settings, &self.games);
                    self.from_setup = None;
                    self.add_session(i, ctx);
                }
            }
        }
        let mut finished = Vec::new();
        for s in &mut self.sessions {
            let st = self.install_ui.entry(s.inst.id.clone()).or_default();
            if !st.open {
                continue;
            }
            match install::window(ctx, frame, s, st, &self.settings, &self.runners, &self.games) {
                install::Outcome::None => {}
                install::Outcome::Done(g) => finished.push((s.inst.id.clone(), Some(*g))),
                install::Outcome::Cancelled => finished.push((s.inst.id.clone(), None)),
            }
        }
        for (id, game) in finished {
            self.sessions.retain(|s| s.inst.id != id);
            self.install_ui.remove(&id);
            if let Some(g) = game {
                let name = g.name.clone();
                let lookup = g.clone();
                self.media_tasks
                    .push((g.id.clone(), task::Task::spawn(ctx, move || crate::api::find_official(&lookup))));
                self.store(g);
                self.selected = Some(id);
                self.info(trf!("{name} is installed.", "{name} est installé."));
            }
        }
        let mut done = Vec::new();
        self.media_tasks.retain(|(id, t)| match t.poll() {
            Some(r) => {
                done.push((id.clone(), r));
                false
            }
            None => true,
        });
        for (id, r) in done {
            let Some(mut g) = self.game(&id).cloned() else { continue };
            if let Ok(Some(api)) = r {
                for kind in [game::Media::Banner, game::Media::Cover] {
                    ctx.forget_image(&format!("file://{}", g.media_path(kind).display()));
                }
                if g.slug.is_empty() {
                    g.slug = api.slug;
                }
                if g.year.is_none() {
                    g.year = api.year;
                }
                self.store(g);
            }
        }
    }

    /// Fermeture de cellier pendant qu'une étape tourne : on prévient.
    fn quit_guard(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.sessions.iter().any(Session::busy) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_quit = true;
        }
        if !self.confirm_quit {
            return;
        }
        egui::Modal::new(egui::Id::unique("confirm_quit")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading(tr!("An install is running", "Une installation est en cours"));
            ui.add_space(6.0);
            ui.label(tr!(
                "It is not cancelled: the programs already started keep running, and the install can be resumed from where it is the next time cellier opens.",
                "Elle n'est pas annulée : les programmes déjà lancés continuent, et l'installation se reprend là où elle en est au prochain lancement de cellier."
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(tr!("Quit anyway", "Quitter quand même")).strong()).clicked() {
                    self.quitting = true;
                    self.confirm_quit = false;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button(tr!("Stay", "Rester")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.confirm_quit = false;
                }
            });
        });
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
        let mut finished = Vec::new();
        self.deleting.retain(|(name, t)| match t.poll() {
            Some(r) => {
                finished.push((name.clone(), r));
                false
            }
            None => true,
        });
        for (name, r) in finished {
            match r {
                Ok(()) => {
                    self.info(trf!("{name} and its files are deleted.", "{name} et ses fichiers sont supprimés."))
                }
                Err(e) => self.error(trf!("{name}: deletion incomplete: {e}", "{name} : suppression incomplète : {e}")),
            }
        }
        let Some(f) = &mut self.forget else { return };
        let Some(g) = self.games.iter().find(|g| g.id == f.id).cloned() else {
            self.forget = None;
            return;
        };
        let running = self.running.is_running(&g.id);
        match f.show(ctx, &g, &self.games, &self.settings, running) {
            forget::Outcome::Open => {}
            forget::Outcome::Close => self.forget = None,
            forget::Outcome::Remove(dir) => {
                self.forget = None;
                if let Err(e) = g.forget() {
                    self.error(e.to_string());
                }
                self.games.retain(|x| x.id != g.id);
                if self.selected.as_deref() == Some(&g.id) {
                    self.selected = self.games.first().map(|g| g.id.clone());
                }
                match dir {
                    Some(dir) => {
                        self.info(trf!("Deleting {}…", "Suppression de {}…", crate::paths::display(&dir)));
                        self.deleting.push((g.name.clone(), task::Task::spawn(ctx, move || forget::delete(&dir))));
                    }
                    None => self.info(trf!(
                        "{} was removed from the library.",
                        "{} a été retiré de la bibliothèque.",
                        g.name
                    )),
                }
            }
        }
    }
}

/// Tailles de texte : 14 px au moins, même pour le petit texte et le journal
/// (egui descend à 9 px par défaut, illisible).
fn readable_text(style: &mut egui::Style) {
    use egui::{FontFamily, FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Small, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(21.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(14.0, FontFamily::Monospace)),
    ]
    .into();
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_ended();
        for s in &mut self.sessions {
            s.poll(&self.settings, &self.runners);
        }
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
                .default_size(360.0)
                .size_range(280.0..=520.0)
                .show(ui, |ui| self.details(ui, &g, &mut actions));
        }
        egui::CentralPanel::default().show(ui, |ui| self.library(ui, &mut actions));
        self.windows(&ctx, frame);
        self.install_windows(&ctx, frame);
        self.quit_guard(&ctx);
        for action in actions {
            self.apply(action, &ctx, frame);
        }
        if !self.running.games.is_empty() {
            // Le temps de jeu affiché avance.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }
}
