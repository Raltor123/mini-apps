//! Lissage de la chrominance : filtre bilatéral guidé par la luminance.
//!
//! Sur une photo sombre de téléphone, le défaut le plus visible après éclaircissement est
//! la chrominance : des plaques vertes et magenta de basse fréquence. Comme l'œil est peu
//! sensible aux détails de couleur, on peut lisser fort, à condition de respecter les
//! vrais contours de couleur et de luminance.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::nlm::fast_exp_neg;
use crate::plane::Plane;

#[derive(Clone, Copy, Debug)]
pub struct ChromaParams {
    pub radius: usize,
    /// Écart-type spatial, en pixels du plan filtré.
    pub sigma_s: f32,
    /// Tolérance sur la différence de luminance guide.
    pub sigma_y: f32,
    /// Tolérance sur la différence de chrominance (Cb et Cr ensemble).
    pub sigma_c: f32,
}

/// Filtre `cb` et `cr` (même taille que `guide`).
pub fn bilateral(
    cb: &Plane,
    cr: &Plane,
    guide: &Plane,
    p: &ChromaParams,
    cancel: Option<&AtomicBool>,
) -> (Plane, Plane) {
    let (w, h) = (cb.w, cb.h);
    let r = p.radius;
    let side = 2 * r + 1;
    let (pcb, pcr, pg) = (cb.padded(r), cr.padded(r), guide.padded(r));
    let pw = pcb.w;
    let spatial: Vec<f32> = (0..side * side)
        .map(|k| {
            let (dx, dy) = ((k % side) as f32 - r as f32, (k / side) as f32 - r as f32);
            fast_exp_neg((dx * dx + dy * dy) / (2.0 * p.sigma_s * p.sigma_s))
        })
        .collect();
    let iy = 1.0 / (2.0 * p.sigma_y * p.sigma_y).max(1e-6);
    let ic = 1.0 / (2.0 * p.sigma_c * p.sigma_c).max(1e-6);

    let mut out_cb = Plane::new(w, h);
    let mut out_cr = Plane::new(w, h);
    out_cb
        .data
        .par_chunks_mut(w)
        .zip(out_cr.data.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (rcb, rcr))| {
            if cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
                return;
            }
            for x in 0..w {
                let c = (y + r) * pw + x + r;
                let (cy, cb0, cr0) = (pg.data[c], pcb.data[c], pcr.data[c]);
                let (mut acc_b, mut acc_r, mut acc_w) = (0.0f32, 0.0f32, 0.0f32);
                for j in 0..side {
                    let base = (y + j) * pw + x;
                    let sp = &spatial[j * side..(j + 1) * side];
                    let (gb, gr, gg) = (
                        &pcb.data[base..base + side],
                        &pcr.data[base..base + side],
                        &pg.data[base..base + side],
                    );
                    for i in 0..side {
                        let dy = gg[i] - cy;
                        let (db, dr) = (gb[i] - cb0, gr[i] - cr0);
                        let wgt = sp[i] * fast_exp_neg(dy * dy * iy + (db * db + dr * dr) * ic);
                        acc_b += wgt * gb[i];
                        acc_r += wgt * gr[i];
                        acc_w += wgt;
                    }
                }
                rcb[x] = acc_b / acc_w;
                rcr[x] = acc_r / acc_w;
            }
        });
    (out_cb, out_cr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::{gaussish, mix};

    fn params() -> ChromaParams {
        ChromaParams {
            radius: 4,
            sigma_s: 2.5,
            sigma_y: 12.0,
            sigma_c: 10.0,
        }
    }

    fn plane(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Plane {
        let mut p = Plane::new(w, h);
        for y in 0..h {
            for x in 0..w {
                p.data[y * w + x] = f(x, y);
            }
        }
        p
    }

    fn std(p: &Plane) -> f32 {
        let m = p.mean();
        (p.data.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / p.data.len() as f32).sqrt()
    }

    #[test]
    fn noisy_flat_chroma_is_smoothed_strongly() {
        let n = |x: usize, y: usize, s: u64| 128.0 + 5.0 * gaussish(mix((y * 64 + x) as u64 ^ s));
        let (cb, cr) = (plane(64, 48, |x, y| n(x, y, 1)), plane(64, 48, |x, y| n(x, y, 2)));
        let guide = plane(64, 48, |_, _| 20.0);
        let (ob, or) = bilateral(&cb, &cr, &guide, &params(), None);
        assert!(
            std(&ob) < std(&cb) * 0.4 && std(&or) < std(&cr) * 0.4,
            "{} → {}",
            std(&cb),
            std(&ob)
        );
    }

    #[test]
    fn a_hard_color_edge_is_kept() {
        let cb = plane(64, 32, |x, _| if x < 32 { 100.0 } else { 160.0 });
        let cr = plane(64, 32, |_, _| 128.0);
        let guide = plane(64, 32, |_, _| 50.0);
        let (ob, _) = bilateral(&cb, &cr, &guide, &params(), None);
        assert!((ob.at(29, 10) - 100.0).abs() < 1.0 && (ob.at(34, 10) - 160.0).abs() < 1.0);
    }

    #[test]
    fn a_luma_edge_stops_the_smoothing_too() {
        let guide = plane(64, 32, |x, _| if x < 32 { 20.0 } else { 120.0 });
        // Chrominance sans contour propre mais discontinue avec la luminance.
        let cb = plane(64, 32, |x, _| if x < 32 { 120.0 } else { 126.0 });
        let cr = plane(64, 32, |_, _| 128.0);
        let (ob, _) = bilateral(&cb, &cr, &guide, &params(), None);
        assert!((ob.at(30, 10) - 120.0).abs() < 0.5 && (ob.at(33, 10) - 126.0).abs() < 0.5);
    }

    #[test]
    fn tiny_planes_work() {
        let p = Plane::from_data(1, 1, vec![128.0]);
        let (a, b) = bilateral(&p, &p, &p, &params(), None);
        assert_eq!((a.data[0], b.data[0]), (128.0, 128.0));
    }
}
