//! Erreurs d'entrée / sortie.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("image : {0}")]
    Image(#[from] image::ImageError),
    #[error("archive : {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("{0}")]
    Core(#[from] grain_core::Error),
    #[error("fichier OpenRaster invalide : {0}")]
    Ora(String),
    #[error("JPEG invalide : {0}")]
    Jpeg(String),
    #[error("format non pris en charge : {0}")]
    Unsupported(String),
    #[error("presse-papiers : {0}")]
    Clipboard(String),
}

pub type Result<T> = std::result::Result<T, Error>;
