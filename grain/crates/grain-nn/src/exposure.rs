//! Relevé d'exposition réversible autour du réseau.
//!
//! Les réseaux de débruitage ont été entraînés sur des images d'exposition normale. Une photo
//! prise de nuit, dont la médiane est à 1–8 sur 255, leur est hors distribution : le bruit y
//! est écrasé dans les quantièmes niveaux et le réseau le prend pour du détail. On éclaircit
//! donc *avant* le réseau, puis on remet l'exposition d'origine *après* : l'utilisateur garde
//! la main sur l'éclaircissement final (réglage « Relever » de Grain).
//!
//! La courbe `y = g·x / (1 + (g−1)·x)` (en lumière linéaire) multiplie les ombres par `g`
//! tout en gardant le blanc à 1 : elle n'écrête jamais et s'inverse exactement.

use grain_core::color::{linear_to_srgb, srgb_to_linear};
use rayon::prelude::*;

/// Gain linéaire correspondant à `ev` diaphragmes.
pub fn gain_from_ev(ev: f32) -> f32 {
    ev.exp2()
}

#[inline]
fn lift_one(x: f32, g: f32) -> f32 {
    g * x / (1.0 + (g - 1.0) * x)
}

#[inline]
fn unlift_one(y: f32, g: f32) -> f32 {
    let y = y.clamp(0.0, 1.0);
    y / (g - (g - 1.0) * y)
}

/// Éclaircit `rgb` (sRGB 0..1, entrelacé) de `g` en lumière linéaire.
pub fn apply(rgb: &mut [f32], g: f32) {
    if (g - 1.0).abs() < 1e-6 {
        return;
    }
    rgb.par_iter_mut()
        .for_each(|v| *v = linear_to_srgb(lift_one(srgb_to_linear(v.clamp(0.0, 1.0)), g)));
}

/// Opération inverse de [`apply`].
pub fn invert(rgb: &mut [f32], g: f32) {
    if (g - 1.0).abs() < 1e-6 {
        return;
    }
    rgb.par_iter_mut()
        .for_each(|v| *v = linear_to_srgb(unlift_one(srgb_to_linear(v.clamp(0.0, 1.0)), g)));
}

/// Gain qui amène la luminance médiane de l'image à `target` (valeur sRGB 0..1), limité à
/// `max_ev` diaphragmes. Rend 1 si l'image est déjà assez claire.
pub fn auto_gain(rgb: &[f32], target: f32, max_ev: f32) -> f32 {
    let mut hist = [0u32; 1024];
    let mut n = 0u64;
    for px in rgb.chunks_exact(3).step_by(3) {
        let l = 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        hist[((l.clamp(0.0, 1.0) * 1023.0) as usize).min(1023)] += 1;
        n += 1;
    }
    if n == 0 {
        return 1.0;
    }
    let mut seen = 0u64;
    let mut median = 0.0;
    for (i, &c) in hist.iter().enumerate() {
        seen += u64::from(c);
        if seen * 2 >= n {
            median = i as f32 / 1023.0;
            break;
        }
    }
    let m = srgb_to_linear(median.max(1.0 / 1023.0));
    let t = srgb_to_linear(target.clamp(0.01, 0.9));
    if m >= t {
        return 1.0;
    }
    // Résolution de lift(m, g) = t : g = t(1 − m) / (m(1 − t)).
    let g = t * (1.0 - m) / (m * (1.0 - t));
    g.clamp(1.0, gain_from_ev(max_ev))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_then_invert_is_the_identity() {
        let original: Vec<f32> = (0..300).map(|i| i as f32 / 299.0).collect();
        for &g in &[1.0, 2.0, 7.5, 40.0] {
            let mut v = original.clone();
            apply(&mut v, g);
            invert(&mut v, g);
            let worst = v
                .iter()
                .zip(&original)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 2e-4, "g={g}: {worst}");
        }
    }

    #[test]
    fn lifting_brightens_shadows_but_never_clips_the_white() {
        let mut v = vec![0.0, 0.02, 0.1, 0.5, 1.0];
        let before = v.clone();
        apply(&mut v, 8.0);
        assert_eq!(v[0], 0.0);
        assert!(v[1] > before[1] * 3.0);
        assert!(v.windows(2).all(|p| p[1] >= p[0]));
        assert!((v[4] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn auto_gain_targets_the_median_and_respects_the_cap() {
        // Image très sombre : médiane sRGB ~ 0,02.
        let dark = vec![0.02f32; 3 * 900];
        let g = auto_gain(&dark, 0.25, 4.0);
        assert!((g - 16.0).abs() < 1e-3, "plafonné à +4 EV, obtenu {g}");
        let g = auto_gain(&dark, 0.25, 12.0);
        let mut v = dark.clone();
        apply(&mut v, g);
        assert!(
            (v[0] - 0.25).abs() < 0.01,
            "la médiane doit atteindre la cible : {}",
            v[0]
        );
        // Image déjà claire : pas de relevé.
        assert_eq!(auto_gain(&vec![0.5f32; 300], 0.25, 4.0), 1.0);
    }
}
