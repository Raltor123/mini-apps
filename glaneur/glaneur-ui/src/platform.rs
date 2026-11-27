//! Ce qui change d'une plateforme à l'autre (bureau, téléphone).

use std::path::{Path, PathBuf};

use glaneur_core::ytdlp::Engine;

/// Fondus à faire entendre pendant une lecture, en temps du fichier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fades {
    /// Début et fin du passage gardé.
    pub start: f64,
    pub end: f64,
    /// Durées des fondus (0 : aucun).
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Fades {
    /// En filtre ffmpeg (`afade`), pour ffplay.
    pub fn ffmpeg_filter(&self) -> Option<String> {
        let render = glaneur_core::cut::Render {
            range: Some((self.start, self.end)),
            fade_in: self.fade_in,
            fade_out: self.fade_out,
            exact: false,
        };
        render.fade_filter(0.0, self.end)
    }
}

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
    /// Sélecteur de dossier du système qui répond plus tard (téléphone) :
    /// lancé ici, réponse par [`Platform::picked_folder`].
    fn request_folder(&self) -> bool {
        false
    }
    /// Réponse de [`Platform::request_folder`] : `Some(Ok(dossier))`,
    /// `Some(Err(raison))`, ou `Some(Err(""))` si annulé.
    fn picked_folder(&self) -> Option<Result<PathBuf, String>> {
        None
    }
    /// Racine du stockage (nom affiché, chemin), pour montrer les dossiers
    /// en court.
    fn storage_root(&self) -> Option<(String, PathBuf)> {
        None
    }
    /// Ouvre un fichier, un dossier ou un lien avec l'application par défaut.
    fn open(&self, _target: &str) {}
    /// Sait ouvrir un dossier (explorateur de fichiers).
    fn can_open_folder(&self) -> bool {
        true
    }
    /// Joue `secs` secondes d'un fichier téléchargé à partir de `start`
    /// (`video` : avec l'image si possible ; `fades` : fondus à entendre).
    fn play(
        &self,
        _file: &Path,
        _start: f64,
        _secs: f64,
        _video: bool,
        _fades: Option<Fades>,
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
    /// Dossier des données : la file des téléchargements et leur dossier de
    /// travail.
    fn data_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Garder l'appli en vie pendant les téléchargements (téléphone : service
    /// en arrière-plan).
    fn keep_alive(&self) -> Option<std::sync::Arc<dyn crate::jobs::KeepAlive>> {
        None
    }
    /// Un fichier téléchargé est prêt ou a changé (coupé, étiqueté) : pour
    /// que les applis de musique le voient.
    fn file_changed(&self, _path: &Path) {}
    /// Polices de secours (symboles absents des polices d'egui) : nom et
    /// contenu d'un fichier TTF/OTF.
    fn extra_fonts(&self) -> Vec<(String, Vec<u8>)> {
        vec![]
    }
    /// Texte partagé avec l'appli depuis une autre (lien YouTube…).
    fn shared_text(&self) -> Option<String> {
        None
    }
}
