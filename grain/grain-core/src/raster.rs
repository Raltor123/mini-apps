//! Pixels d'un calque, stockés en tuiles de 256 × 256 RGBA 8 bits.
//!
//! Les tuiles sont partagées par `Arc` : cloner un `Raster` ne copie aucun pixel, et
//! modifier une tuile copie seulement celle-ci (copy-on-write). L'historique en profite :
//! « avant » et « après » ne se distinguent que par les tuiles réellement touchées.
//! Une tuile absente (`None`) vaut « tout à zéro », c'est-à-dire transparente.

use std::fmt;
use std::sync::Arc;

use crate::error::{Error, Result, check_size};
use crate::geometry::{Rect, Transform};
use crate::image::RgbaImage;

/// Côté d'une tuile, en pixels.
pub const TILE: u32 = 256;
/// Taille d'une tuile en octets.
pub const TILE_BYTES: usize = (TILE * TILE * 4) as usize;

#[derive(Clone)]
pub struct Tile(Box<[u8]>);

impl Tile {
    pub fn transparent() -> Self {
        Tile(vec![0u8; TILE_BYTES].into_boxed_slice())
    }

    pub fn data(&self) -> &[u8] {
        &self.0
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

#[derive(Clone)]
pub struct Raster {
    width: u32,
    height: u32,
    tiles_x: u32,
    tiles_y: u32,
    tiles: Vec<Option<Arc<Tile>>>,
}

impl fmt::Debug for Raster {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Raster({}×{}, {} tuiles allouées)", self.width, self.height, self.allocated_tiles())
    }
}

impl Raster {
    /// Raster transparent. Les dimensions ne sont pas bornées ici : voir [`check_size`].
    pub fn new(width: u32, height: u32) -> Self {
        let tiles_x = width.div_ceil(TILE).max(1);
        let tiles_y = height.div_ceil(TILE).max(1);
        Self { width, height, tiles_x, tiles_y, tiles: vec![None; (tiles_x * tiles_y) as usize] }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn tiles_x(&self) -> u32 {
        self.tiles_x
    }

    pub fn tiles_y(&self) -> u32 {
        self.tiles_y
    }

    fn index(&self, tx: u32, ty: u32) -> usize {
        (ty * self.tiles_x + tx) as usize
    }

    pub fn tile(&self, tx: u32, ty: u32) -> Option<&Arc<Tile>> {
        self.tiles.get(self.index(tx, ty)).and_then(Option::as_ref)
    }

    /// Remplace une tuile et rend l'ancienne.
    pub fn set_tile(&mut self, tx: u32, ty: u32, tile: Option<Arc<Tile>>) -> Option<Arc<Tile>> {
        let i = self.index(tx, ty);
        std::mem::replace(&mut self.tiles[i], tile)
    }

    /// Accès en écriture à une tuile (allouée si besoin, copiée si partagée).
    pub fn tile_mut(&mut self, tx: u32, ty: u32) -> &mut Tile {
        let i = self.index(tx, ty);
        let arc = self.tiles[i].get_or_insert_with(|| Arc::new(Tile::transparent()));
        Arc::make_mut(arc)
    }

    pub fn allocated_tiles(&self) -> usize {
        self.tiles.iter().filter(|t| t.is_some()).count()
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        match self.tile(x / TILE, y / TILE) {
            None => [0; 4],
            Some(t) => {
                let i = (((y % TILE) * TILE + (x % TILE)) * 4) as usize;
                [t.0[i], t.0[i + 1], t.0[i + 2], t.0[i + 3]]
            }
        }
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, px: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let i = (((y % TILE) * TILE + (x % TILE)) * 4) as usize;
        if self.tile(x / TILE, y / TILE).is_none() && px == [0; 4] {
            return;
        }
        self.tile_mut(x / TILE, y / TILE).0[i..i + 4].copy_from_slice(&px);
    }

    /// Construit un raster depuis un tampon RGBA.
    pub fn from_rgba(width: u32, height: u32, data: &[u8]) -> Result<Self> {
        check_size(width, height)?;
        let expected = width as usize * height as usize * 4;
        if data.len() != expected {
            return Err(Error::BadBuffer { got: data.len(), expected });
        }
        let mut r = Raster::new(width, height);
        r.write_rect(0, 0, width, height, data);
        Ok(r)
    }

    pub fn from_image(img: &RgbaImage) -> Self {
        let mut r = Raster::new(img.width, img.height);
        r.write_rect(0, 0, img.width, img.height, &img.data);
        r
    }

    pub fn to_image(&self) -> RgbaImage {
        RgbaImage { width: self.width, height: self.height, data: self.read_rect(self.bounds()) }
    }

    /// Lit un rectangle (coordonnées du raster). Ce qui dépasse est transparent.
    pub fn read_rect(&self, r: Rect) -> Vec<u8> {
        let mut out = vec![0u8; r.w as usize * r.h as usize * 4];
        let Some(clip) = r.intersect(&self.bounds()) else {
            return out;
        };
        let (tx0, tx1) = (clip.x as u32 / TILE, (clip.right() as u32 - 1) / TILE);
        let (ty0, ty1) = (clip.y as u32 / TILE, (clip.bottom() as u32 - 1) / TILE);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let Some(tile) = self.tile(tx, ty) else { continue };
                let tile_rect = Rect::new((tx * TILE) as i32, (ty * TILE) as i32, TILE, TILE);
                let Some(inter) = tile_rect.intersect(&clip) else {
                    continue;
                };
                let n = inter.w as usize * 4;
                for row in 0..inter.h as usize {
                    let sy = (inter.y - tile_rect.y) as usize + row;
                    let sx = (inter.x - tile_rect.x) as usize;
                    let s = (sy * TILE as usize + sx) * 4;
                    let dy = (inter.y - r.y) as usize + row;
                    let dx = (inter.x - r.x) as usize;
                    let d = (dy * r.w as usize + dx) * 4;
                    out[d..d + n].copy_from_slice(&tile.0[s..s + n]);
                }
            }
        }
        out
    }

    /// Écrit un tampon RGBA de `w × h` en `(x, y)` (coordonnées du raster). Ce qui dépasse est ignoré.
    pub fn write_rect(&mut self, x: i32, y: i32, w: u32, h: u32, data: &[u8]) {
        debug_assert_eq!(data.len(), w as usize * h as usize * 4);
        let target = Rect::new(x, y, w, h);
        let Some(clip) = target.intersect(&self.bounds()) else {
            return;
        };
        let (tx0, tx1) = (clip.x as u32 / TILE, (clip.right() as u32 - 1) / TILE);
        let (ty0, ty1) = (clip.y as u32 / TILE, (clip.bottom() as u32 - 1) / TILE);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let tile_rect = Rect::new((tx * TILE) as i32, (ty * TILE) as i32, TILE, TILE);
                let Some(inter) = tile_rect.intersect(&clip) else {
                    continue;
                };
                let n = inter.w as usize * 4;
                // Ne pas allouer une tuile pour écrire du vide.
                if self.tile(tx, ty).is_none() {
                    let all_zero = (0..inter.h as usize).all(|row| {
                        let s = (((inter.y - y) as usize + row) * w as usize + (inter.x - x) as usize) * 4;
                        data[s..s + n].iter().all(|&b| b == 0)
                    });
                    if all_zero {
                        continue;
                    }
                }
                let tile = self.tile_mut(tx, ty);
                for row in 0..inter.h as usize {
                    let s = (((inter.y - y) as usize + row) * w as usize + (inter.x - x) as usize) * 4;
                    let dy = (inter.y - tile_rect.y) as usize + row;
                    let dx = (inter.x - tile_rect.x) as usize;
                    let d = (dy * TILE as usize + dx) * 4;
                    tile.0[d..d + n].copy_from_slice(&data[s..s + n]);
                }
            }
        }
    }

    /// Remplit tout le raster d'une couleur.
    pub fn fill(&mut self, px: [u8; 4]) {
        if px == [0; 4] {
            self.tiles.iter_mut().for_each(|t| *t = None);
            return;
        }
        let mut full = Tile::transparent();
        for p in full.0.chunks_exact_mut(4) {
            p.copy_from_slice(&px);
        }
        let shared = Arc::new(full);
        for t in &mut self.tiles {
            *t = Some(shared.clone());
        }
    }

    /// Sous-raster : l'intersection de `r` (coordonnées du raster) avec le raster.
    pub fn cropped(&self, r: Rect) -> Option<Raster> {
        let clip = r.intersect(&self.bounds())?;
        let data = self.read_rect(clip);
        let mut out = Raster::new(clip.w, clip.h);
        out.write_rect(0, 0, clip.w, clip.h, &data);
        Some(out)
    }

    /// Raster tourné ou retourné. Un raster vide le reste, sans passer par une image pleine.
    pub fn transformed(&self, t: Transform) -> Raster {
        let (w, h) = t.size(self.width, self.height);
        if self.allocated_tiles() == 0 {
            return Raster::new(w, h);
        }
        Raster::from_image(&self.to_image().transformed(t))
    }

    /// Nombre de tuiles qui diffèrent (par identité) de celles de `other`.
    pub fn changed_tiles(&self, other: &Raster) -> usize {
        if self.width != other.width || self.height != other.height {
            return self.tiles.len().max(other.tiles.len());
        }
        self.tiles
            .iter()
            .zip(&other.tiles)
            .filter(|(a, b)| match (a, b) {
                (None, None) => false,
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                _ => true,
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                img.set_pixel(x, y, [(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8, 255]);
            }
        }
        img
    }

    #[test]
    fn round_trip_across_tile_borders() {
        let img = gradient(600, 300);
        let r = Raster::from_image(&img);
        assert_eq!(r.tiles_x(), 3);
        assert_eq!(r.tiles_y(), 2);
        assert_eq!(r.to_image(), img);
    }

    #[test]
    fn transparent_regions_stay_unallocated() {
        let mut r = Raster::new(1024, 1024);
        assert_eq!(r.allocated_tiles(), 0);
        r.set_pixel(10, 10, [1, 2, 3, 4]);
        assert_eq!(r.allocated_tiles(), 1);
        assert_eq!(r.pixel(10, 10), [1, 2, 3, 4]);
        assert_eq!(r.pixel(900, 900), [0; 4]);
    }

    #[test]
    fn clones_share_tiles_until_written() {
        let r = Raster::from_image(&gradient(512, 512));
        let mut copy = r.clone();
        assert_eq!(r.changed_tiles(&copy), 0);
        copy.set_pixel(300, 300, [9, 9, 9, 9]);
        assert_eq!(r.changed_tiles(&copy), 1);
        assert_eq!(r.pixel(300, 300), gradient(512, 512).pixel(300, 300));
        assert_eq!(copy.pixel(300, 300), [9, 9, 9, 9]);
    }

    #[test]
    fn read_rect_outside_is_transparent() {
        let r = Raster::from_image(&gradient(10, 10));
        let out = r.read_rect(Rect::new(-2, -2, 4, 4));
        assert_eq!(out.len(), 64);
        assert_eq!(&out[0..4], &[0, 0, 0, 0]);
        let center = (2 * 4 + 2) * 4;
        assert_eq!(&out[center..center + 4], &r.pixel(0, 0));
    }

    #[test]
    fn cropped_keeps_the_pixels() {
        let img = gradient(400, 400);
        let r = Raster::from_image(&img);
        let c = r.cropped(Rect::new(250, 260, 100, 80)).unwrap();
        assert_eq!((c.width(), c.height()), (100, 80));
        assert_eq!(c.pixel(0, 0), img.pixel(250, 260));
        assert_eq!(c.pixel(99, 79), img.pixel(349, 339));
    }
}
