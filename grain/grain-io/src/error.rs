//! Erreurs d'entrée / sortie.

use std::fmt;

use grain_core::trf;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Image(image::ImageError),
    Zip(zip::result::ZipError),
    Core(grain_core::Error),
    Ora(String),
    Jpeg(String),
    Unsupported(String),
    Clipboard(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Core(e) => write!(f, "{e}"),
            Error::Image(e) => f.write_str(&trf!("image: {e}", "image : {e}")),
            Error::Zip(e) => f.write_str(&trf!("archive: {e}", "archive : {e}")),
            Error::Ora(m) => f.write_str(&trf!("invalid OpenRaster file: {m}", "fichier OpenRaster invalide : {m}")),
            Error::Jpeg(m) => f.write_str(&trf!("invalid JPEG: {m}", "JPEG invalide : {m}")),
            Error::Unsupported(m) => f.write_str(&trf!("unsupported format: {m}", "format non pris en charge : {m}")),
            Error::Clipboard(m) => f.write_str(&trf!("clipboard: {m}", "presse-papiers : {m}")),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Image(e) => Some(e),
            Error::Zip(e) => Some(e),
            Error::Core(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<image::ImageError> for Error {
    fn from(e: image::ImageError) -> Self {
        Error::Image(e)
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        Error::Zip(e)
    }
}

impl From<grain_core::Error> for Error {
    fn from(e: grain_core::Error) -> Self {
        Error::Core(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
