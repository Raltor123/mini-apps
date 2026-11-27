//! Erreurs du cœur.

use std::fmt;

use crate::layer::LayerId;
use crate::trf;

/// Erreurs possibles des opérations du cœur.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    LayerNotFound(LayerId),
    LayerLocked(LayerId),
    BadIndex(usize),
    BadSize { w: u32, h: u32 },
    EmptyRect,
    BadBuffer { got: usize, expected: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            Error::LayerNotFound(id) => trf!("layer not found (id {id})", "calque introuvable (id {id})"),
            Error::LayerLocked(id) => trf!("layer locked (id {id})", "calque verrouillé (id {id})"),
            Error::BadIndex(i) => trf!("layer index out of range: {i}", "indice de calque hors limites : {i}"),
            Error::BadSize { w, h } => trf!("invalid size: {w} × {h}", "dimensions invalides : {w} × {h}"),
            Error::EmptyRect => crate::tr!("empty rectangle", "rectangle vide").to_owned(),
            Error::BadBuffer { got, expected } => {
                trf!("buffer of {got} bytes, {expected} expected", "tampon de {got} octets, {expected} attendus")
            }
        })
    }
}

impl std::error::Error for Error {}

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
