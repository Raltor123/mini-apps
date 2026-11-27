//! Couper un fichier déjà téléchargé, avec ffmpeg.
//!
//! - MP3 (et autres fichiers de son) : copie des trames, sans réencoder ni
//!   perdre en qualité ; précis à la trame près (26 ms).
//! - Vidéo exacte : l'image est réencodée en H.264 (libx264, sinon
//!   libopenh264), le son copié ; sinon copie, la coupe tombant alors sur
//!   l'image clé précédente (quelques secondes plus tôt au pire).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Extensions des fichiers de son seul.
const AUDIO: [&str; 6] = ["mp3", "m4a", "opus", "ogg", "flac", "wav"];

pub fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_mp3(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
}

/// Ce que l'on fait d'un fichier : le couper, l'ouvrir et le fermer en
/// fondu.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Render {
    /// Passage gardé (`None` : tout le fichier).
    pub range: Option<(f64, f64)>,
    /// Durées des fondus d'entrée et de sortie, en secondes (0 : aucun).
    pub fade_in: f64,
    pub fade_out: f64,
    /// Coupe de vidéo exacte (réencodée).
    pub exact: bool,
}

impl Render {
    /// Rien à faire : tout le fichier, sans fondu.
    pub fn is_identity(&self) -> bool {
        self.range.is_none() && self.fade_in < 0.05 && self.fade_out < 0.05
    }

    /// Les fondus en filtre ffmpeg (`afade`), pour un fichier de `total`
    /// secondes dont les temps partent de `origin` (le début du passage
    /// après `-ss` ; 0 pour ffplay, qui garde les temps du fichier).
    pub fn fade_filter(&self, origin: f64, total: f64) -> Option<String> {
        let (start, end) = self.range.unwrap_or((0.0, total));
        let mut parts = vec![];
        if self.fade_in >= 0.05 {
            parts.push(format!("afade=t=in:st={:.3}:d={:.3}", (start - origin).max(0.0), self.fade_in));
        }
        if self.fade_out >= 0.05 {
            let st = (end - self.fade_out - origin).max(0.0);
            parts.push(format!("afade=t=out:st={st:.3}:d={:.3}", self.fade_out));
        }
        (!parts.is_empty()).then(|| parts.join(","))
    }
}

/// Comment lancer ffmpeg (et ffprobe, à côté).
#[derive(Clone, Debug)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Variables d'environnement ajoutées (bibliothèques d'Android…).
    pub env: Vec<(OsString, OsString)>,
}

impl Default for Ffmpeg {
    fn default() -> Self {
        Ffmpeg { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), env: vec![] }
    }
}

impl Ffmpeg {
    /// D'après `--ffmpeg-location` de yt-dlp : le dossier, ou le programme.
    pub fn at(location: Option<&Path>) -> Ffmpeg {
        match location {
            None => Ffmpeg::default(),
            Some(p) if p.is_dir() => Ffmpeg { ffmpeg: p.join("ffmpeg"), ffprobe: p.join("ffprobe"), env: vec![] },
            Some(p) => Ffmpeg { ffmpeg: p.to_path_buf(), ffprobe: p.with_file_name("ffprobe"), env: vec![] },
        }
    }

    /// Avec ces variables d'environnement.
    pub fn with_env(mut self, env: Vec<(OsString, OsString)>) -> Ffmpeg {
        self.env = env;
        self
    }

    fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Encodeur H.264 disponible (vérifié une fois).
    pub fn h264_encoder(&self) -> Option<&'static str> {
        static FOUND: OnceLock<Option<&'static str>> = OnceLock::new();
        *FOUND.get_or_init(|| {
            let out =
                self.command(&self.ffmpeg).args(["-hide_banner", "-encoders"]).stdin(Stdio::null()).output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            let has = |name: &str| text.lines().any(|l| l.split_whitespace().nth(1) == Some(name));
            ["libx264", "libopenh264"].into_iter().find(|e| has(e))
        })
    }

    /// Débit total du fichier (bits/s).
    fn bit_rate(&self, path: &Path) -> Option<f64> {
        let out = self
            .command(&self.ffprobe)
            .args(["-v", "error", "-show_entries", "format=bit_rate", "-of", "csv=p=0"])
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }

    /// Forme d'onde du son : `buckets` crêtes (0 à 1, la plus forte à 1),
    /// réparties sur `duration` secondes. Le son est décodé en flux, en
    /// mono à basse fréquence : rapide, même pour une longue vidéo.
    pub fn waveform(&self, path: &Path, duration: f64, buckets: usize) -> Result<Vec<f32>, String> {
        use std::io::Read;
        const RATE: f64 = 4000.0;
        if buckets == 0 || duration <= 0.0 {
            return Ok(vec![]);
        }
        let mut child = self
            .command(&self.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(path)
            .args(["-vn", "-ac", "1", "-ar", &format!("{RATE}"), "-f", "s16le", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{} : {e}", self.ffmpeg.display()))?;
        let per_bucket = ((duration * RATE / buckets as f64).ceil() as usize).max(1);
        let mut peaks = vec![0u16; buckets];
        let mut stdout = child.stdout.take().expect("stdout");
        let mut buf = vec![0u8; 1 << 16];
        let (mut index, mut odd) = (0usize, None::<u8>);
        loop {
            let n = stdout.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let mut bytes = &buf[..n];
            // Un échantillon coupé entre deux lectures.
            if let Some(lo) = odd.take() {
                let v = i16::from_le_bytes([lo, bytes[0]]).unsigned_abs();
                let b = (index / per_bucket).min(buckets - 1);
                peaks[b] = peaks[b].max(v);
                index += 1;
                bytes = &bytes[1..];
            }
            let mut pairs = bytes.chunks_exact(2);
            for pair in &mut pairs {
                let v = i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs();
                let b = (index / per_bucket).min(buckets - 1);
                peaks[b] = peaks[b].max(v);
                index += 1;
            }
            odd = pairs.remainder().first().copied();
        }
        let _ = child.wait();
        let max = peaks.iter().copied().max().unwrap_or(0).max(1) as f32;
        Ok(peaks.iter().map(|&p| p as f32 / max).collect())
    }

    /// Durée du fichier, en secondes.
    pub fn duration(&self, path: &Path) -> Option<f64> {
        let out = self
            .command(&self.ffprobe)
            .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }

    /// Écrit dans `output` le fichier `input` (de `total` secondes) coupé
    /// et fondu selon `render`.
    pub fn render(&self, input: &Path, output: &Path, total: f64, render: &Render) -> Result<(), String> {
        let (start, end) = render.range.unwrap_or((0.0, total));
        if end <= start {
            return Err("passage vide".to_string());
        }
        let mut cmd = self.command(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
        if render.range.is_some() {
            cmd.args(["-ss", &format!("{start:.3}")]);
        }
        cmd.arg("-i").arg(input);
        if render.range.is_some() {
            cmd.args(["-t", &format!("{:.3}", end - start)]);
        }
        // Après `-ss`, les temps repartent de 0.
        let fades = render.fade_filter(start, total);
        let audio_codec: &[&str] = match (&fades, is_mp3(output)) {
            (None, _) => &["-c:a", "copy"],
            (Some(_), true) => &["-c:a", "libmp3lame", "-q:a", "2"],
            (Some(_), false) => &["-c:a", "aac", "-b:a", "192k"],
        };
        if let Some(f) = &fades {
            cmd.args(["-af", f]);
        }
        if is_audio(input) {
            cmd.args(["-map", "0:a"]).args(audio_codec);
        } else {
            let encoder = self.h264_encoder().filter(|_| render.exact && render.range.is_some());
            cmd.args(["-map", "0:v:0", "-map", "0:a?"]).args(audio_codec);
            match encoder {
                Some(encoder) => {
                    cmd.args(["-c:v", encoder]);
                    if encoder == "libx264" {
                        cmd.args(["-preset", "veryfast", "-crf", "18"]);
                    } else {
                        // libopenh264 ne vise qu'un débit : celui du fichier.
                        let rate = self.bit_rate(input).unwrap_or(4e6).clamp(5e5, 4e7);
                        cmd.args(["-b:v", &format!("{:.0}", rate * 1.2)]);
                    }
                    cmd.args(["-pix_fmt", "yuv420p"]);
                }
                None => {
                    cmd.args(["-c:v", "copy", "-avoid_negative_ts", "make_zero"]);
                }
            }
            cmd.args(["-movflags", "+faststart"]);
        }
        cmd.arg(output);
        let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("{} : {e}", self.ffmpeg.display()))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(output);
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("ffmpeg : {}", err.lines().last().unwrap_or("erreur")));
        }
        Ok(())
    }

    /// Écrit dans `output` le passage `start`–`end` (secondes) de `input`.
    /// `exact` ne change rien pour le son seul, toujours précis.
    pub fn cut(&self, input: &Path, output: &Path, start: f64, end: f64, exact: bool) -> Result<(), String> {
        let render = Render { range: Some((start, end)), exact, ..Default::default() };
        self.render(input, output, end, &render)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ffmpeg_present() -> bool {
        crate::ytdlp::which("ffmpeg").is_some() && crate::ytdlp::which("ffprobe").is_some()
    }

    #[test]
    fn cuts_mp3_and_video() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent : essai sauté");
            return;
        }
        let dir = std::env::temp_dir().join(format!("glaneur-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = Ffmpeg::default();
        let make = |args: &[&str], out: &Path| {
            let ok = Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(args)
                .arg(out)
                .status()
                .unwrap()
                .success();
            assert!(ok);
        };

        let mp3 = dir.join("a.mp3");
        make(&["-f", "lavfi", "-i", "sine=frequency=440:duration=20", "-c:a", "libmp3lame"], &mp3);
        // Forme d'onde : du son partout, la plus forte crête à 1.
        let wave = f.waveform(&mp3, 20.0, 100).unwrap();
        assert_eq!(wave.len(), 100);
        assert!(wave.iter().all(|v| *v > 0.5), "{wave:?}");
        assert!(wave.contains(&1.0));

        let cut = dir.join("b.mp3");
        f.cut(&mp3, &cut, 5.0, 12.5, true).unwrap();
        let d = f.duration(&cut).unwrap();
        assert!((d - 7.5).abs() < 0.1, "{d}");

        // Fondus : le début est silencieux, le milieu non.
        let faded = dir.join("c.mp3");
        let render = Render { range: Some((2.0, 12.0)), fade_in: 3.0, fade_out: 3.0, exact: true };
        f.render(&mp3, &faded, 20.0, &render).unwrap();
        assert!((f.duration(&faded).unwrap() - 10.0).abs() < 0.1);
        let wave = f.waveform(&faded, 10.0, 20).unwrap();
        assert!(wave[0] < 0.2 && wave[19] < 0.2 && wave[10] > 0.9, "{wave:?}");
        assert_eq!(
            Render { fade_in: 2.0, fade_out: 1.0, ..Default::default() }.fade_filter(0.0, 30.0).as_deref(),
            Some("afade=t=in:st=0.000:d=2.000,afade=t=out:st=29.000:d=1.000")
        );

        let mp4 = dir.join("a.mp4");
        make(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=10:size=320x240:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=10",
                "-shortest",
                "-c:a",
                "aac",
                "-g",
                "250",
            ],
            &mp4,
        );
        let cut = dir.join("b.mp4");
        f.cut(&mp4, &cut, 3.0, 6.0, true).unwrap();
        let d = f.duration(&cut).unwrap();
        if f.h264_encoder().is_some() {
            assert!((d - 3.0).abs() < 0.15, "{d}");
        }
        assert!(f.cut(&mp4, &cut, 6.0, 6.0, true).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
