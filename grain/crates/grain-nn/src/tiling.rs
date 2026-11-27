//! Découpage en tuiles avec recouvrement et recollage par fondu.
//!
//! Un réseau de débruitage a une taille d'entrée fixe et une mémoire qui croît avec l'image :
//! on le fait passer sur des tuiles carrées qui se recouvrent, puis on recolle en pondérant
//! chaque pixel par sa distance au bord de tuile, pour qu'aucune couture ne reste visible.
//! Ce module ne connaît pas ONNX : il travaille avec n'importe quel [`TileModel`], ce qui
//! permet de le tester exactement avec des modèles factices.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Error, Result};

/// Un réseau qui transforme une tuile `3 × t × t` (planes R, G, B, valeurs 0..1) en une
/// tuile de même forme.
pub trait TileModel {
    fn infer(&self, chw: &[f32], tile: usize) -> Result<Vec<f32>>;
}

/// Positions de départ des tuiles le long d'un axe de longueur `len`.
///
/// La dernière tuile est calée sur le bord (elle recouvre alors un peu plus la précédente) :
/// aucune tuile ne dépasse de l'image, sauf si l'image est plus petite que la tuile.
pub fn starts(len: usize, tile: usize, overlap: usize) -> Vec<usize> {
    assert!(tile > overlap, "le recouvrement doit être plus petit que la tuile");
    if len <= tile {
        return vec![0];
    }
    let stride = tile - overlap;
    let mut v = Vec::new();
    let mut s = 0;
    while s + tile < len {
        v.push(s);
        s += stride;
    }
    v.push(len - tile);
    v
}

/// Indice réfléchi dans `0..n` (miroir), pour compléter une image plus petite que la tuile.
#[inline]
fn mirror(i: usize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let period = 2 * (n - 1);
    let m = i % period;
    if m < n { m } else { period - m }
}

/// Poids de fondu d'un pixel local `i` d'une tuile de côté `t`.
#[inline]
fn ramp(i: usize, t: usize, overlap: usize, fade_start: bool, fade_end: bool) -> f32 {
    let mut w = 1.0f32;
    if fade_start && i < overlap {
        w = w.min((i + 1) as f32 / (overlap + 1) as f32);
    }
    if fade_end && i >= t - overlap {
        w = w.min((t - i) as f32 / (overlap + 1) as f32);
    }
    w
}

/// Réglages d'un passage par tuiles.
pub struct Tiling<'a> {
    /// Côté des tuiles, en pixels.
    pub tile: usize,
    /// Recouvrement entre tuiles voisines, en pixels.
    pub overlap: usize,
    /// Appelé après chaque tuile avec `(faites, total)`.
    pub progress: &'a dyn Fn(usize, usize),
    pub cancel: Option<&'a AtomicBool>,
}

/// Passe `rgb` (`w × h × 3`, entrelacé, valeurs 0..1) dans `model` par tuiles.
/// Rend l'image traitée, de même forme.
pub fn run_tiled(rgb: &[f32], w: usize, h: usize, model: &dyn TileModel, t: &Tiling<'_>) -> Result<Vec<f32>> {
    let Tiling {
        tile,
        overlap,
        progress,
        cancel,
    } = *t;
    assert_eq!(rgb.len(), w * h * 3);
    let xs = starts(w, tile, overlap);
    let ys = starts(h, tile, overlap);
    let total = xs.len() * ys.len();
    let mut acc = vec![0.0f32; w * h * 3];
    let mut wsum = vec![0.0f32; w * h];
    let mut chw = vec![0.0f32; 3 * tile * tile];
    let mut done = 0;
    for &y0 in &ys {
        for &x0 in &xs {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(Error::Cancelled);
            }
            // Extraction (avec complétion par miroir si l'image est plus petite que la tuile).
            for ty in 0..tile {
                let sy = if y0 + ty < h { y0 + ty } else { mirror(y0 + ty, h) };
                for tx in 0..tile {
                    let sx = if x0 + tx < w { x0 + tx } else { mirror(x0 + tx, w) };
                    let src = (sy * w + sx) * 3;
                    for c in 0..3 {
                        chw[c * tile * tile + ty * tile + tx] = rgb[src + c];
                    }
                }
            }
            let out = model.infer(&chw, tile)?;
            if out.len() != chw.len() {
                return Err(Error::Model(format!(
                    "le réseau a rendu {} valeurs au lieu de {}",
                    out.len(),
                    chw.len()
                )));
            }
            // Recollage pondéré : on ne fond que du côté où une autre tuile prend le relais.
            let (fade_l, fade_r) = (x0 > 0, x0 + tile < w);
            let (fade_t, fade_b) = (y0 > 0, y0 + tile < h);
            for ty in 0..tile.min(h - y0) {
                let wy = ramp(ty, tile, overlap, fade_t, fade_b);
                for tx in 0..tile.min(w - x0) {
                    let wt = wy * ramp(tx, tile, overlap, fade_l, fade_r);
                    let dst = (y0 + ty) * w + (x0 + tx);
                    wsum[dst] += wt;
                    for c in 0..3 {
                        acc[dst * 3 + c] += wt * out[c * tile * tile + ty * tile + tx];
                    }
                }
            }
            done += 1;
            progress(done, total);
        }
    }
    for (px, &s) in acc.chunks_exact_mut(3).zip(&wsum) {
        let inv = 1.0 / s.max(1e-12);
        px.iter_mut().for_each(|v| *v *= inv);
    }
    Ok(acc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Modèle factice : rend l'entrée telle quelle.
    struct Identity;
    impl TileModel for Identity {
        fn infer(&self, chw: &[f32], _tile: usize) -> Result<Vec<f32>> {
            Ok(chw.to_vec())
        }
    }

    /// Modèle qui n'est pas l'identité : f(v) = 1 − v (pixel par pixel).
    struct Invert;
    impl TileModel for Invert {
        fn infer(&self, chw: &[f32], _t: usize) -> Result<Vec<f32>> {
            Ok(chw.iter().map(|v| 1.0 - v).collect())
        }
    }

    /// Modèle qui bave : chaque tuile reçoit un décalage constant différent, comme le ferait un
    /// réseau dont la sortie dépend un peu du contenu de la tuile. Sert à vérifier le fondu.
    struct Offset(AtomicUsize);
    impl TileModel for Offset {
        fn infer(&self, chw: &[f32], _t: usize) -> Result<Vec<f32>> {
            let k = self.0.fetch_add(1, Ordering::Relaxed);
            Ok(chw.iter().map(|v| v + 0.01 * (k % 3) as f32).collect())
        }
    }

    fn plain(tile: usize, overlap: usize) -> Tiling<'static> {
        Tiling {
            tile,
            overlap,
            progress: &|_, _| {},
            cancel: None,
        }
    }

    fn pattern(w: usize, h: usize) -> Vec<f32> {
        (0..w * h * 3)
            .map(|i| (((i * 2654435761usize) >> 7) % 1000) as f32 / 1000.0)
            .collect()
    }

    #[test]
    fn starts_cover_the_axis_and_end_on_the_border() {
        assert_eq!(starts(100, 128, 16), vec![0]);
        assert_eq!(starts(128, 128, 16), vec![0]);
        assert_eq!(starts(129, 128, 16), vec![0, 1]);
        let s = starts(2048, 512, 32);
        assert_eq!(s[0], 0);
        assert_eq!(*s.last().unwrap(), 2048 - 512);
        assert!(s.windows(2).all(|p| p[1] > p[0] && p[1] - p[0] <= 512 - 32));
    }

    #[test]
    fn mirror_reflects_without_repeating_the_edge() {
        let v: Vec<usize> = (0..8).map(|i| mirror(i, 3)).collect();
        assert_eq!(v, vec![0, 1, 2, 1, 0, 1, 2, 1]);
        assert_eq!(mirror(5, 1), 0);
    }

    #[test]
    fn identity_model_reproduces_the_image_exactly_for_awkward_sizes() {
        for &(w, h) in &[(37, 29), (64, 64), (65, 130), (200, 70), (1, 90)] {
            let img = pattern(w, h);
            let out = run_tiled(&img, w, h, &Identity, &plain(64, 16)).unwrap();
            let worst = img.iter().zip(&out).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-5, "{w}x{h}: {worst}");
        }
    }

    #[test]
    fn a_pointwise_model_gives_the_same_result_with_any_tiling() {
        let (w, h) = (150, 95);
        let img = pattern(w, h);
        let a = run_tiled(&img, w, h, &Invert, &plain(64, 16)).unwrap();
        let b = run_tiled(&img, w, h, &Invert, &plain(128, 32)).unwrap();
        for ((x, y), o) in a.iter().zip(&b).zip(&img) {
            assert!((x - (1.0 - o)).abs() < 1e-5 && (y - (1.0 - o)).abs() < 1e-5);
        }
    }

    #[test]
    fn overlaps_blend_tile_offsets_smoothly() {
        // Deux tuiles côte à côte avec des décalages différents : au milieu du recouvrement,
        // le résultat est entre les deux, et il n'y a pas de saut entre pixels voisins.
        let (w, h) = (96, 8);
        let img = vec![0.5f32; w * h * 3];
        let out = run_tiled(&img, w, h, &Offset(AtomicUsize::new(0)), &plain(64, 32)).unwrap();
        let row: Vec<f32> = (0..w).map(|x| out[x * 3]).collect();
        let max_step = row.windows(2).map(|p| (p[1] - p[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_step < 0.01 / 20.0, "saut de {max_step}");
        assert!(row.iter().all(|&v| (0.5..=0.52 + 1e-6).contains(&v)));
    }

    #[test]
    fn progress_counts_tiles_and_cancel_stops() {
        let (w, h) = (130, 130);
        let img = pattern(w, h);
        let seen = AtomicUsize::new(0);
        let total_seen = AtomicUsize::new(0);
        let report = |d: usize, t: usize| {
            seen.store(d, Ordering::Relaxed);
            total_seen.store(t, Ordering::Relaxed);
        };
        let t = Tiling {
            progress: &report,
            ..plain(64, 16)
        };
        run_tiled(&img, w, h, &Identity, &t).unwrap();
        assert_eq!(seen.load(Ordering::Relaxed), total_seen.load(Ordering::Relaxed));
        assert_eq!(total_seen.load(Ordering::Relaxed), 9);
        let stop = AtomicBool::new(true);
        let t = Tiling {
            cancel: Some(&stop),
            ..plain(64, 16)
        };
        let r = run_tiled(&img, w, h, &Identity, &t);
        assert!(matches!(r, Err(Error::Cancelled)));
    }
}
