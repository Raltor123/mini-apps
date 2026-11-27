//! Recherche, informations et téléchargement en lançant `yt-dlp`.
//!
//! yt-dlp suit les changements de YouTube bien plus vite que n'importe quelle
//! réimplémentation : on le lance comme programme externe, et on lit son
//! JSON et sa progression.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::video::{Resolved, Video};

/// Débit visé pour les MP3 (VBR de LAME : 0 = meilleur, 9 = pire ; 2 ≈ 190 kb/s,
/// au-delà de la qualité du flux YouTube).
const MP3_QUALITY: &str = "2";

/// Comment lancer yt-dlp.
#[derive(Clone, Debug)]
pub struct Engine {
    /// `yt-dlp`, ou l'interpréteur Python qui le lance (Android).
    pub program: PathBuf,
    /// Arguments placés avant les nôtres (`yt-dlp.zip` après Python…).
    pub prefix: Vec<OsString>,
    /// Variables d'environnement ajoutées.
    pub env: Vec<(OsString, OsString)>,
    /// Dossier (ou chemin) de ffmpeg, s'il n'est pas dans le `PATH`.
    pub ffmpeg: Option<PathBuf>,
    /// Moteurs JavaScript à activer en plus de deno (le seul par défaut) :
    /// YouTube impose des défis en JavaScript pour lire les flux.
    pub js_runtimes: Vec<String>,
    /// Laisse yt-dlp télécharger depuis GitHub le script qui résout ces
    /// défis (`--remote-components ejs:github`), s'il n'est pas installé.
    pub remote_components: bool,
    /// Où yt-dlp met ses fichiers intermédiaires (`-P temp:`) ; sinon à côté
    /// du fichier final. Sur Android, le dossier Musique n'accepte que des
    /// fichiers de son.
    pub temp_dir: Option<PathBuf>,
    /// yt-dlp peut se mettre à jour lui-même (`-U`) : il est à nous, pas à
    /// la distribution.
    pub updatable: bool,
}

/// Cherche `name` dans le `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

impl Engine {
    /// Le `yt-dlp` du `PATH`, avec les moteurs JavaScript installés.
    pub fn detect() -> Option<Engine> {
        let program = which("yt-dlp")?;
        // deno est activé d'office ; sinon on prend le premier présent.
        let js_runtimes = if which("deno").is_some() {
            vec![]
        } else {
            ["node", "bun", "qjs"]
                .iter()
                .find(|r| which(r).is_some())
                .map(|r| vec![if *r == "qjs" { "quickjs".to_string() } else { r.to_string() }])
                .unwrap_or_default()
        };
        Some(Engine {
            program,
            prefix: vec![],
            env: vec![],
            ffmpeg: None,
            js_runtimes,
            remote_components: false,
            temp_dir: None,
            updatable: false,
        })
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.prefix);
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd.stdin(Stdio::null());
        cmd.args(["--no-colors", "--ignore-config", "--no-warnings"]);
        for runtime in &self.js_runtimes {
            cmd.args(["--js-runtimes", runtime]);
        }
        if self.remote_components {
            cmd.args(["--remote-components", "ejs:github"]);
        }
        if let Some(ffmpeg) = &self.ffmpeg {
            cmd.arg("--ffmpeg-location").arg(ffmpeg);
        }
        cmd
    }

    /// Lance yt-dlp et lit le JSON qu'il écrit.
    fn json(&self, args: &[&str]) -> Result<Value, String> {
        let output = self.command().args(args).output().map_err(|e| spawn_error(&self.program, e))?;
        if !output.status.success() {
            return Err(error_from(&String::from_utf8_lossy(&output.stderr)));
        }
        serde_json::from_slice(&output.stdout).map_err(|e| format!("yt-dlp: {e}"))
    }

    /// ffmpeg tel que yt-dlp le lance.
    pub fn ffmpeg(&self) -> crate::cut::Ffmpeg {
        crate::cut::Ffmpeg::at(self.ffmpeg.as_deref()).with_env(self.env.clone())
    }

    /// Version de yt-dlp.
    pub fn version(&self) -> Result<String, String> {
        let output = self.command().arg("--version").output().map_err(|e| spawn_error(&self.program, e))?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Met yt-dlp à jour (dernière version publiée) ; rend sa dernière ligne.
    pub fn update(&self) -> Result<String, String> {
        let output = self.command().arg("-U").output().map_err(|e| spawn_error(&self.program, e))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            return Err(error_from(&format!("{text}\n{}", String::from_utf8_lossy(&output.stderr))));
        }
        Ok(text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_string())
    }

    /// Les `count` premiers résultats de la recherche YouTube.
    pub fn search(&self, query: &str, count: usize) -> Result<Vec<Video>, String> {
        let target = format!("ytsearch{count}:{query}");
        let json = self.json(&["--flat-playlist", "-J", "--", &target])?;
        let entries = json.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(entries.iter().filter_map(Video::from_json).collect())
    }

    /// Ce que désigne un lien : une vidéo (tous ses détails) ou une playlist
    /// (la liste de ses vidéos).
    pub fn resolve(&self, url: &str) -> Result<Resolved, String> {
        let json = self.json(&["--flat-playlist", "-J", "--no-playlist", "-f", "bestaudio/best", "--", url])?;
        Resolved::from_json(&json).ok_or_else(|| "yt-dlp : réponse illisible".to_string())
    }

    /// Télécharge une vidéo ou son son seul ; rend le chemin du fichier.
    ///
    /// `progress` reçoit l'avancement ; `cancel` arrête yt-dlp (les fichiers
    /// partiels sont alors effacés).
    pub fn download(
        &self,
        req: &Request,
        progress: &mut dyn FnMut(Progress),
        cancel: &AtomicBool,
    ) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&req.out_dir).map_err(|e| format!("{}: {e}", req.out_dir.display()))?;
        let mut cmd = self.command();
        // Avant les arguments de la requête, qui finissent par `-- lien`.
        if let Some(temp) = &self.temp_dir {
            let mut arg = OsString::from("temp:");
            arg.push(temp);
            cmd.arg("-P").arg(arg);
        }
        cmd.args(req.args());
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| spawn_error(&self.program, e))?;

        // stderr : lu à part, on n'en garde que la fin pour les erreurs.
        let stderr_text = Arc::new(Mutex::new(String::new()));
        let stderr_thread = child.stderr.take().map(|mut err| {
            let text = Arc::clone(&stderr_text);
            std::thread::spawn(move || {
                let mut buf = String::new();
                let _ = err.read_to_string(&mut buf);
                *text.lock().unwrap() = buf;
            })
        });

        // stdout : lu dans un fil, pour pouvoir surveiller l'annulation ici.
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let stdout = child.stdout.take().expect("stdout");
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        let mut file = None;
        let mut stream = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                remove_partial(&req.out_dir, &req.file_stem);
                return Err(CANCELLED.to_string());
            }
            match rx.recv_timeout(Duration::from_millis(150)) {
                Ok(line) => {
                    if let Some(rest) = line.strip_prefix(FILE_MARK) {
                        file = Some(PathBuf::from(rest.trim()));
                    } else if let Some(p) = parse_progress(&line) {
                        progress(Progress::Downloading { stream, fraction: p.0, speed: p.1, eta: p.2 });
                    } else if line.starts_with("[download] Destination:") {
                        stream += 1;
                    } else if line.starts_with("[ExtractAudio]") || line.starts_with("[Merger]") {
                        progress(Progress::Converting);
                    } else if line.starts_with("[download] Downloading") || line.contains("Downloading 1 time ranges") {
                        progress(Progress::Started);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if let Some(t) = stderr_thread {
            let _ = t.join();
        }
        let stderr = stderr_text.lock().unwrap().clone();
        if !status.success() {
            return Err(error_from(&stderr));
        }
        file.filter(|f| f.exists()).ok_or_else(|| error_from(&stderr))
    }
}

/// Âge en jours d'une version de yt-dlp (`2025.11.12`, `2026.10.21.1`), à
/// la date `today` (jours depuis 1970).
pub fn version_age(version: &str, today: i64) -> Option<i64> {
    let mut parts = version.trim().split('.').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Jours depuis 1970 (calendrier grégorien).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(today - (era * 146097 + doe - 719468))
}

/// Jours depuis 1970, aujourd'hui.
pub fn today() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64 / 86400)
}

/// Message d'erreur d'un téléchargement annulé.
pub const CANCELLED: &str = "cancelled";

const FILE_MARK: &str = "GLANEUR_FILE ";
const PROGRESS_MARK: &str = "GLANEUR_PROGRESS ";

fn spawn_error(program: &Path, e: std::io::Error) -> String {
    format!("{} : {e}", program.display())
}

/// La dernière ligne `ERROR:` de yt-dlp, sinon la dernière ligne.
fn error_from(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let line = lines.iter().rev().find(|l| l.starts_with("ERROR:")).or(lines.last()).copied().unwrap_or("yt-dlp");
    line.trim_start_matches("ERROR:").trim().to_string()
}

/// `GLANEUR_PROGRESS téléchargé total estimé vitesse reste` → (fraction,
/// vitesse en o/s, secondes restantes).
fn parse_progress(line: &str) -> Option<(Option<f32>, Option<f64>, Option<f64>)> {
    let rest = line.strip_prefix(PROGRESS_MARK)?;
    let nums: Vec<Option<f64>> = rest.split_whitespace().map(|s| s.parse::<f64>().ok()).collect();
    let get = |i: usize| nums.get(i).copied().flatten();
    let total = get(1).or(get(2)).filter(|t| *t > 0.0);
    let fraction = match (get(0), total) {
        (Some(done), Some(total)) => Some((done / total).clamp(0.0, 1.0) as f32),
        _ => None,
    };
    Some((fraction, get(3), get(4)))
}

/// Efface les fichiers partiels d'un téléchargement annulé.
fn remove_partial(dir: &Path, stem: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let partial = [".part", ".ytdl", ".temp", ".webm", ".m4a", ".mp4"].iter().any(|ext| name.ends_with(ext))
            || name.contains(".part-Frag");
        if name.starts_with(stem) && partial {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Ce que l'on télécharge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    /// Le son seul (seul le flux audio est téléchargé), converti en MP3.
    Mp3,
    /// La vidéo, en MP4, au plus `max_height` lignes.
    Video { max_height: Option<u32> },
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Kind::Mp3 => "mp3",
            Kind::Video { .. } => "mp4",
        }
    }
}

/// Un téléchargement.
#[derive(Clone, Debug)]
pub struct Request {
    pub url: String,
    pub kind: Kind,
    /// Seulement ce passage (secondes) ; seul lui est téléchargé.
    pub range: Option<(f64, f64)>,
    /// Coupe exacte de la vidéo (réencodée : plus lent). Toujours exacte pour
    /// un MP3.
    pub precise_cut: bool,
    pub out_dir: PathBuf,
    /// Nom du fichier, sans extension.
    pub file_stem: String,
}

impl Request {
    fn args(&self) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        let mut push = |s: &str| a.push(s.into());
        push("--no-playlist");
        push("--newline");
        push("--progress");
        push("--no-quiet");
        push("--progress-template");
        push(&format!(
            "download:{PROGRESS_MARK}%(progress.downloaded_bytes)s %(progress.total_bytes)s \
             %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s"
        ));
        push("--print");
        push(&format!("after_move:{FILE_MARK}%(filepath)s"));
        match self.kind {
            Kind::Mp3 => {
                for s in ["-f", "bestaudio/best", "-x", "--audio-format", "mp3", "--audio-quality", MP3_QUALITY] {
                    push(s);
                }
            }
            Kind::Video { max_height } => {
                // MP4 lisible partout : H.264 et AAC à résolution égale.
                let res = max_height.map_or("res".to_string(), |h| format!("res:{h}"));
                for s in ["-f", "bv*+ba/b", "-S", &format!("{res},vcodec:h264,acodec:aac"), "--merge-output-format"] {
                    push(s);
                }
                push("mp4");
                push("--embed-metadata");
            }
        }
        if let Some((start, end)) = self.range {
            push("--download-sections");
            push(&format!("*{start:.2}-{end:.2}"));
            // Sans réencodage, ffmpeg coupe au bloc près (jusqu'à 10 s
            // d'écart) ; réencoder le son seul est rapide.
            if self.precise_cut || self.kind == Kind::Mp3 {
                push("--force-keyframes-at-cuts");
            }
        }
        push("-P");
        push(&self.out_dir.to_string_lossy());
        push("-o");
        // `%` a un sens dans les modèles de yt-dlp.
        push(&format!("{}.%(ext)s", self.file_stem.replace('%', "%%")));
        push("--");
        push(&self.url);
        a
    }
}

/// Avancement d'un téléchargement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// yt-dlp a trouvé les flux et commence.
    Started,
    /// Flux n° `stream` (vidéo puis audio) ; fraction inconnue pour un
    /// passage découpé.
    Downloading { stream: usize, fraction: Option<f32>, speed: Option<f64>, eta: Option<f64> },
    /// Conversion en MP3 ou assemblage de la vidéo.
    Converting,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress("GLANEUR_PROGRESS 50 200 NA 1000.5 3"), Some((Some(0.25), Some(1000.5), Some(3.0))));
        assert_eq!(parse_progress("GLANEUR_PROGRESS 50 NA 100 NA NA"), Some((Some(0.5), None, None)));
        assert_eq!(parse_progress("GLANEUR_PROGRESS 50 NA NA NA NA"), Some((None, None, None)));
        assert_eq!(parse_progress("[download] 5%"), None);
    }

    #[test]
    fn ages() {
        // 2026-11-27 = jour 20784 depuis 1970.
        assert_eq!(version_age("2026.11.27", 20784), Some(0));
        assert_eq!(version_age("2025.11.12", 20784), Some(380));
        assert_eq!(version_age("2026.10.21.1", 20784), Some(37));
        assert_eq!(version_age("abc", 20784), None);
    }

    #[test]
    fn errors() {
        assert_eq!(
            error_from("WARNING: x\nERROR: [youtube] abc: Video unavailable\n"),
            "[youtube] abc: Video unavailable"
        );
        assert_eq!(error_from("boom\n"), "boom");
    }

    #[test]
    fn request_args() {
        let req = Request {
            url: "https://youtu.be/x".into(),
            kind: Kind::Mp3,
            range: Some((30.0, 45.5)),
            precise_cut: true,
            out_dir: "/tmp/m".into(),
            file_stem: "A - 100% B".into(),
        };
        let args: Vec<String> = req.args().iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let joined = args.join(" ");
        assert!(joined.contains("-x --audio-format mp3"));
        assert!(joined.contains("--download-sections *30.00-45.50"));
        assert!(joined.contains("--force-keyframes-at-cuts"), "sinon la coupe tombe au bloc près");
        assert!(joined.ends_with("-o A - 100%% B.%(ext)s -- https://youtu.be/x"));

        let video = Request { kind: Kind::Video { max_height: Some(720) }, precise_cut: false, ..req };
        let joined = video.args().iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        assert!(joined.contains("-S res:720,vcodec:h264,acodec:aac --merge-output-format mp4"));
        assert!(!joined.contains("--force-keyframes-at-cuts"));
    }
}
