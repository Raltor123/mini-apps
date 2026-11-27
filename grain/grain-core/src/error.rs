//! Erreurs du cœur.

use crate::layer::LayerId;

/// Erreurs possibles des opérations du cœur.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("calque introuvable (id {0})")]
    LayerNotFound(LayerId),
    #[error("calque verrouillé (id {0})")]
    LayerLocked(LayerId),
    #[error("indice de calque hors limites : {0}")]
    BadIndex(usize),
    #[error("dimensions invalides : {w} × {h}")]
    BadSize { w: u32, h: u32 },
    #[error("rectangle vide")]
    EmptyRect,
    #[error("tampon de {got} octets, {expected} attendus")]
    BadBuffer { got: usize, expected: usize },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Plus grand côté accepté, en pixels.
pub const MAX_SIDE: u32 = 32_768;
/// Plus grande surface acceptée (256 mégapixels), pour éviter de saturer la mémoire.
pub const MAX_AREA: u64 = 268_435_456;

/// Vérifie qu'une taille est exploitable.
pub fn check_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_AREA {
        return Err(Error::BadSize { w, h });
    }
    Ok(())
}
