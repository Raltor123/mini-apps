//! Redimensionnement : Lanczos3 séparable, en lumière linéaire, alpha prémultiplié.
//!
//! Filtrer dans l'espace sRGB assombrit les détails fins (une grille noir et blanc ne
//! devient pas gris 50 %) et salit les bords des zones semi-transparentes ; on convertit
//! donc en lumière linéaire et on prémultiplie avant de filtrer.
//!
//! Écart au plan initial : le plan prévoyait `fast_image_resize`. Ce module est écrit en
//! interne parce qu'il doit faire exactement cela (linéaire + prémultiplié + bords
//! répliqués) et qu'il reste assez court pour être testé en entier.

use rayon::prelude::*;

use crate::color::{linear_to_u8_fast, u8_to_linear};
use crate::error::{Result, check_size};
use crate::image::RgbaImage;

const SUPPORT: f64 = 3.0;

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

fn lanczos3(x: f64) -> f64 {
    if x.abs() >= SUPPORT {
        0.0
    } else {
        sinc(x) * sinc(x / SUPPORT)
    }
}

/// Coefficients d'un axe : pour chaque sortie, indice du premier échantillon et poids.
struct Axis {
    start: Vec<i32>,
    weights: Vec<Vec<f32>>,
}

fn axis(src_len: u32, dst_len: u32) -> Axis {
    let scale = f64::from(src_len) / f64::from(dst_len);
    let fscale = scale.max(1.0);
    let radius = SUPPORT * fscale;
    let mut start = Vec::with_capacity(dst_len as usize);
    let mut weights = Vec::with_capacity(dst_len as usize);
    for i in 0..dst_len {
        let center = (f64::from(i) + 0.5) * scale;
        let first = (center - radius).floor() as i32;
        let last = (center + radius).ceil() as i32;
        let mut w: Vec<f64> = (first..last)
            .map(|j| lanczos3((f64::from(j) + 0.5 - center) / fscale))
            .collect();
        let sum: f64 = w.iter().sum();
        if sum.abs() > 1e-12 {
            w.iter_mut().for_each(|v| *v /= sum);
        }
        start.push(first);
        weights.push(w.into_iter().map(|v| v as f32).collect());
    }
    Axis { start, weights }
}

/// Redimensionne une image RGBA. Rend une copie si la taille ne change pas.
pub fn resize(src: &RgbaImage, new_w: u32, new_h: u32) -> Result<RgbaImage> {
    check_size(new_w, new_h)?;
    if new_w == src.width && new_h == src.height {
        return Ok(src.clone());
    }
    let (sw, sh) = (src.width as usize, src.height as usize);
    let (nw, nh) = (new_w as usize, new_h as usize);
    let ax = axis(src.width, new_w);
    let ay = axis(src.height, new_h);

    // Passe horizontale : chaque ligne source est convertie (linéaire, prémultipliée)
    // puis filtrée. `tmp` fait `sh × nw` pixels de 4 flottants.
    let mut tmp = vec![0.0f32; sh * nw * 4];
    tmp.par_chunks_mut(nw * 4).enumerate().for_each(|(y, out)| {
        let row = &src.data[y * sw * 4..(y + 1) * sw * 4];
        let mut lin = vec![0.0f32; sw * 4];
        for (px, l) in row.chunks_exact(4).zip(lin.chunks_exact_mut(4)) {
            let a = f32::from(px[3]) / 255.0;
            l[0] = u8_to_linear(px[0]) * a;
            l[1] = u8_to_linear(px[1]) * a;
            l[2] = u8_to_linear(px[2]) * a;
            l[3] = a;
        }
        for x in 0..nw {
            let first = ax.start[x];
            let mut acc = [0.0f32; 4];
            for (k, &w) in ax.weights[x].iter().enumerate() {
                let sx = (first + k as i32).clamp(0, sw as i32 - 1) as usize;
                let p = &lin[sx * 4..sx * 4 + 4];
                acc[0] += w * p[0];
                acc[1] += w * p[1];
                acc[2] += w * p[2];
                acc[3] += w * p[3];
            }
            out[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }
    });

    // Passe verticale, puis retour en octets sRGB non prémultipliés.
    let mut out = vec![0u8; nw * nh * 4];
    out.par_chunks_mut(nw * 4).enumerate().for_each(|(y, dst)| {
        let first = ay.start[y];
        let mut acc = vec![0.0f32; nw * 4];
        for (k, &w) in ay.weights[y].iter().enumerate() {
            let sy = (first + k as i32).clamp(0, sh as i32 - 1) as usize;
            let line = &tmp[sy * nw * 4..(sy + 1) * nw * 4];
            for (a, &v) in acc.iter_mut().zip(line) {
                *a += w * v;
            }
        }
        for (a, d) in acc.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let alpha = a[3].clamp(0.0, 1.0);
            if alpha < 1.0 / 1024.0 {
                d.copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let inv = 1.0 / alpha;
            d[0] = linear_to_u8_fast(a[0] * inv);
            d[1] = linear_to_u8_fast(a[1] * inv);
            d[2] = linear_to_u8_fast(a[2] * inv);
            d[3] = (alpha * 255.0 + 0.5) as u8;
        }
    });
    RgbaImage::from_raw(new_w, new_h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_size_is_a_copy() {
        let img = RgbaImage::filled(7, 5, [10, 20, 30, 255]).unwrap();
        assert_eq!(resize(&img, 7, 5).unwrap(), img);
    }

    #[test]
    fn flat_color_stays_flat_at_any_scale() {
        let img = RgbaImage::filled(40, 30, [200, 100, 50, 255]).unwrap();
        for (w, h) in [(13, 9), (80, 61), (1, 1), (40, 7)] {
            let r = resize(&img, w, h).unwrap();
            assert!(r.data.chunks_exact(4).all(|p| p == [200, 100, 50, 255]), "{w}×{h}");
        }
    }

    #[test]
    fn black_and_white_grid_averages_in_linear_light() {
        // 1 pixel sur 2 blanc : en lumière linéaire, la moyenne vaut 0,5 → sRGB ≈ 188,
        // et non 128 comme avec un filtre appliqué sur les valeurs sRGB.
        let mut img = RgbaImage::filled(64, 64, [0, 0, 0, 255]).unwrap();
        for y in 0..64 {
            for x in 0..64 {
                if (x + y) % 2 == 0 {
                    img.set_pixel(x, y, [255, 255, 255, 255]);
                }
            }
        }
        let r = resize(&img, 16, 16).unwrap();
        let v = r.pixel(8, 8)[0];
        assert!((185..=191).contains(&v), "valeur {v}");
    }

    #[test]
    fn transparent_pixels_do_not_bleed_their_color() {
        // Moitié gauche rouge opaque, moitié droite transparente *noire* : après réduction,
        // le bord ne doit pas virer au brun foncé.
        let mut img = RgbaImage::new(32, 8).unwrap();
        for y in 0..8 {
            for x in 0..16 {
                img.set_pixel(x, y, [255, 0, 0, 255]);
            }
        }
        let r = resize(&img, 16, 4).unwrap();
        for x in 0..16 {
            let p = r.pixel(x, 2);
            if p[3] > 8 {
                assert!(p[0] >= 250 && p[1] <= 2, "x={x}: {p:?}");
            }
        }
        assert_eq!(r.pixel(15, 2)[3], 0);
        assert_eq!(r.pixel(0, 2), [255, 0, 0, 255]);
    }

    #[test]
    fn upscale_keeps_dimensions_and_corners() {
        let mut img = RgbaImage::filled(4, 4, [0, 0, 0, 255]).unwrap();
        img.set_pixel(0, 0, [255, 255, 255, 255]);
        let r = resize(&img, 16, 16).unwrap();
        assert_eq!((r.width, r.height), (16, 16));
        assert!(r.pixel(0, 0)[0] > 200);
        assert!(r.pixel(15, 15)[0] < 10);
    }
}
