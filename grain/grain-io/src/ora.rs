//! OpenRaster (.ora) : une archive zip avec `stack.xml` et un PNG par calque.
//! Spécification : <https://www.openraster.org/>.
//!
//! Limites connues : les groupes (`<stack>` imbriqués) sont aplatis, sans leur opacité ni
//! leur visibilité propres ; les masques et calques de réglage n'existent pas dans Grain.
//! Extension privée : le profil ICC du document est gardé dans `grain/profile.icc`
//! (ignoré par les autres logiciels).

use std::io::{Cursor, Read, Seek, Write};

use grain_core::error::{MAX_AREA, check_size};
use grain_core::resample;
use grain_core::{BlendMode, Document, Layer, Raster, Rect, RgbaImage};
use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{Error, Result};
use crate::formats::{decode_bytes, encode_png};
use grain_core::{tr, trf};

const MAX_LAYERS: usize = 512;
const MAX_ENTRY: u64 = 1 << 30;
const ICC_PATH: &str = "grain/profile.icc";

fn bad(msg: impl Into<String>) -> Error {
    Error::Ora(msg.into())
}

struct LayerInfo {
    src: String,
    name: String,
    x: i32,
    y: i32,
    opacity: f32,
    visible: bool,
    blend: BlendMode,
    locked: bool,
}

fn read_entry<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str, max: u64) -> Result<Vec<u8>> {
    let entry = zip.by_name(name).map_err(|_| bad(trf!("missing entry “{name}”", "entrée « {name} » absente")))?;
    let mut out = Vec::new();
    entry.take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(bad(trf!("entry “{name}” too large", "entrée « {name} » démesurée")));
    }
    Ok(out)
}

fn parse_stack(xml: &[u8]) -> Result<(u32, u32, Vec<LayerInfo>)> {
    let text =
        std::str::from_utf8(xml).map_err(|_| bad(tr!("stack.xml is not UTF-8", "stack.xml n'est pas de l'UTF-8")))?;
    let mut reader = Reader::from_str(text);
    let mut size: Option<(u32, u32)> = None;
    let mut layers = Vec::new();
    loop {
        let ev = reader.read_event().map_err(|e| bad(trf!("stack.xml: {e}", "stack.xml : {e}")))?;
        let e = match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => e,
            _ => continue,
        };
        let is_image = e.name().as_ref() == b"image";
        let is_layer = e.name().as_ref() == b"layer";
        if !is_image && !is_layer {
            continue;
        }
        let get = |key: &str| -> Result<Option<String>> {
            for a in e.attributes() {
                let a = a.map_err(|e| bad(trf!("attribute: {e}", "attribut : {e}")))?;
                if a.key.as_ref() == key.as_bytes() {
                    let v = a
                        .decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())
                        .map_err(|e| bad(trf!("attribute: {e}", "attribut : {e}")))?;
                    return Ok(Some(v.into_owned()));
                }
            }
            Ok(None)
        };
        if is_image {
            let w = get("w")?.and_then(|v| v.trim().parse().ok());
            let h = get("h")?.and_then(|v| v.trim().parse().ok());
            if let (Some(w), Some(h)) = (w, h) {
                size = Some((w, h));
            }
        } else {
            if layers.len() >= MAX_LAYERS {
                return Err(bad(trf!("more than {MAX_LAYERS} layers", "plus de {MAX_LAYERS} calques")));
            }
            let src =
                get("src")?.ok_or_else(|| bad(tr!("layer without a src attribute", "calque sans attribut src")))?;
            layers.push(LayerInfo {
                name: get("name")?.unwrap_or_else(|| trf!("Layer {}", "Calque {}", layers.len() + 1)),
                x: get("x")?.and_then(|v| v.trim().parse().ok()).unwrap_or(0),
                y: get("y")?.and_then(|v| v.trim().parse().ok()).unwrap_or(0),
                opacity: get("opacity")?
                    .and_then(|v| v.trim().parse::<f32>().ok())
                    .filter(|o| o.is_finite())
                    .map_or(1.0, |o| o.clamp(0.0, 1.0)),
                visible: get("visibility")?.is_none_or(|v| v != "hidden"),
                blend: get("composite-op")?.and_then(|v| BlendMode::from_ora(&v)).unwrap_or_default(),
                locked: get("edit-locked")?.is_some_and(|v| v == "true"),
                src,
            });
        }
    }
    let (w, h) = size
        .ok_or_else(|| bad(tr!("image size missing from stack.xml", "dimensions de l'image absentes de stack.xml")))?;
    Ok((w, h, layers))
}

/// Lit un document OpenRaster.
pub fn read<R: Read + Seek>(r: R) -> Result<Document> {
    let mut zip = ZipArchive::new(r)?;
    let xml = read_entry(&mut zip, "stack.xml", 16 << 20)?;
    let (w, h, infos) = parse_stack(&xml)?;
    check_size(w, h)?;

    let mut total_area: u64 = 0;
    // stack.xml liste du haut vers le bas ; Grain range du bas vers le haut.
    let mut layers = Vec::with_capacity(infos.len());
    for (n, info) in infos.iter().rev().enumerate() {
        let png = read_entry(&mut zip, &info.src, MAX_ENTRY)?;
        let img = decode_bytes(&png).map_err(|e| bad(trf!("layer “{}”: {e}", "calque « {} » : {e}", info.name)))?.image;
        total_area += u64::from(img.width) * u64::from(img.height);
        if total_area > MAX_AREA * 2 {
            return Err(bad(tr!("the layers add up to too many pixels", "les calques totalisent trop de pixels")));
        }
        let mut layer = Layer::new(n as u64 + 1, &info.name, Raster::from_image(&img), (info.x, info.y));
        layer.props.opacity = info.opacity;
        layer.props.visible = info.visible;
        layer.props.blend = info.blend;
        layer.props.locked = info.locked;
        layers.push(layer);
    }
    let mut doc = Document::from_parts(Rect::new(0, 0, w, h), layers);
    if let Ok(icc) = read_entry(&mut zip, ICC_PATH, 16 << 20) {
        doc.set_icc(Some(icc));
    }
    Ok(doc)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Écrit un document OpenRaster.
pub fn write<W: Write + Seek>(doc: &Document, w: W) -> Result<()> {
    let canvas = doc.canvas();
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(w);

    // `mimetype` doit venir en premier et ne pas être compressé.
    zip.start_file("mimetype", stored)?;
    zip.write_all(b"image/openraster")?;

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!("<image version=\"0.0.3\" w=\"{}\" h=\"{}\">\n <stack>\n", canvas.w, canvas.h));
    let n = doc.layers().len();
    for (i, layer) in doc.layers().iter().enumerate().rev() {
        let p = &layer.props;
        let src = format!("data/layer{}.png", n - i);
        xml.push_str(&format!(
            "  <layer name=\"{}\" src=\"{}\" x=\"{}\" y=\"{}\" opacity=\"{}\" visibility=\"{}\" composite-op=\"{}\"{}/>\n",
            xml_escape(&p.name),
            src,
            i64::from(p.offset.0) - i64::from(canvas.x),
            i64::from(p.offset.1) - i64::from(canvas.y),
            p.opacity,
            if p.visible { "visible" } else { "hidden" },
            p.blend.ora_name(),
            if p.locked { " edit-locked=\"true\"" } else { "" },
        ));
        zip.start_file(&src, stored)?;
        zip.write_all(&encode_png(&layer.raster.to_image(), None)?)?;
    }
    xml.push_str(" </stack>\n</image>\n");
    zip.start_file("stack.xml", SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
    zip.write_all(xml.as_bytes())?;

    let merged = doc.render()?;
    zip.start_file("mergedimage.png", stored)?;
    zip.write_all(&encode_png(&merged, None)?)?;
    zip.start_file("Thumbnails/thumbnail.png", stored)?;
    zip.write_all(&encode_png(&thumbnail(&merged)?, None)?)?;

    if let Some(icc) = doc.icc() {
        zip.start_file(ICC_PATH, stored)?;
        zip.write_all(icc)?;
    }
    zip.finish()?;
    Ok(())
}

fn thumbnail(img: &RgbaImage) -> Result<RgbaImage> {
    let longest = img.width.max(img.height);
    if longest <= 256 {
        return Ok(img.clone());
    }
    let s = 256.0 / f64::from(longest);
    let w = ((f64::from(img.width) * s).round() as u32).max(1);
    let h = ((f64::from(img.height) * s).round() as u32).max(1);
    Ok(resample::resize(img, w, h)?)
}

pub fn write_to_vec(doc: &Document) -> Result<Vec<u8>> {
    let mut cur = Cursor::new(Vec::new());
    write(doc, &mut cur)?;
    Ok(cur.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, px: [u8; 4]) -> RgbaImage {
        RgbaImage::filled(w, h, px).unwrap()
    }

    fn sample_doc() -> Document {
        let mut d = Document::new(64, 48, Some([20, 30, 40, 255])).unwrap();
        let a = d.add_layer_from_image(&solid(20, 10, [255, 0, 0, 255]), "Rouge & <co>", Some((5, -3))).unwrap();
        let b = d.add_layer_from_image(&solid(8, 8, [0, 255, 0, 128]), "Vert", Some((30, 30))).unwrap();
        let mut p = d.layer(a).unwrap().props.clone();
        p.opacity = 0.5;
        p.blend = BlendMode::Multiply;
        d.set_layer_props(a, p).unwrap();
        let mut p = d.layer(b).unwrap().props.clone();
        p.visible = false;
        p.locked = true;
        d.set_layer_props(b, p).unwrap();
        d.set_icc(Some(vec![9; 40]));
        d
    }

    #[test]
    fn round_trip_keeps_layers_props_and_pixels() {
        let d = sample_doc();
        let back = read(Cursor::new(write_to_vec(&d).unwrap())).unwrap();
        assert_eq!(back.canvas(), Rect::new(0, 0, 64, 48));
        assert_eq!(back.layers().len(), 3);
        for (a, b) in d.layers().iter().zip(back.layers()) {
            assert_eq!(a.props, b.props, "{}", a.props.name);
            assert_eq!(a.raster.to_image(), b.raster.to_image());
        }
        assert_eq!(back.layers()[1].props.name, "Rouge & <co>");
        assert_eq!(back.render().unwrap(), d.render().unwrap());
        assert_eq!(back.icc(), d.icc());
    }

    #[test]
    fn canvas_origin_is_written_relative() {
        let mut d = Document::new(100, 100, Some([1, 1, 1, 255])).unwrap();
        d.crop(Rect::new(10, 10, 50, 50), false).unwrap();
        let back = read(Cursor::new(write_to_vec(&d).unwrap())).unwrap();
        assert_eq!(back.canvas(), Rect::new(0, 0, 50, 50));
        assert_eq!(back.layers()[0].props.offset, (-10, -10));
        assert_eq!(back.render().unwrap(), d.render().unwrap());
    }

    #[test]
    fn mimetype_is_first_and_stored() {
        let bytes = write_to_vec(&sample_doc()).unwrap();
        let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let first = zip.by_index(0).unwrap();
        assert_eq!(first.name(), "mimetype");
        assert_eq!(first.compression(), CompressionMethod::Stored);
    }

    #[test]
    fn reads_a_file_from_another_app() {
        // Calques sans x/y/opacity, groupe imbriqué, composite-op inconnu : tolérés.
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = ZipWriter::new(&mut buf);
            let o = SimpleFileOptions::default();
            z.start_file("mimetype", o).unwrap();
            z.write_all(b"image/openraster").unwrap();
            z.start_file("stack.xml", o).unwrap();
            z.write_all(
                br#"<image w="10" h="10"><stack><stack name="g">
                  <layer src="data/h.png" name="haut" composite-op="svg:plus" opacity="0.25"/>
                  </stack><layer src="data/b.png"/></stack></image>"#,
            )
            .unwrap();
            z.start_file("data/h.png", o).unwrap();
            z.write_all(&encode_png(&solid(4, 4, [1, 2, 3, 255]), None).unwrap()).unwrap();
            z.start_file("data/b.png", o).unwrap();
            z.write_all(&encode_png(&solid(10, 10, [9, 9, 9, 255]), None).unwrap()).unwrap();
            z.finish().unwrap();
        }
        let d = read(Cursor::new(buf.into_inner())).unwrap();
        assert_eq!(d.layers().len(), 2);
        assert_eq!(d.layers()[0].props.name, "Layer 2");
        assert_eq!(d.layers()[1].props.name, "haut");
        assert_eq!(d.layers()[1].props.opacity, 0.25);
        assert_eq!(d.layers()[1].props.blend, BlendMode::Normal);
    }

    #[test]
    fn broken_files_are_errors_not_panics() {
        assert!(read(Cursor::new(b"pas un zip".to_vec())).is_err());
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = ZipWriter::new(&mut buf);
            let o = SimpleFileOptions::default();
            z.start_file("stack.xml", o).unwrap();
            z.write_all(br#"<image w="10" h="10"><stack><layer src="manque.png"/></stack></image>"#).unwrap();
            z.finish().unwrap();
        }
        let err = read(Cursor::new(buf.into_inner())).unwrap_err();
        assert!(err.to_string().contains("manque.png"), "{err}");
    }

    #[test]
    fn absurd_canvas_is_refused() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = ZipWriter::new(&mut buf);
            z.start_file("stack.xml", SimpleFileOptions::default()).unwrap();
            z.write_all(br#"<image w="999999" h="999999"><stack/></image>"#).unwrap();
            z.finish().unwrap();
        }
        assert!(read(Cursor::new(buf.into_inner())).is_err());
    }
}
