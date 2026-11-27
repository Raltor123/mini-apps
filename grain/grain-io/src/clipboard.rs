//! Presse-papiers d'images via `wl-clipboard` (Wayland, donc Sway) ou `xclip` (X11).
//!
//! On passe par ces outils plutôt que par une bibliothèque : ils sont dans les dépôts
//! d'Arch (`wl-clipboard`), parlent le protocole que Sway comprend, et se testent avec de
//! faux exécutables.

use std::io::{Read, Seek, SeekFrom, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use grain_core::RgbaImage;

use crate::error::{Error, Result};
use crate::formats::{LoadedImage, decode_bytes, encode_png};
use grain_core::{tr, trf};

/// Types MIME acceptés, du préféré (sans perte) au moins bon.
const PREFERRED: [&str; 5] = ["image/png", "image/webp", "image/tiff", "image/bmp", "image/jpeg"];
const MAX_CLIPBOARD: usize = 512 << 20;

/// Choisit le type d'image à demander parmi ceux que le presse-papiers propose.
pub fn pick_image_type<'a>(offered: &[&'a str]) -> Option<&'a str> {
    PREFERRED.iter().find_map(|want| offered.iter().copied().find(|o| o.eq_ignore_ascii_case(want)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wayland,
    X11,
}

/// Commandes à lancer. Le premier élément est le programme, les suivants ses premiers arguments.
#[derive(Clone, Debug)]
pub struct Backend {
    pub kind: Kind,
    pub paste: Vec<String>,
    pub copy: Vec<String>,
}

impl Backend {
    /// Wayland si `WAYLAND_DISPLAY` est défini, X11 sinon.
    pub fn detect() -> Self {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() { Self::wayland() } else { Self::x11() }
    }

    pub fn wayland() -> Self {
        Self { kind: Kind::Wayland, paste: vec!["wl-paste".into()], copy: vec!["wl-copy".into()] }
    }

    pub fn x11() -> Self {
        let x = |extra: &[&str]| {
            let mut v = vec!["xclip".to_string(), "-selection".into(), "clipboard".into()];
            v.extend(extra.iter().map(|s| (*s).to_owned()));
            v
        };
        Self { kind: Kind::X11, paste: x(&[]), copy: x(&[]) }
    }

    fn command(&self, base: &[String], extra: &[&str]) -> Result<(Command, String)> {
        let (prog, lead) =
            base.split_first().ok_or_else(|| Error::Clipboard(tr!("empty command", "commande vide").into()))?;
        let mut cmd = Command::new(prog);
        cmd.args(lead).args(extra);
        Ok((cmd, prog.clone()))
    }

    fn spawn_error(&self, prog: &str, e: &std::io::Error) -> Error {
        if e.kind() == std::io::ErrorKind::NotFound {
            let pkg = if self.kind == Kind::Wayland { "wl-clipboard" } else { "xclip" };
            Error::Clipboard(trf!("“{prog}” not found (package {pkg})", "« {prog} » est introuvable (paquet {pkg})"))
        } else {
            Error::Clipboard(trf!("{prog}: {e}", "{prog} : {e}"))
        }
    }

    fn failure(prog: &str, status: std::process::ExitStatus, stderr: &[u8]) -> Error {
        let msg = String::from_utf8_lossy(stderr);
        let msg = msg.trim();
        Error::Clipboard(if msg.is_empty() {
            trf!("{prog} failed ({status})", "{prog} a échoué ({status})")
        } else {
            msg.to_owned()
        })
    }

    /// Lance une commande de lecture et rend sa sortie.
    fn read(&self, base: &[String], extra: &[&str]) -> Result<Vec<u8>> {
        let (mut cmd, prog) = self.command(base, extra)?;
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = cmd.spawn().map_err(|e| self.spawn_error(&prog, &e))?;
        let out = child.wait_with_output().map_err(|e| Error::Clipboard(e.to_string()))?;
        if !out.status.success() {
            return Err(Self::failure(&prog, out.status, &out.stderr));
        }
        Ok(out.stdout)
    }

    /// Lance une commande d'écriture avec `data` sur son entrée.
    ///
    /// `wl-copy` et `xclip -i` se détachent : un processus reste en arrière-plan pour servir le
    /// presse-papiers jusqu'à la prochaine copie, et il hérite de la sortie et des erreurs. On
    /// n'attend donc que la fin du premier processus : sortie vers /dev/null, erreurs dans un
    /// fichier temporaire (un tube resterait ouvert par le processus de fond, et le lire jusqu'au
    /// bout bloquerait jusqu'à la copie suivante).
    fn write(&self, base: &[String], extra: &[&str], data: &[u8]) -> Result<()> {
        let (mut cmd, prog) = self.command(base, extra)?;
        let mut err_file = stderr_file()?;
        cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(err_file.try_clone()?);
        let mut child = cmd.spawn().map_err(|e| self.spawn_error(&prog, &e))?;
        let written = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(data),
            None => Ok(()),
        };
        let status = child.wait().map_err(|e| Error::Clipboard(e.to_string()))?;
        if !status.success() {
            let mut stderr = Vec::new();
            err_file.seek(SeekFrom::Start(0))?;
            err_file.take(64 << 10).read_to_end(&mut stderr)?;
            return Err(Self::failure(&prog, status, &stderr));
        }
        written.map_err(|e| Error::Clipboard(trf!("write: {e}", "écriture : {e}")))
    }

    fn list_types(&self) -> Result<Vec<String>> {
        let out = match self.kind {
            Kind::Wayland => self.read(&self.paste, &["--list-types"])?,
            Kind::X11 => self.read(&self.paste, &["-t", "TARGETS", "-o"])?,
        };
        Ok(String::from_utf8_lossy(&out).lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect())
    }

    /// Lit l'image du presse-papiers.
    pub fn read_image(&self) -> Result<LoadedImage> {
        let types = self.list_types()?;
        let refs: Vec<&str> = types.iter().map(String::as_str).collect();
        let mime = pick_image_type(&refs).ok_or_else(|| {
            Error::Clipboard(tr!("the clipboard holds no image", "le presse-papiers ne contient pas d'image").into())
        })?;
        let bytes = match self.kind {
            Kind::Wayland => self.read(&self.paste, &["--no-newline", "--type", mime])?,
            Kind::X11 => self.read(&self.paste, &["-t", mime, "-o"])?,
        };
        if bytes.is_empty() || bytes.len() > MAX_CLIPBOARD {
            return Err(Error::Clipboard(
                tr!("unusable clipboard content", "contenu du presse-papiers inutilisable").into(),
            ));
        }
        decode_bytes(&bytes)
            .map_err(|e| Error::Clipboard(trf!("unreadable image ({mime}): {e}", "image illisible ({mime}) : {e}")))
    }

    /// Place l'image (en PNG, sans perte) dans le presse-papiers.
    pub fn write_image(&self, img: &RgbaImage) -> Result<()> {
        let png = encode_png(img, None)?;
        match self.kind {
            Kind::Wayland => self.write(&self.copy, &["--type", "image/png"], &png),
            Kind::X11 => self.write(&self.copy, &["-t", "image/png", "-i"], &png),
        }
    }
}

/// Fichier anonyme pour les erreurs d'une commande : créé puis aussitôt supprimé, il vit tant
/// qu'il reste ouvert.
fn stderr_file() -> Result<std::fs::File> {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("grain-clipboard-{}-{n}.err", std::process::id()));
    let file = std::fs::File::options().read(true).write(true).create_new(true).open(&path)?;
    let _ = std::fs::remove_file(&path);
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grain-clip-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Faux `wl-paste` / `wl-copy` : des scripts lancés par `sh`, jamais exécutés directement.
    fn fake(d: &Path, types: &str, data: &Path) -> Backend {
        let paste = d.join("paste.sh");
        std::fs::write(
            &paste,
            format!(
                "case \"$1\" in --list-types) printf '{types}';; *) echo \"$@\" > '{0}/args'; cat '{1}';; esac\n",
                d.display(),
                data.display()
            ),
        )
        .unwrap();
        let copy = d.join("copy.sh");
        std::fs::write(&copy, format!("echo \"$@\" > '{0}/copy-args'; cat > '{0}/copied'\n", d.display())).unwrap();
        Backend {
            kind: Kind::Wayland,
            paste: vec!["sh".into(), paste.display().to_string()],
            copy: vec!["sh".into(), copy.display().to_string()],
        }
    }

    #[test]
    fn picks_lossless_types_first() {
        assert_eq!(pick_image_type(&["text/plain", "image/jpeg", "image/png"]), Some("image/png"));
        assert_eq!(pick_image_type(&["image/jpeg", "image/bmp"]), Some("image/bmp"));
        assert_eq!(pick_image_type(&["text/plain", "text/html"]), None);
        assert_eq!(pick_image_type(&["IMAGE/PNG"]), Some("IMAGE/PNG"));
    }

    #[test]
    fn reads_an_image_through_the_paste_command() {
        let d = dir("read");
        let img = RgbaImage::filled(5, 3, [10, 20, 30, 255]).unwrap();
        let data = d.join("img.png");
        std::fs::write(&data, encode_png(&img, None).unwrap()).unwrap();
        let be = fake(&d, "text/plain\\nimage/png\\n", &data);
        let got = be.read_image().unwrap();
        assert_eq!(got.image, img);
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        assert!(args.contains("--type image/png"), "{args}");
    }

    #[test]
    fn text_only_clipboard_gives_a_clear_error() {
        let d = dir("text");
        let data = d.join("none");
        std::fs::write(&data, b"").unwrap();
        let be = fake(&d, "text/plain\\n", &data);
        let err = be.read_image().unwrap_err().to_string();
        assert!(err.contains("holds no image"), "{err}");
    }

    #[test]
    fn writes_png_to_the_copy_command() {
        let d = dir("write");
        let be = fake(&d, "", &d.join("x"));
        let img = RgbaImage::filled(4, 4, [1, 2, 3, 255]).unwrap();
        be.write_image(&img).unwrap();
        let copied = std::fs::read(d.join("copied")).unwrap();
        assert_eq!(decode_bytes(&copied).unwrap().image, img);
        assert!(std::fs::read_to_string(d.join("copy-args")).unwrap().contains("image/png"));
    }

    /// Le vrai `wl-copy` (comme `xclip -i`) se détache : un processus reste en arrière-plan pour
    /// servir le presse-papiers, avec la sortie et les erreurs héritées. La copie doit rendre la
    /// main dès que le premier processus se termine, sans attendre celui de fond (régression : la
    /// copie ne finissait jamais).
    #[test]
    fn copy_returns_while_the_copy_tool_keeps_serving_in_the_background() {
        let d = dir("detach");
        let copy = d.join("copy.sh");
        std::fs::write(&copy, format!("cat > '{0}/copied'\nsleep 30 &\nexit 0\n", d.display())).unwrap();
        let be = Backend { kind: Kind::Wayland, paste: vec![], copy: vec!["sh".into(), copy.display().to_string()] };
        let img = RgbaImage::filled(4, 4, [1, 2, 3, 255]).unwrap();
        let t0 = std::time::Instant::now();
        be.write_image(&img).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(10), "la copie a attendu le processus de fond");
        assert!(std::fs::read(d.join("copied")).is_ok_and(|b| !b.is_empty()));
    }

    #[test]
    fn copy_failure_keeps_the_tool_message() {
        let d = dir("copyfail");
        let copy = d.join("copy.sh");
        std::fs::write(&copy, "cat > /dev/null\necho 'Failed to connect to a Wayland server' >&2\nexit 1\n").unwrap();
        let be = Backend { kind: Kind::Wayland, paste: vec![], copy: vec!["sh".into(), copy.display().to_string()] };
        let img = RgbaImage::filled(4, 4, [1, 2, 3, 255]).unwrap();
        let err = be.write_image(&img).unwrap_err().to_string();
        assert!(err.contains("Failed to connect"), "{err}");
    }

    #[test]
    fn missing_tool_says_which_package_to_install() {
        let be = Backend { kind: Kind::Wayland, paste: vec!["grain-outil-inexistant".into()], copy: vec![] };
        let err = be.read_image().unwrap_err().to_string();
        assert!(err.contains("wl-clipboard"), "{err}");
    }
}
