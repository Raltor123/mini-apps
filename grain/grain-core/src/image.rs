//! Image RGBA 8 bits, alpha non prémultiplié : le format d'échange entre les crates.

use crate::error::{Error, Result, check_size};
use crate::geometry::Transform;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// `width × height × 4` octets, ligne par ligne.
    pub data: Vec<u8>,
}

impl RgbaImage {
    /// Image entièrement transparente.
    pub fn new(width: u32, height: u32) -> Result<Self> {
        check_size(width, height)?;
        Ok(Self { width, height, data: vec![0; width as usize * height as usize * 4] })
    }

    pub fn filled(width: u32, height: u32, px: [u8; 4]) -> Result<Self> {
        check_size(width, height)?;
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..(width as usize * height as usize) {
            data.extend_from_slice(&px);
        }
        Ok(Self { width, height, data })
    }

    pub fn from_raw(width: u32, height: u32, data: Vec<u8>) -> Result<Self> {
        check_size(width, height)?;
        let expected = width as usize * height as usize * 4;
        if data.len() != expected {
            return Err(Error::BadBuffer { got: data.len(), expected });
        }
        Ok(Self { width, height, data })
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, px: [u8; 4]) {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        self.data[i..i + 4].copy_from_slice(&px);
    }

    /// Image tournée d'un quart de tour, d'un demi-tour, ou retournée en miroir.
    pub fn transformed(&self, t: Transform) -> RgbaImage {
        let (w, h) = (self.width, self.height);
        let (nw, nh) = t.size(w, h);
        let mut data = vec![0u8; self.data.len()];
        for (i, px) in self.data.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
            let (nx, ny) = t.map_pixel(x, y, w, h);
            let d = (ny as usize * nw as usize + nx as usize) * 4;
            data[d..d + 4].copy_from_slice(px);
        }
        RgbaImage { width: nw, height: nh, data }
    }

    /// Vrai si tous les pixels sont opaques.
    pub fn is_opaque(&self) -> bool {
        self.data.chunks_exact(4).all(|p| p[3] == 255)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3 × 2, chaque pixel porte son numéro : 0 1 2 / 3 4 5.
    fn numbered() -> RgbaImage {
        let data = (0..6u8).flat_map(|i| [i, 0, 0, 255]).collect();
        RgbaImage::from_raw(3, 2, data).unwrap()
    }

    fn numbers(img: &RgbaImage) -> Vec<u8> {
        img.data.chunks_exact(4).map(|p| p[0]).collect()
    }

    #[test]
    fn quarter_turns_and_flips() {
        let img = numbered();
        let cases = [
            (Transform::RotateCw, (2, 3), vec![3, 0, 4, 1, 5, 2]),
            (Transform::RotateCcw, (2, 3), vec![2, 5, 1, 4, 0, 3]),
            (Transform::Rotate180, (3, 2), vec![5, 4, 3, 2, 1, 0]),
            (Transform::FlipHorizontal, (3, 2), vec![2, 1, 0, 5, 4, 3]),
            (Transform::FlipVertical, (3, 2), vec![3, 4, 5, 0, 1, 2]),
        ];
        for (t, size, expected) in cases {
            let out = img.transformed(t);
            assert_eq!((out.width, out.height), size, "{t:?}");
            assert_eq!(numbers(&out), expected, "{t:?}");
            assert_eq!(out.transformed(t.inverse()), img, "{t:?}");
        }
    }
}
