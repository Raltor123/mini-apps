//! Ce qui change d'une plateforme à l'autre (bureau, téléphone).

use std::path::{Path, PathBuf};

use glaneur_core::ytdlp::Engine;

/// Une lecture en cours (pour choisir où couper).
pub trait Playback {
    fn is_playing(&mut self) -> bool;
    fn stop(&mut self);
}

pub trait Platform {
    /// Fichier des réglages.
    fn settings_file(&self) -> Option<PathBuf>;
    /// Cache : les fichiers entiers mis de côté avant une coupe.
    fn cache_dir(&self) -> PathBuf;
    /// Fichier de la langue choisie.
    fn lang_file(&self) -> Option<PathBuf>;
    fn default_music_dir(&self) -> PathBuf;
    fn default_video_dir(&self) -> PathBuf;
    /// yt-dlp, ou ce qui manque pour le lancer.
    fn engine(&self) -> Result<Engine, String>;
    /// Choisir un dossier (`None` : annulé ou impossible).
    fn pick_folder(&self, _start: &Path) -> Option<PathBuf> {
        None
    }
    fn can_pick_folder(&self) -> bool {
        false
    }
    /// Ouvre un fichier, un dossier ou un lien avec l'application par défaut.
    fn open(&self, _target: &str) {}
    /// Joue `secs` secondes d'un fichier téléchargé à partir de `start`
    /// (`video` : avec l'image ; `filter` : filtre audio de ffmpeg, les
    /// fondus, en temps du fichier).
    fn play(
        &self,
        _file: &Path,
        _start: f64,
        _secs: f64,
        _video: bool,
        _filter: Option<&str>,
    ) -> Option<Box<dyn Playback>> {
        None
    }
    fn can_play(&self) -> bool {
        false
    }
    /// Zone de l'écran hors barres système, en pixels : (gauche, haut,
    /// droite, bas). `None` : toute la fenêtre est utilisable.
    fn content_rect(&self) -> Option<[i32; 4]> {
        None
    }
    /// Bouton retour sur l'écran principal : quitter (mettre en arrière-plan).
    fn leave(&self) {}
    /// Garder l'écran allumé (téléchargements en cours) ou non.
    fn keep_screen_on(&self, _on: bool) {}
    /// Texte partagé avec l'appli depuis une autre (lien YouTube…).
    fn shared_text(&self) -> Option<String> {
        None
    }
}
