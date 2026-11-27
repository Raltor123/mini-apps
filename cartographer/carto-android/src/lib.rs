//! Cartographer pour Android : la bibliothèque native chargée par la
//! `NativeActivity` (point d'entrée [`android_main`]).

pub mod heading;
mod import;
pub mod native;
pub mod phone_app;
mod photos;
mod receive;
mod search_ui;
#[cfg(target_os = "android")]
mod sensor;

pub use heading::{Heading, HeadingSource};
pub use phone_app::{PhoneApp, Platform};

#[cfg(target_os = "android")]
mod android {
    use std::path::PathBuf;

    use carto_ui::i18n::{self, Lang};
    use winit::platform::android::activity::AndroidApp;

    use crate::{PhoneApp, Platform};

    #[unsafe(no_mangle)]
    fn android_main(app: AndroidApp) {
        android_logger::init_once(
            android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("cartographer"),
        );
        std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));

        // Dossier des fichiers de l'appli sur le stockage partagé
        // (/sdcard/Android/data/<paquet>/files) : `adb push` peut y écrire.
        let files = app.external_data_path().or_else(|| app.internal_data_path()).unwrap_or_else(|| PathBuf::from("."));
        let lang_file = app.internal_data_path().map(|d| d.join("language"));
        let system = app.config().language().as_deref().and_then(Lang::parse).unwrap_or(Lang::En);
        i18n::set(lang_file.as_deref().and_then(i18n::load).unwrap_or(system));

        let rect_app = app.clone();
        let back_app = app.clone();
        let platform = Platform {
            content_rect: Some(Box::new(move || {
                let r = rect_app.content_rect();
                [r.left, r.top, r.right, r.bottom]
            })),
            leave: Some(Box::new(move || {
                if let Err(e) = move_task_to_back(&back_app) {
                    log::error!("moveTaskToBack: {e}");
                }
            })),
            compass: Some(crate::sensor::SensorCompass::start(c"org.miniapps.cartographer")),
            native: Some(std::sync::Arc::new(crate::native::JniUi::new(app.clone()))),
        };

        let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
        let plans = files.join(carto_core::PLANS_SUBDIR);
        if let Err(e) = eframe::run_native(
            "Cartographer",
            options,
            Box::new(move |cc| Ok(Box::new(PhoneApp::new(cc, plans, lang_file, platform)))),
        ) {
            log::error!("{e}");
        }

        // La boucle d'événements de winit ne peut pas être recréée dans le
        // même processus : si Android détruit l'activité, on termine le
        // processus pour qu'un relancement reparte de zéro.
        log::info!("fin de l'activité, arrêt du processus");
        std::process::exit(0);
    }

    /// Met l'appli en arrière-plan sans la fermer, comme le fait Android
    /// (12+) pour le bouton retour sur l'écran principal d'une appli.
    fn move_task_to_back(app: &AndroidApp) -> jni::errors::Result<()> {
        use jni::objects::JObject;
        use jni::refs::Global;
        use jni::{JValue, jni_sig, jni_str};

        // SAFETY : pointeurs fournis par android-activity, valides tant que `app` l'est.
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
        vm.attach_current_thread(|env| {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
            env.call_method(&activity, jni_str!("moveTaskToBack"), jni_sig!("(Z)Z"), &[JValue::Bool(true)])?;
            Ok(())
        })
    }
}
