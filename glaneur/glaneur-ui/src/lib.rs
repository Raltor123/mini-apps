//! Glaneur : l'interface (egui), commune au bureau et au téléphone.
//!
//! La plateforme fournit ses chemins, yt-dlp et quelques services
//! ([`Platform`]) ; [`App::ui`] dessine tout, en deux colonnes sur un grand
//! écran, en onglets sur un petit.

pub mod i18n;

mod app;
mod crop;
mod dialog;
mod editor;
mod folders;
mod jobs;
mod meta;
mod platform;
mod settings;
pub mod text;

pub use app::App;
pub use jobs::KeepAlive;
pub use platform::{Fades, Platform, Playback};
pub use settings::Settings;
