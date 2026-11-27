//! Glaneur (bureau) : chercher sur YouTube, télécharger une vidéo ou son son
//! seul en MP3, avec les métadonnées du morceau.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use eframe::egui;
use glaneur_core::ytdlp::{Engine, which};
use glaneur_ui::i18n::{self, Lang};
use glaneur_ui::{App, Fades, Platform, Playback, tr};

fn home() -> PathBuf {
    env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `$XDG_CONFIG_HOME/glaneur`.
fn config_dir() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("glaneur")
}

/// Dossier XDG de l'utilisateur (`MUSIC`, `VIDEOS`), d'après
/// `~/.config/user-dirs.dirs` ; sinon `~/<fallback>`.
fn user_dir(key: &str, fallback: &str) -> PathBuf {
    let file = config_dir().parent().map(|c| c.join("user-dirs.dirs"));
    let text = file.and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let var = format!("XDG_{key}_DIR=");
    text.lines()
        .filter_map(|l| l.trim().strip_prefix(&var))
        .map(|v| v.trim_matches('"').replace("$HOME", &home().to_string_lossy()))
        .map(PathBuf::from)
        .find(|p| p.is_absolute() && p != &home())
        .unwrap_or_else(|| home().join(fallback))
}

/// Langue de la locale du système (`LANGUAGE`, puis `LC_ALL`,
/// `LC_MESSAGES`, `LANG`) ; anglais si elle n'est ni anglaise ni française.
fn system_lang() -> Lang {
    let var = |k: &str| env::var(k).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
    let languages = var("LANGUAGE").unwrap_or_default();
    languages.split(':').chain([locale.as_str()]).find_map(Lang::parse).unwrap_or(Lang::En)
}

/// Lecture par `ffplay` (fenêtre pour une vidéo, aucune pour le son).
struct FfPlay(Child);

impl Playback for FfPlay {
    fn is_playing(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for FfPlay {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Desktop;

impl Platform for Desktop {
    fn settings_file(&self) -> Option<PathBuf> {
        Some(config_dir().join("settings.json"))
    }

    fn cache_dir(&self) -> PathBuf {
        env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".cache"))
            .join("glaneur")
    }

    fn data_dir(&self) -> Option<PathBuf> {
        // $XDG_DATA_HOME/glaneur : la file des téléchargements, leur dossier
        // de travail.
        let base = env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".local/share"));
        Some(base.join("glaneur"))
    }

    fn lang_file(&self) -> Option<PathBuf> {
        Some(config_dir().join("language"))
    }

    fn default_music_dir(&self) -> PathBuf {
        user_dir("MUSIC", "Music")
    }

    fn default_video_dir(&self) -> PathBuf {
        user_dir("VIDEOS", "Videos")
    }

    fn engine(&self) -> Result<Engine, String> {
        let engine = Engine::detect()
            .ok_or_else(|| tr!("yt-dlp not found in PATH.", "yt-dlp introuvable dans le PATH.").to_string())?;
        if which("ffmpeg").is_none() {
            return Err(tr!("ffmpeg not found in PATH.", "ffmpeg introuvable dans le PATH.").to_string());
        }
        Ok(engine)
    }

    fn pick_folder(&self, start: &Path) -> Option<PathBuf> {
        rfd::FileDialog::new().set_directory(start).pick_folder()
    }

    fn can_pick_folder(&self) -> bool {
        true
    }

    fn open(&self, target: &str) {
        let _ = Command::new("xdg-open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    fn play(&self, file: &Path, start: f64, secs: f64, video: bool, fades: Option<Fades>) -> Option<Box<dyn Playback>> {
        let mut cmd = Command::new("ffplay");
        cmd.args(["-autoexit", "-loglevel", "quiet", "-ss", &format!("{start:.2}"), "-t", &format!("{secs:.2}")]);
        if let Some(f) = fades.and_then(|f| f.ffmpeg_filter()) {
            cmd.arg("-af").arg(f);
        }
        if video {
            cmd.args(["-window_title", "Glaneur", "-x", "640"]);
        } else {
            cmd.arg("-nodisp");
        }
        let child = cmd.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        Some(Box::new(FfPlay(child)))
    }

    fn can_play(&self) -> bool {
        which("ffplay").is_some()
    }
}

struct DesktopApp {
    app: App,
    /// `GLANEUR_SCREENSHOT=fichier.png` : capture de la fenêtre au bout de
    /// `GLANEUR_SCREENSHOT_AFTER` secondes (8 par défaut), puis quitte. Pour
    /// la documentation et les essais.
    screenshot: Option<(PathBuf, std::time::Instant, bool)>,
}

impl DesktopApp {
    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, at, asked)) = &mut self.screenshot else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        if *asked || std::time::Instant::now() < *at {
            return;
        }
        *asked = true;
        let (path, ctx2) = (path.clone(), ctx.clone());
        ctx.request_screenshot(move |image| {
            let [w, h] = image.size;
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            match image::RgbaImage::from_raw(w as u32, h as u32, bytes).map(|img| img.save(&path)) {
                Some(Ok(())) => eprintln!("{}", path.display()),
                other => eprintln!("capture : {other:?}"),
            }
            ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx2.request_repaint();
        });
    }
}

impl eframe::App for DesktopApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.app.shutdown();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
        let ctx = ui.ctx().clone();
        self.screenshot(&ctx);
    }
}

fn main() -> eframe::Result {
    let platform = Desktop;
    // `glaneur <recherche ou lien>` : lance la recherche, ouvre le lien ;
    // `glaneur --mp3 <lien>` : télécharge son MP3 (ceux d'une playlist).
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mp3 = args.first().is_some_and(|a| a == "--mp3");
    if mp3 {
        args.remove(0);
    }
    let text = args.join(" ");
    let screenshot = env::var_os("GLANEUR_SCREENSHOT").map(|f| {
        let after = env::var("GLANEUR_SCREENSHOT_AFTER").ok().and_then(|s| s.parse().ok()).unwrap_or(8.0);
        (PathBuf::from(f), std::time::Instant::now() + std::time::Duration::from_secs_f64(after), false)
    });
    i18n::set(platform.lang_file().as_deref().and_then(i18n::load).unwrap_or_else(system_lang));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Glaneur")
            .with_app_id("glaneur")
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([420.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Glaneur",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(egui::ThemePreference::System);
            let mut app = App::new(&cc.egui_ctx, Box::new(platform));
            if mp3 {
                app.download_mp3_of(&text);
            } else if !text.trim().is_empty() {
                app.open_text(&text);
            }
            Ok(Box::new(DesktopApp { app, screenshot }))
        }),
    )
}
