//! Images choisies pour un jeu : on garde du JPEG ou du PNG, que
//! l'interface sait lire ; les autres formats sont convertis en PNG.

use std::io::Cursor;

use image::ImageFormat;

/// Formats proposés dans le sélecteur de fichiers.
pub const FILTER: (&str, &[&str]) =
    ("Images", &["png", "PNG", "jpg", "JPG", "jpeg", "JPEG", "webp", "WEBP", "bmp", "BMP", "ico", "ICO"]);

/// Vérifie que `bytes` est une image JPEG ou PNG lisible.
pub fn check(bytes: &[u8]) -> Result<(), String> {
    match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg | ImageFormat::Png) => {
            image::load_from_memory(bytes).map(|_| ()).map_err(|e| e.to_string())
        }
        Ok(f) => Err(format!("{f:?}")),
        Err(e) => Err(e.to_string()),
    }
}

/// Image prête à enregistrer : JPEG et PNG tels quels, le reste (WebP,
/// BMP, ICO) converti en PNG. Une icône .ico donne sa plus grande taille.
pub fn prepare(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let format = image::guess_format(&bytes).map_err(|e| e.to_string())?;
    let img = image::load_from_memory_with_format(&bytes, format).map_err(|e| e.to_string())?;
    if matches!(format, ImageFormat::Jpeg | ImageFormat::Png) {
        return Ok(bytes);
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(format: ImageFormat) -> Vec<u8> {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 3, image::Rgba([200, 10, 10, 255])));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn kept_or_converted() {
        let png = encode(ImageFormat::Png);
        assert_eq!(prepare(png.clone()).unwrap(), png);
        let bmp = prepare(encode(ImageFormat::Bmp)).unwrap();
        assert_eq!(image::guess_format(&bmp).unwrap(), ImageFormat::Png);
        assert!(check(&bmp).is_ok());
        assert!(check(&encode(ImageFormat::Bmp)).is_err());
        assert!(prepare(b"not an image".to_vec()).is_err());
    }
}
