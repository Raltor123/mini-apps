//! Distantlens pour Android : la bibliothèque native chargée par la
//! `NativeActivity` (point d'entrée [`android_main`]).

#[cfg(target_os = "android")]
mod capture;
pub mod phone_app;
pub mod server;
pub mod source;

pub use phone_app::{Native, PhoneApp, Platform};

#[cfg(target_os = "android")]
mod android {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI8, Ordering};

    use jni::objects::{JObject, JString};
    use jni::refs::Global;
    use jni::{Env, JValue, jni_sig, jni_str};
    use lens_ui::i18n::{self, Lang};
    use winit::platform::android::activity::AndroidApp;

    use crate::capture::NdkSource;
    use crate::{Native, PhoneApp, Platform};

    #[unsafe(no_mangle)]
    fn android_main(app: AndroidApp) {
        android_logger::init_once(
            android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("distantlens"),
        );
        std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));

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
                let moved = with_activity(&back_app, |env, activity| {
                    env.call_method(activity, jni_str!("moveTaskToBack"), jni_sig!("(Z)Z"), &[JValue::Bool(true)])?;
                    Ok(())
                });
                if let Err(e) = moved {
                    log::error!("moveTaskToBack: {e}");
                }
            })),
            device_name: device_name(&app),
            native: Some(Arc::new(JniNative { app: app.clone(), screen_on: AtomicI8::new(-1) })),
            source: Some(Arc::new(NdkSource)),
        };

        let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
        if let Err(e) = eframe::run_native(
            "Distantlens",
            options,
            Box::new(move |cc| Ok(Box::new(PhoneApp::new(cc, lang_file, platform)))),
        ) {
            log::error!("{e}");
        }

        // La boucle d'événements de winit ne peut pas être recréée dans le
        // même processus : si Android détruit l'activité, on termine le
        // processus pour qu'un relancement reparte de zéro.
        log::info!("fin de l'activité, arrêt du processus");
        std::process::exit(0);
    }

    /// Appelle `f` avec l'activité (`MainActivity`), depuis le fil courant.
    fn with_activity<T>(
        app: &AndroidApp,
        f: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>,
    ) -> jni::errors::Result<T> {
        // SAFETY : pointeurs fournis par android-activity, valides tant que `app` l'est.
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
        vm.attach_current_thread(|env| {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
            f(env, &activity)
        })
    }

    /// Nom de l'appareil (`MainActivity.deviceName`).
    fn device_name(app: &AndroidApp) -> Option<String> {
        let name = with_activity(app, |env, activity| {
            let obj = env.call_method(activity, jni_str!("deviceName"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let s: JString = env.cast_local::<JString>(obj)?;
            Ok(Some(s.try_to_string(env)?))
        });
        match name {
            Ok(name) => name.filter(|n| !n.trim().is_empty()),
            Err(e) => {
                log::error!("deviceName: {e}");
                None
            }
        }
    }

    /// Appels à `MainActivity` par JNI.
    struct JniNative {
        app: AndroidApp,
        /// Dernier état demandé pour l'écran (-1 : jamais) : on n'appelle
        /// Java que s'il change.
        screen_on: AtomicI8,
    }

    // SAFETY : AndroidApp est partageable entre fils ; les appels JNI
    // attachent le fil courant.
    unsafe impl Send for JniNative {}
    unsafe impl Sync for JniNative {}

    impl Native for JniNative {
        fn camera_allowed(&self) -> bool {
            with_activity(&self.app, |env, activity| {
                env.call_method(activity, jni_str!("hasCameraPermission"), jni_sig!("()Z"), &[])?.z()
            })
            .unwrap_or_else(|e| {
                log::error!("hasCameraPermission: {e}");
                false
            })
        }

        fn ask_camera(&self) {
            if let Err(e) = with_activity(&self.app, |env, activity| {
                env.call_method(activity, jni_str!("requestCameraPermission"), jni_sig!("()V"), &[])?;
                Ok(())
            }) {
                log::error!("requestCameraPermission: {e}");
            }
        }

        fn device_orientation(&self) -> Option<u32> {
            with_activity(&self.app, |env, activity| {
                env.call_method(activity, jni_str!("deviceOrientation"), jni_sig!("()I"), &[])?.i()
            })
            .ok()
            .and_then(|d| u32::try_from(d).ok())
        }

        fn keep_screen_on(&self, on: bool) {
            if self.screen_on.swap(i8::from(on), Ordering::Relaxed) == i8::from(on) {
                return;
            }
            if let Err(e) = with_activity(&self.app, |env, activity| {
                env.call_method(activity, jni_str!("keepScreenOn"), jni_sig!("(Z)V"), &[JValue::Bool(on)])?;
                Ok(())
            }) {
                log::error!("keepScreenOn: {e}");
            }
        }
    }
}
