//! La file des téléchargements : chacun dans un fil, quelques-uns à la fois.
//!
//! On télécharge le fichier entier ; la coupe et les métadonnées se règlent
//! ensuite, sur le fichier ([`Jobs::apply`]). Avant la première coupe, le
//! fichier entier est mis de côté dans le cache, pour pouvoir changer la
//! coupe autant de fois qu'on veut.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use glaneur_core::cut::{Ffmpeg, Render};
use glaneur_core::matching::{self, Candidate, Target};
use glaneur_core::tags::{self, sanitize_file_name};
use glaneur_core::ytdlp::{self, Engine, Kind, Progress, Request};
use glaneur_core::{Tags, Video, deezer};

use crate::settings::Settings;
use crate::tr;

/// D'où viennent les métadonnées d'un MP3 au téléchargement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaPlan {
    /// Le morceau Deezer le plus probable s'il l'est assez, sinon d'après la
    /// vidéo.
    Auto,
    /// D'après la vidéo seule.
    FromVideo,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    /// Recherche des métadonnées.
    Matching,
    Starting,
    Downloading {
        stream: usize,
        fraction: Option<f32>,
        speed: Option<f64>,
        eta: Option<f64>,
    },
    Converting,
    Tagging,
    Done,
    Failed(String),
    Cancelled,
}

impl State {
    pub fn is_active(&self) -> bool {
        !matches!(self, State::Waiting | State::Done | State::Failed(_) | State::Cancelled)
    }

    pub fn is_finished(&self) -> bool {
        matches!(self, State::Done | State::Failed(_) | State::Cancelled)
    }
}

pub struct Job {
    pub id: u64,
    pub video: Video,
    pub kind: Kind,
    pub meta: MetaPlan,
    pub state: State,
    pub cancel: Arc<AtomicBool>,
    /// Le fichier, une fois téléchargé.
    pub file: Option<PathBuf>,
    /// Les étiquettes écrites (MP3).
    pub tags: Option<Tags>,
    /// Les morceaux Deezer trouvés au téléchargement.
    pub candidates: Option<Vec<Candidate>>,
    /// Note du morceau Deezer retenu au téléchargement (`None` : aucun).
    pub match_score: Option<f32>,
    /// Coupe et métadonnées vues (enregistrées, ou passées telles quelles).
    pub reviewed: bool,
    /// Le passage gardé, si le fichier a été coupé.
    pub cut: Option<(f64, f64)>,
    /// Fondus d'entrée et de sortie appliqués (secondes).
    pub fades: (f64, f64),
    /// Le fichier entier, mis de côté à la première coupe.
    pub original: Option<PathBuf>,
    /// Coupe ou étiquettes en cours d'écriture.
    pub editing: bool,
    pub edit_error: Option<String>,
}

impl Job {
    /// Un MP3 dont le morceau n'a pas été reconnu avec certitude, pas encore
    /// vérifié.
    pub fn needs_review(&self) -> bool {
        self.kind == Kind::Mp3
            && !self.reviewed
            && self.tags.is_some()
            && !matches!(self.state, State::Failed(_) | State::Cancelled)
            && self.match_score.is_none_or(|s| s < matching::CONFIDENT)
    }
}

/// Ce que l'on change sur un fichier téléchargé.
#[derive(Clone, Debug)]
pub struct Edit {
    /// Nouvelles étiquettes (MP3).
    pub tags: Option<Tags>,
    /// Passage à garder (`None` : tout le fichier).
    pub cut: Option<(f64, f64)>,
    /// Fondus d'entrée et de sortie (secondes, 0 : aucun).
    pub fades: (f64, f64),
    /// Nouveau nom du fichier, sans extension.
    pub name: Option<String>,
}

struct Edited {
    file: PathBuf,
    tags: Option<Tags>,
    cut: Option<(f64, f64)>,
    fades: (f64, f64),
    original: Option<PathBuf>,
}

enum Event {
    State(State),
    Matched { tags: Tags, candidates: Option<Vec<Candidate>>, score: Option<f32> },
    Done(PathBuf),
    Edited(Result<Edited, String>),
}

/// Nouvelle d'un fil : le téléchargement concerné et ce qui arrive.
type Message = (u64, Event);

#[derive(Default)]
pub struct Jobs {
    pub list: Vec<Job>,
    next_id: u64,
    channel: Option<(Sender<Message>, Receiver<Message>)>,
}

impl Jobs {
    /// Met une vidéo dans la file ; rend son numéro.
    pub fn add(&mut self, video: Video, kind: Kind, meta: MetaPlan) -> u64 {
        self.next_id += 1;
        self.list.push(Job {
            id: self.next_id,
            video,
            kind,
            meta,
            state: State::Waiting,
            cancel: Arc::new(AtomicBool::new(false)),
            file: None,
            tags: None,
            candidates: None,
            match_score: None,
            reviewed: false,
            cut: None,
            fades: (0.0, 0.0),
            original: None,
            editing: false,
            edit_error: None,
        });
        self.next_id
    }

    pub fn get(&self, id: u64) -> Option<&Job> {
        self.list.iter().find(|j| j.id == id)
    }

    /// Téléchargements ou modifications en cours.
    pub fn busy(&self) -> usize {
        self.list.iter().filter(|j| j.state.is_active() || j.editing).count()
    }

    pub fn pending(&self) -> usize {
        self.list.iter().filter(|j| !j.state.is_finished()).count()
    }

    fn sender(&mut self) -> Sender<Message> {
        self.channel.get_or_insert_with(channel).0.clone()
    }

    /// Lit les nouvelles des fils, lance les téléchargements en attente.
    pub fn poll(&mut self, engine: Option<&Engine>, settings: &Settings, ctx: &egui::Context) {
        if let Some((_, rx)) = &self.channel {
            while let Ok((id, event)) = rx.try_recv() {
                let Some(job) = self.list.iter_mut().find(|j| j.id == id) else { continue };
                match event {
                    // Un fil annulé peut encore envoyer une étape.
                    Event::State(_) if job.state == State::Cancelled => {}
                    Event::State(s) => job.state = s,
                    Event::Matched { tags, candidates, score } => {
                        job.tags = Some(tags);
                        job.candidates = candidates;
                        job.match_score = score;
                    }
                    Event::Done(file) => {
                        job.file = Some(file);
                        job.state = State::Done;
                    }
                    Event::Edited(result) => {
                        job.editing = false;
                        match result {
                            Ok(e) => {
                                job.file = Some(e.file);
                                job.tags = e.tags.or(job.tags.take());
                                job.cut = e.cut;
                                job.fades = e.fades;
                                job.original = e.original;
                                job.edit_error = None;
                                job.reviewed = true;
                            }
                            Err(e) => job.edit_error = Some(e),
                        }
                    }
                }
            }
        }
        let Some(engine) = engine else { return };
        while self.list.iter().filter(|j| j.state.is_active()).count() < settings.parallel {
            let Some(i) = self.list.iter().position(|j| j.state == State::Waiting) else { break };
            self.list[i].state = State::Starting;
            let tx = self.sender();
            let job = &self.list[i];
            let work = Work {
                id: job.id,
                video: job.video.clone(),
                kind: job.kind,
                meta: job.meta,
                cancel: Arc::clone(&job.cancel),
                engine: engine.clone(),
                out_dir: match job.kind {
                    Kind::Mp3 => settings.music_dir.clone(),
                    Kind::Video { .. } => settings.video_dir.clone(),
                },
            };
            let ctx = ctx.clone();
            std::thread::spawn(move || work.run(&tx, &ctx));
        }
    }

    pub fn cancel(&mut self, id: u64) {
        if let Some(job) = self.list.iter_mut().find(|j| j.id == id) {
            job.cancel.store(true, Ordering::Relaxed);
            if !job.state.is_finished() {
                job.state = State::Cancelled;
            }
        }
    }

    /// À la fermeture : arrête les téléchargements en cours (yt-dlp est tué
    /// et les fichiers partiels effacés par leur fil) et attend un peu
    /// qu'ils le fassent.
    pub fn shutdown(&mut self) {
        let running: Vec<u64> = self.list.iter().filter(|j| j.state.is_active()).map(|j| j.id).collect();
        for id in &running {
            self.cancel(*id);
        }
        let Some((_, rx)) = &self.channel else { return };
        let mut left = running.len();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while left > 0 {
            let wait = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(wait) {
                Ok((_, Event::State(State::Cancelled | State::Failed(_)) | Event::Done(_))) => left -= 1,
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    pub fn mark_reviewed(&mut self, id: u64) {
        if let Some(job) = self.list.iter_mut().find(|j| j.id == id) {
            job.reviewed = true;
        }
    }

    /// Le téléchargement avant (`step` = -1) ou après (1) `id` dans la liste.
    pub fn neighbour(&self, id: u64, step: isize) -> Option<u64> {
        let i = self.list.iter().position(|j| j.id == id)? as isize + step;
        usize::try_from(i).ok().and_then(|i| self.list.get(i)).map(|j| j.id)
    }

    /// Le prochain à vérifier après `id` (en reprenant au début).
    pub fn next_to_review(&self, id: Option<u64>) -> Option<u64> {
        let start = id.and_then(|id| self.list.iter().position(|j| j.id == id)).map_or(0, |i| i + 1);
        let n = self.list.len();
        (0..n).map(|k| &self.list[(start + k) % n.max(1)]).find(|j| j.needs_review() && Some(j.id) != id).map(|j| j.id)
    }

    /// Relance un téléchargement échoué ou annulé.
    pub fn retry(&mut self, id: u64) {
        if let Some(job) = self.list.iter_mut().find(|j| j.id == id) {
            job.cancel = Arc::new(AtomicBool::new(false));
            job.state = State::Waiting;
            job.file = None;
        }
    }

    /// Retire un téléchargement fini de la liste (le fichier reste ; le
    /// fichier entier mis de côté est effacé).
    pub fn remove(&mut self, id: u64) {
        self.list.retain(|j| {
            let keep = j.id != id || !j.state.is_finished() || j.editing;
            if !keep && let Some(original) = &j.original {
                let _ = std::fs::remove_file(original);
            }
            keep
        });
    }

    pub fn clear_finished(&mut self) {
        let ids: Vec<u64> =
            self.list.iter().filter(|j| matches!(j.state, State::Done | State::Cancelled)).map(|j| j.id).collect();
        for id in ids {
            self.remove(id);
        }
    }

    /// Coupe le fichier téléchargé et réécrit ses étiquettes (puis le
    /// renomme d'après elles). `cache` : où mettre de côté le fichier entier.
    pub fn apply(&mut self, id: u64, edit: Edit, ffmpeg: Ffmpeg, cache: PathBuf, exact: bool, ctx: &egui::Context) {
        let tx = self.sender();
        let Some(job) = self.list.iter_mut().find(|j| j.id == id) else { return };
        let Some(file) = job.file.clone() else { return };
        if job.editing || job.state != State::Done {
            return;
        }
        job.editing = true;
        job.edit_error = None;
        let current = Current { cut: job.cut, fades: job.fades, tags: job.tags.clone() };
        let original = job.original.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = apply_edit(&file, original, current, edit, &ffmpeg, &cache, id, exact);
            let _ = tx.send((id, Event::Edited(result)));
            ctx.request_repaint();
        });
    }
}

/// Ce qu'est le fichier avant une modification.
struct Current {
    cut: Option<(f64, f64)>,
    fades: (f64, f64),
    tags: Option<Tags>,
}

/// Le travail de [`Jobs::apply`], dans un fil.
#[allow(clippy::too_many_arguments)]
fn apply_edit(
    file: &Path,
    original: Option<PathBuf>,
    current: Current,
    edit: Edit,
    ffmpeg: &Ffmpeg,
    cache: &Path,
    id: u64,
    exact: bool,
) -> Result<Edited, String> {
    let err = |e: std::io::Error| format!("{} : {e}", file.display());
    let mut original = original;
    let rendered = edit.cut != current.cut || edit.fades != current.fades;
    if rendered {
        let render = Render { range: edit.cut, fade_in: edit.fades.0, fade_out: edit.fades.1, exact };
        if render.is_identity() {
            // Retour au fichier entier.
            if let Some(o) = &original {
                std::fs::copy(o, file).map_err(err)?;
            }
        } else {
            // Le fichier entier, mis de côté une fois pour toutes.
            let source = match &original {
                Some(o) => o.clone(),
                None => {
                    std::fs::create_dir_all(cache).map_err(err)?;
                    let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                    let stored = cache.join(format!("{}-{id}.{ext}", std::process::id()));
                    std::fs::copy(file, &stored).map_err(err)?;
                    original = Some(stored.clone());
                    stored
                }
            };
            let total = ffmpeg.duration(&source).ok_or_else(|| format!("{} : durée inconnue", source.display()))?;
            let tmp = temp_name(file);
            ffmpeg.render(&source, &tmp, total, &render)?;
            std::fs::rename(&tmp, file).map_err(err)?;
        }
    }
    let mut file = file.to_path_buf();
    let is_mp3 = file.extension().is_some_and(|e| e == "mp3");
    // Recouper un MP3 perd sa pochette : on réécrit aussi les étiquettes.
    let tags = edit.tags.as_ref().or(current.tags.as_ref().filter(|_| rendered));
    if is_mp3 && let Some(tags) = tags {
        write_tags(&file, tags)?;
    }
    if let Some(name) = &edit.name {
        file = tags::rename_to(&file, &sanitize_file_name(name))?;
    }
    Ok(Edited { file, tags: edit.tags, cut: edit.cut, fades: edit.fades, original })
}

/// `.nom.glaneur.ext`, à côté du fichier.
fn temp_name(file: &Path) -> PathBuf {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
    file.with_file_name(format!(".{stem}.glaneur.{ext}"))
}

/// Télécharge la pochette et écrit les étiquettes.
fn write_tags(file: &Path, tags: &Tags) -> Result<(), String> {
    let cover = tags.cover_url.as_deref().and_then(|url| match deezer::fetch_bytes(url) {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            log::warn!("pochette : {e}");
            None
        }
    });
    tags.write_mp3(file, cover.as_deref())
}

/// Ce dont un fil a besoin pour un téléchargement.
struct Work {
    id: u64,
    video: Video,
    kind: Kind,
    meta: MetaPlan,
    cancel: Arc<AtomicBool>,
    engine: Engine,
    out_dir: PathBuf,
}

impl Work {
    fn run(self, tx: &Sender<Message>, ctx: &egui::Context) {
        let send = |e: Event| {
            let _ = tx.send((self.id, e));
            ctx.request_repaint();
        };
        match self.download(&send) {
            Ok(file) => send(Event::Done(file)),
            Err(e) if e == ytdlp::CANCELLED => send(Event::State(State::Cancelled)),
            Err(e) => send(Event::State(State::Failed(e))),
        }
    }

    fn download(&self, send: &dyn Fn(Event)) -> Result<PathBuf, String> {
        let (tags, candidates, score) = match (self.kind, self.meta) {
            (Kind::Video { .. }, _) => (None, None, None),
            (Kind::Mp3, MetaPlan::FromVideo) => (Some(Tags::from_video(&self.video, None)), None, None),
            (Kind::Mp3, MetaPlan::Auto) => {
                send(Event::State(State::Matching));
                let found = matching::find(&Target::of(&self.video, None)).ok();
                let best = found.as_ref().and_then(|c| c.first()).filter(|c| c.score >= matching::CONFIDENT);
                let tags = match best {
                    Some(c) => {
                        let details = deezer::details(&c.track).ok();
                        Tags::from_deezer(&c.track, details.as_ref(), &self.video.url)
                    }
                    None => Tags::from_video(&self.video, None),
                };
                let score = best.map(|c| c.score);
                (Some(tags), found, score)
            }
        };
        if let Some(tags) = &tags {
            send(Event::Matched { tags: tags.clone(), candidates, score });
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ytdlp::CANCELLED.to_string());
        }
        send(Event::State(State::Starting));
        let stem = match &tags {
            Some(t) => t.file_stem(),
            None => sanitize_file_name(&self.video.title),
        };
        let request = Request {
            url: self.video.url.clone(),
            kind: self.kind,
            range: None,
            precise_cut: false,
            file_stem: tags::unique_stem(&self.out_dir, &stem, self.kind.extension()),
            out_dir: self.out_dir.clone(),
        };
        let mut on_progress = |p: Progress| {
            send(Event::State(match p {
                Progress::Started => State::Starting,
                Progress::Downloading { stream, fraction, speed, eta } => {
                    State::Downloading { stream, fraction, speed, eta }
                }
                Progress::Converting => State::Converting,
            }))
        };
        let file = self.engine.download(&request, &mut on_progress, &self.cancel)?;
        if let Some(tags) = &tags
            && file.extension().is_some_and(|e| e == "mp3")
        {
            send(Event::State(State::Tagging));
            write_tags(&file, tags)?;
        }
        Ok(file)
    }
}

/// « 1,2 Mo/s ».
pub fn speed_text(bytes_per_sec: f64) -> String {
    let (value, unit) = if bytes_per_sec >= 1e6 {
        (bytes_per_sec / 1e6, tr!("MB/s", "Mo/s"))
    } else {
        (bytes_per_sec / 1e3, tr!("kB/s", "ko/s"))
    };
    let text = format!("{value:.1} {unit}");
    if crate::i18n::is_fr() { text.replace('.', ",") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_and_review() {
        let mut jobs = Jobs::default();
        let ids: Vec<u64> = (0..4).map(|_| jobs.add(Video::default(), Kind::Mp3, MetaPlan::Auto)).collect();
        assert_eq!(jobs.neighbour(ids[0], -1), None);
        assert_eq!(jobs.neighbour(ids[0], 1), Some(ids[1]));
        assert_eq!(jobs.neighbour(ids[3], 1), None);
        // Reconnu avec certitude, pas reconnu, pas encore cherché, vidéo.
        for (i, score) in [Some(0.9), Some(0.5), None].into_iter().enumerate() {
            jobs.list[i].tags = Some(Tags::default());
            jobs.list[i].match_score = score;
        }
        jobs.list[2].state = State::Done;
        jobs.list[3].kind = Kind::Video { max_height: None };
        let to_check: Vec<bool> = jobs.list.iter().map(Job::needs_review).collect();
        assert_eq!(to_check, [false, true, true, false]);
        assert_eq!(jobs.next_to_review(None), Some(ids[1]));
        assert_eq!(jobs.next_to_review(Some(ids[1])), Some(ids[2]));
        assert_eq!(jobs.next_to_review(Some(ids[2])), Some(ids[1]), "reprend au début");
        jobs.mark_reviewed(ids[1]);
        assert_eq!(jobs.next_to_review(Some(ids[2])), None);
    }

    fn wait(jobs: &mut Jobs, engine: &Engine, settings: &Settings, until: impl Fn(&Job) -> bool) {
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while !until(&jobs.list[0]) {
            assert!(start.elapsed().as_secs() < 120, "trop long");
            jobs.poll(Some(engine), settings, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Téléchargement réel (réseau, yt-dlp, ffmpeg) : `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_then_cuts_and_retags() {
        let engine = Engine::detect().expect("yt-dlp");
        let dir = std::env::temp_dir().join(format!("glaneur-jobs-{}", std::process::id()));
        let cache = dir.join("cache");
        let settings = Settings { music_dir: dir.clone(), video_dir: dir.clone(), ..Default::default() };
        let video = Video {
            id: "VHoT4N43jK8".into(),
            url: glaneur_core::input::video_url("VHoT4N43jK8"),
            title: "Stromae - Alors on danse (Official Video)".into(),
            channel: Some("Stromae".into()),
            duration: Some(235.0),
            ..Default::default()
        };
        let mut jobs = Jobs::default();
        let id = jobs.add(video, Kind::Mp3, MetaPlan::Auto);
        wait(&mut jobs, &engine, &settings, |j| j.state.is_finished());
        let job = &jobs.list[0];
        assert_eq!(job.state, State::Done, "{:?}", job.state);
        let file = job.file.clone().unwrap();
        assert_eq!(file.file_name().unwrap(), "Stromae - Alors On Danse.mp3");
        assert_eq!(Tags::read_mp3(&file).unwrap().artist, "Stromae");
        // Celles du téléchargement, avec l'adresse de la pochette.
        let tags = job.tags.clone().unwrap();
        assert!(tags.cover_url.is_some());
        assert!(job.candidates.as_ref().is_some_and(|c| c.len() > 1));
        let ffmpeg = Ffmpeg::default();
        let full = ffmpeg.duration(&file).unwrap();
        assert!(full > 200.0, "{full}");

        // Couper et changer le titre : fichier coupé, renommé, étiqueté.
        let ctx = egui::Context::default();
        let other = Tags { title: "Autre titre".into(), ..tags.clone() };
        let name = Some(other.file_stem());
        let edit = Edit { tags: Some(other), cut: Some((20.0, 32.0)), fades: (0.0, 0.0), name };
        jobs.apply(id, edit, ffmpeg.clone(), cache.clone(), true, &ctx);
        wait(&mut jobs, &engine, &settings, |j| !j.editing);
        let job = &jobs.list[0];
        assert_eq!(job.edit_error, None);
        let renamed = job.file.clone().unwrap();
        assert_eq!(renamed.file_name().unwrap(), "Stromae - Autre titre.mp3");
        assert!(!file.exists());
        let d = ffmpeg.duration(&renamed).unwrap();
        assert!((d - 12.0).abs() < 0.2, "{d}");
        assert_eq!(Tags::read_mp3(&renamed).unwrap().title, "Autre titre");

        // Autre coupe, depuis le fichier entier ; puis plus de coupe.
        jobs.apply(
            id,
            Edit { tags: None, cut: Some((0.0, 5.0)), fades: (1.0, 1.0), name: None },
            ffmpeg.clone(),
            cache.clone(),
            true,
            &ctx,
        );
        wait(&mut jobs, &engine, &settings, |j| !j.editing);
        assert!((ffmpeg.duration(&renamed).unwrap() - 5.0).abs() < 0.2);
        // Étiquettes et pochette gardées malgré la nouvelle coupe et les fondus.
        assert_eq!(Tags::read_mp3(&renamed).unwrap().title, "Autre titre");
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
            .arg(&renamed)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&probe.stdout).contains("video"), "pochette perdue");
        jobs.apply(
            id,
            Edit { name: Some(tags.file_stem()), tags: Some(tags), cut: None, fades: (0.0, 0.0) },
            ffmpeg.clone(),
            cache.clone(),
            true,
            &ctx,
        );
        wait(&mut jobs, &engine, &settings, |j| !j.editing);
        let back = jobs.list[0].file.clone().unwrap();
        assert!((ffmpeg.duration(&back).unwrap() - full).abs() < 0.5);
        assert_eq!(back.file_name().unwrap(), "Stromae - Alors On Danse.mp3");

        jobs.remove(id);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0, "le fichier entier mis de côté est effacé");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
