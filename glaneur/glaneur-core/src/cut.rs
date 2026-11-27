//! Couper un fichier déjà téléchargé, avec ffmpeg.
//!
//! - MP3 (et autres fichiers de son) : copie des trames, sans réencoder ni
//!   perdre en qualité ; précis à la trame près (26 ms).
//! - Vidéo exacte : l'image est réencodée en H.264 (libx264, sinon
//!   libopenh264), le son copié ; sinon copie, la coupe tombant alors sur
//!   l'image clé précédente (quelques secondes plus tôt au pire).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Extensions des fichiers de son seul.
const AUDIO: [&str; 6] = ["mp3", "m4a", "opus", "ogg", "flac", "wav"];

pub fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

/// Comment lancer ffmpeg (et ffprobe, à côté).
#[derive(Clone, Debug)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Default for Ffmpeg {
    fn default() -> Self {
        Ffmpeg { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into() }
    }
}

impl Ffmpeg {
    /// D'après `--ffmpeg-location` de yt-dlp : le dossier, ou le programme.
    pub fn at(location: Option<&Path>) -> Ffmpeg {
        match location {
            None => Ffmpeg::default(),
            Some(p) if p.is_dir() => Ffmpeg { ffmpeg: p.join("ffmpeg"), ffprobe: p.join("ffprobe") },
            Some(p) => Ffmpeg { ffmpeg: p.to_path_buf(), ffprobe: p.with_file_name("ffprobe") },
        }
    }

    /// Encodeur H.264 disponible (vérifié une fois).
    pub fn h264_encoder(&self) -> Option<&'static str> {
        static FOUND: OnceLock<Option<&'static str>> = OnceLock::new();
        *FOUND.get_or_init(|| {
            let out =
                Command::new(&self.ffmpeg).args(["-hide_banner", "-encoders"]).stdin(Stdio::null()).output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            let has = |name: &str| text.lines().any(|l| l.split_whitespace().nth(1) == Some(name));
            ["libx264", "libopenh264"].into_iter().find(|e| has(e))
        })
    }

    /// Débit total du fichier (bits/s).
    fn bit_rate(&self, path: &Path) -> Option<f64> {
        let out = Command::new(&self.ffprobe)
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
        let mut child = Command::new(&self.ffmpeg)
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
        let out = Command::new(&self.ffprobe)
            .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }

    /// Écrit dans `output` le passage `start`–`end` (secondes) de `input`.
    /// `exact` ne change rien pour le son seul, toujours précis.
    pub fn cut(&self, input: &Path, output: &Path, start: f64, end: f64, exact: bool) -> Result<(), String> {
        if end <= start {
            return Err("passage vide".to_string());
        }
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
        cmd.args(["-ss", &format!("{start:.3}")]).arg("-i").arg(input);
        cmd.args(["-t", &format!("{:.3}", end - start)]);
        if is_audio(input) {
            cmd.args(["-map", "0:a", "-c", "copy"]);
        } else {
            match self.h264_encoder().filter(|_| exact) {
                Some(encoder) => {
                    cmd.args(["-map", "0:v:0", "-map", "0:a?", "-c:a", "copy", "-c:v", encoder]);
                    if encoder == "libx264" {
                        cmd.args(["-preset", "veryfast", "-crf", "18"]);
                    } else {
                        // libopenh264 ne vise qu'un débit : celui du fichier.
                        let rate = self.bit_rate(input).unwrap_or(4e6).clamp(5e5, 4e7);
                        cmd.args(["-b:v", &format!("{:.0}", rate * 1.2)]);
                    }
                    cmd.args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"]);
                }
                None => {
                    cmd.args(["-map", "0", "-c", "copy", "-avoid_negative_ts", "make_zero"]);
                }
            }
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
