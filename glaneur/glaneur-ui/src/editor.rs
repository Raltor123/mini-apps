//! Ce que l'on règle sur un téléchargement : le passage à garder (avec un
//! lecteur) et, pour un MP3, les métadonnées.

use std::path::{Path, PathBuf};
use std::time::Instant;

use glaneur_core::cut::{Ffmpeg, is_audio};
use glaneur_core::ytdlp::Kind;

use glaneur_core::tags::{same_name, sanitize_file_name};

use crate::crop::{Crop, CropAction};
use crate::jobs::{Edit, Job, State};
use crate::meta::MetaEditor;
use crate::platform::{Fades, Platform, Playback};
use crate::{text, tr};

/// Points de la forme d'onde (assez pour une barre large).
const WAVEFORM_BUCKETS: usize = 1500;

fn stem_of(file: &Path) -> String {
    file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Lecture d'un fichier ; la position avance avec l'horloge.
#[derive(Default)]
pub struct Player {
    playback: Option<Box<dyn Playback>>,
    /// Lecture lancée à cette position…
    from: f64,
    /// … à cet instant…
    started: Option<Instant>,
    /// … et arrêtée là.
    until: f64,
    /// Position à l'arrêt.
    pos: f64,
    /// Les fondus que l'on entend (voir [`Crop::fade_signature`]).
    fades: Option<[f64; 4]>,
}

impl Player {
    pub fn is_playing(&self) -> bool {
        self.playback.is_some()
    }

    pub fn position(&self) -> f64 {
        match (self.playback.is_some(), self.started) {
            (true, Some(t)) => (self.from + t.elapsed().as_secs_f64()).min(self.until),
            _ => self.pos,
        }
    }

    /// Joue `file` de `from` à `until`.
    /// `fades` : fondus à faire entendre.
    pub fn play(&mut self, platform: &dyn Platform, file: &Path, from: f64, until: f64, fades: Option<Fades>) {
        self.stop();
        self.pos = from;
        if until - from < 0.2 {
            return;
        }
        self.playback = platform.play(file, from, until - from, !is_audio(file), fades);
        self.from = from;
        self.until = until;
        self.started = Some(Instant::now());
    }

    pub fn stop(&mut self) {
        self.pos = self.position();
        if let Some(mut p) = self.playback.take() {
            p.stop();
        }
    }

    /// Lecture finie toute seule ?
    pub fn poll(&mut self) {
        if let Some(p) = &mut self.playback
            && !p.is_playing()
        {
            self.pos = self.position();
            self.playback = None;
        }
    }
}

pub struct Editor {
    pub job: u64,
    pub meta: Option<MetaEditor>,
    /// Une fois le fichier téléchargé (il faut sa durée).
    pub crop: Option<Crop>,
    pub player: Player,
    /// Les étiquettes du téléchargement ont été reprises.
    adopted: bool,
    /// Forme d'onde du son (calculée en arrière-plan).
    waveform: Vec<f32>,
    waveform_rx: Option<std::sync::mpsc::Receiver<Vec<f32>>>,
    ctx: egui::Context,
    /// Nom du fichier tapé (`None` : pour un MP3, « Artiste - Titre » ;
    /// sinon le nom actuel).
    name: Option<String>,
}

impl Editor {
    pub fn new(ctx: &egui::Context, job: &Job) -> Editor {
        let meta = (job.kind == Kind::Mp3)
            .then(|| MetaEditor::new(ctx, &job.video, None, job.candidates.clone(), job.tags.clone()));
        Editor {
            job: job.id,
            meta,
            crop: None,
            player: Player::default(),
            adopted: job.tags.is_some(),
            name: None,
            waveform: vec![],
            waveform_rx: None,
            ctx: ctx.clone(),
        }
    }

    /// Le fichier entier (celui que l'on écoute et que l'on coupe).
    fn source(job: &Job) -> Option<PathBuf> {
        job.original.clone().or_else(|| job.file.clone())
    }

    /// Suit le téléchargement : étiquettes trouvées, fichier arrivé.
    pub fn sync(&mut self, job: &Job, ffmpeg: &Ffmpeg) {
        self.player.poll();
        if !self.adopted
            && let (Some(meta), Some(tags)) = (&mut self.meta, &job.tags)
        {
            meta.adopt(tags);
            self.adopted = true;
        }
        if self.crop.is_none()
            && job.state == State::Done
            && let Some(file) = Self::source(job)
        {
            let duration = ffmpeg.duration(&file).or(job.video.duration).unwrap_or(0.0);
            self.crop = Some(Crop::new(duration, job.cut, job.fades));
            let (tx, rx) = std::sync::mpsc::channel();
            let (ffmpeg, ctx) = (ffmpeg.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let wave = ffmpeg.waveform(&file, duration, WAVEFORM_BUCKETS).unwrap_or_default();
                let _ = tx.send(wave);
                ctx.request_repaint();
            });
            self.waveform_rx = Some(rx);
        }
        if let Some(rx) = &self.waveform_rx
            && let Ok(wave) = rx.try_recv()
        {
            self.waveform = wave;
            self.waveform_rx = None;
        }
    }

    /// Ce qui a changé par rapport au fichier.
    pub fn edit(&self, job: &Job) -> Option<Edit> {
        let cut = self.crop.as_ref().map_or(job.cut, Crop::range);
        let fades = self.crop.as_ref().map_or(job.fades, Crop::fades);
        let tags = self.meta.as_ref().map(|m| m.tags.clone()).filter(|t| Some(t) != job.tags.as_ref());
        let current = job.file.as_deref().map(stem_of);
        let name = self.wanted_name().filter(|w| current.as_deref().is_some_and(|c| !same_name(c, w)));
        let changed = cut != job.cut || fades != job.fades || tags.is_some() || name.is_some();
        changed.then_some(Edit { tags, cut, fades, name, save: false })
    }

    /// Le nom voulu : celui tapé, sinon « Artiste - Titre » pour un MP3.
    fn wanted_name(&self) -> Option<String> {
        match &self.name {
            Some(n) if !n.trim().is_empty() => Some(sanitize_file_name(n)),
            Some(_) => None,
            None => self.meta.as_ref().map(|m| m.tags.file_stem()),
        }
    }

    /// Le nom du fichier, modifiable.
    pub fn name_ui(&mut self, ui: &mut egui::Ui, job: &Job) {
        let Some(file) = &job.file else { return };
        let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let mut text = match &self.name {
            Some(n) => n.clone(),
            None => self.wanted_name().unwrap_or_else(|| stem_of(file)),
        };
        ui.horizontal(|ui| {
            ui.label(tr!("File name", "Nom du fichier"));
            let width = (ui.available_width() - 70.0).max(80.0);
            if text::field(ui, "file-name", &mut text, tr!("File name", "Nom du fichier"), "", width).changed {
                self.name = Some(text);
            }
            ui.weak(format!(".{ext}"));
            if self.name.is_some()
                && self.meta.is_some()
                && ui
                    .small_button("↺")
                    .on_hover_text(tr!("Name from artist and title", "Nom d'après l'artiste et le titre"))
                    .clicked()
            {
                self.name = None;
            }
        });
    }

    /// Lecture / pause (bouton ou barre d'espace).
    pub fn toggle(&mut self, job: &Job, platform: &dyn Platform) {
        self.player_action(job, platform, CropAction::TogglePlay);
    }

    /// Tête de lecture au début du passage gardé (touche Origine).
    pub fn rewind(&mut self, job: &Job, platform: &dyn Platform) {
        if let Some(start) = self.crop.as_ref().map(|c| c.start) {
            self.player_action(job, platform, CropAction::Seek(start));
        }
    }

    fn player_action(&mut self, job: &Job, platform: &dyn Platform, action: CropAction) {
        let (Some(crop), Some(file)) = (&self.crop, Self::source(job)) else { return };
        let playing = self.player.is_playing();
        // On écoute jusqu'à la fin du passage gardé, si l'on part d'avant.
        let until = |from: f64| if from < crop.end - 0.2 { crop.end } else { crop.duration };
        // Les fondus s'entendent si l'on part dans le passage gardé.
        let filter = |from: f64| {
            let inside = from >= crop.start - 0.05 && from < crop.end;
            let any = crop.fade_in >= 0.05 || crop.fade_out >= 0.05;
            (inside && any).then_some(Fades {
                start: crop.start,
                end: crop.end,
                fade_in: crop.fade_in,
                fade_out: crop.fade_out,
            })
        };
        match action {
            CropAction::TogglePlay if playing => self.player.stop(),
            CropAction::TogglePlay => {
                let mut from = self.player.position();
                if from >= until(from) - 0.2 {
                    from = crop.start;
                }
                self.player.play(platform, &file, from, until(from), filter(from));
                self.player.fades = Some(crop.fade_signature());
            }
            CropAction::Seek(t) if playing => {
                self.player.play(platform, &file, t, until(t), filter(t));
                self.player.fades = Some(crop.fade_signature());
            }
            CropAction::Seek(t) => {
                self.player.stop();
                self.player.pos = t;
            }
        }
    }

    /// Dessine la coupe et son lecteur.
    pub fn crop_ui(
        &mut self,
        ui: &mut egui::Ui,
        job: &Job,
        platform: &dyn Platform,
        heatmap: &[(f64, f64, f32)],
        chapters: &[glaneur_core::Chapter],
    ) {
        let Some(crop) = &mut self.crop else { return };
        let playing = self.player.is_playing();
        let action = crop.ui(ui, &self.waveform, heatmap, chapters, self.player.position(), playing);
        if playing {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        // Fondus changés en pleine lecture : on reprend au même endroit pour
        // les entendre (pas plus de 4 fois par seconde).
        let changed = self.player.fades.is_some_and(|f| f != crop.fade_signature());
        let settled = self.player.started.is_some_and(|t| t.elapsed().as_secs_f64() >= 0.25);
        let action =
            action.or_else(|| (playing && changed && settled).then(|| CropAction::Seek(self.player.position())));
        if let Some(action) = action {
            self.player_action(job, platform, action);
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.player.stop();
    }
}
