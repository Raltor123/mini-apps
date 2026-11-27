//! La file des téléchargements.
//!
//! Elle vit dans un état partagé, à part de l'interface :
//! - un fil de répartition lance les téléchargements en attente, quelques-uns
//!   à la fois, même quand l'interface ne tourne plus (appli en
//!   arrière-plan sur le téléphone) ;
//! - chaque téléchargement, dans son fil, y écrit son avancement ;
//! - l'état est enregistré sur disque à chaque étape : on retrouve ses
//!   téléchargements (et on peut changer leurs métadonnées) après avoir
//!   fermé l'appli ; ceux qui n'étaient pas finis reprennent.
//!
//! On télécharge le fichier entier dans un dossier de travail ; on le
//! coupe et on l'étiquette là, puis on le **valide** : il est alors rangé
//! dans son dossier (Musique…). Avant la première coupe, le fichier entier
//! est mis de côté pour pouvoir changer la coupe autant qu'on veut.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glaneur_core::cut::{Ffmpeg, Render};
use glaneur_core::matching::{self, Candidate, Target};
use glaneur_core::tags::{self, sanitize_file_name};
use glaneur_core::ytdlp::{self, Engine, Kind, Progress, Request};
use glaneur_core::{Tags, Video, deezer};
use serde::{Deserialize, Serialize};

use crate::tr;

/// D'où viennent les métadonnées d'un MP3 au téléchargement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetaPlan {
    /// Le morceau Deezer le plus probable s'il l'est assez, sinon d'après la
    /// vidéo.
    Auto,
    /// D'après la vidéo seule.
    FromVideo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

fn new_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: u64,
    pub video: Video,
    pub kind: Kind,
    pub meta: MetaPlan,
    pub state: State,
    #[serde(skip, default = "new_flag")]
    pub cancel: Arc<AtomicBool>,
    /// Le fichier, une fois téléchargé (dans le dossier de travail, puis,
    /// validé, dans `dest_dir`).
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
    /// Où ranger le fichier une fois validé.
    pub dest_dir: PathBuf,
    /// Validé : rangé dans `dest_dir`.
    pub saved: bool,
    /// Coupe, étiquettes ou rangement en cours.
    #[serde(skip)]
    pub editing: bool,
    #[serde(skip)]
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

    /// Téléchargé mais pas encore validé (rangé).
    pub fn to_validate(&self) -> bool {
        self.state == State::Done && !self.saved
    }

    /// Occupe un téléchargement (en cours ou en attente) ou une modification.
    fn is_busy(&self) -> bool {
        self.state.is_active() || self.state == State::Waiting || self.editing
    }
}

/// Ce que l'on change sur un fichier téléchargé.
#[derive(Clone, Debug, Default)]
pub struct Edit {
    /// Nouvelles étiquettes (MP3).
    pub tags: Option<Tags>,
    /// Passage à garder (`None` : tout le fichier).
    pub cut: Option<(f64, f64)>,
    /// Fondus d'entrée et de sortie (secondes, 0 : aucun).
    pub fades: (f64, f64),
    /// Nouveau nom du fichier, sans extension.
    pub name: Option<String>,
    /// Valider : ranger le fichier dans son dossier.
    pub save: bool,
}

/// Garder l'appli en vie tant que des téléchargements tournent (service
/// Android en arrière-plan) : appelé avec leur nombre, 0 quand tout est
/// fini.
pub trait KeepAlive: Send + Sync {
    fn set(&self, busy: usize);
}

/// Réglages de la file.
#[derive(Clone)]
pub struct Config {
    pub engine: Option<Engine>,
    pub parallel: usize,
    /// Ranger les fichiers dès qu'ils sont téléchargés, sans validation.
    pub auto_save: bool,
}

struct Inner {
    list: Vec<Job>,
    next_id: u64,
    /// Change à chaque modification (l'interface recopie alors la liste).
    version: u64,
    config: Config,
    /// Dossier de travail des téléchargements.
    staging: PathBuf,
    /// Fichier où la file est enregistrée.
    store: Option<PathBuf>,
    ctx: Option<egui::Context>,
    keep_alive: Option<Arc<dyn KeepAlive>>,
    reported_busy: usize,
    /// Plus rien ne démarre (fermeture).
    stopped: bool,
}

impl Inner {
    fn find(&mut self, id: u64) -> Option<&mut Job> {
        self.list.iter_mut().find(|j| j.id == id)
    }

    fn save(&self) {
        let Some(store) = &self.store else { return };
        let Ok(text) = serde_json::to_string(&self.list) else { return };
        if let Some(dir) = store.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Écrit à côté puis remplace : jamais de fichier à moitié écrit.
        let tmp = store.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, store);
        }
    }

    fn report_busy(&mut self) {
        let busy = self.list.iter().filter(|j| j.is_busy()).count();
        if busy != self.reported_busy {
            self.reported_busy = busy;
            if let Some(k) = &self.keep_alive {
                k.set(busy);
            }
        }
    }
}

#[derive(Clone)]
struct Shared(Arc<(Mutex<Inner>, Condvar)>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Après une modification : nouvelle version, enregistrement si
    /// `persist`, réveil du répartiteur et de l'interface.
    fn changed(&self, mut inner: MutexGuard<'_, Inner>, persist: bool) {
        inner.version += 1;
        if persist {
            inner.save();
        }
        inner.report_busy();
        let ctx = inner.ctx.clone();
        drop(inner);
        self.0.1.notify_all();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    fn update(&self, id: u64, persist: bool, f: impl FnOnce(&mut Job)) {
        let mut inner = self.lock();
        if let Some(job) = inner.find(id) {
            f(job);
        }
        self.changed(inner, persist);
    }
}

/// La file, vue de l'interface : `list` est une copie de l'état partagé,
/// rafraîchie par [`Jobs::refresh`].
pub struct Jobs {
    pub list: Vec<Job>,
    seen: u64,
    shared: Shared,
}

impl Jobs {
    /// Reprend la file enregistrée dans `store` (les téléchargements
    /// inachevés repartent) et lance le répartiteur.
    pub fn new(store: Option<PathBuf>, staging: PathBuf) -> Jobs {
        let mut list: Vec<Job> = store
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        for job in &mut list {
            if job.state.is_active() {
                job.state = State::Waiting;
            }
            // Fichier disparu entre-temps (effacé à la main…).
            if job.state == State::Done && job.file.as_ref().is_none_or(|f| !f.exists()) {
                job.state = State::Failed(tr!("File not found", "Fichier introuvable").to_string());
            }
        }
        clean_staging(&staging, &list);
        let next_id = list.iter().map(|j| j.id).max().unwrap_or(0);
        let inner = Inner {
            list,
            next_id,
            version: 1,
            config: Config { engine: None, parallel: 2, auto_save: false },
            staging,
            store,
            ctx: None,
            keep_alive: None,
            reported_busy: 0,
            stopped: false,
        };
        let shared = Shared(Arc::new((Mutex::new(inner), Condvar::new())));
        let dispatcher = shared.clone();
        std::thread::Builder::new()
            .name("glaneur-jobs".into())
            .spawn(move || dispatch(dispatcher))
            .expect("fil de la file");
        let mut jobs = Jobs { list: vec![], seen: 0, shared };
        jobs.refresh();
        jobs
    }

    /// yt-dlp, nombre de téléchargements simultanés, rangement direct ;
    /// l'interface à réveiller ; le maintien en vie (téléphone).
    pub fn configure(&self, config: Config, ctx: &egui::Context, keep_alive: Option<Arc<dyn KeepAlive>>) {
        let mut inner = self.shared.lock();
        inner.config = config;
        inner.ctx = Some(ctx.clone());
        if keep_alive.is_some() {
            inner.keep_alive = keep_alive;
            inner.reported_busy = usize::MAX;
        }
        self.shared.changed(inner, false);
    }

    /// Recopie l'état partagé s'il a changé.
    pub fn refresh(&mut self) {
        let inner = self.shared.lock();
        if inner.version != self.seen {
            self.seen = inner.version;
            self.list = inner.list.clone();
        }
    }

    fn modify(&mut self, f: impl FnOnce(&mut Inner)) {
        let mut inner = self.shared.lock();
        f(&mut inner);
        self.shared.changed(inner, true);
        self.refresh();
    }

    /// Met une vidéo dans la file ; rend son numéro. `dest_dir` : où la
    /// ranger une fois validée.
    pub fn add(&mut self, video: Video, kind: Kind, meta: MetaPlan, dest_dir: PathBuf) -> u64 {
        let mut id = 0;
        self.modify(|inner| {
            inner.next_id += 1;
            id = inner.next_id;
            inner.list.push(Job {
                id,
                video,
                kind,
                meta,
                state: State::Waiting,
                cancel: new_flag(),
                file: None,
                tags: None,
                candidates: None,
                match_score: None,
                reviewed: false,
                cut: None,
                fades: (0.0, 0.0),
                original: None,
                dest_dir,
                saved: false,
                editing: false,
                edit_error: None,
            });
        });
        id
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

    pub fn cancel(&mut self, id: u64) {
        self.modify(|inner| {
            if let Some(job) = inner.find(id) {
                job.cancel.store(true, Ordering::Relaxed);
                if !job.state.is_finished() {
                    job.state = State::Cancelled;
                }
            }
        });
    }

    /// Relance un téléchargement échoué ou annulé.
    pub fn retry(&mut self, id: u64) {
        self.modify(|inner| {
            if let Some(job) = inner.find(id) {
                job.cancel = new_flag();
                job.state = State::Waiting;
                job.file = None;
            }
        });
    }

    /// Retire un téléchargement fini de la liste. Un fichier validé reste ;
    /// un fichier pas encore validé (dans le dossier de travail) et le
    /// fichier entier mis de côté sont effacés.
    pub fn remove(&mut self, id: u64) {
        self.modify(|inner| {
            inner.list.retain(|j| {
                let keep = j.id != id || !j.state.is_finished() || j.editing;
                if !keep {
                    if let Some(original) = &j.original {
                        let _ = std::fs::remove_file(original);
                    }
                    if !j.saved
                        && let Some(file) = &j.file
                    {
                        let _ = std::fs::remove_file(file);
                    }
                }
                keep
            });
        });
    }

    /// Retire les téléchargements validés et les annulés.
    pub fn clear_finished(&mut self) {
        let ids: Vec<u64> = self
            .list
            .iter()
            .filter(|j| (j.state == State::Done && j.saved) || j.state == State::Cancelled)
            .map(|j| j.id)
            .collect();
        for id in ids {
            self.remove(id);
        }
    }

    pub fn mark_reviewed(&mut self, id: u64) {
        self.modify(|inner| {
            if let Some(job) = inner.find(id) {
                job.reviewed = true;
            }
        });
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

    /// Coupe le fichier, réécrit ses étiquettes, le renomme et, si demandé,
    /// le valide (le range dans son dossier). `cache` : où mettre de côté
    /// le fichier entier.
    pub fn apply(&mut self, id: u64, edit: Edit, ffmpeg: Ffmpeg, cache: PathBuf, exact: bool) {
        let mut work = None;
        self.modify(|inner| {
            let Some(job) = inner.find(id) else { return };
            if job.editing || job.state != State::Done || job.file.is_none() {
                return;
            }
            job.editing = true;
            job.edit_error = None;
            work = Some(job.clone());
        });
        let Some(job) = work else { return };
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let result = apply_edit(&job, edit, &ffmpeg, &cache, exact);
            shared.update(id, true, |j| {
                j.editing = false;
                match result {
                    Ok(e) => {
                        j.file = Some(e.file);
                        if let Some(tags) = e.tags {
                            j.tags = Some(tags);
                        }
                        j.cut = e.cut;
                        j.fades = e.fades;
                        j.original = e.original;
                        j.saved = e.saved;
                        j.reviewed = true;
                    }
                    Err(e) => j.edit_error = Some(e),
                }
            });
        });
    }

    /// À la fermeture : arrête les téléchargements en cours (yt-dlp est
    /// tué, les fichiers partiels effacés) et les remet en attente : ils
    /// reprendront au prochain lancement.
    pub fn shutdown(&mut self) {
        let running: Vec<u64> = {
            let mut inner = self.shared.lock();
            inner.stopped = true;
            let ids: Vec<u64> = inner.list.iter().filter(|j| j.state.is_active()).map(|j| j.id).collect();
            for job in inner.list.iter().filter(|j| ids.contains(&j.id)) {
                job.cancel.store(true, Ordering::Relaxed);
            }
            ids
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let inner = self.shared.lock();
            if !inner.list.iter().any(|j| running.contains(&j.id) && j.state.is_active()) {
                break;
            }
            drop(inner);
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut inner = self.shared.lock();
        for job in inner.list.iter_mut().filter(|j| running.contains(&j.id)) {
            job.state = State::Waiting;
            job.cancel = new_flag();
        }
        inner.save();
        if let Some(k) = &inner.keep_alive {
            k.set(0);
        }
    }
}

/// Efface du dossier de travail ce qu'aucun téléchargement n'utilise
/// (fichiers partiels d'une session interrompue…).
fn clean_staging(staging: &Path, list: &[Job]) {
    let Ok(entries) = std::fs::read_dir(staging) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let used = list.iter().any(|j| j.file.as_deref() == Some(path.as_path()));
        if !used && path.is_file() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Le répartiteur : lance les téléchargements en attente.
fn dispatch(shared: Shared) {
    let mut inner = shared.lock();
    loop {
        if !inner.stopped
            && let Some(engine) = inner.config.engine.clone()
        {
            let parallel = inner.config.parallel.max(1);
            let mut started = false;
            while inner.list.iter().filter(|j| j.state.is_active()).count() < parallel {
                let staging = inner.staging.clone();
                let auto_save = inner.config.auto_save;
                let Some(job) = inner.list.iter_mut().find(|j| j.state == State::Waiting) else { break };
                job.state = State::Starting;
                let work = Work {
                    id: job.id,
                    video: job.video.clone(),
                    kind: job.kind,
                    meta: job.meta,
                    cancel: Arc::clone(&job.cancel),
                    engine: engine.clone(),
                    staging,
                    dest_dir: job.dest_dir.clone(),
                    auto_save,
                    shared: shared.clone(),
                };
                std::thread::spawn(move || work.run());
                started = true;
            }
            if started {
                inner.version += 1;
                inner.report_busy();
                if let Some(ctx) = &inner.ctx {
                    ctx.request_repaint();
                }
            }
        }
        inner = match shared.0.1.wait_timeout(inner, Duration::from_secs(2)) {
            Ok((guard, _)) => guard,
            Err(e) => e.into_inner().0,
        };
    }
}

/// Résultat d'une modification.
struct Edited {
    file: PathBuf,
    tags: Option<Tags>,
    cut: Option<(f64, f64)>,
    fades: (f64, f64),
    original: Option<PathBuf>,
    saved: bool,
}

/// Le travail de [`Jobs::apply`], dans un fil.
fn apply_edit(job: &Job, edit: Edit, ffmpeg: &Ffmpeg, cache: &Path, exact: bool) -> Result<Edited, String> {
    let file = job.file.clone().ok_or("pas de fichier")?;
    let err = |e: std::io::Error| format!("{} : {e}", file.display());
    let mut original = job.original.clone();
    let rendered = edit.cut != job.cut || edit.fades != job.fades;
    if rendered {
        let render = Render { range: edit.cut, fade_in: edit.fades.0, fade_out: edit.fades.1, exact };
        if render.is_identity() {
            // Retour au fichier entier.
            if let Some(o) = &original {
                std::fs::copy(o, &file).map_err(err)?;
            }
        } else {
            // Le fichier entier, mis de côté une fois pour toutes.
            let source = match &original {
                Some(o) => o.clone(),
                None => {
                    std::fs::create_dir_all(cache).map_err(err)?;
                    let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                    let stored = cache.join(format!("{}-{}.{ext}", job.id, job.video.id));
                    std::fs::copy(&file, &stored).map_err(err)?;
                    original = Some(stored.clone());
                    stored
                }
            };
            let total = ffmpeg.duration(&source).ok_or_else(|| format!("{} : durée inconnue", source.display()))?;
            let tmp = temp_name(&file);
            ffmpeg.render(&source, &tmp, total, &render)?;
            std::fs::rename(&tmp, &file).map_err(err)?;
        }
    }
    let mut file = file.clone();
    let is_mp3 = file.extension().is_some_and(|e| e == "mp3");
    // Recouper un MP3 perd sa pochette : on réécrit aussi les étiquettes.
    let tags = edit.tags.as_ref().or(job.tags.as_ref().filter(|_| rendered));
    if is_mp3 && let Some(tags) = tags {
        write_tags(&file, tags)?;
    }
    if let Some(name) = &edit.name {
        file = tags::rename_to(&file, &sanitize_file_name(name))?;
    }
    let mut saved = job.saved;
    if edit.save && !saved {
        file = tags::move_to(&file, &job.dest_dir)?;
        saved = true;
    }
    Ok(Edited { file, tags: edit.tags, cut: edit.cut, fades: edit.fades, original, saved })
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

/// Un téléchargement, dans son fil.
struct Work {
    id: u64,
    video: Video,
    kind: Kind,
    meta: MetaPlan,
    cancel: Arc<AtomicBool>,
    engine: Engine,
    staging: PathBuf,
    dest_dir: PathBuf,
    auto_save: bool,
    shared: Shared,
}

impl Work {
    /// Change l'état du téléchargement, sauf s'il a été annulé entre-temps.
    fn state(&self, state: State, persist: bool) {
        self.shared.update(self.id, persist, |j| {
            if j.state != State::Cancelled {
                j.state = state;
            }
        });
    }

    fn run(self) {
        match self.download() {
            Ok(file) => {
                let (file, saved) = match self.auto_save {
                    true => match tags::move_to(&file, &self.dest_dir) {
                        Ok(moved) => (moved, true),
                        Err(e) => {
                            log::warn!("{e}");
                            (file, false)
                        }
                    },
                    false => (file, false),
                };
                self.shared.update(self.id, true, |j| {
                    j.file = Some(file);
                    j.saved = saved;
                    j.state = State::Done;
                });
            }
            Err(e) if e == ytdlp::CANCELLED => self.state(State::Cancelled, true),
            Err(e) => self.state(State::Failed(e), true),
        }
    }

    fn download(&self) -> Result<PathBuf, String> {
        let (tags, candidates, score) = match (self.kind, self.meta) {
            (Kind::Video { .. }, _) => (None, None, None),
            (Kind::Mp3, MetaPlan::FromVideo) => (Some(Tags::from_video(&self.video, None)), None, None),
            (Kind::Mp3, MetaPlan::Auto) => {
                self.state(State::Matching, false);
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
            let tags = tags.clone();
            self.shared.update(self.id, true, |j| {
                j.tags = Some(tags);
                j.candidates = candidates;
                j.match_score = score;
            });
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ytdlp::CANCELLED.to_string());
        }
        self.state(State::Starting, false);
        let stem = match &tags {
            Some(t) => t.file_stem(),
            None => sanitize_file_name(&self.video.title),
        };
        std::fs::create_dir_all(&self.staging).map_err(|e| format!("{} : {e}", self.staging.display()))?;
        let request = Request {
            url: self.video.url.clone(),
            kind: self.kind,
            range: None,
            precise_cut: false,
            file_stem: tags::unique_stem(&self.staging, &stem, self.kind.extension()),
            out_dir: self.staging.clone(),
        };
        let mut on_progress = |p: Progress| {
            self.state(
                match p {
                    Progress::Started => State::Starting,
                    Progress::Downloading { stream, fraction, speed, eta } => {
                        State::Downloading { stream, fraction, speed, eta }
                    }
                    Progress::Converting => State::Converting,
                },
                false,
            )
        };
        let file = self.engine.download(&request, &mut on_progress, &self.cancel)?;
        if let Some(tags) = &tags
            && file.extension().is_some_and(|e| e == "mp3")
        {
            self.state(State::Tagging, false);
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

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glaneur-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn navigation_and_review() {
        let dir = temp_dir("nav");
        let mut jobs = Jobs::new(None, dir.join("staging"));
        let ids: Vec<u64> =
            (0..4).map(|_| jobs.add(Video::default(), Kind::Mp3, MetaPlan::Auto, dir.clone())).collect();
        assert_eq!(jobs.neighbour(ids[0], -1), None);
        assert_eq!(jobs.neighbour(ids[0], 1), Some(ids[1]));
        assert_eq!(jobs.neighbour(ids[3], 1), None);
        // Reconnu avec certitude, pas reconnu, pas encore cherché, vidéo.
        jobs.modify(|inner| {
            for (i, score) in [Some(0.9), Some(0.5), None].into_iter().enumerate() {
                inner.list[i].tags = Some(Tags::default());
                inner.list[i].match_score = score;
            }
            inner.list[2].state = State::Done;
            inner.list[3].kind = Kind::Video { max_height: None };
        });
        let to_check: Vec<bool> = jobs.list.iter().map(Job::needs_review).collect();
        assert_eq!(to_check, [false, true, true, false]);
        assert_eq!(jobs.next_to_review(None), Some(ids[1]));
        assert_eq!(jobs.next_to_review(Some(ids[1])), Some(ids[2]));
        assert_eq!(jobs.next_to_review(Some(ids[2])), Some(ids[1]), "reprend au début");
        jobs.mark_reviewed(ids[1]);
        assert_eq!(jobs.next_to_review(Some(ids[2])), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_and_restored() {
        let dir = temp_dir("store");
        let store = dir.join("downloads.json");
        let staging = dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        {
            let mut jobs = Jobs::new(Some(store.clone()), staging.clone());
            std::fs::write(staging.join("a.mp3"), b"son").unwrap();
            std::fs::write(staging.join("orphelin.part"), b"").unwrap();
            let a = jobs.add(Video::default(), Kind::Mp3, MetaPlan::Auto, dir.clone());
            let b = jobs.add(Video::default(), Kind::Mp3, MetaPlan::Auto, dir.clone());
            jobs.modify(|inner| {
                let job = inner.find(a).unwrap();
                job.state = State::Done;
                job.file = Some(staging.join("a.mp3"));
                inner.find(b).unwrap().state = State::Converting;
            });
        }
        let jobs = Jobs::new(Some(store), staging.clone());
        assert_eq!(jobs.list.len(), 2);
        assert!(jobs.list[0].to_validate());
        assert_eq!(jobs.list[1].state, State::Waiting, "un téléchargement interrompu reprend");
        assert!(staging.join("a.mp3").exists());
        assert!(!staging.join("orphelin.part").exists(), "les restes sont effacés");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn wait(jobs: &mut Jobs, until: impl Fn(&Job) -> bool) {
        let start = Instant::now();
        loop {
            jobs.refresh();
            if until(&jobs.list[0]) {
                break;
            }
            assert!(start.elapsed().as_secs() < 120, "trop long");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Téléchargement réel (réseau, yt-dlp, ffmpeg) : `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_then_cuts_retags_and_validates() {
        let engine = Engine::detect().expect("yt-dlp");
        let dir = temp_dir("jobs");
        let (cache, music) = (dir.join("cache"), dir.join("music"));
        let mut jobs = Jobs::new(Some(dir.join("downloads.json")), dir.join("staging"));
        let ctx = egui::Context::default();
        jobs.configure(Config { engine: Some(engine), parallel: 2, auto_save: false }, &ctx, None);
        let video = Video {
            id: "VHoT4N43jK8".into(),
            url: glaneur_core::input::video_url("VHoT4N43jK8"),
            title: "Stromae - Alors on danse (Official Video)".into(),
            channel: Some("Stromae".into()),
            duration: Some(235.0),
            ..Default::default()
        };
        let id = jobs.add(video, Kind::Mp3, MetaPlan::Auto, music.clone());
        wait(&mut jobs, |j| j.state.is_finished());
        let job = jobs.list[0].clone();
        assert_eq!(job.state, State::Done, "{:?}", job.state);
        let file = job.file.clone().unwrap();
        assert!(file.starts_with(dir.join("staging")), "téléchargé dans le dossier de travail");
        assert_eq!(file.file_name().unwrap(), "Stromae - Alors On Danse.mp3");
        let tags = job.tags.clone().unwrap();
        assert!(tags.cover_url.is_some());
        let ffmpeg = Ffmpeg::default();
        let full = ffmpeg.duration(&file).unwrap();

        // Coupe, fondus et nouveau titre, puis validation : rangé.
        let other = Tags { title: "Autre titre".into(), ..tags.clone() };
        let edit = Edit {
            name: Some(other.file_stem()),
            tags: Some(other),
            cut: Some((20.0, 32.0)),
            fades: (1.0, 1.0),
            save: true,
        };
        jobs.apply(id, edit, ffmpeg.clone(), cache.clone(), true);
        wait(&mut jobs, |j| !j.editing);
        let job = jobs.list[0].clone();
        assert_eq!(job.edit_error, None);
        assert!(job.saved);
        let saved = job.file.clone().unwrap();
        assert_eq!(saved, music.join("Stromae - Autre titre.mp3"));
        assert!(!file.exists());
        assert!((ffmpeg.duration(&saved).unwrap() - 12.0).abs() < 0.2);
        assert_eq!(Tags::read_mp3(&saved).unwrap().title, "Autre titre");

        // Validé, on peut encore revenir au fichier entier, sur place.
        let edit = Edit { name: Some(tags.file_stem()), tags: Some(tags), ..Default::default() };
        jobs.apply(id, edit, ffmpeg.clone(), cache.clone(), true);
        wait(&mut jobs, |j| !j.editing);
        let back = jobs.list[0].file.clone().unwrap();
        assert_eq!(back, music.join("Stromae - Alors On Danse.mp3"));
        assert!((ffmpeg.duration(&back).unwrap() - full).abs() < 0.5);

        jobs.remove(id);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0, "le fichier entier mis de côté est effacé");
        assert!(back.exists(), "le fichier validé reste");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
