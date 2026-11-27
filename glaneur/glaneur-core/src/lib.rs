//! Glaneur : le cœur, sans interface.
//!
//! - [`input`] : ce que l'utilisateur tape (recherche, lien de vidéo ou de
//!   playlist) ;
//! - [`ytdlp`] : recherche, informations et téléchargement par `yt-dlp` ;
//! - [`deezer`] et [`matching`] : métadonnées des musiques, classées de la
//!   plus probable à la moins probable ;
//! - [`tags`] : étiquettes ID3 des MP3 et noms de fichiers ;
//! - [`cut`] : couper un fichier téléchargé.

pub mod cut;
pub mod deezer;
pub mod input;
pub mod matching;
pub mod tags;
pub mod time;
pub mod video;
pub mod ytdlp;

pub use input::Input;
pub use tags::Tags;
pub use video::{Chapter, Details, Playlist, Video};
