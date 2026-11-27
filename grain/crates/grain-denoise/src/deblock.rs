//! Déblocage par recompression sur grilles décalées (Nosratinia, 2001).
//!
//! Pour chaque décalage (sx, sy), on découpe l'image en blocs 8×8 sur la grille décalée,
//! on applique la DCT, on arrondit chaque coefficient au multiple le plus proche de son
//! pas de quantification — exactement ce que fait l'encodeur JPEG — puis on revient en
//! arrière. La moyenne des résultats sur tous les décalages est l'image débloquée.
//!
//! Intuition : un bloc visible est une discontinuité qui ne coïncide qu'avec *une* grille ;
//! sur les 63 autres grilles, la discontinuité est coupée en deux blocs et le quantificateur
//! la lisse. Les structures réelles (arêtes, textures nettes) dépassent le pas de
//! quantification sur toutes les grilles et ressortent intactes.

use rayon::prelude::*;

use crate::dct::{fdct8, idct8};
use crate::plane::Plane;

const STRIPE: usize = 64;

fn load_block(src: &Plane, x0: isize, y0: isize) -> [f32; 64] {
    let mut b = [0.0f32; 64];
    let inside = x0 >= 0 && y0 >= 0 && x0 + 8 <= src.w as isize && y0 + 8 <= src.h as isize;
    for r in 0..8 {
        if inside {
            let s = (y0 as usize + r) * src.w + x0 as usize;
            b[r * 8..r * 8 + 8].copy_from_slice(&src.data[s..s + 8]);
        } else {
            for c in 0..8 {
                b[r * 8 + c] = src.clamped(x0 + c as isize, y0 + r as isize);
            }
        }
        for c in 0..8 {
            b[r * 8 + c] -= 128.0;
        }
    }
    b
}

/// Moyenne des recompressions sur `shifts_per_axis²` grilles (1, 2, 4 ou 8 par axe).
/// `table` est la table de quantification en ordre naturel. `strength` = 0 rend l'entrée,
/// 1 la moyenne complète.
pub fn requantize_average(src: &Plane, table: &[u16; 64], shifts_per_axis: usize, strength: f32) -> Plane {
    let spa = match shifts_per_axis {
        0 | 1 => 1,
        2 | 3 => 2,
        4..=7 => 4,
        _ => 8,
    };
    let step = 8 / spa;
    let n_shifts = (spa * spa) as f32;
    let q: [f32; 64] = std::array::from_fn(|i| f32::from(table[i].max(1)));
    let (w, h) = (src.w, src.h);
    let mut avg = Plane::new(w, h);
    avg.data.par_chunks_mut(STRIPE * w).enumerate().for_each(|(si, chunk)| {
        let y0 = si * STRIPE;
        let y1 = y0 + chunk.len() / w;
        for sy in (0..8usize).step_by(step) {
            for sx in (0..8usize).step_by(step) {
                // Premier bloc de la grille décalée qui touche la bande : celui qui contient la ligne y0.
                let mut by = sy as isize + 8 * (y0 as isize - sy as isize).div_euclid(8);
                while by < y1 as isize {
                    let mut bx = sx as isize + 8 * (-(sx as isize)).div_euclid(8);
                    while bx < w as isize {
                        let mut c = fdct8(&load_block(src, bx, by));
                        for (v, &qq) in c.iter_mut().zip(&q) {
                            *v = (*v / qq).round() * qq;
                        }
                        let rec = idct8(&c);
                        for r in 0..8 {
                            let y = by + r as isize;
                            if y < y0 as isize || y >= y1 as isize {
                                continue;
                            }
                            let row = (y as usize - y0) * w;
                            for cc in 0..8 {
                                let x = bx + cc as isize;
                                if x >= 0 && (x as usize) < w {
                                    chunk[row + x as usize] += rec[r * 8 + cc] + 128.0;
                                }
                            }
                        }
                        bx += 8;
                    }
                    by += 8;
                }
            }
        }
        for v in chunk.iter_mut() {
            *v /= n_shifts;
        }
    });
    if strength >= 1.0 {
        return avg;
    }
    let s = strength.clamp(0.0, 1.0);
    for (a, &o) in avg.data.iter_mut().zip(&src.data) {
        *a = o + s * (*a - o);
    }
    avg
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table IJG de luminance à qualité 50 (la table de référence).
    const Q50: [u16; 64] = [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29,
        51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121,
        120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ];

    /// Compresse puis décompresse `src` sur la grille alignée : ce que ferait un JPEG.
    fn jpeg_like(src: &Plane, table: &[u16; 64]) -> Plane {
        requantize_average(src, table, 1, 1.0)
    }

    fn smooth_scene(w: usize, h: usize) -> Plane {
        let mut p = Plane::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                p.data[y * w + x] = 90.0 + 60.0 * fx + 40.0 * (fy * 6.0).sin() + 25.0 * ((fx + fy) * 9.0).cos();
            }
        }
        p
    }

    fn mse(a: &Plane, b: &Plane) -> f32 {
        a.data.iter().zip(&b.data).map(|(x, y)| (x - y) * (x - y)).sum::<f32>() / a.data.len() as f32
    }

    /// Saut moyen aux frontières de blocs 8×8, mesuré horizontalement.
    fn boundary_jump(p: &Plane) -> f32 {
        let mut s = 0.0;
        let mut n = 0;
        for y in 0..p.h {
            for x in (8..p.w).step_by(8) {
                s += (p.at(x, y) - p.at(x - 1, y)).abs();
                n += 1;
            }
        }
        s / n as f32
    }

    #[test]
    fn flat_planes_on_the_quantisation_lattice_are_unchanged() {
        // Le pas du DC est 16 / 8 = 2 niveaux : 56 = 128 − 72 est un multiple. Une valeur
        // hors du réseau (57) serait arrondie, comme le ferait l'encodeur.
        let p = Plane::from_data(21, 13, vec![56.0; 21 * 13]);
        let out = requantize_average(&p, &Q50, 4, 1.0);
        assert!(out.data.iter().all(|&v| (v - 56.0).abs() < 1e-3));
    }

    #[test]
    fn strength_zero_is_identity_and_tiny_images_work() {
        let p = smooth_scene(5, 3);
        assert_eq!(requantize_average(&p, &Q50, 8, 0.0), p);
        let out = requantize_average(&Plane::from_data(1, 1, vec![9.0]), &Q50, 8, 1.0);
        assert_eq!((out.w, out.h), (1, 1));
    }

    #[test]
    fn removes_block_artifacts_and_lowers_the_error() {
        let clean = smooth_scene(160, 96);
        let compressed = jpeg_like(&clean, &Q50);
        let fixed = requantize_average(&compressed, &Q50, 8, 1.0);
        assert!(
            boundary_jump(&fixed) < boundary_jump(&compressed),
            "les sauts aux frontières doivent baisser"
        );
        assert!(
            mse(&fixed, &clean) < mse(&compressed, &clean),
            "{} vs {}",
            mse(&fixed, &clean),
            mse(&compressed, &clean)
        );
    }

    #[test]
    fn sharp_edges_survive() {
        let (w, h) = (64, 32);
        let mut p = Plane::new(w, h);
        for y in 0..h {
            for x in 0..w {
                p.data[y * w + x] = if x < 30 { 40.0 } else { 220.0 };
            }
        }
        let out = requantize_average(&jpeg_like(&p, &Q50), &Q50, 4, 1.0);
        assert!(out.at(10, 10) < 50.0 && out.at(50, 10) > 210.0);
        // L'arête reste étroite : trois pixels plus loin, on est déjà revenu au plateau.
        assert!(
            out.at(26, 10) < 55.0 && out.at(34, 10) > 205.0,
            "{} {}",
            out.at(26, 10),
            out.at(34, 10)
        );
    }

    #[test]
    fn fewer_shifts_cost_less_but_still_help() {
        let clean = smooth_scene(96, 64);
        let compressed = jpeg_like(&clean, &Q50);
        let fixed = requantize_average(&compressed, &Q50, 2, 1.0);
        assert!(mse(&fixed, &clean) <= mse(&compressed, &clean));
    }
}
