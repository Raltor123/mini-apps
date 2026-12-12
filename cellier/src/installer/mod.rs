//! Installations : un script Lutris (ou un setup.exe) déroulé étape par
//! étape, dont l'état est enregistré après chaque étape
//! (`~/.local/share/cellier/installs/<id>.json`).
//!
//! Fermer la fenêtre de l'installation, ou cellier, ne l'annule jamais : on
//! la reprend plus tard où elle en était. Si une étape échoue, on peut la
//! refaire, la passer, ouvrir les outils Wine dans le préfixe, ou choisir
//! l'exécutable et terminer quand même.

pub mod exe;
pub mod run;
pub mod script;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api;
use crate::game::{self, EnvVar, Game, Platform};
use crate::i18n::{tr, trf};
use crate::launch;
use crate::lutris::{pairs, text};
use crate::paths;
use crate::runner::{Program, Runner};
use crate::settings::Settings;
use script::{FileItem, directive, substitute};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepState {
    Pending,
    Done,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Phase {
    /// Choix du dossier, de la version de Proton, des fichiers à fournir.
    Setup,
    Downloading,
    /// Déroulement des étapes (en cours, ou en pause si `paused`).
    Steps,
    /// Le script demande de choisir une option.
    Input {
        id: Option<String>,
        description: String,
        options: Vec<(String, String)>,
        preselect: String,
    },
    /// Le script demande un disque contenant `requires`.
    Disc {
        requires: String,
        message: String,
    },
    /// Une étape (ou un téléchargement) a échoué.
    Failed {
        error: String,
    },
    /// Une étape tournait quand cellier a été fermé.
    Interrupted,
    /// Toutes les étapes sont faites : choisir l'exécutable.
    Finish,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Install {
    pub id: String,
    /// Le jeu tel qu'il sera ajouté (nom, préfixe, version de Proton…).
    pub game: Game,
    pub installer_slug: String,
    /// Variante du script (`GOG`, `Setup.exe`…).
    pub version: String,
    pub description: String,
    pub notes: String,
    pub script: Value,
    /// `wine` ou `linux`.
    pub script_runner: String,
    /// `$GAMEDIR` : dossier du jeu (et préfixe pour un jeu Windows).
    pub target: PathBuf,
    pub files: Vec<FileItem>,
    pub steps: Vec<Value>,
    pub states: Vec<StepState>,
    /// Prochaine étape à faire.
    pub step: usize,
    pub inputs: Vec<(Option<String>, String)>,
    pub disc: Option<PathBuf>,
    pub phase: Phase,
    /// Ne pas enchaîner l'étape suivante.
    pub paused: bool,
    /// Une étape tourne (si cellier se ferme, elle sera dite interrompue).
    pub running: bool,
    pub created: i64,
    /// Version de Wine demandée par le script (remplacée par celle choisie).
    pub script_wine: String,
}

impl Default for Install {
    fn default() -> Self {
        Install {
            id: String::new(),
            game: Game::default(),
            installer_slug: String::new(),
            version: String::new(),
            description: String::new(),
            notes: String::new(),
            script: Value::Null,
            script_runner: "wine".into(),
            target: PathBuf::new(),
            files: Vec::new(),
            steps: Vec::new(),
            states: Vec::new(),
            step: 0,
            inputs: Vec::new(),
            disc: None,
            phase: Phase::Setup,
            paused: false,
            running: false,
            created: 0,
            script_wine: String::new(),
        }
    }
}

/// Runners de scripts que cellier sait dérouler.
pub fn supported_runner(runner: &str) -> bool {
    matches!(runner, "wine" | "linux")
}

impl Install {
    /// Nouvelle installation depuis un script de lutris.net.
    pub fn from_installer(inst: &api::Installer, settings: &Settings, library: &[Game]) -> Result<Install, String> {
        if !supported_runner(&inst.runner) {
            return Err(trf!(
                "Scripts for “{}” are not supported (only Wine and Linux)",
                "Les scripts pour « {} » ne sont pas pris en charge (seulement Wine et Linux)",
                inst.runner
            ));
        }
        let script = &inst.script;
        let name = if inst.name.is_empty() { inst.game_slug.clone() } else { inst.name.clone() };
        let id = new_install_id(&name, library);
        let mut game = Game {
            name,
            slug: inst.game_slug.clone(),
            year: inst.year,
            platform: if inst.runner == "linux" { Platform::Linux } else { Platform::Windows },
            options: settings.new_game.clone(),
            installer_slug: inst.slug.clone(),
            args: script["game"]["args"].as_str().map(str::to_string).unwrap_or_default(),
            ..Default::default()
        };
        game.env = pairs(&script["system"]["env"]).into_iter().map(|(k, v)| EnvVar::new(&k, &v)).collect();
        game.dll_overrides = pairs(&script["wine"]["overrides"]);
        if let Some(gog) = inst.gogid.filter(|&g| g > 0) {
            game.service = "gog".into();
            game.service_id = gog.to_string();
        } else if let Some(steam) = inst.steamid.filter(|&s| s > 0) {
            game.umu_id = format!("umu-{steam}");
        }
        let mut steps: Vec<Value> = script["installer"].as_array().cloned().unwrap_or_default();
        let mut files = script::files(script);
        let mut target = settings.games_dir.join(paths::slugify(&game.slug_or_name()));
        let mut notes = inst.notes.clone();
        // Dépendances (`requires`) : comme Lutris, un jeu déjà installé prête
        // son dossier (son préfixe) ; sinon son script passe d'abord.
        let groups = api::requirements(script);
        for (k, group) in groups.iter().enumerate() {
            let fetched = inst.dependencies.get(k).map(Vec::as_slice).unwrap_or_default();
            let installed = library.iter().find(|g| {
                group.iter().any(|a| *a == g.installer_slug || *a == g.slug)
                    || fetched.iter().any(|f| f.game_slug == g.slug)
            });
            let line = if let Some(g) = installed {
                target = match g.platform {
                    Platform::Windows => g.prefix.clone(),
                    Platform::Linux => g.directory.clone().unwrap_or_else(|| g.prefix.clone()),
                };
                trf!(
                    "Installed into {}'s folder ({}).",
                    "Installé dans le dossier de {} ({}).",
                    g.name,
                    paths::display(&target)
                )
            } else {
                let Some(dep) = fetched.iter().find(|d| supported_runner(&d.runner)) else {
                    return Err(trf!(
                        "This script needs “{}”, which could not be loaded.",
                        "Ce script a besoin de « {} », qui n'a pas pu être chargé.",
                        group.join(" | ")
                    ));
                };
                let dep_steps = dep.script["installer"].as_array().cloned().unwrap_or_default();
                steps.splice(0..0, dep_steps);
                for f in script::files(&dep.script).into_iter().rev() {
                    if !files.iter().any(|x| x.id == f.id) {
                        files.insert(0, f);
                    }
                }
                trf!(
                    "{} ({}) is installed first, in the same folder.",
                    "{} ({}) est installé d'abord, dans le même dossier.",
                    dep.name,
                    dep.version
                )
            };
            notes = if notes.trim().is_empty() { line } else { format!("{line}\n\n{notes}") };
        }
        Ok(Install {
            id,
            game,
            installer_slug: inst.slug.clone(),
            version: inst.version.clone(),
            description: inst.description.clone(),
            notes,
            files,
            states: vec![StepState::Pending; steps.len()],
            steps,
            script: script.clone(),
            script_runner: inst.runner.clone(),
            target,
            created: game::now(),
            script_wine: script["wine"]["version"].as_str().unwrap_or_default().to_string(),
            ..Default::default()
        })
    }

    /// Nouvelle installation depuis un programme d'installation Windows.
    pub fn from_setup(name: &str, setup: &Path, settings: &Settings, library: &[Game]) -> Install {
        let script = serde_json::json!({
            "files": [{"setup": setup.to_string_lossy()}],
            "game": {"prefix": "$GAMEDIR"},
            "installer": [
                {"task": {"name": "create_prefix"}},
                {"task": {"name": "wineexec", "executable": "setup"}},
            ],
        });
        let steps: Vec<Value> = script["installer"].as_array().cloned().unwrap_or_default();
        Install {
            id: new_install_id(name, library),
            game: Game {
                name: name.to_string(),
                platform: Platform::Windows,
                options: settings.new_game.clone(),
                ..Default::default()
            },
            version: "setup.exe".into(),
            files: script::files(&script),
            states: vec![StepState::Pending; steps.len()],
            steps,
            target: settings.games_dir.join(paths::slugify(name)),
            script,
            created: game::now(),
            ..Default::default()
        }
    }

    fn file(&self) -> PathBuf {
        paths::installs_dir().join(format!("{}.json", self.id))
    }

    pub fn save(&self) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        paths::write_atomic(&self.file(), &json)
    }

    pub fn cache_dir(&self) -> PathBuf {
        paths::cache_dir().join("installs").join(&self.id)
    }

    pub fn log_path(&self) -> PathBuf {
        paths::logs_dir().join(format!("{}.install.log", self.id))
    }

    /// Variables du script (`$GAMEDIR`, `$CACHE`, `$INPUT`…).
    pub fn vars(&self, runners: &[Runner], settings: &Settings) -> HashMap<String, String> {
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let mut v = HashMap::new();
        v.insert("GAMEDIR".into(), s(&self.target));
        v.insert("CACHE".into(), s(&self.cache_dir()));
        v.insert("HOME".into(), s(&paths::home()));
        v.insert("USER".into(), std::env::var("USER").unwrap_or_default());
        v.insert("VERSION".into(), self.version.clone());
        v.insert("STEAM_DATA_DIR".into(), s(&paths::data_home().join("Steam")));
        v.insert("RESOLUTION".into(), "1920x1080".into());
        v.insert("RESOLUTION_WIDTH".into(), "1920".into());
        v.insert("RESOLUTION_HEIGHT".into(), "1080".into());
        if let Some(d) = &self.disc {
            v.insert("DISC".into(), s(d));
        }
        if let Ok(r) = launch::runner_for(&self.game.runner, settings, runners) {
            v.insert("WINEBIN".into(), s(&r.wine()));
        }
        for (k, val) in self.script["variables"].as_object().into_iter().flatten() {
            v.insert(k.clone(), text(val).unwrap_or_default());
        }
        if let Some((_, last)) = self.inputs.last() {
            v.insert("INPUT".into(), last.clone());
        }
        for (id, val) in &self.inputs {
            if let Some(id) = id {
                v.insert(format!("INPUT_{id}"), val.clone());
            }
        }
        v
    }

    /// Met le préfixe du jeu d'après le script et le dossier choisi.
    pub fn apply_target(&mut self, runners: &[Runner], settings: &Settings) {
        if self.game.platform == Platform::Windows {
            let prefix = self.script["game"]["prefix"].as_str().unwrap_or("$GAMEDIR").to_string();
            self.game.prefix = PathBuf::from(substitute(&prefix, &self.vars(runners, settings)));
        } else {
            self.game.directory = Some(self.target.clone());
        }
    }

    /// Exécutable donné par le script, complété.
    pub fn script_exe(&self, runners: &[Runner], settings: &Settings) -> Option<PathBuf> {
        let exe = self.script["game"]["exe"].as_str().filter(|e| !e.is_empty() && !e.contains("_xXx_"))?;
        let exe = PathBuf::from(substitute(exe, &self.vars(runners, settings)));
        if exe.is_absolute() {
            return Some(exe);
        }
        [self.target.join(&exe), self.game.prefix.join(&exe)]
            .into_iter()
            .find(|p| p.exists())
            .or(Some(self.target.join(exe)))
    }

    pub fn done_count(&self) -> usize {
        self.states.iter().filter(|s| **s != StepState::Pending).count()
    }

    /// Libellé court de l'état, pour la liste des installations.
    pub fn status(&self) -> String {
        match &self.phase {
            Phase::Setup => tr!("not started", "pas commencée").into(),
            Phase::Downloading => tr!("downloading", "téléchargement").into(),
            Phase::Steps if self.paused => {
                trf!("paused — {}/{}", "en pause — {}/{}", self.done_count(), self.steps.len())
            }
            Phase::Steps => trf!("step {}/{}", "étape {}/{}", (self.step + 1).min(self.steps.len()), self.steps.len()),
            Phase::Input { .. } | Phase::Disc { .. } => tr!("waiting for you", "attend votre réponse").into(),
            Phase::Failed { .. } => tr!("failed — can be resumed", "échec — reprenable").into(),
            Phase::Interrupted => tr!("interrupted — can be resumed", "interrompue — reprenable").into(),
            Phase::Finish => tr!("choose the executable", "choisir l'exécutable").into(),
        }
    }
}

impl Game {
    fn slug_or_name(&self) -> String {
        if self.slug.is_empty() { self.name.clone() } else { self.slug.clone() }
    }
}

/// Identifiant libre, ni pris par un jeu ni par une autre installation.
fn new_install_id(name: &str, library: &[Game]) -> String {
    let base = paths::slugify(name);
    let free = |id: &str| {
        !library.iter().any(|g| g.id == id)
            && !paths::games_dir().join(format!("{id}.json")).exists()
            && !paths::installs_dir().join(format!("{id}.json")).exists()
    };
    if free(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| free(id)).unwrap()
}

/// Installations en cours, enregistrées. Une étape qui tournait quand
/// cellier s'est fermé est marquée interrompue.
pub fn load_all() -> Vec<Install> {
    let mut list = Vec::new();
    let Ok(entries) = std::fs::read_dir(paths::installs_dir()) else { return list };
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|d| serde_json::from_slice::<Install>(&d).map_err(|e| e.to_string()))
        {
            Ok(mut i) => {
                i.id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if i.running {
                    i.phase = Phase::Interrupted;
                    i.running = false;
                } else if i.phase == Phase::Downloading {
                    // Les téléchargements reprennent quand on relance l'installation.
                    i.phase = Phase::Setup;
                } else if i.phase == Phase::Steps {
                    // Rien ne repart tout seul au démarrage de cellier.
                    i.paused = true;
                }
                list.push(i);
            }
            Err(e) => eprintln!("cellier: {}: {e}", path.display()),
        }
    }
    list.sort_by_key(|i| i.created);
    list
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

enum Work {
    Downloads,
    Step(usize),
    /// Outil ou programme lancé à la main dans le préfixe.
    Tool,
}

/// Une installation et ce qui tourne pour elle.
pub struct Session {
    pub inst: Install,
    worker: Option<(Work, run::Worker)>,
    pub log: VecDeque<String>,
    pub progress: Option<(Option<f32>, String)>,
    /// Message d'un outil lancé à la main qui a échoué.
    pub tool_error: Option<String>,
    wake: Waker,
}

const LOG_LINES: usize = 400;

impl Session {
    pub fn new(inst: Install, wake: Waker) -> Self {
        let mut log = VecDeque::new();
        // Reprend la fin du journal d'une installation déjà commencée.
        if let Ok(text) = std::fs::read_to_string(inst.log_path()) {
            let lines: Vec<&str> = text.lines().collect();
            log.extend(lines[lines.len().saturating_sub(100)..].iter().map(|l| l.to_string()));
        }
        Session { inst, worker: None, log, progress: None, tool_error: None, wake }
    }

    pub fn busy(&self) -> bool {
        self.worker.is_some()
    }

    /// Une étape (pas un outil) tourne.
    pub fn step_running(&self) -> Option<usize> {
        match &self.worker {
            Some((Work::Step(i), _)) => Some(*i),
            _ => None,
        }
    }

    pub fn downloading(&self) -> bool {
        matches!(self.worker, Some((Work::Downloads, _)))
    }

    fn save(&self) {
        if let Err(e) = self.inst.save() {
            eprintln!("cellier: {}: {e}", self.inst.id);
        }
    }

    fn log_line(&mut self, line: String) {
        if self.log.len() >= LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    fn ctx(&self, settings: &Settings, runners: &[Runner]) -> Result<run::Ctx, String> {
        let launch = match self.inst.game.platform {
            Platform::Windows => Some(launch::wine_context(&self.inst.game, settings, runners, false)?),
            Platform::Linux => None,
        };
        let files = self.inst.files.iter().filter_map(|f| f.path.clone().map(|p| (f.id.clone(), p))).collect();
        Ok(run::Ctx {
            launch,
            target: self.inst.target.clone(),
            cache: self.inst.cache_dir(),
            vars: self.inst.vars(runners, settings),
            files,
            env: pairs(&self.inst.script["system"]["env"]),
            log_file: self.inst.log_path(),
        })
    }

    fn waker(&self) -> impl Fn() + Send + 'static {
        let w = self.wake.clone();
        move || w()
    }

    /// Fichiers à fournir encore manquants.
    pub fn missing_files(&self) -> Vec<&FileItem> {
        self.inst.files.iter().filter(|f| !f.is_download() && f.path.as_ref().is_none_or(|p| !p.exists())).collect()
    }

    /// Lance l'installation après le choix des réglages.
    pub fn begin(&mut self, settings: &Settings, runners: &[Runner]) {
        self.inst.apply_target(runners, settings);
        if let Err(e) = std::fs::create_dir_all(&self.inst.target) {
            self.inst.phase = Phase::Failed { error: format!("{} : {e}", self.inst.target.display()) };
            self.save();
            return;
        }
        let downloads: Vec<FileItem> = self
            .inst
            .files
            .iter()
            .filter(|f| f.is_download() && f.path.as_ref().is_none_or(|p| !p.exists()))
            .cloned()
            .collect();
        if downloads.is_empty() {
            self.inst.phase = Phase::Steps;
        } else {
            match self.ctx(settings, runners) {
                Ok(ctx) => {
                    self.inst.phase = Phase::Downloading;
                    let worker =
                        run::downloads(ctx, downloads, lutris_cache(), self.inst.game.slug.clone(), self.waker());
                    self.worker = Some((Work::Downloads, worker));
                }
                Err(e) => self.inst.phase = Phase::Failed { error: e },
            }
        }
        self.save();
    }

    /// Lit les messages de l'étape en cours et enchaîne la suivante.
    pub fn poll(&mut self, settings: &Settings, runners: &[Runner]) {
        let mut done = None;
        if let Some((_, w)) = &self.worker {
            let mut lines = Vec::new();
            while let Ok(ev) = w.rx.try_recv() {
                match ev {
                    run::Event::Log(l) => lines.push(l),
                    run::Event::Progress(f, t) => self.progress = Some((f, t)),
                    run::Event::Done(r) => done = Some(r),
                }
            }
            for l in lines {
                self.log_line(l);
            }
        }
        if let Some(result) = done {
            let (work, _) = self.worker.take().unwrap();
            self.progress = None;
            self.finished(work, result);
        }
        self.advance(settings, runners);
    }

    fn finished(&mut self, work: Work, result: Result<Vec<(String, PathBuf)>, String>) {
        self.inst.running = false;
        match (work, result) {
            (Work::Tool, Ok(_)) => {}
            (Work::Tool, Err(e)) => self.tool_error = Some(e),
            (Work::Downloads, Ok(updated)) => {
                self.apply_files(updated);
                self.inst.phase = Phase::Steps;
            }
            (Work::Step(i), Ok(updated)) => {
                self.apply_files(updated);
                self.inst.states[i] = StepState::Done;
                self.inst.step = i + 1;
            }
            (_, Err(error)) => self.inst.phase = Phase::Failed { error },
        }
        self.save();
    }

    fn apply_files(&mut self, updated: Vec<(String, PathBuf)>) {
        for (id, path) in updated {
            if let Some(f) = self.inst.files.iter_mut().find(|f| f.id == id) {
                f.path = Some(path);
            }
        }
    }

    /// Démarre l'étape suivante si rien ne tourne et que rien ne l'empêche.
    fn advance(&mut self, settings: &Settings, runners: &[Runner]) {
        if self.worker.is_some() || self.inst.phase != Phase::Steps || self.inst.paused {
            return;
        }
        let i = self.inst.step;
        if i >= self.inst.steps.len() {
            self.inst.phase = Phase::Finish;
            self.save();
            return;
        }
        let step = self.inst.steps[i].clone();
        let (name, p) = directive(&step);
        let vars = self.inst.vars(runners, settings);
        match name.as_str() {
            "input_menu" => {
                let options = p["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| o.as_object()?.iter().next().map(|(k, v)| (k.clone(), text(v).unwrap_or_default())))
                    .collect();
                self.inst.phase = Phase::Input {
                    id: p.get("id").and_then(text),
                    description: p.get("description").and_then(text).unwrap_or_default(),
                    options,
                    preselect: substitute(&p.get("preselect").and_then(text).unwrap_or_default(), &vars),
                };
                self.save();
            }
            "insert-disc" | "insert_disc" => {
                self.inst.phase = Phase::Disc {
                    requires: p.get("requires").and_then(text).unwrap_or_default(),
                    message: p.get("message").and_then(text).unwrap_or_default(),
                };
                self.save();
            }
            _ => match self.ctx(settings, runners) {
                Ok(ctx) => {
                    self.log_line(String::new());
                    let worker = run::step(ctx, step, self.waker());
                    self.worker = Some((Work::Step(i), worker));
                    self.inst.running = true;
                    self.save();
                }
                Err(e) => {
                    self.inst.phase = Phase::Failed { error: e };
                    self.save();
                }
            },
        }
    }

    /// Réponse à un choix du script.
    pub fn answer(&mut self, value: String) {
        if let Phase::Input { id, .. } = &self.inst.phase {
            self.inst.inputs.push((id.clone(), value));
            self.step_done();
        }
    }

    /// Le disque demandé est là (dossier où il est monté).
    pub fn disc(&mut self, dir: PathBuf) -> Result<(), String> {
        let Phase::Disc { requires, .. } = &self.inst.phase else { return Ok(()) };
        if exe::find_case_insensitive(&dir, requires).is_none_or(|p| !p.exists()) {
            return Err(trf!("{} is not on this disc", "{} n'est pas sur ce disque", requires));
        }
        self.inst.disc = Some(dir);
        self.step_done();
        Ok(())
    }

    fn step_done(&mut self) {
        let i = self.inst.step;
        if i < self.inst.states.len() {
            self.inst.states[i] = StepState::Done;
        }
        self.inst.step = i + 1;
        self.inst.phase = Phase::Steps;
        self.save();
    }

    /// Refait l'étape qui a échoué (ou été interrompue).
    pub fn retry(&mut self, settings: &Settings, runners: &[Runner]) {
        self.tool_error = None;
        if self.inst.files.iter().any(|f| f.is_download() && f.path.as_ref().is_none_or(|p| !p.exists())) {
            self.begin(settings, runners);
        } else {
            self.inst.phase = Phase::Steps;
            self.inst.paused = false;
            self.save();
        }
    }

    /// Passe l'étape en cours (échouée, interrompue ou en attente).
    pub fn skip(&mut self) {
        let i = self.inst.step;
        if i < self.inst.states.len() {
            self.inst.states[i] = StepState::Skipped;
        }
        self.inst.step = i + 1;
        self.inst.phase = Phase::Steps;
        self.save();
    }

    /// L'étape interrompue s'était en fait bien terminée.
    pub fn mark_done(&mut self) {
        self.step_done();
    }

    /// Met en pause : l'étape en cours se termine, la suivante attend.
    pub fn set_paused(&mut self, paused: bool) {
        self.inst.paused = paused;
        self.save();
    }

    /// Arrête l'étape en cours (le programme lancé et le préfixe).
    pub fn kill(&mut self) {
        if let Some((_, w)) = &self.worker {
            w.kill();
        }
    }

    /// Passe directement au choix de l'exécutable.
    pub fn finish_now(&mut self) {
        if self.worker.is_none() {
            self.inst.phase = Phase::Finish;
            self.save();
        }
    }

    /// Revient aux étapes depuis le choix de l'exécutable (refaire la dernière…).
    pub fn back_to_steps(&mut self, from: usize) {
        for s in self.inst.states.iter_mut().skip(from) {
            *s = StepState::Pending;
        }
        self.inst.step = from.min(self.inst.steps.len());
        self.inst.phase = Phase::Steps;
        self.inst.paused = true;
        self.inst.running = false;
        self.save();
    }

    /// Lance un outil ou un programme dans le préfixe, entre deux étapes.
    pub fn tool(&mut self, program: Program, settings: &Settings, runners: &[Runner]) -> Result<(), String> {
        if self.worker.is_some() {
            // Pendant une étape : sans attendre, à côté de l'installateur.
            let ctx = launch::wine_context(&self.inst.game, settings, runners, true)?;
            return launch::run_tool(&ctx, &program, &format!("{}.tool", self.inst.id));
        }
        if !self.inst.game.prefix.as_os_str().is_empty() {
            std::fs::create_dir_all(&self.inst.game.prefix).map_err(|e| e.to_string())?;
        }
        let ctx = self.ctx(settings, runners)?;
        self.log_line(String::new());
        self.worker = Some((Work::Tool, run::program(ctx, program, self.waker())));
        Ok(())
    }

    /// Exécutables proposés pour terminer.
    pub fn candidates(&self, settings: &Settings, runners: &[Runner]) -> Vec<exe::Candidate> {
        let prefix = (self.inst.game.platform == Platform::Windows).then_some(self.inst.game.prefix.as_path());
        exe::candidates(&self.inst.game.name, &self.inst.target, prefix, self.inst.script_exe(runners, settings))
    }

    /// Termine : le jeu, avec son exécutable, prêt à être ajouté à la bibliothèque.
    pub fn complete(&self, exe: PathBuf, args: String, clean_downloads: bool) -> Game {
        let mut g = self.inst.game.clone();
        g.id = self.inst.id.clone();
        g.exe = exe;
        if !args.is_empty() {
            g.args = args;
        }
        if let Some(wd) = self.inst.script["game"]["working_dir"].as_str() {
            g.working_dir = Some(PathBuf::from(substitute(wd, &self.inst.vars(&[], &Settings::default()))));
        }
        g.installed_at = game::now();
        let _ = std::fs::remove_file(self.inst.file());
        if clean_downloads {
            let _ = std::fs::remove_dir_all(self.inst.cache_dir());
        }
        g
    }

    /// Abandonne l'installation ; `delete_files` supprime aussi le dossier du jeu.
    pub fn cancel(&mut self, delete_files: bool) -> std::io::Result<()> {
        self.kill();
        let _ = std::fs::remove_file(self.inst.file());
        let _ = std::fs::remove_dir_all(self.inst.cache_dir());
        if delete_files && self.inst.target.is_dir() {
            std::fs::remove_dir_all(&self.inst.target)?;
        }
        Ok(())
    }
}

/// Dossier de cache des installateurs choisi dans Lutris (`pga_cache_path`).
fn lutris_cache() -> Option<PathBuf> {
    let text = std::fs::read_to_string(paths::data_home().join("lutris/lutris.conf")).ok()?;
    text.lines()
        .find_map(|l| {
            l.trim().strip_prefix("pga_cache_path")?.trim().strip_prefix('=').map(|v| PathBuf::from(v.trim()))
        })
        .filter(|p| p.is_dir())
}

/// Essai réel avec le Proton par défaut : `CELLIER_TEST_DIR=/tmp/x cargo test
/// real_install -- --ignored --nocapture` (crée un préfixe dans ce dossier).
#[cfg(test)]
#[test]
#[ignore]
fn real_install() {
    let dir = PathBuf::from(std::env::var("CELLIER_TEST_DIR").expect("CELLIER_TEST_DIR"));
    let settings = Settings { games_dir: dir.clone(), ..Settings::load() };
    let runners = crate::runner::detect();
    let script = serde_json::json!({
        "game": {"exe": "drive_c/windows/system32/notepad.exe", "prefix": "$GAMEDIR"},
        "installer": [
            {"task": {"name": "create_prefix"}},
            {"task": {"name": "set_regedit", "path": "HKEY_CURRENT_USER\\Software\\Cellier", "key": "test", "value": "ok"}},
            {"write_file": {"file": "$GAMEDIR/hello.txt", "content": "dir=$GAMEDIR"}},
            {"task": {"name": "wineexec", "executable": "cmd", "args": "/c echo hello-from-wine"}},
        ],
    });
    let api = api::Installer {
        name: "Cellier Test".into(),
        game_slug: "cellier-test".into(),
        slug: "cellier-test-wine".into(),
        runner: "wine".into(),
        script,
        ..Default::default()
    };
    let mut inst = Install::from_installer(&api, &settings, &[]).unwrap();
    inst.id = "cellier-test-run".into();
    let mut s = Session::new(inst, Arc::new(|| {}));
    s.begin(&settings, &runners);
    let start = std::time::Instant::now();
    while !matches!(s.inst.phase, Phase::Finish | Phase::Failed { .. }) && start.elapsed().as_secs() < 600 {
        s.poll(&settings, &runners);
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    for l in &s.log {
        println!("| {l}");
    }
    println!("phase: {:?}", s.inst.phase);
    assert_eq!(s.inst.phase, Phase::Finish);
    let user_reg = std::fs::read_to_string(s.inst.target.join("user.reg")).unwrap();
    assert!(user_reg.contains("Software\\\\Cellier") && user_reg.contains("\"test\"=\"ok\""));
    assert!(std::fs::read_to_string(s.inst.target.join("hello.txt")).unwrap().ends_with("cellier-test"));
    let c = s.candidates(&settings, &runners);
    println!("candidates: {:?}", c.iter().take(3).collect::<Vec<_>>());
    assert_eq!(c[0].source, exe::Source::Script);
    let _ = std::fs::remove_file(s.inst.file());
}

#[cfg(test)]
#[test]
fn dependencies() {
    let sc2 = api::Installer {
        name: "StarCraft II".into(),
        game_slug: "starcraft-ii".into(),
        runner: "wine".into(),
        script: serde_json::json!({"requires": "battlenet-standard", "game": {"exe": "drive_c/b.exe", "prefix": "$GAMEDIR"}}),
        dependencies: vec![vec![api::Installer {
            name: "Battle.net".into(),
            game_slug: "battlenet".into(),
            slug: "battlenet-standard".into(),
            runner: "wine".into(),
            script: serde_json::json!({"files": [{"setup": "N/A:Setup"}], "installer": [{"task": {"name": "create_prefix"}}]}),
            ..Default::default()
        }]],
        ..Default::default()
    };
    let settings = Settings { games_dir: "/g".into(), ..Default::default() };
    // Battle.net absent : son script passe d'abord.
    let i = Install::from_installer(&sc2, &settings, &[]).unwrap();
    assert_eq!((i.steps.len(), i.files.len(), i.target.as_path()), (1, 1, Path::new("/g/starcraft-ii")));
    // Battle.net installé : on s'installe dans son préfixe, sans étape.
    let bnet = Game {
        slug: "battlenet".into(),
        prefix: "/g/battlenet".into(),
        platform: Platform::Windows,
        ..Default::default()
    };
    let i = Install::from_installer(&sc2, &settings, &[bnet]).unwrap();
    assert_eq!((i.steps.len(), i.target.as_path()), (0, Path::new("/g/battlenet")));
    // Dépendance introuvable : erreur claire.
    let lone = api::Installer { dependencies: vec![], ..sc2 };
    assert!(Install::from_installer(&lone, &settings, &[]).is_err());
}
