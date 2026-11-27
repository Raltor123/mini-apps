//! Lecture et écriture des images raster, et des documents (OpenRaster ou image simple).

use std::io::{Cursor, Write};
use std::path::Path;

use grain_core::error::{MAX_SIDE, check_size};
use grain_core::{Document, RgbaImage};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::tiff::TiffEncoder;
use image::codecs::webp::WebPEncoder;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};

use crate::error::{Error, Result};
use crate::jpeg::{self, JpegInfo};
use crate::ora;

/// Une image décodée, avec ce que le fichier disait d'elle.
#[derive(Debug)]
pub struct LoadedImage {
    pub image: RgbaImage,
    /// Profil ICC embarqué, conservé tel quel (les pixels ne sont pas convertis).
    pub icc: Option<Vec<u8>>,
    /// Pour un JPEG : tables de quantification, sous-échantillonnage, etc.
    pub jpeg: Option<JpegInfo>,
    pub format: Option<ImageFormat>,
}

fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(MAX_SIDE);
    l.max_image_height = Some(MAX_SIDE);
    l.max_alloc = Some(2 << 30);
    l
}

/// Décode une image en mémoire. L'orientation EXIF est appliquée : la photo ressort droite.
/// Les images 16 bits sont ramenées à 8 bits.
pub fn decode_bytes(bytes: &[u8]) -> Result<LoadedImage> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format();
    let mut decoder = reader.into_decoder()?;
    decoder.set_limits(limits())?;
    let icc = decoder.icc_profile()?;
    let orientation = decoder.orientation()?;
    let mut dynimg = DynamicImage::from_decoder(decoder)?;
    dynimg.apply_orientation(orientation);
    let rgba = dynimg.into_rgba8();
    let (w, h) = rgba.dimensions();
    check_size(w, h)?;
    let image = RgbaImage::from_raw(w, h, rgba.into_raw())?;
    let jpeg = if format == Some(ImageFormat::Jpeg) {
        jpeg::parse(bytes).ok()
    } else {
        None
    };
    Ok(LoadedImage {
        image,
        icc,
        jpeg,
        format,
    })
}

pub fn load_image(path: &Path) -> Result<LoadedImage> {
    decode_bytes(&std::fs::read(path)?)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Ouvre un fichier : `.ora` donne ses calques, toute autre image donne un document à un calque.
pub fn load_document(path: &Path) -> Result<Document> {
    if extension(path) == "ora" {
        return ora::read(std::fs::File::open(path)?);
    }
    let loaded = load_image(path)?;
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Calque");
    let mut doc = Document::from_image(&loaded.image, name)?;
    doc.set_icc(loaded.icc);
    Ok(doc)
}

#[derive(Clone, Debug)]
pub struct SaveOptions {
    /// Qualité JPEG (1..=100).
    pub jpeg_quality: u8,
    /// Couleur sur laquelle la transparence est aplatie pour un JPEG.
    pub background: [u8; 3],
    /// Profil ICC à écrire ; à défaut, celui du document.
    pub icc: Option<Vec<u8>>,
}

impl Default for SaveOptions {
    fn default() -> Self {
        Self {
            jpeg_quality: 95,
            background: [255, 255, 255],
            icc: None,
        }
    }
}

/// Encode en PNG, avec profil ICC si fourni.
pub fn encode_png(img: &RgbaImage, icc: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
    if let Some(p) = icc {
        let _ = enc.set_icc_profile(p.to_vec());
    }
    enc.write_image(&img.data, img.width, img.height, ExtendedColorType::Rgba8)?;
    Ok(out)
}

fn encode_by_extension(path: &Path, img: &RgbaImage, opts: &SaveOptions) -> Result<Vec<u8>> {
    let icc = opts.icc.as_deref();
    match extension(path).as_str() {
        "png" => encode_png(img, icc),
        "jpg" | "jpeg" => {
            let mut rgb = Vec::with_capacity(img.width as usize * img.height as usize * 3);
            for p in img.data.chunks_exact(4) {
                let a = u32::from(p[3]);
                for (&c, &bg) in p[..3].iter().zip(&opts.background) {
                    rgb.push(((u32::from(c) * a + u32::from(bg) * (255 - a) + 127) / 255) as u8);
                }
            }
            let mut out = Vec::new();
            let mut enc = JpegEncoder::new_with_quality(&mut out, opts.jpeg_quality.clamp(1, 100));
            if let Some(p) = icc {
                let _ = enc.set_icc_profile(p.to_vec());
            }
            enc.write_image(&rgb, img.width, img.height, ExtendedColorType::Rgb8)?;
            Ok(out)
        }
        "webp" => {
            let mut out = Vec::new();
            let mut enc = WebPEncoder::new_lossless(&mut out);
            if let Some(p) = icc {
                let _ = enc.set_icc_profile(p.to_vec());
            }
            enc.write_image(&img.data, img.width, img.height, ExtendedColorType::Rgba8)?;
            Ok(out)
        }
        "tif" | "tiff" => {
            let mut out = Cursor::new(Vec::new());
            TiffEncoder::new(&mut out).write_image(&img.data, img.width, img.height, ExtendedColorType::Rgba8)?;
            Ok(out.into_inner())
        }
        other => Err(Error::Unsupported(format!(
            "extension « .{other} » (png, jpg, webp, tiff, ora)"
        ))),
    }
}

/// Écrit `bytes` dans `path` sans jamais laisser un fichier à moitié écrit : on passe par
/// un fichier voisin, renommé à la fin.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".grain-tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(res?)
}

/// Enregistre un PNG RGB 16 bits (`rgb` : `width × height × 3` échantillons entrelacés).
pub fn save_png16(path: &Path, width: u32, height: u32, rgb: &[u16], icc: Option<&[u8]>) -> Result<()> {
    check_size(width, height)?;
    let expected = width as usize * height as usize * 3;
    if rgb.len() != expected {
        return Err(Error::Core(grain_core::Error::BadBuffer {
            got: rgb.len(),
            expected,
        }));
    }
    let bytes: Vec<u8> = rgb.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let mut out = Vec::new();
    let mut enc = PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
    if let Some(p) = icc {
        let _ = enc.set_icc_profile(p.to_vec());
    }
    enc.write_image(&bytes, width, height, ExtendedColorType::Rgb16)?;
    write_atomic(path, &out)
}

/// Enregistre une image (format selon l'extension : png, jpg, webp, tiff).
pub fn save_image(path: &Path, img: &RgbaImage, opts: &SaveOptions) -> Result<()> {
    write_atomic(path, &encode_by_extension(path, img, opts)?)
}

/// Enregistre un document : `.ora` garde les calques, les autres formats reçoivent l'image aplatie.
pub fn save_document(path: &Path, doc: &Document, opts: &SaveOptions) -> Result<()> {
    if extension(path) == "ora" {
        return write_atomic(path, &ora::write_to_vec(doc)?);
    }
    let mut opts = opts.clone();
    if opts.icc.is_none() {
        opts.icc = doc.icc().map(<[u8]>::to_vec);
    }
    save_image(path, &doc.render()?, &opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                img.set_pixel(x, y, [(x * 5) as u8, (y * 9) as u8, ((x ^ y) * 3) as u8, 255]);
            }
        }
        img
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("grain-io-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn png_round_trip_is_lossless_and_keeps_icc() {
        let img = gradient(37, 21);
        let icc = vec![7u8; 300];
        let bytes = encode_png(&img, Some(&icc)).unwrap();
        let back = decode_bytes(&bytes).unwrap();
        assert_eq!(back.image, img);
        assert_eq!(back.icc.as_deref(), Some(&icc[..]));
        assert_eq!(back.format, Some(ImageFormat::Png));
        assert!(back.jpeg.is_none());
    }

    #[test]
    fn jpeg_save_reports_its_quality_on_reload() {
        let path = tmp("q60.jpg");
        save_image(
            &path,
            &gradient(64, 48),
            &SaveOptions {
                jpeg_quality: 60,
                ..Default::default()
            },
        )
        .unwrap();
        let loaded = load_image(&path).unwrap();
        let info = loaded.jpeg.expect("infos JPEG");
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(info.luma_quality().unwrap().quality, 60);
        assert_eq!(loaded.image.width, 64);
    }

    #[test]
    fn alpha_is_flattened_on_white_for_jpeg() {
        let img = RgbaImage::new(16, 16).unwrap(); // entièrement transparent
        let path = tmp("alpha.jpg");
        save_image(&path, &img, &SaveOptions::default()).unwrap();
        let back = load_image(&path).unwrap().image;
        assert!(back.pixel(8, 8)[0] >= 250);
    }

    #[test]
    fn png16_keeps_sixteen_bits() {
        let path = tmp("deep.png");
        let px: Vec<u16> = vec![0, 257, 40_000, 65_535, 1, 2];
        save_png16(&path, 2, 1, &px, None).unwrap();
        let img = image::open(&path).unwrap().into_rgb16();
        assert_eq!(img.into_raw(), px);
        assert!(save_png16(&path, 2, 2, &px, None).is_err());
    }

    #[test]
    fn webp_and_tiff_round_trip() {
        let img = gradient(20, 20);
        for name in ["a.webp", "a.tiff"] {
            let path = tmp(name);
            save_image(&path, &img, &SaveOptions::default()).unwrap();
            assert_eq!(load_image(&path).unwrap().image, img, "{name}");
        }
    }

    #[test]
    fn unknown_extension_is_an_error_and_writes_nothing() {
        let path = tmp("x.xyz");
        let err = save_image(&path, &gradient(4, 4), &SaveOptions::default()).unwrap_err();
        assert!(matches!(err, Error::Unsupported(_)));
        assert!(!path.exists());
    }

    #[test]
    fn undecodable_data_is_an_error() {
        assert!(decode_bytes(b"ceci n'est pas une image").is_err());
        assert!(decode_bytes(&[]).is_err());
    }

    #[test]
    fn document_round_trip_through_png_keeps_the_profile() {
        let mut doc = Document::from_image(&gradient(10, 10), "p").unwrap();
        doc.set_icc(Some(vec![1, 2, 3, 4, 5, 6, 7, 8]));
        let path = tmp("doc.png");
        save_document(&path, &doc, &SaveOptions::default()).unwrap();
        let back = load_document(&path).unwrap();
        assert_eq!(back.render().unwrap(), doc.render().unwrap());
        assert_eq!(back.icc(), doc.icc());
    }
}
