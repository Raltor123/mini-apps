//! L'écran : barre de recherche, liste des vidéos (recherche ou playlist),
//! panneau de la vidéo choisie, téléchargements.
//!
//! Un MP3 se télécharge dès le clic ; une vidéo après le choix de sa
//! qualité. Ensuite seulement on coupe (avec un lecteur) et, pour un MP3,
//! on choisit les métadonnées : le panneau montre alors le téléchargement.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, channel};

use egui::{Align, Color32, Key, Layout, RichText, vec2};
use glaneur_core::cut::Ffmpeg;
use glaneur_core::input::{self, Input};
use glaneur_core::video::Resolved;
use glaneur_core::ytdlp::{Engine, Kind};
use glaneur_core::{Details, Playlist, Video, time};

use crate::dialog::Dialog;
use crate::editor::Editor;
use crate::i18n;
use crate::jobs::{Job, Jobs, MetaPlan, State, speed_text};
use crate::platform::Platform;
use crate::settings::{self, Settings};
use crate::text;
use crate::{tr, trf};

/// Au-delà (jours), yt-dlp est signalé comme ancien.
const OLD_YT_DLP_DAYS: i64 = 60;

/// Résultats demandés à chaque recherche (et en plus, à chaque « Plus »).
const PAGE: usize = 20;
/// En dessous, une colonne et des onglets (téléphone).
const NARROW: f32 = 760.0;
const THUMB: egui::Vec2 = egui::vec2(160.0, 90.0);

/// Ce que montre la liste.
enum List {
    Empty,
    Search { query: String, videos: Vec<Video>, asked: usize },
    Playlist(Playlist),
}

impl List {
    fn videos(&self) -> &[Video] {
        match self {
            List::Empty => &[],
            List::Search { videos, .. } => videos,
            List::Playlist(p) => &p.entries,
        }
    }
}

/// Réponse d'une recherche ou d'un lien.
enum Loaded {
    Search { query: String, videos: Vec<Video>, asked: usize },
    Video { details: Box<Details>, playlist: Option<String> },
    Playlist(Playlist),
}

/// Le panneau de côté.
enum Side {
    None,
    /// Une vidéo pas encore téléchargée : MP3, ou vidéo de telle qualité.
    Video {
        video: Video,
        height: Option<u32>,
    },
    /// Un téléchargement : coupe et métadonnées.
    Job(Box<Editor>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    List,
    Side,
    Downloads,
}

pub struct App {
    platform: Box<dyn Platform>,
    settings: Settings,
    engine: Result<Engine, String>,
    ffmpeg: Ffmpeg,
    yt_dlp_version: Option<Receiver<String>>,
    /// Mise à jour de yt-dlp en cours, et son dernier message.
    updating: Option<Receiver<Result<String, String>>>,
    update_message: Option<String>,
    version: String,
    query: String,
    loading: Option<Receiver<Result<Loaded, String>>>,
    error: Option<String>,
    list: List,
    /// Playlist du lien collé (`watch?v=…&list=…`).
    playlist_hint: Option<String>,
    checked: HashSet<String>,
    side: Side,
    details_cache: HashMap<String, Details>,
    details_rx: HashMap<String, Receiver<Result<Details, String>>>,
    jobs: Jobs,
    tab: Tab,
    show_settings: bool,
    /// Faire défiler la liste des téléchargements jusqu'à celui ouvert.
    scroll_to_job: bool,
    /// Dernier fichier signalé à la plateforme, par téléchargement.
    notified: HashMap<u64, std::path::PathBuf>,
    /// Téléchargements en cours de modification.
    editing: HashSet<u64>,
    /// Choix de dossier du système en cours (téléphone) : pour les vidéos ?
    folder_request: Option<bool>,
    /// Dossier refusé (pas le droit d'y écrire…).
    folder_error: Option<String>,
    /// Télécharger le MP3 du lien dès qu'il est lu (`glaneur --mp3 <lien>`).
    mp3_when_loaded: bool,
    ctx: egui::Context,
}

impl App {
    pub fn new(ctx: &egui::Context, platform: Box<dyn Platform>) -> App {
        egui_extras::install_image_loaders(ctx);
        // Les libellés ne se sélectionnent pas : un clic sur le titre d'une
        // ligne l'ouvre, comme ailleurs sur la ligne.
        ctx.global_style_mut(|s| s.interaction.selectable_labels = false);
        add_fonts(ctx, platform.extra_fonts());
        let defaults = Settings {
            music_dir: platform.default_music_dir(),
            video_dir: platform.default_video_dir(),
            ..Default::default()
        };
        let settings = Settings::load(platform.settings_file().as_deref(), defaults);
        // La file enregistrée, et son dossier de travail.
        let data = platform.data_dir().unwrap_or_else(|| platform.cache_dir());
        let jobs = Jobs::new(platform.data_dir().map(|d| d.join("downloads.json")), data.join("staging"));
        clean_originals(&platform.cache_dir(), &jobs.list);
        let engine = platform.engine();
        let ffmpeg = engine.as_ref().map(Engine::ffmpeg).unwrap_or_default();
        let mut app = App {
            engine,
            ffmpeg,
            platform,
            settings,
            yt_dlp_version: None,
            updating: None,
            update_message: None,
            version: String::new(),
            query: String::new(),
            loading: None,
            error: None,
            list: List::Empty,
            playlist_hint: None,
            checked: HashSet::new(),
            side: Side::None,
            details_cache: HashMap::new(),
            details_rx: HashMap::new(),
            jobs,
            tab: Tab::List,
            show_settings: false,
            mp3_when_loaded: false,
            folder_request: None,
            folder_error: None,
            notified: HashMap::new(),
            editing: HashSet::new(),
            scroll_to_job: false,
            ctx: ctx.clone(),
        };
        app.apply_engine_settings();
        app.ask_version();
        app
    }

    /// Réglages de la file des téléchargements.
    fn configure_jobs(&self) {
        let config = crate::jobs::Config {
            engine: self.engine().cloned(),
            parallel: self.settings.parallel,
            auto_save: self.settings.auto_save,
        };
        self.jobs.configure(config, &self.ctx, self.platform.keep_alive());
    }

    fn ask_version(&mut self) {
        let Some(engine) = self.engine().cloned() else { return };
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(engine.version().unwrap_or_default());
            ctx.request_repaint();
        });
        self.yt_dlp_version = Some(rx);
    }

    /// Met yt-dlp à jour (s'il est à nous).
    fn update_engine(&mut self) {
        let Some(engine) = self.engine().cloned().filter(|e| e.updatable) else { return };
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(engine.update());
            ctx.request_repaint();
        });
        self.updating = Some(rx);
        self.update_message = None;
    }

    /// yt-dlp à jour, ou de quand il date ; bouton de mise à jour.
    fn update_ui(&mut self, ui: &mut egui::Ui, banner: bool) {
        let Some(engine) = self.engine() else { return };
        if !engine.updatable {
            return;
        }
        let age = glaneur_core::ytdlp::version_age(&self.version, glaneur_core::ytdlp::today());
        let old = age.is_some_and(|a| a > OLD_YT_DLP_DAYS);
        if banner && !old && self.updating.is_none() && self.update_message.is_none() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(a) = age.filter(|_| old) {
                ui.colored_label(
                    Color32::from_rgb(220, 150, 40),
                    trf!(
                        "yt-dlp is {} days old: YouTube may refuse it.",
                        "yt-dlp date de {} jours : YouTube risque de le refuser.",
                        a
                    ),
                );
            }
            if self.updating.is_some() {
                ui.spinner();
                ui.weak(tr!("Updating yt-dlp…", "Mise à jour de yt-dlp…"));
            } else if ui.button(tr!("Update yt-dlp", "Mettre à jour yt-dlp")).clicked() {
                self.update_engine();
            }
            if let Some(m) = &self.update_message {
                ui.weak(m);
            }
        });
    }

    /// À la fermeture de l'application.
    pub fn shutdown(&mut self) {
        self.stop_playback();
        self.jobs.shutdown();
    }

    fn apply_engine_settings(&mut self) {
        if let Ok(engine) = &mut self.engine {
            engine.remote_components = self.settings.remote_components;
        }
        self.configure_jobs();
    }

    fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref().ok()
    }

    fn save_settings(&mut self) {
        self.settings.save(self.platform.settings_file().as_deref());
        self.apply_engine_settings();
    }

    // --- Recherche et liens ----------------------------------------------

    /// Tape `text` dans la barre et le lance (ligne de commande, lien partagé).
    pub fn open_text(&mut self, text: &str) {
        self.query = text.trim().to_string();
        self.submit();
    }

    /// Télécharge tout de suite le MP3 d'un lien de vidéo (ou de toutes les
    /// vidéos d'une playlist).
    pub fn download_mp3_of(&mut self, link: &str) {
        self.mp3_when_loaded = true;
        self.open_text(link);
    }

    /// Lance ce que la barre demande : recherche ou lien.
    fn submit(&mut self) {
        let Some(input) = Input::parse(&self.query) else { return };
        self.load(input, PAGE);
    }

    fn load(&mut self, input: Input, count: usize) {
        let Some(engine) = self.engine().cloned() else { return };
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let resolved = |r: Resolved, playlist: Option<String>| match r {
                Resolved::Video(details) => Loaded::Video { details, playlist },
                Resolved::Playlist(p) => Loaded::Playlist(p),
            };
            let result = match input {
                Input::Search(query) => {
                    engine.search(&query, count).map(|videos| Loaded::Search { query, videos, asked: count })
                }
                Input::Video { id, playlist } => engine.resolve(&input::video_url(&id)).map(|r| resolved(r, playlist)),
                Input::Playlist(id) => engine.resolve(&input::playlist_url(&id)).map(|r| resolved(r, None)),
                Input::Url(url) => engine.resolve(&url).map(|r| resolved(r, None)),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.loading = Some(rx);
        self.error = None;
    }

    /// Les chapitres et « moments les plus revus » d'une vidéo, demandés une
    /// fois.
    fn want_details(&mut self, video: &Video) {
        if self.details_cache.contains_key(&video.id) || self.details_rx.contains_key(&video.id) {
            return;
        }
        let Some(engine) = self.engine().cloned() else { return };
        let (tx, rx) = channel();
        let url = video.url.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = engine.resolve(&url).and_then(|r| match r {
                Resolved::Video(d) => Ok(*d),
                Resolved::Playlist(_) => Err("playlist".to_string()),
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.details_rx.insert(video.id.clone(), rx);
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.yt_dlp_version
            && let Ok(v) = rx.try_recv()
        {
            self.version = v;
            self.yt_dlp_version = None;
        }
        if let Some(rx) = &self.updating
            && let Ok(result) = rx.try_recv()
        {
            self.updating = None;
            self.update_message = Some(match result {
                Ok(line) => line,
                Err(e) => e,
            });
            self.ask_version();
        }
        if let Some(rx) = &self.loading
            && let Ok(result) = rx.try_recv()
        {
            self.loading = None;
            match result {
                Err(e) => self.error = Some(e),
                Ok(Loaded::Search { query, videos, asked }) => {
                    let more = matches!(&self.list, List::Search { query: q, .. } if *q == query);
                    if !more {
                        self.checked.clear();
                    }
                    self.list = List::Search { query, videos, asked };
                    self.playlist_hint = None;
                }
                Ok(Loaded::Playlist(p)) if std::mem::take(&mut self.mp3_when_loaded) => {
                    let first = p.entries.len();
                    for v in p.entries.clone() {
                        self.download_mp3(v, false);
                    }
                    if let Some(job) = self.jobs.list.iter().rev().nth(first.saturating_sub(1)) {
                        let id = job.id;
                        self.open_job(id);
                    }
                    self.list = List::Playlist(p);
                    self.playlist_hint = None;
                }
                Ok(Loaded::Playlist(p)) => {
                    // Toute la playlist cochée : prête à télécharger.
                    self.checked = p.entries.iter().map(|v| v.id.clone()).collect();
                    self.list = List::Playlist(p);
                    self.playlist_hint = None;
                    self.tab = Tab::List;
                }
                Ok(Loaded::Video { details, playlist }) => {
                    self.checked.clear();
                    let video = details.video.clone();
                    self.details_cache.insert(video.id.clone(), *details);
                    self.list = List::Search { query: String::new(), videos: vec![video.clone()], asked: 1 };
                    self.playlist_hint = playlist;
                    if std::mem::take(&mut self.mp3_when_loaded) {
                        self.download_mp3(video, true);
                    } else {
                        self.open_video(video);
                    }
                }
            }
        }
        let mut arrived = vec![];
        self.details_rx.retain(|id, rx| match rx.try_recv() {
            Ok(result) => {
                arrived.push((id.clone(), result));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        for (id, result) in arrived {
            if let Ok(d) = result {
                self.details_cache.insert(id, d);
            }
        }
        self.jobs.refresh();
        // Fichiers rangés ou modifiés : on le dit à la plateforme.
        for job in &self.jobs.list {
            let Some(file) = job.file.as_ref().filter(|_| job.state == State::Done && job.saved) else { continue };
            if job.editing {
                self.editing.insert(job.id);
                continue;
            }
            let edited = self.editing.remove(&job.id);
            if edited || self.notified.get(&job.id) != Some(file) {
                self.platform.file_changed(file);
                self.notified.insert(job.id, file.clone());
            }
        }
        if self.jobs.busy() > 0 {
            self.ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        if let Side::Job(editor) = &mut self.side {
            match self.jobs.get(editor.job) {
                Some(job) => {
                    editor.sync(job, &self.ffmpeg);
                    if let (Some(meta), Some(d)) = (&mut editor.meta, self.details_cache.get(&job.video.id)) {
                        meta.set_details(d);
                    }
                }
                None => self.side = Side::None,
            }
        }
    }

    /// Ouvre le panneau d'une vidéo : son téléchargement s'il y en a un,
    /// sinon le choix du format.
    fn open_video(&mut self, video: Video) {
        let existing = self.jobs.list.iter().rev().find(|j| j.video.id == video.id).map(|j| j.id);
        match existing {
            Some(id) => self.open_job(id),
            None => {
                self.want_details(&video);
                self.side = Side::Video { video, height: self.settings.video_height };
                self.tab = Tab::Side;
            }
        }
    }

    fn open_job(&mut self, id: u64) {
        if matches!(&self.side, Side::Job(e) if e.job == id) {
            self.tab = Tab::Side;
            return;
        }
        let Some(job) = self.jobs.get(id) else { return };
        let video = job.video.clone();
        let mut editor = Editor::new(&self.ctx, job);
        editor.sync(job, &self.ffmpeg);
        self.side = Side::Job(Box::new(editor));
        self.scroll_to_job = true;
        self.want_details(&video);
        self.tab = Tab::Side;
    }

    fn meta_plan(&self) -> MetaPlan {
        if self.settings.auto_metadata { MetaPlan::Auto } else { MetaPlan::FromVideo }
    }

    /// Télécharge le son d'une vidéo, tout de suite.
    fn download_mp3(&mut self, video: Video, open: bool) {
        let dir = self.settings.music_dir.clone();
        let id = self.jobs.add(video, Kind::Mp3, self.meta_plan(), dir);
        if open {
            self.open_job(id);
        }
    }

    fn download_video(&mut self, video: Video, height: Option<u32>, open: bool) {
        let dir = self.settings.video_dir.clone();
        let id = self.jobs.add(video, Kind::Video { max_height: height }, MetaPlan::FromVideo, dir);
        if open {
            self.open_job(id);
        }
    }

    fn stop_playback(&mut self) {
        if let Side::Job(editor) = &mut self.side {
            editor.player.stop();
        }
    }

    // --- Dessin ------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.poll();
        text::poll(ui.ctx());
        if let Some(shared) = self.platform.shared_text() {
            self.open_text(&shared);
        }
        // Barres système (téléphone) : on réserve leur place.
        if let Some([_, top, _, bottom]) = self.platform.content_rect().filter(|r| r[3] > r[1]) {
            let ppp = ui.ctx().pixels_per_point();
            let height = ui.ctx().viewport_rect().height() * ppp;
            let bars = [("status-bar", top as f32 / ppp, true), ("nav-bar", (height - bottom as f32) / ppp, false)];
            for (id, size, at_top) in bars {
                if size > 0.0 {
                    let panel = if at_top { egui::Panel::top(id) } else { egui::Panel::bottom(id) };
                    panel.exact_size(size).frame(egui::Frame::NONE).show_separator_line(false).show(ui, |_| {});
                }
            }
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::BrowserBack)) {
            self.back();
        }
        let narrow = ui.available_width() < NARROW;
        let typing = ui.ctx().egui_wants_keyboard_input();
        if ui.input(|i| i.key_pressed(Key::Escape)) && !self.show_settings {
            self.stop_playback();
        }
        // Espace : lecture / pause ; Page préc. / suiv. : téléchargement
        // précédent / suivant (hors saisie). Ctrl+Entrée : enregistrer et
        // passer au suivant.
        if !typing && ui.input(|i| i.key_pressed(Key::Space)) {
            self.toggle_playback();
        }
        if let Side::Job(editor) = &self.side {
            let id = editor.job;
            let step = ui.input(|i| {
                if i.key_pressed(Key::PageDown) {
                    1
                } else if i.key_pressed(Key::PageUp) {
                    -1
                } else {
                    0
                }
            });
            if !typing
                && step != 0
                && let Some(other) = self.jobs.neighbour(id, step)
            {
                self.open_job(other);
            }
            if !typing && ui.input(|i| i.key_pressed(Key::Home)) {
                self.rewind();
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter)) {
                self.save_and_next();
            }
        }
        self.settings_window(ui.ctx());
        self.poll_folder();

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui, narrow);
            if narrow {
                self.tabs(ui);
            }
            ui.add_space(4.0);
        });

        if narrow {
            egui::CentralPanel::default().show(ui, |ui| match self.tab {
                Tab::List => self.list_ui(ui),
                Tab::Side => self.side_panel(ui),
                Tab::Downloads => self.downloads_ui(ui),
            });
            return;
        }
        if !self.jobs.list.is_empty() {
            egui::Panel::bottom("downloads").resizable(true).default_size(190.0).min_size(80.0).show(ui, |ui| {
                ui.add_space(4.0);
                self.downloads_ui(ui);
            });
        }
        if !matches!(self.side, Side::None) {
            egui::Panel::right("side")
                .resizable(true)
                .default_size(460.0)
                .min_size(340.0)
                .show(ui, |ui| self.side_panel(ui));
        }
        egui::CentralPanel::default().show(ui, |ui| self.list_ui(ui));
    }

    fn rewind(&mut self) {
        let Side::Job(editor) = &mut self.side else { return };
        let Some(job) = self.jobs.get(editor.job) else { return };
        editor.rewind(job, self.platform.as_ref());
    }

    /// Bouton retour (téléphone) : revenir à la liste, sinon quitter.
    fn back(&mut self) {
        if self.show_settings {
            self.show_settings = false;
        } else if self.tab != Tab::List {
            self.stop_playback();
            self.tab = Tab::List;
        } else if !matches!(self.side, Side::None) {
            self.side = Side::None;
        } else {
            self.platform.leave();
        }
    }

    fn toggle_playback(&mut self) {
        let Side::Job(editor) = &mut self.side else { return };
        let Some(job) = self.jobs.get(editor.job) else { return };
        editor.toggle(job, self.platform.as_ref());
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        ui.horizontal(|ui| {
            let right = if narrow { 150.0 } else { 220.0 };
            let hint = tr!(
                "Search YouTube, or paste a link (video, playlist)",
                "Chercher sur YouTube, ou coller un lien (vidéo, playlist)"
            );
            let width = (ui.available_width() - right).max(120.0);
            let title = tr!("Search or link", "Recherche ou lien");
            let enter = text::field(ui, "query", &mut self.query, title, hint, width).submitted;
            let can = self.engine.is_ok() && self.loading.is_none();
            if (ui.add_enabled(can, egui::Button::new(tr!("Search", "Chercher"))).clicked() || enter) && can {
                self.submit();
            }
            if self.loading.is_some() {
                ui.spinner();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("⚙").on_hover_text(tr!("Settings", "Réglages")).clicked() {
                    self.show_settings = !self.show_settings;
                }
                if !narrow {
                    ui.label(RichText::new("Glaneur").strong());
                }
            });
        });
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let pending = self.jobs.pending();
            let downloads = if pending > 0 {
                trf!("Downloads ({})", "Téléchargements ({})", pending)
            } else {
                tr!("Downloads", "Téléchargements").to_string()
            };
            let tabs = [
                (Tab::List, tr!("List", "Liste").to_string()),
                (Tab::Side, tr!("Video", "Vidéo").to_string()),
                (Tab::Downloads, downloads),
            ];
            for (tab, label) in tabs {
                if tab == Tab::Side && matches!(self.side, Side::None) {
                    continue;
                }
                if ui.add(egui::Button::selectable(self.tab == tab, label).min_size(vec2(0.0, 32.0))).clicked() {
                    self.tab = tab;
                }
            }
        });
    }

    fn list_ui(&mut self, ui: &mut egui::Ui) {
        if let Err(e) = &self.engine {
            missing_engine(ui, e);
            return;
        }
        let videos = self.list.videos().to_vec();
        // En-tête : titre de la playlist, actions sur les vidéos cochées.
        match &self.list {
            List::Empty => {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.heading(tr!("Find a video", "Trouver une vidéo"));
                    ui.label(tr!(
                        "Type words to search YouTube, or paste the link of a video or a playlist.",
                        "Tapez des mots pour chercher sur YouTube, ou collez le lien d'une vidéo ou d'une playlist."
                    ));
                });
                return;
            }
            List::Playlist(p) => {
                ui.horizontal_wrapped(|ui| {
                    ui.heading(&p.title);
                    let count = p.entries.len();
                    ui.weak(match &p.channel {
                        Some(c) => trf!("{} · {} videos", "{} · {} vidéos", c, count),
                        None => trf!("{} videos", "{} vidéos", count),
                    });
                });
            }
            List::Search { .. } => {
                if let Some(id) = self.playlist_hint.clone() {
                    ui.horizontal(|ui| {
                        ui.label(tr!("This video is part of a playlist.", "Cette vidéo fait partie d'une playlist."));
                        if ui.button(tr!("Open the playlist", "Ouvrir la playlist")).clicked() {
                            self.load(Input::Playlist(id), 0);
                        }
                    });
                }
            }
        }
        self.update_ui(ui, true);
        self.batch_bar(ui, &videos);
        ui.separator();

        let shown = match &self.side {
            Side::Video { video, .. } => Some(video.id.clone()),
            Side::Job(e) => self.jobs.get(e.job).map(|j| j.video.id.clone()),
            Side::None => None,
        };
        let mut action = None;
        let mut load_more = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for video in &videos {
                let selected = shown.as_ref() == Some(&video.id);
                let mut checked = self.checked.contains(&video.id);
                match video_row(ui, video, selected, &mut checked) {
                    RowAction::None => {}
                    a => action = Some((a, video.clone())),
                }
                if checked {
                    self.checked.insert(video.id.clone());
                } else {
                    self.checked.remove(&video.id);
                }
            }
            if let List::Search { asked, videos, query } = &self.list
                && !query.is_empty()
                && videos.len() >= *asked
            {
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    let enabled = self.loading.is_none();
                    if ui.add_enabled(enabled, egui::Button::new(tr!("More results", "Plus de résultats"))).clicked() {
                        load_more = true;
                    }
                });
            }
        });
        match action {
            Some((RowAction::Mp3, v)) => self.download_mp3(v, true),
            // La vidéo : d'abord le choix de la qualité.
            Some((RowAction::Video, v)) => {
                self.want_details(&v);
                self.side = Side::Video { video: v, height: self.settings.video_height };
                self.tab = Tab::Side;
            }
            Some((_, v)) => self.open_video(v),
            None => {}
        }
        if load_more && let List::Search { query, asked, .. } = &self.list {
            let (query, count) = (query.clone(), asked + PAGE);
            self.load(Input::Search(query), count);
        }
    }

    /// Cocher tout, et télécharger les vidéos cochées.
    fn batch_bar(&mut self, ui: &mut egui::Ui, videos: &[Video]) {
        if videos.len() < 2 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let n = videos.iter().filter(|v| self.checked.contains(&v.id)).count();
            let all = n == videos.len();
            let mut all_box = all;
            if ui.checkbox(&mut all_box, tr!("All", "Toutes")).changed() {
                if all {
                    self.checked.clear();
                } else {
                    self.checked.extend(videos.iter().map(|v| v.id.clone()));
                }
            }
            if n == 0 {
                return;
            }
            ui.weak(trf!("{} checked:", "{} cochée(s) :", n));
            let chosen: Vec<Video> = videos.iter().filter(|v| self.checked.contains(&v.id)).cloned().collect();
            let mp3 = ui.button(trf!("⬇ {} MP3", "⬇ {} MP3", n)).on_hover_text(tr!(
                "Sound only, with the metadata of the most likely song",
                "Son seul, avec les métadonnées du morceau le plus probable"
            ));
            if mp3.clicked() {
                for v in chosen.clone() {
                    self.download_mp3(v, false);
                }
            }
            ui.separator();
            height_combo(ui, "batch-height", &mut self.settings.video_height);
            if ui.button(trf!("⬇ {} videos", "⬇ {} vidéos", n)).clicked() {
                for v in chosen {
                    self.download_video(v, self.settings.video_height, false);
                }
                self.save_settings();
            }
        });
    }

    fn side_ui(&mut self, ui: &mut egui::Ui) {
        let mut close = false;
        ui.horizontal(|ui| {
            ui.heading(match &self.side {
                Side::Job(_) => tr!("Download", "Téléchargement"),
                _ => tr!("Download", "Télécharger"),
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("✕").on_hover_text(tr!("Close", "Fermer")).clicked() {
                    close = true;
                }
            });
        });
        match &self.side {
            Side::None => {
                ui.weak(tr!("Choose a video in the list.", "Choisissez une vidéo dans la liste."));
            }
            Side::Video { .. } => self.video_side(ui),
            Side::Job(_) => self.job_side(ui),
        }
        if close {
            self.side = Side::None;
            self.tab = Tab::List;
        }
    }

    /// Vidéo pas encore téléchargée : MP3 tout de suite, ou vidéo d'une
    /// qualité choisie.
    fn video_side(&mut self, ui: &mut egui::Ui) {
        let Side::Video { video, height } = &mut self.side else { return };
        video_header(ui, video, 360.0, self.platform.as_ref());
        ui.add_space(10.0);
        let mut mp3 = false;
        let mut download = false;
        let wide = vec2(ui.available_width().min(320.0), 34.0);
        if ui
            .add(
                egui::Button::new(RichText::new(tr!("⬇ MP3 (sound only)", "⬇ MP3 (son seul)")).strong()).min_size(wide),
            )
            .clicked()
        {
            mp3 = true;
        }
        ui.weak(tr!(
            "Only the audio stream is downloaded: much less data.",
            "Seul le flux audio est téléchargé : bien moins de données."
        ));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(tr!("Video quality", "Qualité de la vidéo"));
            height_combo(ui, "height", height);
        });
        if ui.add(egui::Button::new(RichText::new(tr!("⬇ Video", "⬇ Vidéo")).strong()).min_size(wide)).clicked() {
            download = true;
        }
        ui.add_space(6.0);
        ui.weak(tr!(
            "Cutting and metadata come once it is downloaded.",
            "La coupe et les métadonnées se règlent une fois le fichier téléchargé."
        ));
        let (video, height) = (video.clone(), *height);
        if mp3 {
            self.download_mp3(video, true);
        } else if download {
            self.download_video(video, height, true);
        }
    }

    /// Un téléchargement : avancement, coupe avec lecteur, métadonnées.
    fn job_side(&mut self, ui: &mut egui::Ui) {
        let Side::Job(editor) = &mut self.side else { return };
        let Some(job) = self.jobs.get(editor.job) else { return };
        let platform = self.platform.as_ref();
        let mut action = None;
        if self.jobs.list.len() > 1 {
            action = navigation(ui, &self.jobs, job.id);
            ui.separator();
        }
        video_header(ui, &job.video, 240.0, platform);
        ui.horizontal_wrapped(|ui| {
            ui.strong(kind_label(job.kind));
            job_status(ui, job);
            action = job_buttons(ui, job, platform.can_open_folder());
        });
        if let Some(dir) = job.file.as_deref().and_then(std::path::Path::parent) {
            ui.weak(dir.display().to_string());
        }
        editor.name_ui(ui, job);
        if job.needs_review() {
            ui.colored_label(
                Color32::from_rgb(220, 150, 40),
                tr!(
                    "⚠ Song not recognized for sure: check the metadata.",
                    "⚠ Morceau pas reconnu avec certitude : vérifiez les métadonnées."
                ),
            );
        } else if let Some(c) = editor.meta.as_ref().and_then(|m| m.recognized()) {
            ui.colored_label(
                Color32::from_rgb(60, 170, 90),
                trf!("♫ Recognized: {} — {}", "♫ Reconnue : {} — {}", c.track.artist.name, c.track.title),
            );
        }
        ui.add_space(8.0);

        ui.strong(tr!("Part to keep", "Passage à garder"));
        if editor.crop.is_some() {
            let (heatmap, chapters) = match self.details_cache.get(&job.video.id) {
                Some(d) => (d.heatmap.as_slice(), d.chapters.as_slice()),
                None => (&[][..], &[][..]),
            };
            editor.crop_ui(ui, job, platform, heatmap, chapters);
        } else {
            ui.weak(tr!("Available once downloaded.", "Disponible une fois le fichier téléchargé."));
        }
        ui.add_space(8.0);

        if let Some(meta) = &mut editor.meta {
            egui::CollapsingHeader::new(RichText::new(tr!("Metadata", "Métadonnées")).strong())
                .default_open(true)
                .show(ui, |ui| meta.ui(ui));
            ui.add_space(8.0);
        }

        if let Some(a) = action {
            self.job_action(a);
        }
    }

    /// Enregistre ce qui a changé (ou note le téléchargement comme vu), puis
    /// passe au suivant de la liste.
    fn save_and_next(&mut self) {
        let Side::Job(editor) = &self.side else { return };
        let Some(job) = self.jobs.get(editor.job) else { return };
        let (id, edit, done) = (job.id, editor.edit(job), job.state == State::Done);
        if job.to_validate() {
            // Valider : ranger le fichier (avec ce qui a changé).
            if job.editing {
                return;
            }
            let edit = edit.unwrap_or_else(|| unchanged(job));
            self.apply(id, crate::jobs::Edit { save: true, ..edit });
        } else {
            match edit {
                Some(edit) if done && !job.editing => self.apply(id, edit),
                Some(_) => return,
                None if done => self.jobs.mark_reviewed(id),
                None => {}
            }
        }
        if let Some(next) = self.jobs.neighbour(id, 1) {
            self.open_job(next);
        }
    }

    fn apply(&mut self, id: u64, edit: crate::jobs::Edit) {
        if let Side::Job(editor) = &mut self.side {
            editor.player.stop();
        }
        let cache = self.platform.cache_dir();
        let exact = self.settings.precise_cut;
        self.jobs.apply(id, edit, self.ffmpeg.clone(), cache, exact);
    }

    /// Le bouton qui enregistre coupe et métadonnées, en bas du panneau
    /// (toujours visible).
    fn save_bar(&mut self, ui: &mut egui::Ui) {
        let Side::Job(editor) = &mut self.side else { return };
        let Some(job) = self.jobs.get(editor.job) else { return };
        let edit = editor.edit(job);
        let ready = job.state == State::Done && !job.editing;
        let has_next = self.jobs.neighbour(job.id, 1).is_some();
        let validate = job.to_validate();
        let (mut save, mut next) = (false, false);
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let label = if validate { tr!("Validate", "Valider") } else { tr!("Save", "Enregistrer") };
            let button = egui::Button::new(RichText::new(label).strong()).min_size(vec2(120.0, 34.0));
            let hint = tr!(
                "Saves the changes and puts the file in its folder",
                "Enregistre les modifications et range le fichier dans son dossier"
            );
            let button = ui.add_enabled(ready && (validate || edit.is_some()), button);
            save = if validate { button.on_hover_text(hint) } else { button }.clicked();
            if has_next {
                let label = if validate {
                    tr!("Validate and next ▶", "Valider et suivant ▶")
                } else if edit.is_some() {
                    tr!("Save and next ▶", "Enregistrer et suivant ▶")
                } else {
                    tr!("Next ▶", "Suivant ▶")
                };
                let enabled = if validate { ready } else { edit.is_none() || ready };
                let button = egui::Button::new(RichText::new(label).strong()).min_size(vec2(120.0, 34.0));
                next = ui.add_enabled(enabled, button).on_hover_text(tr!("Ctrl+Enter", "Ctrl+Entrée")).clicked();
            }
            if job.editing {
                ui.spinner();
            }
        });
        if job.state != State::Done && edit.is_some() {
            ui.weak(tr!("Saved once downloaded.", "À enregistrer une fois le fichier téléchargé."));
        }
        if validate {
            ui.weak(trf!(
                "Not filed yet: “Validate” puts it in {}.",
                "Pas encore rangé : « Valider » le met dans {}.",
                crate::folders::short(&job.dest_dir, self.platform.storage_root().as_ref())
            ));
        }
        if let Some(e) = &job.edit_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        ui.add_space(4.0);
        let id = job.id;
        let unchanged_edit = unchanged(job);
        if next {
            self.save_and_next();
        } else if save {
            match (validate, edit) {
                (true, edit) => self.apply(id, crate::jobs::Edit { save: true, ..edit.unwrap_or(unchanged_edit) }),
                (false, Some(edit)) => self.apply(id, edit),
                (false, None) => {}
            }
        }
    }

    /// Le panneau de côté : son contenu défile, le bouton d'enregistrement
    /// reste en bas.
    fn side_panel(&mut self, ui: &mut egui::Ui) {
        if matches!(self.side, Side::Job(_)) {
            egui::Panel::bottom("save").show(ui, |ui| self.save_bar(ui));
        }
        // Barre de défilement à part, pas par-dessus le contenu : elle
        // cachait le bout de la barre de coupe.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(6.0);
            self.side_ui(ui);
        });
    }

    fn job_action(&mut self, action: JobAction) {
        match action {
            JobAction::Remove(id) => {
                self.jobs.remove(id);
                if matches!(&self.side, Side::Job(e) if e.job == id) {
                    self.side = Side::None;
                }
            }
            JobAction::Cancel(id) => self.jobs.cancel(id),
            JobAction::Retry(id) => self.jobs.retry(id),
            JobAction::Open(target) => self.platform.open(&target),
            JobAction::Show(id) => self.open_job(id),
        }
    }

    fn downloads_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(tr!("Downloads", "Téléchargements"));
            let to_check = self.jobs.list.iter().filter(|j| j.needs_review()).count();
            if to_check > 0
                && ui
                    .button(trf!("⚠ Check ({})", "⚠ Vérifier ({})", to_check))
                    .on_hover_text(tr!(
                        "Open the songs that were not recognized for sure, one after the other",
                        "Ouvrir l'un après l'autre les morceaux pas reconnus avec certitude"
                    ))
                    .clicked()
                && let Some(id) = self.jobs.next_to_review(None)
            {
                self.open_job(id);
            }
            let to_validate: Vec<Job> =
                self.jobs.list.iter().filter(|j| j.to_validate() && !j.editing).cloned().collect();
            if !to_validate.is_empty()
                && ui
                    .button(trf!("Validate all ({})", "Tout valider ({})", to_validate.len()))
                    .on_hover_text(tr!(
                        "Puts the downloaded files in their folders, as they are",
                        "Range les fichiers téléchargés dans leurs dossiers, tels quels"
                    ))
                    .clicked()
            {
                for job in &to_validate {
                    self.apply(job.id, crate::jobs::Edit { save: true, ..unchanged(job) });
                }
            }
            if self.jobs.list.iter().any(|j| (j.state == State::Done && j.saved) || j.state == State::Cancelled)
                && ui.small_button(tr!("Clear finished", "Retirer les terminés")).clicked()
            {
                self.jobs.clear_finished();
                if let Side::Job(e) = &self.side
                    && self.jobs.get(e.job).is_none()
                {
                    self.side = Side::None;
                }
            }
        });
        if self.jobs.list.is_empty() {
            ui.weak(tr!("Nothing yet.", "Rien pour l'instant."));
            return;
        }
        let shown = match &self.side {
            Side::Job(e) => Some(e.job),
            _ => None,
        };
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("jobs").auto_shrink([false, false]).show(ui, |ui| {
            let can_open_folder = self.platform.can_open_folder();
            for job in &self.jobs.list {
                // Toute la ligne s'ouvre d'un clic ; ses boutons restent à part.
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), egui::Sense::click());
                let selected = shown == Some(job.id);
                let visuals = ui.style().interact_selectable(&resp, selected);
                if selected || resp.hovered() {
                    ui.painter().rect_filled(rect, 4.0, visuals.weak_bg_fill);
                }
                let mut row = ui.new_child(
                    egui::UiBuilder::new().max_rect(rect.shrink(3.0)).layout(Layout::left_to_right(Align::Center)),
                );
                if let Some(url) = &job.video.thumbnail {
                    row.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(64.0, 36.0)).corner_radius(3.0));
                }
                row.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let remove_hint = if job.to_validate() {
                        tr!("Delete this download (not filed yet)", "Supprimer ce téléchargement (pas encore rangé)")
                    } else {
                        tr!("Remove from the list (the file stays)", "Retirer de la liste (le fichier reste)")
                    };
                    if job.state.is_finished()
                        && !job.editing
                        && ui.small_button("✕").on_hover_text(remove_hint).clicked()
                    {
                        action = Some(JobAction::Remove(job.id));
                    }
                    if let Some(a) = job_buttons(ui, job, can_open_folder) {
                        action = Some(a);
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let name = match (&job.tags, job.kind) {
                            (Some(t), Kind::Mp3) => t.file_stem(),
                            _ => job.video.title.clone(),
                        };
                        ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                        ui.horizontal(|ui| {
                            let cut = job.cut.map(|(a, b)| format!(" · ✂ {}–{}", time::format(a), time::format(b)));
                            ui.weak(format!("{}{}", kind_label(job.kind), cut.unwrap_or_default()));
                            job_status(ui, job);
                            if job.to_validate() {
                                ui.colored_label(ui.visuals().hyperlink_color, tr!("to validate", "à valider"))
                                    .on_hover_text(tr!(
                                        "Downloaded, not filed yet: open it, then “Validate”",
                                        "Téléchargé, pas encore rangé : ouvrez-le, puis « Valider »"
                                    ));
                            }
                            if job.needs_review() {
                                ui.colored_label(Color32::from_rgb(220, 150, 40), tr!("⚠ to check", "⚠ à vérifier"))
                                    .on_hover_text(tr!(
                                        "Song not recognized for sure: check the metadata",
                                        "Morceau pas reconnu avec certitude : vérifiez les métadonnées"
                                    ));
                            }
                        });
                    });
                });
                if selected && std::mem::take(&mut self.scroll_to_job) {
                    resp.scroll_to_me(Some(Align::Center));
                }
                if resp.clicked() && action.is_none() {
                    action = Some(JobAction::Show(job.id));
                }
                ui.add_space(2.0);
            }
        });
        if let Some(a) = action {
            self.job_action(a);
        }
    }

    /// Réponse du sélecteur de dossier du système (téléphone).
    fn poll_folder(&mut self) {
        let Some(for_videos) = self.folder_request else { return };
        let Some(answer) = self.platform.picked_folder() else { return };
        self.folder_request = None;
        match answer {
            Ok(dir) => {
                let ext = if for_videos { "mp4" } else { "mp3" };
                match crate::folders::check_writable(&dir, ext) {
                    Ok(()) => {
                        if for_videos {
                            self.settings.video_dir = dir;
                        } else {
                            self.settings.music_dir = dir;
                        }
                        self.folder_error = None;
                        self.save_settings();
                    }
                    Err(e) => {
                        self.folder_error = Some(trf!(
                            "The app may not write there ({}). Choose Music, Download, Movies… or one of their sub-folders.",
                            "L'appli n'a pas le droit d'écrire là ({}). Choisissez Music, Download, Movies… ou l'un de leurs sous-dossiers.",
                            e
                        ))
                    }
                }
            }
            Err(e) if e.is_empty() => {}
            Err(e) => self.folder_error = Some(e),
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = true;
        let before = self.settings.clone();
        // Sur le téléphone, un cadre à la largeur de l'écran étroit ; sur
        // l'ordinateur, une fenêtre à part.
        let width = (ctx.content_rect().width() - 16.0).min(460.0);
        let top = egui::pos2(ctx.content_rect().center().x, 70.0);
        Dialog::new(tr!("Settings", "Réglages"))
            // Même fenêtre (même place) quelle que soit la langue du titre.
            .id(egui::Id::unique("settings-window"))
            .open(&mut open)
            .default_size([480.0, 560.0])
            .embedded(move |w| {
                w.default_width(width)
                    .max_width(width)
                    // Sous la barre d'état et la barre de recherche du téléphone.
                    .pivot(egui::Align2::CENTER_TOP)
                    .default_pos(top)
            })
            .show(ctx, |ui| self.settings_ui(ui));
        if self.settings != before {
            self.save_settings();
        }
        self.show_settings = open;
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let folders =
            [(tr!("MP3 folder", "Dossier des MP3"), true), (tr!("Video folder", "Dossier des vidéos"), false)];
        for (label, mp3) in folders {
            ui.strong(label);
            ui.horizontal_wrapped(|ui| {
                let dir = if mp3 { &mut self.settings.music_dir } else { &mut self.settings.video_dir };
                match self.platform.can_pick_folder() {
                    // Téléphone : choisi avec le sélecteur d'Android, pas tapé.
                    false => {
                        ui.label(crate::folders::short(dir, self.platform.storage_root().as_ref()));
                        let waiting = self.folder_request == Some(!mp3);
                        if ui.add_enabled(!waiting, egui::Button::new(tr!("Choose…", "Choisir…"))).clicked()
                            && self.platform.request_folder()
                        {
                            self.folder_request = Some(!mp3);
                            self.folder_error = None;
                        }
                    }
                    // Ordinateur : tapé, ou choisi avec le sélecteur du système.
                    _ => {
                        let mut text = dir.display().to_string();
                        let width = (ui.available_width() - 40.0).max(120.0);
                        if text::field(ui, ("dir", mp3), &mut text, label, "", width).changed {
                            *dir = text.into();
                        }
                        if self.platform.can_pick_folder()
                            && ui.button("…").on_hover_text(tr!("Choose…", "Choisir…")).clicked()
                            && let Some(d) = self.platform.pick_folder(dir)
                        {
                            *dir = d;
                        }
                    }
                }
            });
            ui.add_space(4.0);
        }
        if let Some(e) = &self.folder_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Video quality", "Qualité vidéo"));
            height_combo(ui, "set-height", &mut self.settings.video_height);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Simultaneous downloads", "Téléchargements simultanés"));
            ui.add(egui::Slider::new(&mut self.settings.parallel, 1..=4));
        });
        ui.add_space(4.0);
        ui.checkbox(
            &mut self.settings.precise_cut,
            tr!("Exact video cuts (re-encodes: slower)", "Coupes de vidéo exactes (réencodage : plus lent)"),
        );
        ui.checkbox(
            &mut self.settings.auto_metadata,
            tr!(
                "Quick MP3 downloads (playlists…): Deezer metadata of the most likely song",
                "MP3 rapides (playlists…) : métadonnées Deezer du morceau le plus probable"
            ),
        );
        ui.checkbox(
            &mut self.settings.auto_save,
            tr!(
                "File downloads right away, without validating them",
                "Ranger les téléchargements tout de suite, sans les valider"
            ),
        );
        // Le yt-dlp embarqué (téléphone) a déjà son solveur.
        let own_engine = self.engine().is_some_and(|e| e.updatable);
        if !own_engine {
            ui.checkbox(
                &mut self.settings.remote_components,
                tr!(
                    "Let yt-dlp fetch its YouTube challenge solver from GitHub (if it is not installed)",
                    "Laisser yt-dlp récupérer sur GitHub son solveur des défis de YouTube (s'il n'est pas installé)"
                ),
            )
            .on_hover_text(tr!(
                "YouTube hides some streams behind JavaScript challenges. yt-dlp solves them with a script (yt-dlp-ejs) and a JavaScript runtime (deno, node…). Without them, some formats may be missing.",
                "YouTube cache certains flux derrière des défis en JavaScript. yt-dlp les résout avec un script (yt-dlp-ejs) et un moteur JavaScript (deno, node…). Sans eux, certains formats peuvent manquer."
            ));
        }
        ui.separator();
        match &self.engine {
            Ok(e) if e.updatable => {
                ui.weak(trf!("yt-dlp {} (built in)", "yt-dlp {} (embarqué)", self.version));
            }
            Ok(e) => {
                ui.weak(format!("yt-dlp {} — {}", self.version, e.program.display()));
                let js = if e.js_runtimes.is_empty() { "deno".to_string() } else { e.js_runtimes.join(", ") };
                ui.weak(trf!("JavaScript: {}", "JavaScript : {}", js));
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
        self.update_ui(ui, false);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(tr!("Language", "Langue"));
            for lang in i18n::Lang::ALL {
                if ui.selectable_label(i18n::current() == lang, lang.native_name()).clicked() {
                    i18n::choose(lang, self.platform.lang_file().as_deref());
                }
            }
        });
    }
}

enum JobAction {
    Remove(u64),
    Cancel(u64),
    Retry(u64),
    Open(String),
    Show(u64),
}

/// ◀ n / N ▶, et le prochain morceau à vérifier.
fn navigation(ui: &mut egui::Ui, jobs: &Jobs, id: u64) -> Option<JobAction> {
    let mut action = None;
    let n = jobs.list.len();
    let pos = jobs.list.iter().position(|j| j.id == id).map_or(0, |i| i + 1);
    ui.horizontal(|ui| {
        let (prev, next) = (jobs.neighbour(id, -1), jobs.neighbour(id, 1));
        if ui
            .add_enabled(prev.is_some(), egui::Button::new("◀"))
            .on_hover_text(tr!("Previous (Page Up)", "Précédent (Page préc.)"))
            .clicked()
        {
            action = prev.map(JobAction::Show);
        }
        ui.label(format!("{pos} / {n}"));
        if ui
            .add_enabled(next.is_some(), egui::Button::new("▶"))
            .on_hover_text(tr!("Next (Page Down)", "Suivant (Page suiv.)"))
            .clicked()
        {
            action = next.map(JobAction::Show);
        }
        let to_check = jobs.list.iter().filter(|j| j.needs_review() && j.id != id).count();
        if to_check > 0 && ui.button(trf!("⚠ Next to check ({})", "⚠ Suivant à vérifier ({})", to_check)).clicked()
        {
            action = jobs.next_to_review(Some(id)).map(JobAction::Show);
        }
    });
    action
}

/// Annuler, réessayer, ouvrir le fichier ou son dossier.
fn job_buttons(ui: &mut egui::Ui, job: &Job, can_open_folder: bool) -> Option<JobAction> {
    let mut action = None;
    match &job.state {
        State::Done => {
            // Pas encore rangé : sur le téléphone, le dossier de travail est
            // privé, les autres applis ne peuvent pas l'ouvrir.
            if let Some(file) = job.file.as_ref().filter(|_| job.saved || can_open_folder) {
                if ui.small_button(tr!("Open", "Ouvrir")).clicked() {
                    action = Some(JobAction::Open(file.display().to_string()));
                }
                if let Some(dir) = file.parent().filter(|_| can_open_folder)
                    && ui.small_button(tr!("Folder", "Dossier")).clicked()
                {
                    action = Some(JobAction::Open(dir.display().to_string()));
                }
            }
        }
        State::Failed(_) | State::Cancelled => {
            if ui.small_button(tr!("Retry", "Réessayer")).clicked() {
                action = Some(JobAction::Retry(job.id));
            }
        }
        _ => {
            if ui.small_button(tr!("Cancel", "Annuler")).clicked() {
                action = Some(JobAction::Cancel(job.id));
            }
        }
    }
    action
}

fn kind_label(kind: Kind) -> String {
    match kind {
        Kind::Mp3 => "MP3".to_string(),
        Kind::Video { max_height } => format!("{} {}", tr!("Video", "Vidéo"), settings::height_label(max_height)),
    }
}

fn height_combo(ui: &mut egui::Ui, id: &str, height: &mut Option<u32>) {
    egui::ComboBox::from_id_salt(id).selected_text(settings::height_label(*height)).show_ui(ui, |ui| {
        for h in settings::HEIGHTS {
            ui.selectable_value(height, h, settings::height_label(h));
        }
    });
}

/// Miniature, titre, chaîne, durée.
fn video_header(ui: &mut egui::Ui, video: &Video, max_width: f32, platform: &dyn Platform) {
    if let Some(url) = &video.thumbnail {
        let w = ui.available_width().min(max_width);
        ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(w, w * 9.0 / 16.0)).corner_radius(6.0));
    }
    ui.add(egui::Label::new(RichText::new(&video.title).strong().size(16.0)).wrap());
    ui.horizontal_wrapped(|ui| {
        if let Some(c) = &video.channel {
            ui.label(c);
        }
        if let Some(d) = video.duration {
            ui.weak(time::format(d));
        }
        if ui.small_button("↗").on_hover_text(tr!("Open on YouTube", "Ouvrir sur YouTube")).clicked() {
            platform.open(&video.url);
        }
    });
}

/// Ajoute des polices de secours, après celles d'egui.
fn add_fonts(ctx: &egui::Context, fonts: Vec<(String, Vec<u8>)>) {
    if fonts.is_empty() {
        return;
    }
    let mut defs = egui::FontDefinitions::default();
    for (name, bytes) in fonts {
        defs.font_data.insert(name.clone(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            defs.families.entry(family).or_default().push(name.clone());
        }
    }
    ctx.set_fonts(defs);
}

/// Efface les fichiers entiers mis de côté qu'aucun téléchargement n'utilise
/// plus.
fn clean_originals(dir: &std::path::Path, jobs: &[Job]) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !jobs.iter().any(|j| j.original.as_deref() == Some(path.as_path())) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Une modification qui ne change rien (pour seulement valider).
fn unchanged(job: &Job) -> crate::jobs::Edit {
    crate::jobs::Edit { cut: job.cut, fades: job.fades, ..Default::default() }
}

fn job_status(ui: &mut egui::Ui, job: &Job) {
    match &job.state {
        State::Waiting => {
            ui.weak(tr!("waiting", "en attente"));
        }
        State::Matching => {
            ui.spinner();
            ui.weak(tr!("looking for the song…", "recherche du morceau…"));
        }
        State::Starting => {
            ui.spinner();
            ui.weak(tr!("starting…", "démarrage…"));
        }
        State::Downloading { stream, fraction, speed, eta } => {
            let mut text = String::new();
            if *stream > 1 {
                text.push_str(&trf!("stream {} · ", "flux {} · ", stream));
            }
            if let Some(s) = speed {
                text.push_str(&speed_text(*s));
            }
            if let Some(e) = eta {
                text.push_str(&format!(" · {}", time::format(*e)));
            }
            match fraction {
                Some(f) => {
                    ui.add(egui::ProgressBar::new(*f).desired_width(160.0).show_percentage());
                }
                None => {
                    ui.spinner();
                }
            }
            ui.weak(text);
        }
        State::Converting => {
            ui.spinner();
            ui.weak(match job.kind {
                Kind::Mp3 => tr!("converting to MP3…", "conversion en MP3…"),
                Kind::Video { .. } => tr!("assembling…", "assemblage…"),
            });
        }
        State::Tagging => {
            ui.spinner();
            ui.weak(tr!("writing the tags…", "écriture des étiquettes…"));
        }
        State::Done => {
            ui.colored_label(Color32::from_rgb(60, 170, 90), "✔");
            if job.editing {
                ui.spinner();
            }
        }
        State::Failed(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e).on_hover_text(e);
        }
        State::Cancelled => {
            ui.weak(tr!("cancelled", "annulé"));
        }
    }
}

enum RowAction {
    None,
    Open,
    Mp3,
    Video,
}

fn video_row(ui: &mut egui::Ui, video: &Video, selected: bool, checked: &mut bool) -> RowAction {
    let mut action = RowAction::None;
    // Écran étroit (téléphone) : miniature plus petite, boutons sous le titre.
    let compact = ui.available_width() < 560.0;
    let thumb = if compact { vec2(128.0, 72.0) } else { THUMB };
    let height = thumb.y + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
    let visuals = ui.style().interact_selectable(&resp, selected);
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, visuals.weak_bg_fill);
    }
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(Layout::left_to_right(Align::Center)));
    child.checkbox(checked, "");
    if let Some(url) = &video.thumbnail {
        let image = child.add(egui::Image::new(url.as_str()).fit_to_exact_size(thumb).corner_radius(4.0));
        // La durée sur la miniature, comme sur YouTube.
        let text = if video.live { Some("LIVE".to_string()) } else { video.duration.map(time::format) };
        if let Some(text) = text {
            let font = egui::FontId::proportional(12.0);
            let galley = child.painter().layout_no_wrap(text, font, Color32::WHITE);
            let pos = image.rect.right_bottom() - galley.size() - vec2(6.0, 4.0);
            let bg = egui::Rect::from_min_size(pos - vec2(3.0, 1.0), galley.size() + vec2(6.0, 2.0));
            child.painter().rect_filled(bg, 3.0, Color32::from_black_alpha(190));
            child.painter().galley(pos, galley, Color32::WHITE);
        }
    }
    child.add_space(6.0);
    let mut buttons = |ui: &mut egui::Ui| {
        let video_hint = tr!("Choose the quality and download", "Choisir la qualité et télécharger");
        let mp3_hint =
            tr!("Download the sound now, with metadata", "Télécharger le son tout de suite, avec ses métadonnées");
        if ui.button("MP3").on_hover_text(mp3_hint).clicked() {
            action = RowAction::Mp3;
        }
        if ui.button(tr!("Video", "Vidéo")).on_hover_text(video_hint).clicked() {
            action = RowAction::Video;
        }
    };
    let text_width = if compact { child.available_width() } else { (child.available_width() - 120.0).max(60.0) };
    child.allocate_ui(vec2(text_width, thumb.y), |ui| {
        ui.vertical(|ui| {
            if compact {
                // Le titre sur deux lignes au plus, puis la chaîne et les boutons.
                ui.spacing_mut().item_spacing.y = 2.0;
                let title = egui::Label::new(RichText::new(&video.title).strong()).wrap_mode(egui::TextWrapMode::Wrap);
                ui.allocate_ui(vec2(ui.available_width(), 34.0), |ui| ui.add(title));
                let mut meta = video.channel.clone().unwrap_or_default();
                if let Some(v) = video.views {
                    meta = if meta.is_empty() { views_text(v) } else { format!("{meta} · {}", views_text(v)) };
                }
                ui.add(egui::Label::new(RichText::new(meta).weak().small()).truncate());
                ui.horizontal(|ui| buttons(ui));
            } else {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(&video.title).strong()).truncate());
                if let Some(c) = &video.channel {
                    ui.add(egui::Label::new(c).truncate());
                }
                if let Some(v) = video.views {
                    ui.weak(views_text(v));
                }
            }
        });
    });
    if !compact {
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.horizontal(|ui| buttons(ui));
        });
    }
    if resp.clicked() && matches!(action, RowAction::None) {
        action = RowAction::Open;
    }
    action
}

/// « 1,2 M vues ».
fn views_text(n: u64) -> String {
    let (value, unit) = match n {
        n if n >= 1_000_000_000 => (n as f64 / 1e9, tr!("B", "Md")),
        n if n >= 1_000_000 => (n as f64 / 1e6, "M"),
        n if n >= 1_000 => (n as f64 / 1e3, "k"),
        n => return trf!("{} views", "{} vues", n),
    };
    let number = if value < 10.0 { format!("{value:.1}") } else { format!("{value:.0}") };
    let number = if i18n::is_fr() { number.replace('.', ",") } else { number };
    trf!("{} {} views", "{} {} vues", number, unit)
}

fn missing_engine(ui: &mut egui::Ui, error: &str) {
    ui.add_space(20.0);
    ui.heading(tr!("yt-dlp is needed", "yt-dlp est nécessaire"));
    ui.label(tr!(
        "Glaneur downloads with yt-dlp (and ffmpeg). Install them, then restart Glaneur:",
        "Glaneur télécharge avec yt-dlp (et ffmpeg). Installez-les, puis relancez Glaneur :"
    ));
    for line in [
        "Fedora : sudo dnf install yt-dlp ffmpeg",
        "Arch : sudo pacman -S yt-dlp ffmpeg deno",
        "Debian/Ubuntu : sudo apt install pipx ffmpeg && pipx install 'yt-dlp[default]'",
    ] {
        ui.code(line);
    }
    ui.weak(error);
}
