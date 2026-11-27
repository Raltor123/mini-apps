//! Génération d'un fichier de tuiles depuis une image, en flux : l'image est
//! lue ligne par ligne (PNG) et n'est jamais entière en mémoire. Chaque niveau
//! accumule une bande de `tile_size` lignes ; quand elle est pleine, ses
//! tuiles sont encodées en parallèle puis écrites, et chaque paire de lignes
//! est réduite de moitié pour alimenter le niveau suivant.
//!
//! Le décodage de l'image tourne dans son propre fil, en même temps que
//! l'encodage des tuiles. La mémoire tient surtout aux bandes (environ
//! largeur × `tile_size` × octets par pixel × 4/3) : [`Options::memory`]
//! réduit la taille des tuiles pour rester sous un plafond (téléphone).

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};

use rayon::prelude::*;

use crate::{HEADER_LEN, MAGIC, VERSION, level_count, level_size};

pub const DEFAULT_TILE_SIZE: u32 = 512;
/// Plus petite taille de tuile choisie pour tenir dans [`Options::memory`].
pub const MIN_TILE_SIZE: u32 = 128;

/// Réglages d'un découpage.
#[derive(Clone, Debug)]
pub struct Options {
    /// Côté des tuiles voulu, en pixels.
    pub tile_size: u32,
    /// Mémoire visée pour les bandes en cours, en octets : au-delà, les
    /// tuiles sont plus petites (jusqu'à [`MIN_TILE_SIZE`]).
    pub memory: Option<usize>,
    /// Formats autres que PNG (décodés en entier) : nombre de pixels
    /// au-delà duquel l'image est refusée.
    pub max_decoded_pixels: Option<u64>,
    /// Fils d'encodage des tuiles (`None` : un par cœur).
    pub threads: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Options { tile_size: DEFAULT_TILE_SIZE, memory: None, max_decoded_pixels: None, threads: None }
    }
}

/// Mémoire des bandes de tous les niveaux pour une image de cette largeur.
pub fn strip_memory(width: u32, channels: usize, tile_size: u32) -> usize {
    width as usize * tile_size as usize * channels * 4 / 3
}

/// Taille de tuile : `wanted`, divisée par deux tant que les bandes
/// dépassent `memory` (sans descendre sous [`MIN_TILE_SIZE`]).
pub fn tile_size_for(width: u32, channels: usize, wanted: u32, memory: Option<usize>) -> u32 {
    let mut size = wanted;
    if let Some(memory) = memory {
        while size / 2 >= MIN_TILE_SIZE && strip_memory(width, channels, size) > memory {
            size /= 2;
        }
    }
    size
}

/// Source de lignes de pixels (`channels` octets par pixel, 8 bits).
trait RowSource {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn channels(&self) -> usize;
    /// Copie la ligne suivante dans `out` (longueur `width * channels`).
    fn next_row(&mut self, out: &mut [u8]) -> Result<(), String>;
}

type Input = BufReader<File>;

/// Ouvre l'image : PNG (reconnu à sa signature) lu en flux, autres formats
/// décodés en entier.
fn open_source(file: File, label: &str, max_decoded: Option<u64>) -> Result<Box<dyn RowSource + Send>, String> {
    let mut input = BufReader::with_capacity(1 << 20, file);
    let head = input.fill_buf().map_err(|e| format!("{label}: {e}"))?;
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(Box::new(PngSource::new(input, label)?))
    } else {
        Ok(Box::new(MemorySource::new(input, label, max_decoded)?))
    }
}

/// PNG lu ligne par ligne, converti en 8 bits (palette dépliée).
struct PngSource {
    reader: png::Reader<Input>,
    width: u32,
    height: u32,
    channels: usize,
}

impl PngSource {
    fn new(input: Input, label: &str) -> Result<Self, String> {
        // Pas de limite mémoire globale : on ne lit qu'une ligne à la fois.
        let mut decoder = png::Decoder::new_with_limits(input, png::Limits { bytes: usize::MAX });
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let reader = decoder.read_info().map_err(|e| format!("{label}: {e}"))?;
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
    fn new(input: Input, label: &str, max_pixels: Option<u64>) -> Result<Self, String> {
        let mut reader = image::ImageReader::new(input).with_guessed_format().map_err(|e| format!("{label}: {e}"))?;
        if reader.format().is_none() {
            return Err(format!("{label}: format d'image inconnu / unknown image format"));
        }
        reader.no_limits();
        let decoder = reader.into_decoder().map_err(|e| format!("{label}: {e}"))?;
        let (w, h) = image::ImageDecoder::dimensions(&decoder);
        if let Some(max) = max_pixels
            && w as u64 * h as u64 > max
        {
            return Err(format!(
                "{label}: {w}×{h} px, trop grande pour ce format (seul le PNG est lu en flux) : convertissez-la \
                 en PNG / too large for this format, convert it to PNG"
            ));
        }
        let img = image::DynamicImage::from_decoder(decoder).map_err(|e| format!("{label}: {e}"))?;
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
    /// Fils d'encodage des tuiles.
    pool: rayon::ThreadPool,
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

    /// Découpe la bande du niveau en tuiles, les encode en parallèle et les
    /// écrit, par paquets (quelques tuiles par fil) pour ne pas garder toute
    /// la rangée encodée en mémoire.
    fn flush_strip(&mut self, level: usize) -> io::Result<()> {
        let (tile, c) = (self.tile_size as usize, self.channels);
        let LevelBuilder { width, strip_rows, strip, entries, tile_row, .. } = &mut self.levels[level];
        let (width, rows) = (*width as usize, *strip_rows as usize);
        let cols = width.div_ceil(tile);
        let batch = self.pool.current_num_threads().max(1) * 2;
        for first in (0..cols).step_by(batch) {
            let strip = &*strip;
            let tiles: Vec<io::Result<Vec<u8>>> = self.pool.install(|| {
                (first..cols.min(first + batch))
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
                    .collect()
            });
            for t in tiles {
                let t = t?;
                self.out.write_all(&t)?;
                entries.push((self.offset, t.len() as u32));
                self.offset += t.len() as u64;
            }
        }
        strip.clear();
        *strip_rows = 0;
        *tile_row += 1;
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
    pub tile_size: u32,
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
    let file = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let options = Options { tile_size, ..Options::default() };
    build_from_file(file, &src.display().to_string(), dst, &options, progress, cancel)
}

/// Comme [`build`], depuis un fichier déjà ouvert (par ex. un descripteur
/// donné par Android) ; `label` nomme l'image dans les messages d'erreur.
pub fn build_from_file(
    file: File,
    label: &str,
    dst: &Path,
    options: &Options,
    progress: &dyn Fn(f32),
    cancel: &AtomicBool,
) -> Result<Summary, String> {
    let mut source = open_source(file, label, options.max_decoded_pixels)?;
    let (width, height, channels) = (source.width(), source.height(), source.channels());
    let tile_size = tile_size_for(width, channels, options.tile_size, options.memory);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(options.threads.unwrap_or(0))
        .thread_name(|i| format!("tiles-encode-{i}"))
        .build()
        .map_err(|e| e.to_string())?;

    let tmp = dst.with_extension("cartotiles.part");
    let result = std::thread::scope(|scope| {
        // Décodage dans son propre fil, quelques lignes d'avance. Il s'arrête
        // de lui-même quand la réception cesse (erreur, annulation).
        let (tx, rx) = sync_channel::<Result<Vec<u8>, String>>(64);
        scope.spawn(move || {
            let row_len = width as usize * channels;
            for _ in 0..height {
                let mut row = vec![0; row_len];
                let r = source.next_row(&mut row).map(|()| row);
                let failed = r.is_err();
                if tx.send(r).is_err() || failed {
                    return;
                }
            }
        });
        let rows = Rows { rx, height, progress, cancel };
        write_tiles(rows, pool, &tmp, width, height, channels, tile_size)
    });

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

/// Lignes décodées, reçues du fil de décodage.
struct Rows<'a> {
    rx: Receiver<Result<Vec<u8>, String>>,
    height: u32,
    progress: &'a dyn Fn(f32),
    cancel: &'a AtomicBool,
}

fn write_tiles(
    rows: Rows,
    pool: rayon::ThreadPool,
    tmp: &Path,
    width: u32,
    height: u32,
    channels: usize,
    tile_size: u32,
) -> Result<Summary, String> {
    let file = File::create(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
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
    let mut b = Builder { out, offset: HEADER_LEN, tile_size, channels, levels, pool };

    for y in 0..rows.height {
        if rows.cancel.load(Ordering::Relaxed) {
            return Err("annulé / cancelled".into());
        }
        let row = rows.rx.recv().map_err(|_| "image tronquée / truncated image".to_owned())??;
        b.push_row(0, row).map_err(|e| e.to_string())?;
        if y % 256 == 0 {
            (rows.progress)(y as f32 / rows.height as f32);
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
    (rows.progress)(1.0);
    Ok(Summary { width, height, tile_size, levels: level_total, tiles, bytes })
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
    fn memory_cap_shrinks_tiles() {
        // 50 000 px de large en RGBA : 512 → 137 Mo de bandes, 256 → 68 Mo.
        assert_eq!(tile_size_for(50_000, 4, 512, None), 512);
        assert_eq!(tile_size_for(50_000, 4, 512, Some(200 << 20)), 512);
        assert_eq!(tile_size_for(50_000, 4, 512, Some(80 << 20)), 256);
        assert_eq!(tile_size_for(50_000, 4, 512, Some(1 << 20)), MIN_TILE_SIZE);
    }

    #[test]
    fn from_open_file_by_signature() {
        let dir = std::env::temp_dir().join(format!("carto-tiles-fd-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (w, h) = (600u32, 400u32);
        let data: Vec<u8> = (0..w * h).flat_map(|i| pixel(i % w, i / w)).collect();
        let no_cancel = AtomicBool::new(false);
        // Sans extension : le format est reconnu à sa signature.
        let png = dir.join("carte");
        image::save_buffer_with_format(&png, &data, w, h, image::ColorType::Rgb8, image::ImageFormat::Png).unwrap();
        let dst = dir.join("carte.cartotiles");
        // Plafond mémoire : 600 × 512 × 3 × 4/3 > 700 ko → tuiles de 256.
        let options = Options { memory: Some(700_000), threads: Some(2), ..Options::default() };
        let s = build_from_file(File::open(&png).unwrap(), "carte", &dst, &options, &|_| {}, &no_cancel).unwrap();
        assert_eq!((s.width, s.height, s.tile_size, s.levels), (w, h, 256, 3));
        let set = TileSet::open(&dst).unwrap();
        let key = TileKey { level: 0, x: 2, y: 1 };
        let (tw, th, px) = set.decode_tile(&mut File::open(&dst).unwrap(), key).unwrap();
        assert_eq!((tw, th), (88, 144));
        assert_eq!(px[..3], pixel(512, 256));

        // JPEG trop grand pour être décodé en entier : refusé.
        let jpg = dir.join("photo");
        image::save_buffer_with_format(&jpg, &data, w, h, image::ColorType::Rgb8, image::ImageFormat::Jpeg).unwrap();
        let options = Options { max_decoded_pixels: Some(100_000), ..Options::default() };
        let err = build_from_file(File::open(&jpg).unwrap(), "photo", &dst, &options, &|_| {}, &no_cancel).unwrap_err();
        assert!(err.contains("PNG"), "{err}");
        // Pas une image.
        let txt = dir.join("notes");
        fs::write(&txt, "bonjour").unwrap();
        let options = Options::default();
        assert!(build_from_file(File::open(&txt).unwrap(), "notes", &dst, &options, &|_| {}, &no_cancel).is_err());
        // Les échecs ne laissent pas de fichier entamé.
        assert!(!dst.with_extension("cartotiles.part").exists());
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
