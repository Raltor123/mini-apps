//! Génération d'un fichier de tuiles depuis une image, en flux : l'image est
//! lue ligne par ligne (PNG) et n'est jamais entière en mémoire. Chaque niveau
//! accumule une bande de `tile_size` lignes ; quand elle est pleine, ses
//! tuiles sont encodées en parallèle puis écrites, et chaque paire de lignes
//! est réduite de moitié pour alimenter le niveau suivant.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::{HEADER_LEN, MAGIC, VERSION, level_count, level_size};

pub const DEFAULT_TILE_SIZE: u32 = 512;

/// Source de lignes de pixels (`channels` octets par pixel, 8 bits).
trait RowSource {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn channels(&self) -> usize;
    /// Copie la ligne suivante dans `out` (longueur `width * channels`).
    fn next_row(&mut self, out: &mut [u8]) -> Result<(), String>;
}

/// PNG lu ligne par ligne, converti en 8 bits (palette dépliée).
struct PngSource {
    reader: png::Reader<BufReader<File>>,
    width: u32,
    height: u32,
    channels: usize,
}

impl PngSource {
    fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Pas de limite mémoire globale : on ne lit qu'une ligne à la fois.
        let mut decoder = png::Decoder::new_with_limits(BufReader::new(file), png::Limits { bytes: usize::MAX });
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let reader = decoder.read_info().map_err(|e| format!("{}: {e}", path.display()))?;
        let info = reader.info();
        if info.interlaced {
            return Err("PNG entrelacé (Adam7) : non pris en charge pour le découpage, ré-enregistrez l'image sans \
                        entrelacement / interlaced PNG not supported"
                .into());
        }
        let (width, height) = (info.width, info.height);
        let channels = match reader.output_color_type().0 {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return Err("palette non dépliée".into()),
        };
        Ok(PngSource { reader, width, height, channels })
    }
}

impl RowSource for PngSource {
    fn width(&self) -> u32 {
        self.width
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn channels(&self) -> usize {
        self.channels
    }
    fn next_row(&mut self, out: &mut [u8]) -> Result<(), String> {
        let row = self.reader.next_row().map_err(|e| e.to_string())?.ok_or("PNG tronqué")?;
        out.copy_from_slice(&row.data()[..out.len()]);
        Ok(())
    }
}

/// Autres formats (JPEG...) : décodés en entier, en RGB ou RGBA.
struct MemorySource {
    pixels: Vec<u8>,
    width: u32,
    height: u32,
    channels: usize,
    row: usize,
}

impl MemorySource {
    fn open(path: &Path) -> Result<Self, String> {
        let mut reader = image::ImageReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        reader.no_limits();
        let img = reader.with_guessed_format().map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())?;
        let (width, height) = (img.width(), img.height());
        let (pixels, channels) = if img.color().has_alpha() {
            (img.into_rgba8().into_raw(), 4)
        } else if img.color().has_color() {
            (img.into_rgb8().into_raw(), 3)
        } else {
            (img.into_luma8().into_raw(), 1)
        };
        Ok(MemorySource { pixels, width, height, channels, row: 0 })
    }
}

impl RowSource for MemorySource {
    fn width(&self) -> u32 {
        self.width
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn channels(&self) -> usize {
        self.channels
    }
    fn next_row(&mut self, out: &mut [u8]) -> Result<(), String> {
        let len = out.len();
        out.copy_from_slice(&self.pixels[self.row * len..(self.row + 1) * len]);
        self.row += 1;
        Ok(())
    }
}

/// Un niveau de la pyramide en cours de construction.
struct LevelBuilder {
    level: u32,
    width: u32,
    height: u32,
    /// Bande de lignes en attente d'être découpée en tuiles.
    strip: Vec<u8>,
    strip_rows: u32,
    /// Ligne de tuiles suivante.
    tile_row: u32,
    /// Lignes reçues au total.
    rows_seen: u32,
    /// Ligne précédente, en attente de sa paire pour la réduction.
    pending: Option<Vec<u8>>,
    /// Index des tuiles de ce niveau (position, taille).
    entries: Vec<(u64, u32)>,
}

struct Builder<W: Write + Seek> {
    out: W,
    offset: u64,
    tile_size: u32,
    channels: usize,
    levels: Vec<LevelBuilder>,
}

impl<W: Write + Seek> Builder<W> {
    fn push_row(&mut self, level: usize, row: Vec<u8>) -> io::Result<()> {
        let c = self.channels;
        let has_next = level + 1 < self.levels.len();
        let lb = &mut self.levels[level];
        lb.strip.extend_from_slice(&row);
        lb.strip_rows += 1;
        lb.rows_seen += 1;
        let last_row = lb.rows_seen == lb.height;

        // Réduction pour le niveau suivant : moyenne de 2×2 pixels.
        let mut half = None;
        if has_next {
            match lb.pending.take() {
                None if !last_row => lb.pending = Some(row),
                prev => {
                    let top = prev.as_deref().unwrap_or(&row);
                    half = Some(downsample(top, &row, lb.width as usize, c));
                }
            }
        }
        if lb.strip_rows == self.tile_size || last_row {
            self.flush_strip(level)?;
        }
        if let Some(h) = half {
            self.push_row(level + 1, h)?;
        }
        Ok(())
    }

    /// Découpe la bande du niveau en tuiles, les encode en parallèle et les écrit.
    fn flush_strip(&mut self, level: usize) -> io::Result<()> {
        let (tile, c) = (self.tile_size as usize, self.channels);
        let lb = &mut self.levels[level];
        let (width, rows) = (lb.width as usize, lb.strip_rows as usize);
        let cols = width.div_ceil(tile);
        let strip = &lb.strip;
        let tiles: Vec<io::Result<Vec<u8>>> = (0..cols)
            .into_par_iter()
            .map(|x| {
                let x0 = x * tile;
                let w = tile.min(width - x0);
                let mut pixels = Vec::with_capacity(w * rows * c);
                for y in 0..rows {
                    let start = (y * width + x0) * c;
                    pixels.extend_from_slice(&strip[start..start + w * c]);
                }
                encode_png(&pixels, w as u32, rows as u32, c)
            })
            .collect();
        for t in tiles {
            let t = t?;
            self.out.write_all(&t)?;
            lb.entries.push((self.offset, t.len() as u32));
            self.offset += t.len() as u64;
        }
        lb.strip.clear();
        lb.strip_rows = 0;
        lb.tile_row += 1;
        Ok(())
    }
}

fn downsample(a: &[u8], b: &[u8], width: usize, c: usize) -> Vec<u8> {
    let half = width.div_ceil(2);
    let mut out = Vec::with_capacity(half * c);
    for x in 0..half {
        let (x0, x1) = (2 * x, (2 * x + 1).min(width - 1));
        for k in 0..c {
            let sum = a[x0 * c + k] as u32 + a[x1 * c + k] as u32 + b[x0 * c + k] as u32 + b[x1 * c + k] as u32;
            out.push(((sum + 2) / 4) as u8);
        }
    }
    out
}

fn encode_png(pixels: &[u8], w: u32, h: u32, c: usize) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut enc = png::Encoder::new(&mut buf, w, h);
    enc.set_color(match c {
        1 => png::ColorType::Grayscale,
        2 => png::ColorType::GrayscaleAlpha,
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    });
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header().map_err(io::Error::other)?;
    writer.write_image_data(pixels).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    Ok(buf)
}

/// Résumé d'un découpage.
#[derive(Clone, Copy, Debug)]
pub struct Summary {
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    pub tiles: usize,
    pub bytes: u64,
}

/// Découpe l'image `src` en tuiles dans `dst`. `progress` reçoit la part
/// traitée (0 à 1) ; mettre `cancel` à vrai interrompt le travail. Le fichier
/// est écrit à côté puis renommé : `dst` n'est jamais laissé incomplet.
pub fn build(
    src: &Path,
    dst: &Path,
    tile_size: u32,
    progress: &dyn Fn(f32),
    cancel: &AtomicBool,
) -> Result<Summary, String> {
    let is_png = src.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
    let mut source: Box<dyn RowSource> =
        if is_png { Box::new(PngSource::open(src)?) } else { Box::new(MemorySource::open(src)?) };
    let (width, height, channels) = (source.width(), source.height(), source.channels());

    let tmp = dst.with_extension("cartotiles.part");
    let result = (|| -> Result<Summary, String> {
        let file = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let mut out = BufWriter::with_capacity(1 << 20, file);
        // En-tête provisoire : la position de l'index est écrite à la fin.
        out.write_all(&[0; HEADER_LEN as usize]).map_err(|e| e.to_string())?;
        let levels = (0..level_count(width, height, tile_size))
            .map(|level| {
                let (w, h) = level_size(width, height, level);
                LevelBuilder {
                    level,
                    width: w,
                    height: h,
                    strip: Vec::with_capacity((w as usize) * (tile_size as usize) * channels),
                    strip_rows: 0,
                    tile_row: 0,
                    rows_seen: 0,
                    pending: None,
                    entries: vec![],
                }
            })
            .collect();
        let mut b = Builder { out, offset: HEADER_LEN, tile_size, channels, levels };

        let row_len = width as usize * channels;
        for y in 0..height {
            if cancel.load(Ordering::Relaxed) {
                return Err("annulé / cancelled".into());
            }
            let mut row = vec![0; row_len];
            source.next_row(&mut row)?;
            b.push_row(0, row).map_err(|e| e.to_string())?;
            if y % 256 == 0 {
                progress(y as f32 / height as f32);
            }
        }

        // Index, puis en-tête définitif.
        let index_offset = b.offset;
        let mut tiles = 0;
        for lb in &b.levels {
            let cols = lb.width.div_ceil(tile_size);
            let rows = lb.height.div_ceil(tile_size);
            debug_assert_eq!(lb.tile_row, rows, "niveau {}", lb.level);
            if lb.entries.len() != (cols * rows) as usize {
                return Err(format!("niveau {} incomplet", lb.level));
            }
            tiles += lb.entries.len();
            b.out.write_all(&cols.to_le_bytes()).map_err(|e| e.to_string())?;
            b.out.write_all(&rows.to_le_bytes()).map_err(|e| e.to_string())?;
            for (off, len) in &lb.entries {
                b.out.write_all(&off.to_le_bytes()).map_err(|e| e.to_string())?;
                b.out.write_all(&len.to_le_bytes()).map_err(|e| e.to_string())?;
            }
        }
        let level_total = b.levels.len() as u32;
        let mut file = b.out.into_inner().map_err(|e| e.to_string())?;
        let bytes = file.stream_position().map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut header = Vec::with_capacity(HEADER_LEN as usize);
        header.extend_from_slice(MAGIC);
        for v in [VERSION, tile_size, width, height, level_total] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        header.extend_from_slice(&index_offset.to_le_bytes());
        file.write_all(&header).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        progress(1.0);
        Ok(Summary { width, height, levels: level_total, tiles, bytes })
    })();

    match result {
        Ok(summary) => {
            fs::rename(&tmp, dst).map_err(|e| format!("{}: {e}", dst.display()))?;
            Ok(summary)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TileKey, TileSet};

    /// Image de test : un dégradé dont chaque pixel se retrouve exactement.
    fn pixel(x: u32, y: u32) -> [u8; 3] {
        [(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8]
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("carto-tiles-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (w, h) = (1000u32, 700u32);
        let src = dir.join("src.png");
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                data.extend_from_slice(&pixel(x, y));
            }
        }
        image::save_buffer(&src, &data, w, h, image::ColorType::Rgb8).unwrap();

        let dst = dir.join("src.png.cartotiles");
        let summary = build(&src, &dst, 256, &|_| {}, &AtomicBool::new(false)).unwrap();
        // 1000×700 → 500×350 → 250×175 : 3 niveaux, 4×3 + 2×2 + 1 tuiles.
        assert_eq!(summary.levels, 3);
        assert_eq!(summary.tiles, 12 + 4 + 1);

        let set = TileSet::open(&dst).unwrap();
        assert_eq!((set.width, set.height, set.level_count()), (w, h, 3));
        let mut f = File::open(&dst).unwrap();
        // Tuile de bord, pleine résolution : pixels exacts.
        let key = TileKey { level: 0, x: 3, y: 2 };
        assert_eq!(set.tile_rect(key), (768, 512, 232, 188));
        let (tw, th, px) = set.decode_tile(&mut f, key).unwrap();
        assert_eq!((tw, th), (232, 188));
        let at = |x: u32, y: u32| &px[((y * tw + x) * 4) as usize..((y * tw + x) * 4 + 3) as usize];
        assert_eq!(at(0, 0), pixel(768, 512));
        assert_eq!(at(231, 187), pixel(999, 699));
        // Niveau réduit : taille attendue.
        let (tw, th, _) = set.decode_tile(&mut f, TileKey { level: 2, x: 0, y: 0 }).unwrap();
        assert_eq!((tw, th), (250, 175));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("carto-tiles-cancel-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.png");
        image::save_buffer(&src, &vec![0u8; 300 * 300], 300, 300, image::ColorType::L8).unwrap();
        let dst = dir.join("a.png.cartotiles");
        assert!(build(&src, &dst, 128, &|_| {}, &AtomicBool::new(true)).is_err());
        assert!(!dst.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
