//! L'écran : barre de recherche, liste des vidéos (recherche ou playlist),
//! fiche de la vidéo choisie (format, coupe, métadonnées), téléchargements.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, channel};

use egui::{Align, Color32, Key, Layout, RichText, vec2};
use glaneur_core::input::{self, Input};
use glaneur_core::video::Resolved;
use glaneur_core::ytdlp::{Engine, Kind};
use glaneur_core::{Details, Playlist, Video, time};

use crate::crop::{Crop, LISTEN_SECS, Listen};
use crate::i18n::{self, Lang};
use crate::jobs::{Jobs, MetaPlan, State, speed_text};
use crate::meta::MetaEditor;
use crate::platform::{Platform, Playback};
use crate::settings::{self, Settings};
use crate::{tr, trf};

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

/// La vidéo ouverte dans la fiche.
struct Selected {
    video: Video,
    details: Option<Details>,
    details_error: Option<String>,
    mp3: bool,
    height: Option<u32>,
    crop: Crop,
    meta: MetaEditor,
}

/// Modifier les étiquettes d'un MP3 déjà téléchargé.
struct Retag {
    job: u64,
    meta: MetaEditor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    List,
    Details,
    Downloads,
}

pub struct App {
    platform: Box<dyn Platform>,
    settings: Settings,
    engine: Result<Engine, String>,
    yt_dlp_version: Option<Receiver<String>>,
    version: String,
    query: String,
    loading: Option<Receiver<Result<Loaded, String>>>,
    error: Option<String>,
    list: List,
    /// Playlist du lien collé (`watch?v=…&list=…`).
    playlist_hint: Option<String>,
    checked: HashSet<String>,
    selected: Option<Selected>,
    details_cache: HashMap<String, Details>,
    details_rx: Option<(String, Receiver<Result<Details, String>>)>,
    jobs: Jobs,
    retag: Option<Retag>,
    tab: Tab,
    show_settings: bool,
    playback: Option<Box<dyn Playback>>,
    ctx: egui::Context,
}

impl App {
    pub fn new(ctx: &egui::Context, platform: Box<dyn Platform>) -> App {
        egui_extras::install_image_loaders(ctx);
        let defaults = Settings {
            music_dir: platform.default_music_dir(),
            video_dir: platform.default_video_dir(),
            ..Default::default()
        };
        let settings = Settings::load(platform.settings_file().as_deref(), defaults);
        let mut app = App {
            engine: platform.engine(),
            platform,
            settings,
            yt_dlp_version: None,
            version: String::new(),
            query: String::new(),
            loading: None,
            error: None,
            list: List::Empty,
            playlist_hint: None,
            checked: HashSet::new(),
            selected: None,
            details_cache: HashMap::new(),
            details_rx: None,
            jobs: Jobs::default(),
            retag: None,
            tab: Tab::List,
            show_settings: false,
            playback: None,
            ctx: ctx.clone(),
        };
        app.apply_engine_settings();
        if let Ok(engine) = &app.engine {
            let (tx, rx) = channel();
            let engine = engine.clone();
            std::thread::spawn(move || {
                let _ = tx.send(engine.version().unwrap_or_default());
            });
            app.yt_dlp_version = Some(rx);
        }
        app
    }

    fn apply_engine_settings(&mut self) {
        if let Ok(engine) = &mut self.engine {
            engine.remote_components = self.settings.remote_components;
        }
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
            let result = match input {
                Input::Search(query) => {
                    engine.search(&query, count).map(|videos| Loaded::Search { query, videos, asked: count })
                }
                Input::Video { id, playlist } => engine.resolve(&input::video_url(&id)).map(|r| match r {
                    Resolved::Video(details) => Loaded::Video { details, playlist },
                    Resolved::Playlist(p) => Loaded::Playlist(p),
                }),
                Input::Playlist(id) => engine.resolve(&input::playlist_url(&id)).map(|r| match r {
                    Resolved::Video(details) => Loaded::Video { details, playlist: None },
                    Resolved::Playlist(p) => Loaded::Playlist(p),
                }),
                Input::Url(url) => engine.resolve(&url).map(|r| match r {
                    Resolved::Video(details) => Loaded::Video { details, playlist: None },
                    Resolved::Playlist(p) => Loaded::Playlist(p),
                }),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.loading = Some(rx);
        self.error = None;
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.yt_dlp_version
            && let Ok(v) = rx.try_recv()
        {
            self.version = v;
            self.yt_dlp_version = None;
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
                    self.select(video);
                }
            }
        }
        if let Some((id, rx)) = &self.details_rx
            && let Ok(result) = rx.try_recv()
        {
            let id = id.clone();
            self.details_rx = None;
            match result {
                Ok(d) => {
                    self.details_cache.insert(id.clone(), d.clone());
                    if let Some(sel) = self.selected.as_mut().filter(|s| s.video.id == id) {
                        sel.set_details(d);
                    }
                }
                Err(e) => {
                    if let Some(sel) = self.selected.as_mut().filter(|s| s.video.id == id) {
                        sel.details_error = Some(e);
                    }
                }
            }
        }
        if let Some(p) = &mut self.playback
            && !p.is_playing()
        {
            self.playback = None;
        }
        let engine = self.engine.as_ref().ok();
        self.jobs.poll(engine, &self.settings, &self.ctx);
        if self.jobs.active() > 0 {
            self.ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// Ouvre la fiche d'une vidéo (et cherche ses détails et ses métadonnées).
    fn select(&mut self, video: Video) {
        if self.selected.as_ref().is_some_and(|s| s.video.id == video.id) {
            self.tab = Tab::Details;
            return;
        }
        self.stop_playback();
        let mut sel = Selected {
            crop: Crop::new(video.duration.unwrap_or(0.0)),
            meta: MetaEditor::new(&self.ctx, &video, None, None, None),
            mp3: self.settings.prefer_mp3,
            height: self.settings.video_height,
            details: None,
            details_error: None,
            video,
        };
        match self.details_cache.get(&sel.video.id) {
            Some(d) => sel.set_details(d.clone()),
            None => {
                if let Some(engine) = self.engine().cloned() {
                    let (tx, rx) = channel();
                    let url = sel.video.url.clone();
                    let ctx = self.ctx.clone();
                    std::thread::spawn(move || {
                        let result = engine.resolve(&url).and_then(|r| match r {
                            Resolved::Video(d) => Ok(*d),
                            Resolved::Playlist(_) => Err("playlist".to_string()),
                        });
                        let _ = tx.send(result);
                        ctx.request_repaint();
                    });
                    self.details_rx = Some((sel.video.id.clone(), rx));
                }
            }
        }
        self.selected = Some(sel);
        self.tab = Tab::Details;
    }

    fn stop_playback(&mut self) {
        if let Some(mut p) = self.playback.take() {
            p.stop();
        }
    }

    /// Ajoute des vidéos à la file, métadonnées automatiques pour les MP3.
    fn enqueue_quick(&mut self, videos: Vec<Video>, mp3: bool) {
        for video in videos {
            let (kind, meta) = if mp3 {
                (Kind::Mp3, if self.settings.auto_metadata { MetaPlan::Auto } else { MetaPlan::FromVideo })
            } else {
                (Kind::Video { max_height: self.settings.video_height }, MetaPlan::FromVideo)
            };
            self.jobs.add(video, kind, None, meta);
        }
    }

    // --- Dessin ------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.poll();
        let narrow = ui.available_width() < NARROW;
        if ui.input(|i| i.key_pressed(Key::Escape)) && self.retag.is_none() && !self.show_settings {
            self.stop_playback();
        }
        self.settings_window(ui.ctx());
        self.retag_window(ui.ctx());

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
                Tab::Details => egui::ScrollArea::vertical().show(ui, |ui| self.details_ui(ui)).inner,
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
        if self.selected.is_some() {
            egui::Panel::right("details").resizable(true).default_size(460.0).min_size(340.0).show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(6.0);
                    self.details_ui(ui);
                });
            });
        }
        egui::CentralPanel::default().show(ui, |ui| self.list_ui(ui));
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        ui.horizontal(|ui| {
            let right = if narrow { 84.0 } else { 260.0 };
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(tr!(
                        "Search YouTube, or paste a link (video, playlist)",
                        "Chercher sur YouTube, ou coller un lien (vidéo, playlist)"
                    ))
                    .desired_width((ui.available_width() - right).max(120.0)),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let can = self.engine.is_ok() && self.loading.is_none();
            if (ui.add_enabled(can, egui::Button::new(tr!("Search", "Chercher"))).clicked() || enter) && can {
                self.submit();
            }
            if self.loading.is_some() {
                ui.spinner();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let current = i18n::current();
                if ui
                    .small_button(current.other().code().to_uppercase())
                    .on_hover_text(current.other().native_name())
                    .clicked()
                {
                    i18n::choose(current.other(), self.platform.lang_file().as_deref());
                }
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
                (Tab::Details, tr!("Video", "Vidéo").to_string()),
                (Tab::Downloads, downloads),
            ];
            for (tab, label) in tabs {
                if tab == Tab::Details && self.selected.is_none() {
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
        self.batch_bar(ui, &videos);
        ui.separator();

        let mut open = None;
        let mut quick = None;
        let mut load_more = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for video in &videos {
                let selected = self.selected.as_ref().is_some_and(|s| s.video.id == video.id);
                let mut checked = self.checked.contains(&video.id);
                match video_row(ui, video, selected, &mut checked) {
                    RowAction::Open => open = Some(video.clone()),
                    RowAction::Mp3 => quick = Some((video.clone(), true)),
                    RowAction::Video => quick = Some((video.clone(), false)),
                    RowAction::None => {}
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
        if let Some(v) = open {
            self.select(v);
        }
        if let Some((v, mp3)) = quick {
            self.enqueue_quick(vec![v], mp3);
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
            if ui
                .button(trf!("⬇ {} MP3", "⬇ {} MP3", n))
                .on_hover_text(tr!(
                    "Sound only, with the metadata of the most likely song",
                    "Son seul, avec les métadonnées du morceau le plus probable"
                ))
                .clicked()
            {
                self.enqueue_quick(chosen.clone(), true);
            }
            if ui.button(trf!("⬇ {} videos", "⬇ {} vidéos", n)).clicked() {
                self.enqueue_quick(chosen, false);
            }
        });
    }

    fn details_ui(&mut self, ui: &mut egui::Ui) {
        let can_play = self.platform.can_play();
        let playing = self.playback.is_some();
        let Some(sel) = &mut self.selected else {
            ui.weak(tr!("Choose a video in the list.", "Choisissez une vidéo dans la liste."));
            return;
        };
        let mut close = false;
        ui.horizontal(|ui| {
            ui.heading(tr!("Download", "Télécharger"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("✕").on_hover_text(tr!("Close", "Fermer")).clicked() {
                    close = true;
                }
            });
        });
        let width = ui.available_width();
        if let Some(url) = &sel.video.thumbnail {
            let w = width.min(360.0);
            ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(w, w * 9.0 / 16.0)).corner_radius(6.0));
        }
        ui.add(egui::Label::new(RichText::new(&sel.video.title).strong().size(16.0)).wrap());
        ui.horizontal_wrapped(|ui| {
            if let Some(c) = &sel.video.channel {
                ui.label(c);
            }
            if let Some(d) = sel.video.duration {
                ui.weak(time::format(d));
            }
            if ui.small_button("↗").on_hover_text(tr!("Open on YouTube", "Ouvrir sur YouTube")).clicked() {
                self.platform.open(&sel.video.url);
            }
        });
        if sel.details.is_none() && sel.details_error.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(tr!("Chapters and streams…", "Chapitres et flux…"));
            });
        }
        if let Some(c) = sel.meta.recognized() {
            ui.colored_label(
                Color32::from_rgb(60, 170, 90),
                trf!("♫ Recognized: {} — {}", "♫ Reconnue : {} — {}", c.track.artist.name, c.track.title),
            );
        }
        ui.add_space(6.0);

        // Format.
        ui.horizontal(|ui| {
            ui.selectable_value(&mut sel.mp3, true, tr!("♫ MP3 (sound only)", "♫ MP3 (son seul)"));
            ui.selectable_value(&mut sel.mp3, false, tr!("🎞 Video", "🎞 Vidéo"));
            if !sel.mp3 {
                egui::ComboBox::from_id_salt("height").selected_text(settings::height_label(sel.height)).show_ui(
                    ui,
                    |ui| {
                        for h in settings::HEIGHTS {
                            ui.selectable_value(&mut sel.height, h, settings::height_label(h));
                        }
                    },
                );
            }
        });
        if sel.mp3 {
            ui.weak(tr!(
                "Only the audio stream is downloaded: much less data.",
                "Seul le flux audio est téléchargé : bien moins de données."
            ));
        }
        ui.add_space(6.0);

        // Coupe.
        let (heatmap, chapters, audio) = match &sel.details {
            Some(d) => (d.heatmap.as_slice(), d.chapters.as_slice(), d.audio_url.clone()),
            None => (&[][..], &[][..], None),
        };
        let listen = sel.crop.ui(ui, heatmap, chapters, can_play && audio.is_some(), playing);
        let range = sel.crop.range();
        ui.add_space(8.0);

        // Métadonnées (MP3).
        if sel.mp3 {
            egui::CollapsingHeader::new(RichText::new(tr!("Metadata", "Métadonnées")).strong())
                .default_open(true)
                .show(ui, |ui| sel.meta.ui(ui));
        }
        ui.add_space(8.0);

        let label = if sel.mp3 {
            tr!("⬇ Download the MP3", "⬇ Télécharger le MP3")
        } else {
            tr!("⬇ Download the video", "⬇ Télécharger la vidéo")
        };
        let button =
            egui::Button::new(RichText::new(label).strong()).min_size(vec2(ui.available_width().min(320.0), 36.0));
        let download = ui.add_enabled(self.engine.is_ok(), button).clicked();
        let dir = if sel.mp3 { &self.settings.music_dir } else { &self.settings.video_dir };
        ui.weak(trf!("Into {}", "Dans {}", dir.display()));

        if download {
            let (kind, meta) = if sel.mp3 {
                (Kind::Mp3, MetaPlan::Fixed(Box::new(sel.meta.tags.clone())))
            } else {
                (Kind::Video { max_height: sel.height }, MetaPlan::FromVideo)
            };
            self.jobs.add(sel.video.clone(), kind, range, meta);
            if let Some(j) = self.jobs.list.last_mut() {
                j.candidates = Some(sel.meta.candidates.clone());
            }
        }
        match listen {
            Some(Listen::From(t)) => {
                self.stop_playback();
                if let Some(url) = audio {
                    self.playback = self.platform.play(&url, t, LISTEN_SECS);
                }
            }
            Some(Listen::Stop) => self.stop_playback(),
            None => {}
        }
        if close {
            self.stop_playback();
            self.selected = None;
            self.tab = Tab::List;
        }
    }

    fn downloads_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(tr!("Downloads", "Téléchargements"));
            if self.jobs.list.iter().any(|j| j.state == State::Done || j.state == State::Cancelled)
                && ui.small_button(tr!("Clear finished", "Retirer les terminés")).clicked()
            {
                self.jobs.clear_finished();
            }
        });
        if self.jobs.list.is_empty() {
            ui.weak(tr!("Nothing yet.", "Rien pour l'instant."));
            return;
        }
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("jobs").auto_shrink([false, false]).show(ui, |ui| {
            for job in self.jobs.list.iter().rev() {
                ui.horizontal(|ui| {
                    if let Some(url) = &job.video.thumbnail {
                        ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(64.0, 36.0)).corner_radius(3.0));
                    }
                    ui.vertical(|ui| {
                        let name = match (&job.tags, job.kind) {
                            (Some(t), Kind::Mp3) => t.file_stem(),
                            _ => job.video.title.clone(),
                        };
                        let kind = match job.kind {
                            Kind::Mp3 => "MP3",
                            Kind::Video { .. } => tr!("Video", "Vidéo"),
                        };
                        let cut = job
                            .range
                            .map(|(a, b)| format!(" · {}–{}", time::format(a), time::format(b)))
                            .unwrap_or_default();
                        ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                        ui.horizontal(|ui| {
                            ui.weak(format!("{kind}{cut}"));
                            job_status(ui, job);
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if job.state.is_finished()
                            && ui
                                .small_button("✕")
                                .on_hover_text(tr!("Remove from the list", "Retirer de la liste"))
                                .clicked()
                        {
                            action = Some(JobAction::Remove(job.id));
                        }
                        match &job.state {
                            State::Done => {
                                if let Some(file) = &job.file {
                                    if ui.small_button(tr!("Open", "Ouvrir")).clicked() {
                                        action = Some(JobAction::Open(file.display().to_string()));
                                    }
                                    if let Some(dir) = file.parent()
                                        && ui.small_button(tr!("Folder", "Dossier")).clicked()
                                    {
                                        action = Some(JobAction::Open(dir.display().to_string()));
                                    }
                                }
                                if job.kind == Kind::Mp3 {
                                    let b = ui.add_enabled(
                                        !job.retagging,
                                        egui::Button::new(tr!("Metadata…", "Métadonnées…")).small(),
                                    );
                                    if b.clicked() {
                                        action = Some(JobAction::Retag(job.id));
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
                    });
                });
                ui.add_space(2.0);
            }
        });
        match action {
            Some(JobAction::Remove(id)) => self.jobs.remove(id),
            Some(JobAction::Cancel(id)) => self.jobs.cancel(id),
            Some(JobAction::Retry(id)) => self.jobs.retry(id),
            Some(JobAction::Open(target)) => self.platform.open(&target),
            Some(JobAction::Retag(id)) => {
                if let Some(job) = self.jobs.list.iter().find(|j| j.id == id) {
                    let current = job.file.as_deref().and_then(glaneur_core::Tags::read_mp3).map(|mut t| {
                        t.cover_url = job.tags.as_ref().and_then(|j| j.cover_url.clone());
                        t.deezer_id = job.tags.as_ref().and_then(|j| j.deezer_id);
                        t
                    });
                    let meta = MetaEditor::new(
                        &self.ctx,
                        &job.video,
                        job.range,
                        job.candidates.clone(),
                        current.or(job.tags.clone()),
                    );
                    self.retag = Some(Retag { job: id, meta });
                }
            }
            None => {}
        }
    }

    fn retag_window(&mut self, ctx: &egui::Context) {
        let Some(retag) = &mut self.retag else { return };
        let mut open = true;
        let mut apply = false;
        egui::Window::new(tr!("MP3 metadata", "Métadonnées du MP3"))
            .open(&mut open)
            .default_width(480.0)
            .collapsible(false)
            .show(ctx, |ui| {
                retag.meta.ui(ui);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    apply = ui.button(RichText::new(tr!("Apply", "Appliquer")).strong()).clicked();
                    ui.weak(tr!(
                        "Rewrites the tags and renames the file.",
                        "Réécrit les étiquettes et renomme le fichier."
                    ));
                });
            });
        if apply {
            let (id, tags) = (retag.job, retag.meta.tags.clone());
            self.jobs.retag(id, tags, ctx);
            self.retag = None;
        } else if !open {
            self.retag = None;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = true;
        let before = self.settings.clone();
        egui::Window::new(tr!("Settings", "Réglages")).open(&mut open).collapsible(false).default_width(460.0).show(
            ctx,
            |ui| {
                egui::Grid::new("settings").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    for (label, mp3) in [(tr!("MP3 folder", "Dossier des MP3"), true), (tr!("Video folder", "Dossier des vidéos"), false)] {
                        ui.label(label);
                        ui.horizontal(|ui| {
                            let dir = if mp3 { &mut self.settings.music_dir } else { &mut self.settings.video_dir };
                            let mut text = dir.display().to_string();
                            if ui.add(egui::TextEdit::singleline(&mut text).desired_width(260.0)).changed() {
                                *dir = text.into();
                            }
                            if self.platform.can_pick_folder()
                                && ui.button("…").clicked()
                                && let Some(d) = self.platform.pick_folder(dir)
                            {
                                *dir = d;
                            }
                        });
                        ui.end_row();
                    }
                    ui.label(tr!("Proposed format", "Format proposé"));
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.settings.prefer_mp3, true, "MP3");
                        ui.selectable_value(&mut self.settings.prefer_mp3, false, tr!("Video", "Vidéo"));
                    });
                    ui.end_row();
                    ui.label(tr!("Video quality", "Qualité vidéo"));
                    egui::ComboBox::from_id_salt("set-height").selected_text(settings::height_label(self.settings.video_height)).show_ui(ui, |ui| {
                        for h in settings::HEIGHTS {
                            ui.selectable_value(&mut self.settings.video_height, h, settings::height_label(h));
                        }
                    });
                    ui.end_row();
                    ui.label(tr!("Simultaneous downloads", "Téléchargements simultanés"));
                    ui.add(egui::Slider::new(&mut self.settings.parallel, 1..=4));
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.checkbox(&mut self.settings.precise_cut, tr!("Exact video cuts (re-encodes: slower)", "Coupes de vidéo exactes (réencodage : plus lent)"));
                ui.checkbox(
                    &mut self.settings.auto_metadata,
                    tr!(
                        "Quick MP3 downloads (playlists…): Deezer metadata of the most likely song",
                        "MP3 rapides (playlists…) : métadonnées Deezer du morceau le plus probable"
                    ),
                );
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
                ui.separator();
                match &self.engine {
                    Ok(e) => {
                        ui.weak(format!("yt-dlp {} — {}", self.version, e.program.display()));
                        let js = if e.js_runtimes.is_empty() { "deno".to_string() } else { e.js_runtimes.join(", ") };
                        ui.weak(trf!("JavaScript: {}", "JavaScript : {}", js));
                    }
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                }
                ui.horizontal(|ui| {
                    ui.label(tr!("Language", "Langue"));
                    for lang in Lang::ALL {
                        if ui.selectable_label(i18n::current() == lang, lang.native_name()).clicked() {
                            i18n::choose(lang, self.platform.lang_file().as_deref());
                        }
                    }
                });
            },
        );
        if self.settings != before {
            self.save_settings();
        }
        self.show_settings = open;
    }
}

enum JobAction {
    Remove(u64),
    Cancel(u64),
    Retry(u64),
    Open(String),
    Retag(u64),
}

impl Selected {
    fn set_details(&mut self, d: Details) {
        if let Some(duration) = d.video.duration {
            self.crop.set_duration(duration);
            self.video.duration = Some(duration);
        }
        self.meta.set_details(&d);
        self.details = Some(d);
    }
}

fn job_status(ui: &mut egui::Ui, job: &crate::jobs::Job) {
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
            if job.retagging {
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
    let height = THUMB.y + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
    let visuals = ui.style().interact_selectable(&resp, selected);
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, visuals.weak_bg_fill);
    }
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(Layout::left_to_right(Align::Center)));
    child.checkbox(checked, "");
    if let Some(url) = &video.thumbnail {
        let image = child.add(egui::Image::new(url.as_str()).fit_to_exact_size(THUMB).corner_radius(4.0));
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
    let buttons = 120.0;
    child.allocate_ui(vec2((child.available_width() - buttons).max(60.0), THUMB.y), |ui| {
        ui.vertical(|ui| {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(&video.title).strong()).wrap_mode(egui::TextWrapMode::Truncate));
            if let Some(c) = &video.channel {
                ui.add(egui::Label::new(c).truncate());
            }
            if let Some(v) = video.views {
                ui.weak(views_text(v));
            }
        });
    });
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .button(tr!("Video", "Vidéo"))
            .on_hover_text(tr!("Download the video now", "Télécharger la vidéo tout de suite"))
            .clicked()
        {
            action = RowAction::Video;
        }
        if ui
            .button("MP3")
            .on_hover_text(tr!(
                "Download the sound now, with metadata",
                "Télécharger le son tout de suite, avec ses métadonnées"
            ))
            .clicked()
        {
            action = RowAction::Mp3;
        }
    });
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
