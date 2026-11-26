//! Tuiles à plusieurs niveaux de détail (LOD) pour afficher des cartes de
//! plusieurs gigaoctets sans jamais les charger en entier.
//!
//! Un fichier `.cartotiles` contient la pyramide d'une image : le niveau 0 à
//! pleine résolution, chaque niveau suivant réduit de moitié, jusqu'à tenir
//! dans une seule tuile. Chaque tuile est un PNG d'au plus `tile_size` pixels
//! de côté (celles du bord droit et du bas sont plus petites).
//!
//! Format (petit-boutiste) :
//!
//! ```text
//! en-tête  "CARTOTIL" | version u32 | tile_size u32 | largeur u32 | hauteur u32
//!          | niveaux u32 | position de l'index u64
//! tuiles   PNG les uns après les autres, dans un ordre quelconque
//! index    pour chaque niveau : colonnes u32 | lignes u32
//!          | puis, ligne par ligne, (position u64, taille u32) de chaque tuile
//! ```

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[cfg(feature = "writer")]
pub mod writer;

pub const MAGIC: &[u8; 8] = b"CARTOTIL";
pub const VERSION: u32 = 1;
pub const EXTENSION: &str = "cartotiles";
pub const HEADER_LEN: u64 = 8 + 4 * 5 + 8;

/// Fichier de tuiles associé à une image : `carte.png` → `carte.png.cartotiles`.
pub fn tiles_path_for(image: &Path) -> PathBuf {
    let mut s = image.as_os_str().to_owned();
    s.push(".");
    s.push(EXTENSION);
    PathBuf::from(s)
}

/// Taille de l'image au niveau `level` (arrondie au supérieur).
pub fn level_size(width: u32, height: u32, level: u32) -> (u32, u32) {
    let d = 1u64 << level;
    (((width as u64).div_ceil(d)) as u32, ((height as u64).div_ceil(d)) as u32)
}

/// Nombre de niveaux pour que le plus réduit tienne dans une tuile.
pub fn level_count(width: u32, height: u32, tile_size: u32) -> u32 {
    let mut level = 0;
    loop {
        let (w, h) = level_size(width, height, level);
        if w.max(h) <= tile_size {
            return level + 1;
        }
        level += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub level: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Debug)]
pub struct Level {
    pub cols: u32,
    pub rows: u32,
    /// (position, taille) de chaque tuile, ligne par ligne.
    entries: Vec<(u64, u32)>,
}

/// Index d'un fichier de tuiles, ouvert en lecture.
#[derive(Debug)]
pub struct TileSet {
    pub path: PathBuf,
    pub tile_size: u32,
    pub width: u32,
    pub height: u32,
    pub levels: Vec<Level>,
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

impl TileSet {
    pub fn open(path: &Path) -> io::Result<TileSet> {
        let mut f = BufReader::new(File::open(path)?);
        let mut magic = [0; 8];
        f.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(invalid("pas un fichier de tuiles / not a tile file"));
        }
        let version = read_u32(&mut f)?;
        if version != VERSION {
            return Err(invalid(format!("version de tuiles {version} non prise en charge")));
        }
        let tile_size = read_u32(&mut f)?;
        let width = read_u32(&mut f)?;
        let height = read_u32(&mut f)?;
        let level_count = read_u32(&mut f)?;
        let index_offset = read_u64(&mut f)?;
        if tile_size == 0 || width == 0 || height == 0 || level_count == 0 || level_count > 40 || index_offset == 0 {
            return Err(invalid("en-tête de tuiles incohérent (fichier incomplet ?)"));
        }
        f.seek(SeekFrom::Start(index_offset))?;
        let mut levels = Vec::with_capacity(level_count as usize);
        for level in 0..level_count {
            let cols = read_u32(&mut f)?;
            let rows = read_u32(&mut f)?;
            let (w, h) = level_size(width, height, level);
            if cols != w.div_ceil(tile_size) || rows != h.div_ceil(tile_size) {
                return Err(invalid("index de tuiles incohérent"));
            }
            let mut entries = Vec::with_capacity((cols * rows) as usize);
            for _ in 0..cols * rows {
                entries.push((read_u64(&mut f)?, read_u32(&mut f)?));
            }
            levels.push(Level { cols, rows, entries });
        }
        Ok(TileSet { path: path.to_owned(), tile_size, width, height, levels })
    }

    pub fn level_count(&self) -> u32 {
        self.levels.len() as u32
    }

    /// Rectangle (x, y, largeur, hauteur) couvert par une tuile, en pixels
    /// du niveau de la tuile.
    pub fn tile_rect(&self, key: TileKey) -> (u32, u32, u32, u32) {
        let (w, h) = level_size(self.width, self.height, key.level);
        let (x0, y0) = (key.x * self.tile_size, key.y * self.tile_size);
        (x0, y0, self.tile_size.min(w - x0), self.tile_size.min(h - y0))
    }

    /// Octets (PNG) d'une tuile, lus dans `file` (ouvert sur `self.path`).
    pub fn read_tile(&self, file: &mut File, key: TileKey) -> io::Result<Vec<u8>> {
        let level = self.levels.get(key.level as usize).ok_or_else(|| invalid("niveau inexistant"))?;
        if key.x >= level.cols || key.y >= level.rows {
            return Err(invalid("tuile hors de l'image"));
        }
        let (offset, len) = level.entries[(key.y * level.cols + key.x) as usize];
        let mut buf = vec![0; len as usize];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Lit et décode une tuile en RGBA 8 bits : (largeur, hauteur, pixels).
    pub fn decode_tile(&self, file: &mut File, key: TileKey) -> Result<(u32, u32, Vec<u8>), String> {
        let bytes = self.read_tile(file, key).map_err(|e| e.to_string())?;
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let rgba = img.to_rgba8();
        Ok((rgba.width(), rgba.height(), rgba.into_raw()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(level_count(512, 512, 512), 1);
        assert_eq!(level_count(513, 10, 512), 2);
        assert_eq!(level_count(34000, 24000, 512), 8);
        assert_eq!(level_size(1001, 3, 1), (501, 2));
        assert_eq!(tiles_path_for(Path::new("/a/carte.png")), PathBuf::from("/a/carte.png.cartotiles"));
    }
}
