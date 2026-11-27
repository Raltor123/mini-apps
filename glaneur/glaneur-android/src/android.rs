//! Le démarrage sur Android et ce que l'interface demande au téléphone, par
//! JNI vers `MainActivity` (Java).

use std::path::{Path, PathBuf};

use glaneur_core::ytdlp::Engine;
use glaneur_ui::i18n::{self, Lang};
use glaneur_ui::text::{self, NativeInput};
use glaneur_ui::{App, Fades, KeepAlive, Platform, Playback};
use jni::objects::{JObject, JString};
use jni::refs::Global;
use jni::{Env, JValue, jni_sig, jni_str};
use winit::platform::android::activity::AndroidApp;

use crate::runtime::{self, Paths};

/// Appels à `MainActivity`.
#[derive(Clone)]
struct Java {
    app: AndroidApp,
}

// SAFETY : AndroidApp est partageable entre fils ; chaque appel JNI attache
// le fil courant.
unsafe impl Send for Java {}
unsafe impl Sync for Java {}

impl Java {
    fn call<T>(&self, f: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>) -> Option<T> {
        // SAFETY : pointeurs fournis par android-activity, valides tant que `app` l'est.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let result = vm.attach_current_thread(|env| {
            let raw = self.app.activity_as_ptr() as jni::sys::jobject;
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
            f(env, &activity)
        });
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                log::error!("JNI : {e}");
                None
            }
        }
    }

    /// Une méthode sans argument qui rend une chaîne (ou null).
    fn string(&self, method: &'static jni::strings::JNIStr) -> Option<String> {
        self.call(|env, activity| {
            let obj = env.call_method(activity, method, jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let s: JString = env.cast_local::<JString>(obj)?;
            Ok(Some(s.try_to_string(env)?))
        })
        .flatten()
    }

    fn paths(&self) -> Option<Paths> {
        self.string(jni_str!("paths")).as_deref().and_then(Paths::parse)
    }

    fn void_string(&self, method: &'static jni::strings::JNIStr, arg: &str) {
        self.call(|env, activity| {
            let arg = env.new_string(arg)?;
            env.call_method(activity, method, jni_sig!("(Ljava/lang/String;)V"), &[JValue::from(&arg)])?;
            Ok(())
        });
    }
}

impl NativeInput for Java {
    fn edit(&self, tag: &str, title: &str, initial: &str) {
        self.call(|env, activity| {
            let (tag, title, initial) = (env.new_string(tag)?, env.new_string(title)?, env.new_string(initial)?);
            env.call_method(
                activity,
                jni_str!("editText"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::from(&tag), JValue::from(&title), JValue::from(&initial)],
            )?;
            Ok(())
        });
    }

    fn poll(&self) -> Option<(String, Option<String>)> {
        let result = self.string(jni_str!("takeResult"))?;
        let mut parts = result.splitn(3, '\t');
        let tag = parts.next()?.to_string();
        let ok = parts.next() == Some("ok");
        Some((tag, ok.then(|| parts.next().unwrap_or("").to_string())))
    }
}

/// Service Android en arrière-plan pendant les téléchargements (avec sa
/// notification) : Android ne suspend pas l'appli.
impl KeepAlive for Java {
    fn set(&self, busy: usize) {
        let text = match busy {
            0 => String::new(),
            1 => glaneur_ui::tr!("1 download", "1 téléchargement").to_string(),
            n => glaneur_ui::trf!("{} downloads", "{} téléchargements", n),
        };
        self.call(|env, activity| {
            let text = env.new_string(&text)?;
            env.call_method(
                activity,
                jni_str!("keepAlive"),
                jni_sig!("(ILjava/lang/String;)V"),
                &[JValue::Int(busy as i32), JValue::from(&text)],
            )?;
            Ok(())
        });
    }
}

/// Lecture par le `MediaPlayer` d'Android.
struct JavaPlayback(Java);

impl Playback for JavaPlayback {
    fn is_playing(&mut self) -> bool {
        self.0
            .call(|env, activity| env.call_method(activity, jni_str!("isPlaying"), jni_sig!("()Z"), &[])?.z())
            .unwrap_or(false)
    }

    fn stop(&mut self) {
        self.0.call(|env, activity| {
            env.call_method(activity, jni_str!("stopPlayback"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }
}

struct Phone {
    java: Java,
    paths: Paths,
    engine: Result<Engine, String>,
    lang_file: PathBuf,
}

fn ms(secs: f64) -> i32 {
    (secs * 1000.0).round().clamp(0.0, i32::MAX as f64) as i32
}

impl Platform for Phone {
    fn settings_file(&self) -> Option<PathBuf> {
        Some(self.paths.files.join("settings.json"))
    }

    fn cache_dir(&self) -> PathBuf {
        // Pas dans le cache d'Android, qu'il vide quand il veut : ces
        // fichiers servent tant que le téléchargement est dans la liste.
        self.paths.files.join("originals")
    }

    fn data_dir(&self) -> Option<PathBuf> {
        Some(self.paths.files.clone())
    }

    fn keep_alive(&self) -> Option<std::sync::Arc<dyn KeepAlive>> {
        Some(std::sync::Arc::new(self.java.clone()))
    }

    fn lang_file(&self) -> Option<PathBuf> {
        Some(self.lang_file.clone())
    }

    fn default_music_dir(&self) -> PathBuf {
        self.paths.music.join("Glaneur")
    }

    fn default_video_dir(&self) -> PathBuf {
        self.paths.movies.join("Glaneur")
    }

    fn engine(&self) -> Result<Engine, String> {
        self.engine.clone()
    }

    fn open(&self, target: &str) {
        self.java.void_string(jni_str!("open"), target);
    }

    fn can_open_folder(&self) -> bool {
        false
    }

    fn request_folder(&self) -> bool {
        self.java
            .call(|env, activity| {
                env.call_method(activity, jni_str!("pickFolder"), jni_sig!("()V"), &[])?;
                Ok(())
            })
            .is_some()
    }

    fn picked_folder(&self) -> Option<Result<PathBuf, String>> {
        let answer = self.java.string(jni_str!("takeFolder"))?;
        let (status, value) = answer.split_once('\t').unwrap_or((&answer, ""));
        Some(match status {
            "ok" => Ok(PathBuf::from(value)),
            "cancel" => Err(String::new()),
            _ if value == "not-internal" => Err(glaneur_ui::tr!(
                "Choose a folder of the internal storage (not an SD card or the cloud).",
                "Choisissez un dossier du stockage interne (pas une carte SD ni le cloud)."
            )
            .to_string()),
            _ => Err(value.to_string()),
        })
    }

    fn storage_root(&self) -> Option<(String, PathBuf)> {
        // /storage/emulated/0 : le « stockage interne » des explorateurs,
        // de VLC…
        let root = self.paths.music.parent()?.to_path_buf();
        Some((glaneur_ui::tr!("Internal storage", "Stockage interne").to_string(), root))
    }

    fn play(
        &self,
        file: &Path,
        start: f64,
        secs: f64,
        _video: bool,
        fades: Option<Fades>,
    ) -> Option<Box<dyn Playback>> {
        let f = fades.unwrap_or(Fades { start: 0.0, end: 0.0, fade_in: 0.0, fade_out: 0.0 });
        let path = file.display().to_string();
        self.java.call(|env, activity| {
            let path = env.new_string(&path)?;
            env.call_method(
                activity,
                jni_str!("play"),
                jni_sig!("(Ljava/lang/String;IIIIII)V"),
                &[
                    JValue::from(&path),
                    JValue::Int(ms(start)),
                    JValue::Int(ms(secs)),
                    JValue::Int(ms(f.start)),
                    JValue::Int(ms(f.fade_in)),
                    JValue::Int(ms(f.end)),
                    JValue::Int(ms(f.fade_out)),
                ],
            )?;
            Ok(())
        })?;
        Some(Box::new(JavaPlayback(self.java.clone())))
    }

    fn can_play(&self) -> bool {
        true
    }

    fn content_rect(&self) -> Option<[i32; 4]> {
        let r = self.java.app.content_rect();
        Some([r.left, r.top, r.right, r.bottom])
    }

    fn leave(&self) {
        self.java.call(|env, activity| {
            env.call_method(activity, jni_str!("moveTaskToBack"), jni_sig!("(Z)Z"), &[JValue::Bool(true)])?;
            Ok(())
        });
    }

    fn extra_fonts(&self) -> Vec<(String, Vec<u8>)> {
        // Symboles d'Android (▶ ✔ ⚙ ⇤ …), absents des polices d'egui.
        ["/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf", "/system/fonts/NotoSansSymbols-Regular.ttf"]
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .map(|bytes| vec![("android-symbols".to_string(), bytes)])
            .unwrap_or_default()
    }

    fn shared_text(&self) -> Option<String> {
        self.java.string(jni_str!("takeShared"))
    }

    fn file_changed(&self, path: &Path) {
        self.java.void_string(jni_str!("scan"), &path.display().to_string());
    }
}

struct PhoneApp(App);

impl eframe::App for PhoneApp {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        self.0.ui(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.0.shutdown();
    }
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("glaneur"),
    );
    std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));

    let java = Java { app: app.clone() };
    let Some(paths) = java.paths() else {
        log::error!("dossiers de l'appli introuvables");
        return;
    };
    let lang_file = paths.files.join("language");
    let system = app.config().language().as_deref().and_then(Lang::parse).unwrap_or(Lang::En);
    i18n::set(i18n::load(&lang_file).unwrap_or(system));

    let started = std::time::Instant::now();
    let engine = runtime::prepare(&paths);
    match &engine {
        Ok(_) => log::info!("moteur prêt en {:.1} s", started.elapsed().as_secs_f32()),
        Err(e) => log::error!("moteur : {e}"),
    }
    text::set_native(Box::new(java.clone()));
    let platform = Phone { java, paths, engine, lang_file };

    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    if let Err(e) = eframe::run_native(
        "Glaneur",
        options,
        Box::new(move |cc| Ok(Box::new(PhoneApp(App::new(&cc.egui_ctx, Box::new(platform)))))),
    ) {
        log::error!("{e}");
    }
    // La boucle d'événements de winit ne peut pas être recréée dans le même
    // processus : si Android détruit l'activité, on repart de zéro.
    log::info!("fin de l'activité, arrêt du processus");
    std::process::exit(0);
}
