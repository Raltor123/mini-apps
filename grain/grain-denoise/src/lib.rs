//! Débruitage mono-image pour photos de téléphone sombres et recompressées en JPEG.
//!
//! Le moteur est *classique* (sans réseau de neurones) et connaît le JPEG :
//!
//! 1. **Déblocage** : quand on connaît les tables de quantification du fichier, on
//!    « recompresse » l'image sur les 64 grilles 8×8 décalées avec ces mêmes tables et on
//!    moyenne (Nosratinia, 2001). Les blocs disparaissent, ce qui est réellement présent
//!    dans l'image reste.
//! 2. **Luminance** : moyennes non locales (NLM) rapides, calculées par bandes.
//! 3. **Chrominance** : filtre bilatéral guidé par la luminance, à la résolution native
//!    de la chrominance (moitié de celle de la luminance en 4:2:0).
//! 4. **Sortie** en virgule flottante, avec relevé optionnel des ombres en lumière
//!    linéaire, tramage et grain : un débruitage qui repasse par des entiers 8 bits avant
//!    d'éclaircir fait réapparaître des bandes dans les noirs.

pub mod chroma;
pub mod dct;
pub mod deblock;
pub mod engine;
pub mod nlm;
pub mod noise;
pub mod output;
pub mod plane;

pub use engine::{Hooks, JpegModel, Params, Preset, Stage, denoise};
pub use output::{FloatImage, Post};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    Core(grain_core::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Cancelled => f.write_str(grain_core::tr!("operation cancelled", "opération annulée")),
            Error::Core(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Core(e) => Some(e),
            Error::Cancelled => None,
        }
    }
}

impl From<grain_core::Error> for Error {
    fn from(e: grain_core::Error) -> Self {
        Error::Core(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
