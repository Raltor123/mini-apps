//! Cœur d'édition de Grain.
//!
//! Document, calques en tuiles, historique annuler/rétablir, modes de fusion,
//! composition CPU et rééchantillonnage en lumière linéaire. Aucune dépendance
//! graphique ni GPU : tout se teste sans fenêtre.

pub mod blend;
pub mod color;
pub mod compose;
pub mod document;
pub mod error;
pub mod geometry;
pub mod history;
pub mod i18n;
pub mod image;
pub mod layer;
pub mod quant;
pub mod raster;
pub mod resample;

pub use blend::BlendMode;
pub use document::{Command, Document};
pub use error::{Error, Result};
pub use geometry::{Anchor, Rect, Transform};
pub use image::RgbaImage;
pub use layer::{Layer, LayerId, LayerProps};
pub use raster::{Raster, TILE, Tile};
