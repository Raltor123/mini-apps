//! Moyennes non locales (Buades, Coll, Morel) rapides.
//!
//! Pour chaque déplacement (dx, dy) de la fenêtre de recherche, on calcule d'un coup la
//! distance entre le patch en x et le patch en x + d pour *tous* les pixels (différence au
//! carré, puis somme sur le patch par sommes glissantes séparables). Le coût par pixel
//! ne dépend donc pas de la taille du patch. Le travail se fait par bandes de lignes, en
//! parallèle ; chaque bande garde ses accumulateurs en mémoire cache.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::plane::Plane;

const BAND: usize = 32;

#[derive(Clone, Copy, Debug)]
pub struct NlmParams {
    /// Paramètre de filtrage : plus il est grand, plus on moyenne de patchs dissemblables.
    pub h: f32,
    /// Écart-type du bruit, pour ne pas pénaliser la distance « normale » entre deux patchs bruités.
    pub sigma: f32,
    pub patch_radius: usize,
    pub search_radius: usize,
}

/// exp(−t) pour t ≥ 0, sans branche (vectorisable), erreur relative < 2·10⁻⁴.
#[inline(always)]
pub fn fast_exp_neg(t: f32) -> f32 {
    let x = (-t * std::f32::consts::LOG2_E).max(-30.0);
    let xi = x.floor();
    let f = x - xi;
    let poly = 1.0
        + f * (std::f32::consts::LN_2 + f * (0.240_226_5 + f * (0.055_504_1 + f * (0.009_618_1 + f * 0.001_333_4))));
    let bits = ((xi as i32 + 127) as u32) << 23;
    poly * f32::from_bits(bits)
}

fn cancelled(c: Option<&AtomicBool>) -> bool {
    c.is_some_and(|f| f.load(Ordering::Relaxed))
}

/// Débruite un plan. Si `cancel` passe à vrai, rend un résultat partiel à ignorer.
pub fn nlm(src: &Plane, p: &NlmParams, cancel: Option<&AtomicBool>) -> Plane {
    let (w, h) = (src.w, src.h);
    let r = p.patch_radius;
    let s = p.search_radius as isize;
    let m = r + p.search_radius;
    let padded = src.padded(m);
    let pw = padded.w;
    let inv_patch = 1.0 / ((2 * r + 1) * (2 * r + 1)) as f32;
    let two_sigma2 = 2.0 * p.sigma * p.sigma;
    let inv_h2 = 1.0 / (p.h * p.h).max(1e-6);
    let mut out = Plane::new(w, h);

    out.data.par_chunks_mut(BAND * w).enumerate().for_each(|(bi, chunk)| {
        if cancelled(cancel) {
            return;
        }
        let y0 = bi * BAND;
        let bh = chunk.len() / w;
        let hrows = bh + 2 * r;
        let mut num = vec![0.0f32; bh * w];
        let mut den = vec![0.0f32; bh * w];
        let mut wmax = vec![0.0f32; bh * w];
        let mut hsum = vec![0.0f32; hrows * w];
        let mut sq = vec![0.0f32; w + 2 * r];
        let mut dist = vec![0.0f32; w];

        for dy in -s..=s {
            if cancelled(cancel) {
                return;
            }
            for dx in -s..=s {
                if dx == 0 && dy == 0 {
                    continue;
                }
                // Somme horizontale (largeur 2r+1) des différences au carré, pour chaque ligne utile.
                for k in 0..hrows {
                    let yy = y0 as isize - r as isize + k as isize;
                    let ra = (yy + m as isize) as usize * pw + (m - r);
                    let rb = ((yy + dy + m as isize) as usize * pw) as isize + (m - r) as isize + dx;
                    let a = &padded.data[ra..ra + w + 2 * r];
                    let b = &padded.data[rb as usize..rb as usize + w + 2 * r];
                    for ((q, &va), &vb) in sq.iter_mut().zip(a).zip(b) {
                        let d = va - vb;
                        *q = d * d;
                    }
                    let hs = &mut hsum[k * w..(k + 1) * w];
                    hs.copy_from_slice(&sq[..w]);
                    for i in 1..=2 * r {
                        for (o, &v) in hs.iter_mut().zip(&sq[i..i + w]) {
                            *o += v;
                        }
                    }
                }
                // Somme verticale, poids, accumulation.
                for yb in 0..bh {
                    dist.fill(0.0);
                    for j in 0..=2 * r {
                        let row = &hsum[(yb + j) * w..(yb + j + 1) * w];
                        for (d, &v) in dist.iter_mut().zip(row) {
                            *d += v;
                        }
                    }
                    let yy = (y0 + yb) as isize;
                    let rb = ((yy + dy + m as isize) as usize) * pw + (m as isize + dx) as usize;
                    let nb = &padded.data[rb..rb + w];
                    let o = yb * w;
                    let (nrow, drow, mrow) = (&mut num[o..o + w], &mut den[o..o + w], &mut wmax[o..o + w]);
                    for x in 0..w {
                        let t = (dist[x] * inv_patch - two_sigma2).max(0.0) * inv_h2;
                        let wt = fast_exp_neg(t);
                        nrow[x] += wt * nb[x];
                        drow[x] += wt;
                        mrow[x] = mrow[x].max(wt);
                    }
                }
            }
        }
        for yb in 0..bh {
            let center = &padded.data[(y0 + yb + m) * pw + m..(y0 + yb + m) * pw + m + w];
            for x in 0..w {
                let i = yb * w + x;
                let wc = wmax[i].max(1e-3);
                chunk[yb * w + x] = (num[i] + wc * center[x]) / (den[i] + wc);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::{gaussish, mix};

    fn params(h: f32, sigma: f32) -> NlmParams {
        NlmParams {
            h,
            sigma,
            patch_radius: 2,
            search_radius: 5,
        }
    }

    fn noisy(w: usize, h: usize, sigma: f32, f: impl Fn(usize, usize) -> f32) -> Plane {
        let mut p = Plane::new(w, h);
        for y in 0..h {
            for x in 0..w {
                p.data[y * w + x] = f(x, y) + sigma * gaussish(mix(((y * w + x) as u64) ^ 0x1234));
            }
        }
        p
    }

    fn rms(a: &Plane, f: impl Fn(usize, usize) -> f32) -> f32 {
        let mut s = 0.0;
        for y in 0..a.h {
            for x in 0..a.w {
                let d = a.at(x, y) - f(x, y);
                s += d * d;
            }
        }
        (s / a.data.len() as f32).sqrt()
    }

    #[test]
    fn exp_approximation_is_accurate() {
        for i in 0..400 {
            let t = i as f32 * 0.04;
            let (a, b) = (fast_exp_neg(t), (-t).exp());
            assert!((a - b).abs() <= 2e-4 * b.max(1e-6) + 1e-9, "t={t}: {a} vs {b}");
        }
        assert!(fast_exp_neg(1e6) < 1e-8);
    }

    #[test]
    fn flat_regions_lose_most_of_their_noise() {
        let p = noisy(96, 80, 6.0, |_, _| 100.0);
        let out = nlm(&p, &params(6.0, 6.0), None);
        let before = rms(&p, |_, _| 100.0);
        let after = rms(&out, |_, _| 100.0);
        assert!(after < before * 0.45, "{before} → {after}");
    }

    #[test]
    fn a_step_edge_stays_sharp() {
        let f = |x: usize, _y: usize| if x < 48 { 60.0 } else { 180.0 };
        let p = noisy(96, 64, 5.0, f);
        let out = nlm(&p, &params(5.0, 5.0), None);
        assert!(rms(&out, f) < rms(&p, f) * 0.6);
        let (left, right) = (out.at(44, 30), out.at(51, 30));
        assert!(
            (left - 60.0).abs() < 8.0 && (right - 180.0).abs() < 8.0,
            "{left} {right}"
        );
    }

    #[test]
    fn constant_plane_is_a_fixed_point_and_tiny_planes_work() {
        let p = Plane::from_data(40, 40, vec![33.0; 1600]);
        let out = nlm(&p, &params(3.0, 3.0), None);
        assert!(out.data.iter().all(|&v| (v - 33.0).abs() < 1e-3));
        let tiny = nlm(
            &Plane::from_data(2, 3, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
            &params(3.0, 3.0),
            None,
        );
        assert_eq!((tiny.w, tiny.h), (2, 3));
        assert!(tiny.data.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn works_when_the_height_is_not_a_multiple_of_the_band() {
        let p = noisy(50, 70, 4.0, |_, y| y as f32);
        let out = nlm(&p, &params(4.0, 4.0), None);
        assert_eq!(out.data.len(), 3500);
        assert!(rms(&out, |_, y| y as f32) < rms(&p, |_, y| y as f32));
    }

    #[test]
    fn cancellation_stops_early() {
        let flag = AtomicBool::new(true);
        let p = noisy(64, 64, 3.0, |_, _| 50.0);
        let t = std::time::Instant::now();
        let _ = nlm(&p, &params(3.0, 3.0), Some(&flag));
        assert!(t.elapsed().as_millis() < 500);
    }
}
