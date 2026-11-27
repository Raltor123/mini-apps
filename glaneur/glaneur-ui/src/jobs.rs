//! La file des téléchargements : chacun dans un fil, quelques-uns à la fois.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use glaneur_core::matching::{self, Candidate, Target};
use glaneur_core::tags::{self, sanitize_file_name};
use glaneur_core::ytdlp::{self, Engine, Kind, Progress, Request};
use glaneur_core::{Tags, Video, deezer};

use crate::settings::Settings;
use crate::tr;

/// D'où viennent les métadonnées d'un MP3.
#[derive(Clone, Debug)]
pub enum MetaPlan {
    /// Celles choisies dans la fiche.
    Fixed(Box<Tags>),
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
    pub range: Option<(f64, f64)>,
    pub meta: MetaPlan,
    pub state: State,
    pub cancel: Arc<AtomicBool>,
    /// Le fichier, une fois téléchargé.
    pub file: Option<PathBuf>,
    /// Les étiquettes écrites (MP3).
    pub tags: Option<Tags>,
    /// Les morceaux Deezer trouvés (pour changer d'avis après coup).
    pub candidates: Option<Vec<Candidate>>,
    /// Modification des étiquettes en cours.
    pub retagging: bool,
}

enum Event {
    State(State),
    Matched { tags: Tags, candidates: Option<Vec<Candidate>> },
    Done(PathBuf),
    Retagged(Result<(PathBuf, Tags), String>),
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
    pub fn add(&mut self, video: Video, kind: Kind, range: Option<(f64, f64)>, meta: MetaPlan) {
        self.next_id += 1;
        self.list.push(Job {
            id: self.next_id,
            video,
            kind,
            range,
            meta,
            state: State::Waiting,
            cancel: Arc::new(AtomicBool::new(false)),
            file: None,
            tags: None,
            candidates: None,
            retagging: false,
        });
    }

    pub fn active(&self) -> usize {
        self.list.iter().filter(|j| j.state.is_active()).count()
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
                    Event::Matched { tags, candidates } => {
                        job.tags = Some(tags);
                        job.candidates = candidates;
                    }
                    Event::Done(file) => {
                        job.file = Some(file);
                        job.state = State::Done;
                    }
                    Event::Retagged(result) => {
                        job.retagging = false;
                        match result {
                            Ok((file, tags)) => {
                                job.file = Some(file);
                                job.tags = Some(tags);
                            }
                            Err(e) => job.state = State::Failed(e),
                        }
                    }
                }
            }
        }
        let Some(engine) = engine else { return };
        while self.active() < settings.parallel {
            let Some(i) = self.list.iter().position(|j| j.state == State::Waiting) else { break };
            self.list[i].state = State::Starting;
            let tx = self.sender();
            let job = &self.list[i];
            let work = Work {
                id: job.id,
                video: job.video.clone(),
                kind: job.kind,
                range: job.range,
                meta: job.meta.clone(),
                cancel: Arc::clone(&job.cancel),
                engine: engine.clone(),
                out_dir: match job.kind {
                    Kind::Mp3 => settings.music_dir.clone(),
                    Kind::Video { .. } => settings.video_dir.clone(),
                },
                precise_cut: settings.precise_cut,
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

    /// Relance un téléchargement échoué ou annulé.
    pub fn retry(&mut self, id: u64) {
        if let Some(job) = self.list.iter_mut().find(|j| j.id == id) {
            job.cancel = Arc::new(AtomicBool::new(false));
            job.state = State::Waiting;
            job.file = None;
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.list.retain(|j| j.id != id || !j.state.is_finished());
    }

    pub fn clear_finished(&mut self) {
        self.list.retain(|j| !j.state.is_finished() || matches!(j.state, State::Failed(_)));
    }

    /// Réécrit les étiquettes d'un MP3 téléchargé, et le renomme.
    pub fn retag(&mut self, id: u64, tags: Tags, ctx: &egui::Context) {
        let tx = self.sender();
        let Some(job) = self.list.iter_mut().find(|j| j.id == id) else { return };
        let Some(file) = job.file.clone() else { return };
        job.retagging = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result =
                write_tags(&file, &tags).and_then(|()| tags::rename_to(&file, &tags.file_stem())).map(|f| (f, tags));
            let _ = tx.send((id, Event::Retagged(result)));
            ctx.request_repaint();
        });
    }
}

/// Télécharge la pochette et écrit les étiquettes.
fn write_tags(file: &std::path::Path, tags: &Tags) -> Result<(), String> {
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
    range: Option<(f64, f64)>,
    meta: MetaPlan,
    cancel: Arc<AtomicBool>,
    engine: Engine,
    out_dir: PathBuf,
    precise_cut: bool,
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
        let (tags, candidates) = match (self.kind, &self.meta) {
            (Kind::Video { .. }, _) => (None, None),
            (Kind::Mp3, MetaPlan::Fixed(tags)) => (Some((**tags).clone()), None),
            (Kind::Mp3, MetaPlan::FromVideo) => (Some(Tags::from_video(&self.video, None)), None),
            (Kind::Mp3, MetaPlan::Auto) => {
                send(Event::State(State::Matching));
                let found = matching::find(&Target::of(&self.video, self.range)).ok();
                let best = found.as_ref().and_then(|c| c.first()).filter(|c| c.score >= matching::CONFIDENT);
                let tags = match best {
                    Some(c) => {
                        let details = deezer::details(&c.track).ok();
                        Tags::from_deezer(&c.track, details.as_ref(), &self.video.url)
                    }
                    None => Tags::from_video(&self.video, None),
                };
                (Some(tags), found)
            }
        };
        if let Some(tags) = &tags {
            send(Event::Matched { tags: tags.clone(), candidates });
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
            range: self.range,
            precise_cut: self.precise_cut,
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

    /// Téléchargement réel (réseau, yt-dlp) : `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_a_cut_mp3_with_metadata() {
        let engine = Engine::detect().expect("yt-dlp");
        let dir = std::env::temp_dir().join(format!("glaneur-jobs-{}", std::process::id()));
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
        jobs.add(video, Kind::Mp3, Some((20.0, 32.0)), MetaPlan::Auto);
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while !jobs.list[0].state.is_finished() {
            assert!(start.elapsed().as_secs() < 120, "trop long");
            jobs.poll(Some(&engine), &settings, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let job = &jobs.list[0];
        assert_eq!(job.state, State::Done, "{:?}", job.state);
        let file = job.file.clone().unwrap();
        assert_eq!(file.file_name().unwrap(), "Stromae - Alors On Danse.mp3");
        let tags = Tags::read_mp3(&file).unwrap();
        assert_eq!(tags.artist, "Stromae");
        assert!(!tags.album.is_empty());
        assert!(job.candidates.as_ref().is_some_and(|c| c.len() > 1));

        // Changer d'avis après coup : nouvelles étiquettes, nouveau nom.
        let other = Tags { title: "Autre titre".into(), ..tags };
        jobs.retag(job.id, other, &ctx);
        while jobs.list[0].retagging {
            jobs.poll(Some(&engine), &settings, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let renamed = jobs.list[0].file.clone().unwrap();
        assert_eq!(renamed.file_name().unwrap(), "Stromae - Autre titre.mp3");
        assert!(!file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
