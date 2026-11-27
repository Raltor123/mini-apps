//! Entrées / sorties de Grain : formats d'image, analyse JPEG, OpenRaster, presse-papiers.

pub mod clipboard;
pub mod error;
pub mod formats;
pub mod jpeg;
pub mod ora;

pub use error::{Error, Result};
pub use formats::{
    LoadedImage, SaveOptions, decode_bytes, encode_png, load_document, load_image, save_document, save_image,
    save_png16,
};
pub use jpeg::{JpegInfo, QualityEstimate};
