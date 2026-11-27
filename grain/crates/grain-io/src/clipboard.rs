//! Presse-papiers d'images via `wl-clipboard` (Wayland, donc Sway) ou `xclip` (X11).
//!
//! On passe par ces outils plutôt que par une bibliothèque : ils sont dans les dépôts
//! d'Arch (`wl-clipboard`), parlent le protocole que Sway comprend, et se testent avec de
//! faux exécutables.

use std::io::Write;
use std::process::{Command, Stdio};

use grain_core::RgbaImage;

use crate::error::{Error, Result};
use crate::formats::{LoadedImage, decode_bytes, encode_png};

/// Types MIME acceptés, du préféré (sans perte) au moins bon.
const PREFERRED: [&str; 5] = ["image/png", "image/webp", "image/tiff", "image/bmp", "image/jpeg"];
const MAX_CLIPBOARD: usize = 512 << 20;

/// Choisit le type d'image à demander parmi ceux que le presse-papiers propose.
pub fn pick_image_type<'a>(offered: &[&'a str]) -> Option<&'a str> {
    PREFERRED
        .iter()
        .find_map(|want| offered.iter().copied().find(|o| o.eq_ignore_ascii_case(want)))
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
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            Self::wayland()
        } else {
            Self::x11()
        }
    }

    pub fn wayland() -> Self {
        Self {
            kind: Kind::Wayland,
            paste: vec!["wl-paste".into()],
            copy: vec!["wl-copy".into()],
        }
    }

    pub fn x11() -> Self {
        let x = |extra: &[&str]| {
            let mut v = vec!["xclip".to_string(), "-selection".into(), "clipboard".into()];
            v.extend(extra.iter().map(|s| (*s).to_owned()));
            v
        };
        Self {
            kind: Kind::X11,
            paste: x(&[]),
            copy: x(&[]),
        }
    }

    fn run(&self, base: &[String], extra: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        let (prog, lead) = base
            .split_first()
            .ok_or_else(|| Error::Clipboard("commande vide".into()))?;
        let mut cmd = Command::new(prog);
        cmd.args(lead)
            .args(extra)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                let pkg = if self.kind == Kind::Wayland {
                    "wl-clipboard"
                } else {
                    "xclip"
                };
                Error::Clipboard(format!("« {prog} » est introuvable (paquet {pkg})"))
            } else {
                Error::Clipboard(format!("{prog} : {e}"))
            }
        })?;
        if let Some(data) = input {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| Error::Clipboard("stdin indisponible".into()))?;
            stdin
                .write_all(data)
                .map_err(|e| Error::Clipboard(format!("écriture : {e}")))?;
        }
        let out = child.wait_with_output().map_err(|e| Error::Clipboard(e.to_string()))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr);
            let msg = msg.trim();
            return Err(Error::Clipboard(if msg.is_empty() {
                format!("{prog} a échoué")
            } else {
                msg.to_owned()
            }));
        }
        Ok(out.stdout)
    }

    fn list_types(&self) -> Result<Vec<String>> {
        let out = match self.kind {
            Kind::Wayland => self.run(&self.paste, &["--list-types"], None)?,
            Kind::X11 => self.run(&self.paste, &["-t", "TARGETS", "-o"], None)?,
        };
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect())
    }

    /// Lit l'image du presse-papiers.
    pub fn read_image(&self) -> Result<LoadedImage> {
        let types = self.list_types()?;
        let refs: Vec<&str> = types.iter().map(String::as_str).collect();
        let mime = pick_image_type(&refs)
            .ok_or_else(|| Error::Clipboard("le presse-papiers ne contient pas d'image".into()))?;
        let bytes = match self.kind {
            Kind::Wayland => self.run(&self.paste, &["--no-newline", "--type", mime], None)?,
            Kind::X11 => self.run(&self.paste, &["-t", mime, "-o"], None)?,
        };
        if bytes.is_empty() || bytes.len() > MAX_CLIPBOARD {
            return Err(Error::Clipboard("contenu du presse-papiers inutilisable".into()));
        }
        decode_bytes(&bytes).map_err(|e| Error::Clipboard(format!("image illisible ({mime}) : {e}")))
    }

    /// Place l'image (en PNG, sans perte) dans le presse-papiers.
    pub fn write_image(&self, img: &RgbaImage) -> Result<()> {
        let png = encode_png(img, None)?;
        match self.kind {
            Kind::Wayland => self.run(&self.copy, &["--type", "image/png"], Some(&png))?,
            Kind::X11 => self.run(&self.copy, &["-t", "image/png", "-i"], Some(&png))?,
        };
        Ok(())
    }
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
        std::fs::write(
            &copy,
            format!("echo \"$@\" > '{0}/copy-args'; cat > '{0}/copied'\n", d.display()),
        )
        .unwrap();
        Backend {
            kind: Kind::Wayland,
            paste: vec!["sh".into(), paste.display().to_string()],
            copy: vec!["sh".into(), copy.display().to_string()],
        }
    }

    #[test]
    fn picks_lossless_types_first() {
        assert_eq!(
            pick_image_type(&["text/plain", "image/jpeg", "image/png"]),
            Some("image/png")
        );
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
        assert!(err.contains("pas d'image"), "{err}");
    }

    #[test]
    fn writes_png_to_the_copy_command() {
        let d = dir("write");
        let be = fake(&d, "", &d.join("x"));
        let img = RgbaImage::filled(4, 4, [1, 2, 3, 255]).unwrap();
        be.write_image(&img).unwrap();
        let copied = std::fs::read(d.join("copied")).unwrap();
        assert_eq!(decode_bytes(&copied).unwrap().image, img);
        assert!(
            std::fs::read_to_string(d.join("copy-args"))
                .unwrap()
                .contains("image/png")
        );
    }

    #[test]
    fn missing_tool_says_which_package_to_install() {
        let be = Backend {
            kind: Kind::Wayland,
            paste: vec!["grain-outil-inexistant".into()],
            copy: vec![],
        };
        let err = be.read_image().unwrap_err().to_string();
        assert!(err.contains("wl-clipboard"), "{err}");
    }
}
