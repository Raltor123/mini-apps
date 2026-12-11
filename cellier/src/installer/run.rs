//! Exécution d'une étape d'installation, dans un fil à part : commandes
//! des scripts Lutris (extraire, copier, lancer un programme dans le
//! préfixe, winetricks, registre…) et téléchargement des fichiers.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::Value;

use super::script::{FileItem, directive, substitute};
use crate::i18n::{tr, trf};
use crate::lutris::{pairs, text};
use crate::runner::{self, Launch, Program};
use crate::util::split_args;

pub enum Event {
    Log(String),
    /// Avancement (fraction si connue) et texte.
    Progress(Option<f32>, String),
    /// Fin de l'étape : fichiers dont le chemin a changé, ou l'erreur.
    Done(Result<Vec<(String, PathBuf)>, String>),
}

/// Ce dont une étape a besoin.
#[derive(Clone)]
pub struct Ctx {
    /// Contexte Wine (préfixe, Proton…) ; `None` pour un jeu Linux.
    pub launch: Option<Launch>,
    pub target: PathBuf,
    pub cache: PathBuf,
    pub vars: HashMap<String, String>,
    pub files: HashMap<String, PathBuf>,
    /// Variables d'environnement du script (`system.env`).
    pub env: Vec<(String, String)>,
    pub log_file: PathBuf,
}

/// Une étape en cours : ses messages, de quoi l'interrompre.
pub struct Worker {
    pub rx: Receiver<Event>,
    pgid: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    launch: Option<Launch>,
}

impl Worker {
    /// Interrompt l'étape : le programme lancé et tout ce qui tourne dans le préfixe.
    pub fn kill(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let pgid = self.pgid.load(Ordering::Relaxed);
        if pgid != 0 {
            // SAFETY : envoi d'un signal à un groupe de processus créé par nous.
            unsafe { libc::kill(-(pgid as i32), libc::SIGTERM) };
        }
        if let Some(l) = &self.launch {
            let _ = l.kill_command().stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

struct Runtime {
    ctx: Ctx,
    tx: Sender<Event>,
    pgid: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    log: Option<std::fs::File>,
    updated: Vec<(String, PathBuf)>,
}

fn start(
    ctx: Ctx,
    wake: impl Fn() + Send + 'static,
    work: impl FnOnce(&mut Runtime) -> Result<(), String> + Send + 'static,
) -> Worker {
    let (tx, rx) = channel();
    let pgid = Arc::new(AtomicU32::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let worker = Worker { rx, pgid: pgid.clone(), stop: stop.clone(), launch: ctx.launch.clone() };
    std::thread::spawn(move || {
        if let Some(dir) = ctx.log_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let log = std::fs::OpenOptions::new().create(true).append(true).open(&ctx.log_file).ok();
        let mut rt = Runtime { ctx, tx, pgid, stop, log, updated: Vec::new() };
        let result = work(&mut rt);
        let result = match result {
            Err(_) if rt.stop.load(Ordering::Relaxed) => Err(tr!("Stopped", "Interrompu").into()),
            r => r,
        };
        if let Err(e) = &result {
            rt.log(&format!("✖ {e}"));
        }
        let _ = rt.tx.send(Event::Done(result.map(|()| rt.updated)));
        wake();
    });
    worker
}

/// Lance une étape du script.
pub fn step(ctx: Ctx, step: Value, wake: impl Fn() + Send + 'static) -> Worker {
    start(ctx, wake, move |rt| rt.directive(&step))
}

/// Télécharge les fichiers du script qui sont sur le web.
pub fn downloads(
    ctx: Ctx,
    items: Vec<FileItem>,
    lutris_cache: Option<PathBuf>,
    slug: String,
    wake: impl Fn() + Send + 'static,
) -> Worker {
    start(ctx, wake, move |rt| {
        for item in items.into_iter().filter(|f| f.is_download() && f.path.as_ref().is_none_or(|p| !p.exists())) {
            // Fichier déjà téléchargé par Lutris (dossier de cache choisi dans Lutris).
            if let Some(dir) = &lutris_cache {
                let cached = dir.join(&slug).join(&item.id).join(&item.filename);
                if cached.is_file() {
                    rt.log(&trf!("{} : found in Lutris' cache", "{} : trouvé dans le cache de Lutris", item.filename));
                    rt.updated.push((item.id.clone(), cached));
                    continue;
                }
            }
            let dest = rt.ctx.cache.join("files").join(&item.id).join(&item.filename);
            if !dest.is_file() {
                rt.log(&trf!("Downloading {}", "Téléchargement de {}", item.url));
                let tx = rt.tx.clone();
                let name = item.filename.clone();
                let progress = move |done: u64, total: Option<u64>| {
                    let mb = done as f64 / 1e6;
                    let (frac, text) = match total {
                        Some(t) if t > 0 => {
                            (Some(done as f32 / t as f32), format!("{name} — {mb:.1} / {:.1} Mo", t as f64 / 1e6))
                        }
                        _ => (None, format!("{name} — {mb:.1} Mo")),
                    };
                    let _ = tx.send(Event::Progress(frac, text));
                };
                crate::api::download(&item.url, &dest, &progress, &rt.stop)?;
            }
            rt.updated.push((item.id.clone(), dest));
        }
        Ok(())
    })
}

/// Lance un programme dans le préfixe (outil, .exe en plus) et attend sa fin.
pub fn program(ctx: Ctx, program: Program, wake: impl Fn() + Send + 'static) -> Worker {
    start(ctx, wake, move |rt| rt.wine(&program))
}

fn param(p: &Value, key: &str) -> Option<String> {
    p.get(key).and_then(text).filter(|s| !s.is_empty())
}

impl Runtime {
    fn log(&mut self, line: &str) {
        if let Some(f) = &mut self.log {
            let _ = writeln!(f, "{line}");
        }
        let _ = self.tx.send(Event::Log(line.to_string()));
    }

    fn sub(&self, s: &str) -> String {
        let mut vars = self.ctx.vars.clone();
        for (id, p) in &self.ctx.files {
            vars.insert(id.clone(), p.to_string_lossy().into_owned());
        }
        for (id, p) in &self.updated {
            vars.insert(id.clone(), p.to_string_lossy().into_owned());
        }
        substitute(s, &vars)
    }

    /// Chemin d'un fichier du script (son identifiant) ou d'un chemin avec variables.
    fn file(&self, id: &str) -> PathBuf {
        if let Some((_, p)) = self.updated.iter().rev().find(|(k, _)| k == id) {
            return p.clone();
        }
        if let Some(p) = self.ctx.files.get(id).or_else(|| self.ctx.files.get(&id.replace('-', "_"))) {
            return p.clone();
        }
        PathBuf::from(self.sub(id))
    }

    fn directive(&mut self, step: &Value) -> Result<(), String> {
        let (name, p) = directive(step);
        self.log(&format!("▶ {}", super::script::describe(step)));
        match name.as_str() {
            "task" => self.task(&p),
            "execute" => self.execute(&p),
            "extract" => {
                let src = param(&p, "file").or_else(|| param(&p, "src")).ok_or("extract: file ?")?;
                let src = self.file(&src);
                let dst = param(&p, "dst").map_or_else(|| self.ctx.target.clone(), |d| PathBuf::from(self.sub(&d)));
                let format = param(&p, "format");
                let nomerge = p.get("nomerge").is_some();
                self.extract(&src, &dst, format.as_deref(), !nomerge)
            }
            "merge" | "copy" => {
                let (src, dst) = self.src_dst(&p)?;
                if !src.exists() {
                    return if p.get("optional").is_some() {
                        Ok(())
                    } else {
                        Err(trf!("{} does not exist", "{} n'existe pas", src.display()))
                    };
                }
                std::fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
                if src.is_file() {
                    let dest = dst.join(src.file_name().unwrap_or_default());
                    if src.parent() != Some(&dst) {
                        std::fs::copy(&src, &dest).map_err(|e| e.to_string())?;
                    }
                    let id = param(&p, "src").unwrap_or_default();
                    if self.ctx.files.contains_key(&id) {
                        self.updated.push((id, dest));
                    }
                    return Ok(());
                }
                copy_tree(&src, &dst).map_err(|e| format!("{} → {} : {e}", src.display(), dst.display()))?;
                if p.get("remove_source").is_some() {
                    let _ = std::fs::remove_dir_all(&src);
                }
                Ok(())
            }
            "move" => {
                let (src, dst) = self.src_dst(&p)?;
                if !src.exists() {
                    return if p.get("optional").is_some() {
                        Ok(())
                    } else {
                        Err(trf!("{} does not exist", "{} n'existe pas", src.display()))
                    };
                }
                let dest = if dst.is_dir() { dst.join(src.file_name().unwrap_or_default()) } else { dst };
                if src.is_file() && dest.exists() {
                    return Ok(());
                }
                move_path(&src, &dest).map_err(|e| format!("{} → {} : {e}", src.display(), dest.display()))
            }
            "rename" => {
                let (src, dst) = self.src_dst(&p)?;
                if dst.is_dir() {
                    let _ = std::fs::remove_dir(&dst);
                }
                if dst.exists() {
                    return Err(trf!("{} already exists", "{} existe déjà", dst.display()));
                }
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                move_path(&src, &dst).map_err(|e| e.to_string())
            }
            "mkdir" => {
                let dir = self.sub(&text(&p).unwrap_or_default());
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())
            }
            "chmodx" => {
                let f = self.file(&text(&p).unwrap_or_default());
                make_executable(&f).map_err(|e| format!("{} : {e}", f.display()))
            }
            "write_file" => {
                let f = self.file(&param(&p, "file").ok_or("write_file: file ?")?);
                let content = self.sub(&param(&p, "content").unwrap_or_default());
                if let Some(dir) = f.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                let append = param(&p, "mode").is_some_and(|m| m.starts_with('a'));
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .append(append)
                    .truncate(!append)
                    .open(&f)
                    .map_err(|e| e.to_string())?;
                file.write_all(content.as_bytes()).map_err(|e| e.to_string())
            }
            "write_json" => {
                let f = self.file(&param(&p, "file").ok_or("write_json: file ?")?);
                let merge = p.get("merge").and_then(Value::as_bool).unwrap_or(true);
                let mut data = if merge {
                    std::fs::read(&f)
                        .ok()
                        .and_then(|d| serde_json::from_slice(&d).ok())
                        .unwrap_or(Value::Object(Default::default()))
                } else {
                    Value::Object(Default::default())
                };
                deep_merge(&mut data, &p["data"]);
                if let Some(dir) = f.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&f, serde_json::to_vec_pretty(&data).unwrap_or_default()).map_err(|e| e.to_string())
            }
            "write_config" => {
                let f = self.file(&param(&p, "file").ok_or("write_config: file ?")?);
                let mut data: Vec<(String, Vec<(String, String)>)> = Vec::new();
                if let Some(map) = p["data"].as_object() {
                    for (section, keys) in map {
                        data.push((section.clone(), pairs(keys).into_iter().map(|(k, v)| (k, self.sub(&v))).collect()));
                    }
                } else {
                    let s = param(&p, "section").unwrap_or_default();
                    let k = param(&p, "key").unwrap_or_default();
                    let v = self.sub(&p.get("value").and_then(text).unwrap_or_default());
                    data.push((s, vec![(k, v)]));
                }
                let merge = p.get("merge").and_then(Value::as_bool).unwrap_or(true);
                let old = if merge { std::fs::read_to_string(&f).unwrap_or_default() } else { String::new() };
                if let Some(dir) = f.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&f, ini_merge(&old, &data)).map_err(|e| e.to_string())
            }
            "substitute_vars" => {
                let f = self.file(&param(&p, "file").ok_or("substitute_vars: file ?")?);
                let content = std::fs::read_to_string(&f).map_err(|e| format!("{} : {e}", f.display()))?;
                std::fs::write(&f, self.sub(&content)).map_err(|e| e.to_string())
            }
            "autosetup_gog_game" | "install_or_extract" | "extract_or_run" => {
                let id = text(&p).or_else(|| param(&p, "file_id")).unwrap_or_default();
                let file = self.file(&id);
                let name = file.to_string_lossy().to_lowercase();
                if name.ends_with(".sh") {
                    // Installateur Linux de GOG : une archive zip après le script.
                    let tmp = self.ctx.cache.join("gog");
                    self.extract(&file, &tmp, Some("zip"), false)?;
                    let data = tmp.join("data/noarch");
                    copy_tree(&data, &self.ctx.target).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_dir_all(&tmp);
                    Ok(())
                } else if name.ends_with(".exe") || name.ends_with(".msi") {
                    self.wine(&Program::File(file, Vec::new()))
                } else {
                    let target = self.ctx.target.clone();
                    self.extract(&file, &target, None, true)
                }
            }
            "eject_disc" => Ok(()),
            other => Err(trf!(
                "The “{other}” command is not supported by cellier",
                "La commande « {other} » n'est pas prise en charge par cellier"
            )),
        }
    }

    fn src_dst(&self, p: &Value) -> Result<(PathBuf, PathBuf), String> {
        let src = param(p, "src").ok_or("src ?")?;
        let dst = param(p, "dst").ok_or("dst ?")?;
        let src = self.file(&src);
        let dst = PathBuf::from(self.sub(&dst));
        let trim = |p: PathBuf| PathBuf::from(p.to_string_lossy().trim_end_matches('/'));
        Ok((trim(src), trim(dst)))
    }

    fn launch_for(&self, p: &Value) -> Result<Launch, String> {
        let mut l = self.ctx.launch.clone().ok_or(tr!("This step needs Wine", "Cette étape demande Wine"))?;
        if let Some(prefix) = param(p, "prefix") {
            l.prefix = PathBuf::from(self.sub(&prefix));
        }
        if param(p, "arch").as_deref() == Some("win32") && l.runner.kind == runner::Kind::Wine {
            l.env.push(("WINEARCH".into(), "win32".into()));
        }
        l.env.extend(self.ctx.env.iter().cloned());
        Ok(l)
    }

    fn task(&mut self, p: &Value) -> Result<(), String> {
        let name = param(p, "name").unwrap_or_default();
        let name = name.rsplit('.').next().unwrap_or("").replace('-', "_");
        let accepted: Vec<i32> = param(p, "return_code").and_then(|c| c.parse().ok()).into_iter().collect();
        match name.as_str() {
            "create_prefix" => {
                let launch = self.launch_for(p)?;
                if let Some(parent) = launch.prefix.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::create_dir_all(&launch.prefix).map_err(|e| e.to_string())?;
                // umu sort parfois en erreur alors que le préfixe est bien créé :
                // comme Lutris, seul compte le résultat.
                let result = self.run_wine(&launch, &Program::CreatePrefix, None, &accepted);
                if !runner::prefix_exists(&launch.prefix) {
                    result?;
                    return Err(trf!(
                        "The prefix was not created in {}",
                        "Le préfixe n'a pas été créé dans {}",
                        launch.prefix.display()
                    ));
                }
                Ok(())
            }
            "wineexec" => {
                let exe = param(p, "executable").ok_or("wineexec: executable ?")?;
                let mut file = self.file(&exe);
                if file.is_relative() && !file.exists() {
                    let launch = self.launch_for(p)?;
                    file = [launch.prefix.join(&file), self.ctx.target.join(&file)]
                        .into_iter()
                        .find(|f| f.exists())
                        .unwrap_or(file);
                }
                let args: Vec<String> =
                    split_args(&param(p, "args").unwrap_or_default()).iter().map(|a| self.sub(a)).collect();
                let wd = param(p, "working_dir").map(|d| PathBuf::from(self.sub(&d)));
                let env: Vec<(String, String)> = pairs(&p["env"]).into_iter().map(|(k, v)| (k, self.sub(&v))).collect();
                let mut launch = self.launch_for(p)?;
                launch.env.extend(env);
                // Un .exe connu de Wine (`winecfg`, `regedit`) plutôt qu'un fichier.
                let program = if file.exists() || exe.contains('/') || file.is_absolute() {
                    Program::File(file, args)
                } else {
                    Program::Builtin(exe, args)
                };
                self.run_wine(&launch, &program, wd, &accepted)
            }
            "winetricks" => {
                let mut args = Vec::new();
                let silent =
                    p.get("silent").and_then(|v| v.as_bool().or_else(|| text(v).map(|t| t != "false"))).unwrap_or(true);
                if silent {
                    args.push("-q".to_string());
                }
                args.extend(split_args(&self.sub(&param(p, "app").unwrap_or_default())));
                let launch = self.launch_for(p)?;
                self.run_wine(&launch, &Program::Winetricks(args), None, &accepted)
            }
            "set_regedit" => {
                let path = self.sub(&param(p, "path").unwrap_or_default());
                let key = self.sub(&param(p, "key").unwrap_or_default());
                let value = p.get("value").and_then(text).map(|v| self.sub(&v));
                let kind = param(p, "type").unwrap_or_else(|| "REG_SZ".into());
                let reg = reg_file(&path, &key, value.as_deref(), &kind);
                self.import_reg(p, &reg)
            }
            "set_regedit_file" => {
                let f = self.file(&param(p, "filename").ok_or("filename ?")?);
                let launch = self.launch_for(p)?;
                self.run_wine(
                    &launch,
                    &Program::Builtin("regedit".into(), vec!["/S".into(), f.to_string_lossy().into()]),
                    None,
                    &[],
                )
            }
            "delete_registry_key" => {
                let key = self.sub(&param(p, "key").unwrap_or_default());
                self.import_reg(p, &format!("REGEDIT4\n\n[-{key}]\n"))
            }
            "winekill" => {
                let launch = self.launch_for(p)?;
                let _ = launch.kill_command().status();
                Ok(())
            }
            "winecfg" => {
                let launch = self.launch_for(p)?;
                self.run_wine(&launch, &Program::Builtin("winecfg".into(), Vec::new()), None, &[])
            }
            "eject_disc" => Ok(()),
            other => Err(trf!(
                "The “{other}” task is not supported by cellier",
                "La tâche « {other} » n'est pas prise en charge par cellier"
            )),
        }
    }

    fn import_reg(&mut self, p: &Value, content: &str) -> Result<(), String> {
        let file = self.ctx.cache.join("cellier.reg");
        std::fs::create_dir_all(&self.ctx.cache).map_err(|e| e.to_string())?;
        std::fs::write(&file, content).map_err(|e| e.to_string())?;
        let launch = self.launch_for(p)?;
        let r = self.run_wine(
            &launch,
            &Program::Builtin("regedit".into(), vec!["/S".into(), file.to_string_lossy().into()]),
            None,
            &[],
        );
        let _ = std::fs::remove_file(&file);
        r
    }

    /// Programme dans le préfixe du contexte (outil, .exe en plus).
    fn wine(&mut self, program: &Program) -> Result<(), String> {
        let launch = self.launch_for(&Value::Null)?;
        self.run_wine(&launch, program, None, &[])
    }

    fn run_wine(
        &mut self,
        launch: &Launch,
        program: &Program,
        wd: Option<PathBuf>,
        accepted: &[i32],
    ) -> Result<(), String> {
        let mut cmd = launch.command(program)?;
        let wd = wd.filter(|d| d.is_dir()).or_else(|| match program {
            Program::File(f, _) => f.parent().map(Path::to_path_buf).filter(|d| d.is_dir()),
            _ => None,
        });
        cmd.current_dir(
            wd.unwrap_or_else(|| if self.ctx.target.is_dir() { self.ctx.target.clone() } else { crate::paths::home() }),
        );
        self.run(cmd, accepted)?;
        if launch.needs_wait() {
            // Wine rend la main avant la fin des programmes lancés par l'installateur.
            let _ = launch.wait_command().status();
        }
        Ok(())
    }

    fn execute(&mut self, p: &Value) -> Result<(), String> {
        let mut cmd;
        if let Some(c) = p.as_str().map(str::to_string).or_else(|| param(p, "command")) {
            cmd = Command::new("bash");
            cmd.arg("-c").arg(self.sub(c.trim()));
        } else {
            let file = self.file(&param(p, "file").ok_or("execute: file ?")?);
            if file.exists() && !runner::is_executable(&file) {
                let _ = make_executable(&file);
            }
            cmd = Command::new(&file);
            cmd.args(split_args(&param(p, "args").unwrap_or_default()).iter().map(|a| self.sub(a)));
        }
        cmd.envs(self.ctx.env.iter().cloned());
        cmd.envs(pairs(&p["env"]).into_iter().map(|(k, v)| (k, self.sub(&v))));
        let wd = param(p, "working_dir").map(|d| PathBuf::from(self.sub(&d))).filter(|d| d.is_dir());
        let target = self.ctx.target.clone();
        std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        cmd.current_dir(wd.unwrap_or(target));
        let accepted: Vec<i32> = param(p, "return_code").and_then(|c| c.parse().ok()).into_iter().collect();
        self.run(cmd, &accepted)
    }

    /// Lance une commande, journalise ses sorties, attend sa fin.
    fn run(&mut self, mut cmd: Command, accepted: &[i32]) -> Result<(), String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(tr!("Stopped", "Interrompu").into());
        }
        let shown: Vec<String> = std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.log(&format!("$ {}", shown.join(" ")));
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        let mut child = cmd.spawn().map_err(|e| format!("{} : {e}", shown[0]))?;
        self.pgid.store(child.id(), Ordering::Relaxed);
        let mut readers = Vec::new();
        for out in [
            child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
            child.stderr.take().map(|e| Box::new(e) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = self.tx.clone();
            let file = self.ctx.log_file.clone();
            readers.push(std::thread::spawn(move || {
                let mut log = std::fs::OpenOptions::new().append(true).open(file).ok();
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(f) = &mut log {
                        let _ = writeln!(f, "{line}");
                    }
                    let _ = tx.send(Event::Log(line));
                }
            }));
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        self.pgid.store(0, Ordering::Relaxed);
        for r in readers {
            let _ = r.join();
        }
        if self.stop.load(Ordering::Relaxed) {
            return Err(tr!("Stopped", "Interrompu").into());
        }
        match status.code() {
            Some(0) => Ok(()),
            Some(c) if accepted.contains(&c) => Ok(()),
            Some(c) => Err(trf!("{} ended with code {c}", "{} s'est terminé avec le code {c}", shown[0])),
            None => Err(trf!("{} was stopped by a signal", "{} a été arrêté par un signal", shown[0])),
        }
    }

    /// Extrait une archive dans `dst`. Si elle ne contient qu'un dossier et
    /// que `merge_single`, c'est le contenu de ce dossier qui va dans `dst`.
    fn extract(&mut self, src: &Path, dst: &Path, format: Option<&str>, merge_single: bool) -> Result<(), String> {
        if !src.exists() {
            return Err(trf!("{} does not exist", "{} n'existe pas", src.display()));
        }
        std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        let tmp = dst.join(format!(".cellier-extract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let name = src.to_string_lossy().to_lowercase();
        let kind = format.map(str::to_lowercase).unwrap_or_else(|| {
            let exts = [
                (".tar.gz", "tar"),
                (".tgz", "tar"),
                (".tar.xz", "tar"),
                (".txz", "tar"),
                (".tar.bz2", "tar"),
                (".tbz2", "tar"),
                (".tar.zst", "tar"),
                (".tar", "tar"),
                (".zip", "zip"),
                (".sh", "zip"),
            ];
            exts.iter().find(|(e, _)| name.ends_with(e)).map_or("7z", |(_, k)| k).to_string()
        });
        let mut cmd;
        let mut accepted = vec![];
        match kind.as_str() {
            "zip" => {
                cmd = Command::new("unzip");
                cmd.args(["-o", "-q"]).arg(src).arg("-d").arg(&tmp);
                // 1 : avertissements (données avant l'archive, comme dans les .sh de GOG).
                accepted.push(1);
            }
            "tar" | "tgz" | "txz" | "gzip" | "bz2" => {
                cmd = Command::new("tar");
                cmd.arg("-xf").arg(src).arg("-C").arg(&tmp);
            }
            "gog" | "innosetup" | "inno" => {
                let inno = runner::find_in_path("innoextract")
                    .or_else(|| {
                        Some(crate::paths::data_home().join("lutris/runtime/innoextract/innoextract"))
                            .filter(|p| p.is_file())
                    })
                    .ok_or(tr!(
                        "innoextract is needed (pacman -S innoextract)",
                        "innoextract est nécessaire (pacman -S innoextract)"
                    ))?;
                cmd = Command::new(inno);
                cmd.args(["-g", "-d"]).arg(&tmp).arg(src);
            }
            _ => {
                cmd = Command::new("7z");
                cmd.args(["x", "-y", "-aoa"]).arg(format!("-o{}", tmp.display())).arg(src);
            }
        }
        self.log(&trf!("Extracting {}", "Extraction de {}", src.display()));
        let result = self.run(cmd, &accepted);
        if let Err(e) = result {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let mut root = tmp.clone();
        if kind == "gog" && tmp.join("app").is_dir() {
            root = tmp.join("app");
        }
        if merge_single {
            let entries: Vec<_> = std::fs::read_dir(&root).map_err(|e| e.to_string())?.flatten().collect();
            if entries.len() == 1 && entries[0].path().is_dir() {
                root = entries[0].path();
            }
        }
        let r = merge_into(&root, dst).map_err(|e| e.to_string());
        let _ = std::fs::remove_dir_all(&tmp);
        r
    }
}

/// Contenu d'un fichier `.reg` qui met (ou efface, sans valeur) une valeur du registre.
pub fn reg_file(path: &str, key: &str, value: Option<&str>, kind: &str) -> String {
    let path = path.replace('/', "\\");
    let formatted = match value {
        None => "-".to_string(),
        Some(v) => match kind {
            "REG_DWORD" => format!("dword:{v}"),
            "REG_BINARY" => format!("hex:{}", v.replace(' ', ",")),
            "REG_EXPAND_SZ" => format!("hex(2):{v}"),
            "REG_MULTI_SZ" => format!("hex(7):{v}"),
            _ => format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")),
        },
    };
    format!("REGEDIT4\n\n[{path}]\n\"{key}\"={formatted}\n")
}

/// Fusionne `patch` dans `base` (objets imbriqués), comme Lutris.
fn deep_merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                deep_merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// Met des clés dans un fichier INI en gardant le reste.
pub fn ini_merge(old: &str, data: &[(String, Vec<(String, String)>)]) -> String {
    let mut sections: Vec<(String, Vec<String>)> = vec![(String::new(), Vec::new())];
    for line in old.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            sections.push((t[1..t.len() - 1].to_string(), Vec::new()));
        } else {
            sections.last_mut().unwrap().1.push(line.to_string());
        }
    }
    for (section, keys) in data {
        let i = match sections.iter().position(|(s, _)| s == section) {
            Some(i) => i,
            None => {
                sections.push((section.clone(), Vec::new()));
                sections.len() - 1
            }
        };
        for (k, v) in keys {
            let lines = &mut sections[i].1;
            let found = lines.iter().position(|l| l.split_once('=').is_some_and(|(lk, _)| lk.trim() == k));
            let line = format!("{k}={v}");
            match found {
                Some(j) => lines[j] = line,
                None => {
                    // Avant les lignes vides de fin de section.
                    let at = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |j| j + 1);
                    lines.insert(at, line);
                }
            }
        }
    }
    let mut out = String::new();
    for (i, (name, lines)) in sections.iter().enumerate() {
        if i > 0 {
            out.push_str(&format!("[{name}]\n"));
        }
        for l in lines {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

pub fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = std::fs::metadata(path)?.permissions();
    perm.set_mode(perm.mode() | 0o755);
    std::fs::set_permissions(path, perm)
}

/// Copie récursive de `src` dans `dst` (les fichiers existants sont remplacés).
pub fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else if ty.is_symlink() {
            let link = std::fs::read_link(entry.path())?;
            let _ = std::fs::remove_file(&to);
            std::os::unix::fs::symlink(link, &to)?;
        } else {
            let _ = std::fs::remove_file(&to);
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

/// Déplace le contenu de `src` dans `dst`, en fusionnant les dossiers.
fn merge_into(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() && to.is_dir() {
            merge_into(&entry.path(), &to)?;
        } else {
            if to.is_dir() {
                std::fs::remove_dir_all(&to)?;
            }
            move_path(&entry.path(), &to)?;
        }
    }
    Ok(())
}

/// Renomme, ou copie puis supprime entre deux systèmes de fichiers.
fn move_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    if std::fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    if src.is_dir() {
        copy_tree(src, dst)?;
        std::fs::remove_dir_all(src)
    } else {
        std::fs::copy(src, dst)?;
        std::fs::remove_file(src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry() {
        assert_eq!(
            reg_file("HKEY_CURRENT_USER/Software/Wine/Direct3D", "renderer", Some("vulkan"), "REG_SZ"),
            "REGEDIT4\n\n[HKEY_CURRENT_USER\\Software\\Wine\\Direct3D]\n\"renderer\"=\"vulkan\"\n"
        );
        assert!(reg_file("K", "v", Some("00000001"), "REG_DWORD").ends_with("\"v\"=dword:00000001\n"));
        assert!(reg_file("K", "v", None, "REG_SZ").ends_with("\"v\"=-\n"));
    }

    #[test]
    fn ini() {
        let old = "top=1\n[Video]\nWidth=800\n\n[Audio]\nVol=3\n";
        let data = vec![
            ("Video".to_string(), vec![("Width".to_string(), "1920".to_string()), ("Height".into(), "1080".into())]),
            ("New".into(), vec![("a".into(), "b".into())]),
        ];
        assert_eq!(ini_merge(old, &data), "top=1\n[Video]\nWidth=1920\nHeight=1080\n\n[Audio]\nVol=3\n[New]\na=b\n");
    }

    #[test]
    fn json_merge() {
        let mut a = serde_json::json!({"a": {"b": 1, "c": 2}, "d": 1});
        deep_merge(&mut a, &serde_json::json!({"a": {"b": 5}, "e": [1]}));
        assert_eq!(a, serde_json::json!({"a": {"b": 5, "c": 2}, "d": 1, "e": [1]}));
    }

    #[test]
    fn extract_and_merge() {
        let dir = std::env::temp_dir().join(format!("cellier-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src/Game");
        std::fs::create_dir_all(src.join("data")).unwrap();
        std::fs::write(src.join("game.exe"), b"x").unwrap();
        std::fs::write(src.join("data/a.pak"), b"y").unwrap();
        let archive = dir.join("game.tar.gz");
        assert!(
            Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(dir.join("src"))
                .arg("Game")
                .status()
                .unwrap()
                .success()
        );
        let (tx, _rx) = channel();
        let ctx = Ctx {
            launch: None,
            target: dir.join("target"),
            cache: dir.join("cache"),
            vars: HashMap::new(),
            files: HashMap::new(),
            env: Vec::new(),
            log_file: dir.join("log"),
        };
        let mut rt =
            Runtime { ctx, tx, pgid: Default::default(), stop: Default::default(), log: None, updated: Vec::new() };
        let target = dir.join("target");
        rt.extract(&archive, &target, None, true).unwrap();
        assert!(target.join("game.exe").is_file() && target.join("data/a.pak").is_file());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
