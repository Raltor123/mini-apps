//! Source de vidéo du téléphone : ses caméras, et une capture que l'on
//! démarre avec des réglages. Sur Android, c'est la caméra et l'encodeur
//! matériel ([`crate::capture`]) ; l'aperçu sur ordinateur n'en a pas.

use lens_core::{CameraInfo, Packet, StreamSettings};

/// Reçoit la vidéo encodée, ou l'erreur qui a arrêté la capture.
pub type Sink = Box<dyn FnMut(Result<Packet, String>) + Send>;

pub trait VideoSource: Send + Sync {
    /// Caméras utilisables (vide sans autorisation d'utiliser la caméra).
    fn cameras(&self) -> Vec<CameraInfo>;
    /// Lance la capture avec `camera` et les réglages `settings` (déjà
    /// ajustés à ce que la caméra sait faire).
    fn start(&self, camera: &CameraInfo, settings: &StreamSettings, sink: Sink) -> Result<Box<dyn Running>, String>;
}

/// Capture en cours ; elle s'arrête quand on la lâche.
pub trait Running: Send {
    /// Demande une image clé au plus tôt (l'ordinateur a perdu le fil).
    fn request_key_frame(&self);
    /// Change le débit de l'encodeur en cours de route.
    fn set_bitrate(&self, kbps: u32);
}
