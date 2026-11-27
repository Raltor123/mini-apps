//! Réglages, enregistrés en JSON.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Où vont les MP3.
    pub music_dir: PathBuf,
    /// Où vont les vidéos.
    pub video_dir: PathBuf,
    /// Hauteur maximale des vidéos (`None` : la meilleure).
    pub video_height: Option<u32>,
    /// Coupe exacte des vidéos (réencodage : plus lent).
    pub precise_cut: bool,
    /// MP3 sans passer par la fiche (playlists…) : métadonnées Deezer du
    /// morceau le plus probable, s'il l'est assez.
    pub auto_metadata: bool,
    /// Ranger les fichiers dès qu'ils sont téléchargés, sans attendre qu'on
    /// les valide.
    pub auto_save: bool,
    /// Téléchargements simultanés.
    pub parallel: usize,
    /// Laisse yt-dlp récupérer sur GitHub le script qui résout les défis
    /// JavaScript de YouTube, s'il n'est pas installé.
    pub remote_components: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            music_dir: PathBuf::new(),
            video_dir: PathBuf::new(),
            video_height: Some(1080),
            precise_cut: true,
            auto_metadata: true,
            auto_save: false,
            parallel: 2,
            remote_components: false,
        }
    }
}

/// Hauteurs de vidéo proposées (`None` : la meilleure).
pub const HEIGHTS: [Option<u32>; 7] = [None, Some(2160), Some(1440), Some(1080), Some(720), Some(480), Some(360)];

pub fn height_label(h: Option<u32>) -> String {
    match h {
        None => crate::tr!("Best", "La meilleure").to_string(),
        Some(2160) => "2160p (4K)".to_string(),
        Some(h) => format!("{h}p"),
    }
}

impl Settings {
    /// Les réglages de `file`, sinon `defaults` ; les dossiers vides sont
    /// remplacés par ceux de `defaults`.
    pub fn load(file: Option<&Path>, defaults: Settings) -> Settings {
        let mut s: Settings = file
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| defaults.clone());
        if s.music_dir.as_os_str().is_empty() {
            s.music_dir = defaults.music_dir;
        }
        if s.video_dir.as_os_str().is_empty() {
            s.video_dir = defaults.video_dir;
        }
        s.parallel = s.parallel.clamp(1, 4);
        s
    }

    pub fn save(&self, file: Option<&Path>) {
        let Some(file) = file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(file, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let file = std::env::temp_dir().join(format!("glaneur-settings-{}.json", std::process::id()));
        let defaults = Settings { music_dir: "/m".into(), video_dir: "/v".into(), ..Default::default() };
        assert_eq!(Settings::load(Some(&file), defaults.clone()), defaults);
        let mine = Settings { auto_metadata: false, parallel: 9, ..defaults.clone() };
        mine.save(Some(&file));
        let back = Settings::load(Some(&file), defaults.clone());
        assert!(!back.auto_metadata);
        assert_eq!(back.parallel, 4);
        std::fs::write(&file, r#"{"auto_metadata": false}"#).unwrap();
        assert_eq!(Settings::load(Some(&file), defaults).music_dir, PathBuf::from("/m"));
        let _ = std::fs::remove_file(file);
    }
}
