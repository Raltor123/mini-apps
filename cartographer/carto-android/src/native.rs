//! Ce que l'interface demande à Android en Java (voir `MainActivity.java`) :
//! boîtes de saisie de texte et photos. Les réponses arrivent plus tard,
//! repérées par une étiquette choisie par l'appelant.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok(String),
    Cancel,
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeResult {
    pub tag: String,
    pub outcome: Outcome,
}

impl NativeResult {
    /// Lit « étiquette \t ok|cancel|error \t valeur ».
    pub fn parse(s: &str) -> Option<NativeResult> {
        let mut parts = s.splitn(3, '\t');
        let tag = parts.next()?.to_owned();
        let status = parts.next()?;
        let value = parts.next().unwrap_or("").to_owned();
        let outcome = match status {
            "ok" => Outcome::Ok(value),
            "cancel" => Outcome::Cancel,
            _ => Outcome::Error(value),
        };
        Some(NativeResult { tag, outcome })
    }
}

pub trait NativeUi: Send + Sync {
    /// Boîte de saisie ; la réponse est le texte saisi.
    fn edit_text(&self, tag: &str, title: &str, initial: &str, numeric: bool, multiline: bool);
    /// Choix d'une photo dans la galerie, copiée dans `dir` ; la réponse est
    /// le nom du fichier.
    fn pick_photo(&self, tag: &str, dir: &Path);
    /// Photo prise avec l'appareil photo, copiée dans `dir`.
    fn take_photo(&self, tag: &str, dir: &Path);
    /// Choix d'une image de carte ; la réponse est « descripteur \t taille
    /// \t nom » (voir [`opened_file`]).
    fn open_map(&self, tag: &str);
    /// Garder l'écran allumé (long travail en cours) ou non.
    fn keep_screen_on(&self, on: bool);
    /// Nom de l'appareil (celui choisi dans les paramètres d'Android, sinon
    /// le modèle).
    fn device_name(&self) -> Option<String>;
    /// Prochaine réponse arrivée, s'il y en a une.
    fn poll(&self) -> Option<NativeResult>;
}

/// Fichier choisi par [`NativeUi::open_map`] : le fichier (ouvert, à nous de
/// le fermer), sa taille en octets (0 si inconnue) et son nom.
pub fn opened_file(value: &str) -> Result<(std::fs::File, u64, String), String> {
    let mut parts = value.splitn(3, '\t');
    let fd: i32 = parts.next().and_then(|v| v.parse().ok()).filter(|fd| *fd >= 0).ok_or("bad descriptor")?;
    let size = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let name = parts.next().unwrap_or("").to_owned();
    // SAFETY : descripteur détaché par Java (ParcelFileDescriptor.detachFd) :
    // il nous appartient, et n'est repris par personne d'autre.
    let file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    Ok((file, size, name))
}

#[cfg(target_os = "android")]
pub use android::JniUi;

#[cfg(target_os = "android")]
mod android {
    use std::path::Path;

    use jni::objects::{JObject, JString};
    use jni::refs::Global;
    use jni::{Env, JValue, jni_sig, jni_str};
    use winit::platform::android::activity::AndroidApp;

    use super::{NativeResult, NativeUi};

    /// Appels à `MainActivity` par JNI.
    pub struct JniUi {
        app: AndroidApp,
    }

    impl JniUi {
        pub fn new(app: AndroidApp) -> Self {
            JniUi { app }
        }

        fn with_activity<T>(&self, f: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<T>) -> Option<T> {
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
                    log::error!("JNI: {e}");
                    None
                }
            }
        }
    }

    // SAFETY : AndroidApp est partageable entre fils ; les appels JNI
    // attachent le fil courant.
    unsafe impl Send for JniUi {}
    unsafe impl Sync for JniUi {}

    impl NativeUi for JniUi {
        fn edit_text(&self, tag: &str, title: &str, initial: &str, numeric: bool, multiline: bool) {
            self.with_activity(|env, activity| {
                let (tag, title, initial) = (env.new_string(tag)?, env.new_string(title)?, env.new_string(initial)?);
                env.call_method(
                    activity,
                    jni_str!("editText"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZZ)V"),
                    &[
                        JValue::from(&tag),
                        JValue::from(&title),
                        JValue::from(&initial),
                        JValue::Bool(numeric),
                        JValue::Bool(multiline),
                    ],
                )?;
                Ok(())
            });
        }

        fn pick_photo(&self, tag: &str, dir: &Path) {
            self.photo("pickPhoto", tag, dir);
        }

        fn take_photo(&self, tag: &str, dir: &Path) {
            self.photo("takePhoto", tag, dir);
        }

        fn open_map(&self, tag: &str) {
            self.with_activity(|env, activity| {
                let tag = env.new_string(tag)?;
                env.call_method(
                    activity,
                    jni_str!("openMap"),
                    jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::from(&tag)],
                )?;
                Ok(())
            });
        }

        fn keep_screen_on(&self, on: bool) {
            self.with_activity(|env, activity| {
                env.call_method(activity, jni_str!("keepScreenOn"), jni_sig!("(Z)V"), &[JValue::Bool(on)])?;
                Ok(())
            });
        }

        fn device_name(&self) -> Option<String> {
            self.with_activity(|env, activity| {
                let obj =
                    env.call_method(activity, jni_str!("deviceName"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
                if obj.is_null() {
                    return Ok(None);
                }
                let s: JString = env.cast_local::<JString>(obj)?;
                Ok(Some(s.try_to_string(env)?))
            })
            .flatten()
            .filter(|n| !n.trim().is_empty())
        }

        fn poll(&self) -> Option<NativeResult> {
            self.with_activity(|env, activity| {
                let obj =
                    env.call_method(activity, jni_str!("takeResult"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
                if obj.is_null() {
                    return Ok(None);
                }
                let s: JString = env.cast_local::<JString>(obj)?;
                Ok(NativeResult::parse(&s.try_to_string(env)?))
            })
            .flatten()
        }
    }

    impl JniUi {
        fn photo(&self, method: &str, tag: &str, dir: &Path) {
            let dir = dir.display().to_string();
            self.with_activity(|env, activity| {
                let (tag, dir) = (env.new_string(tag)?, env.new_string(&dir)?);
                let name = if method == "pickPhoto" { jni_str!("pickPhoto") } else { jni_str!("takePhoto") };
                env.call_method(
                    activity,
                    name,
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::from(&tag), JValue::from(&dir)],
                )?;
                Ok(())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_results() {
        assert_eq!(
            NativeResult::parse("note:3\tok\tSalle\tbasse"),
            Some(NativeResult { tag: "note:3".into(), outcome: Outcome::Ok("Salle\tbasse".into()) })
        );
        assert_eq!(NativeResult::parse("a\tcancel\t").unwrap().outcome, Outcome::Cancel);
        assert_eq!(NativeResult::parse("a\terror\tboum").unwrap().outcome, Outcome::Error("boum".into()));
        assert_eq!(NativeResult::parse("seul"), None);
    }

    #[test]
    fn opened_file_from_descriptor() {
        use std::io::Read;
        use std::os::fd::IntoRawFd;
        let path = std::env::temp_dir().join(format!("carto-fd-{}", std::process::id()));
        std::fs::write(&path, "carte").unwrap();
        let fd = std::fs::File::open(&path).unwrap().into_raw_fd();
        let (mut file, size, name) = opened_file(&format!("{fd}\t5\tCarte\tgéante.png")).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!((text.as_str(), size, name.as_str()), ("carte", 5, "Carte\tgéante.png"));
        assert!(opened_file("x\t1\ta").is_err());
        assert!(opened_file("-1\t1\ta").is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
