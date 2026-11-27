//! Estimation du niveau de bruit et petit générateur pseudo-aléatoire.

use crate::plane::Plane;

/// Estime l'écart-type du bruit blanc d'un plan (même unité que le plan).
///
/// Méthode d'Immerkær : un filtre de type Laplacien (masque 1 −2 1 / −2 4 −2 / 1 −2 1)
/// annule les structures lisses et répond au bruit avec un écart-type de 6σ. Les arêtes et
/// textures ne font que *gonfler* la réponse ; on prend donc un quantile bas des valeurs
/// absolues (30 %, soit 0,385 écart-type pour une loi gaussienne) plutôt que la médiane, ce
/// qui reste fiable sur les images chargées en détails.
pub fn estimate_sigma(p: &Plane) -> f32 {
    if p.w < 5 || p.h < 5 {
        return 0.0;
    }
    let mut vals = Vec::with_capacity((p.w / 2) * (p.h / 2));
    for y in (1..p.h - 1).step_by(2) {
        for x in (1..p.w - 1).step_by(2) {
            let g = |dx: isize, dy: isize| p.at((x as isize + dx) as usize, (y as isize + dy) as usize);
            let r = g(-1, -1) + g(1, -1) + g(-1, 1) + g(1, 1) - 2.0 * (g(0, -1) + g(-1, 0) + g(1, 0) + g(0, 1))
                + 4.0 * g(0, 0);
            vals.push(r.abs());
        }
    }
    let k = (vals.len() as f32 * 0.30) as usize;
    let (_, q, _) = vals.select_nth_unstable_by(k, f32::total_cmp);
    *q / (0.3853 * 6.0)
}

/// Mélangeur de bits (splitmix64) : sert de générateur sans état, donc parallélisable et reproductible.
#[inline]
pub fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Deux nombres uniformes dans [0, 1) tirés d'un même mélange.
#[inline]
pub fn uniform2(key: u64) -> (f32, f32) {
    let h = mix(key);
    let a = (h >> 40) as f32 / (1u64 << 24) as f32;
    let b = ((h >> 16) & 0xFF_FFFF) as f32 / (1u64 << 24) as f32;
    (a, b)
}

/// Variable approximativement gaussienne (somme de quatre uniformes), d'écart-type 1.
#[inline]
pub fn gaussish(key: u64) -> f32 {
    let (a, b) = uniform2(key);
    let (c, d) = uniform2(key ^ 0xA5A5_5A5A_DEAD_BEEF);
    (a + b + c + d - 2.0) * 1.732_050_8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(w: usize, h: usize, sigma: f32, seed: u64) -> Plane {
        let mut p = Plane::new(w, h);
        for (i, v) in p.data.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            *v = 100.0 + 0.2 * x as f32 + 0.1 * y as f32 + sigma * gaussish(mix(seed ^ i as u64));
        }
        p
    }

    #[test]
    fn estimates_white_noise_within_fifteen_percent() {
        for sigma in [1.0f32, 2.5, 6.0] {
            let est = estimate_sigma(&noisy(300, 200, sigma, 7));
            assert!((est - sigma).abs() / sigma < 0.15, "σ = {sigma}, estimé {est}");
        }
    }

    #[test]
    fn structure_does_not_inflate_the_estimate_much() {
        let mut p = noisy(300, 200, 2.0, 3);
        for y in 0..200 {
            for x in 0..300 {
                if (x / 20 + y / 20) % 2 == 0 {
                    p.data[y * 300 + x] += 80.0;
                }
            }
        }
        let est = estimate_sigma(&p);
        assert!((1.5..3.0).contains(&est), "estimé {est}");
    }

    #[test]
    fn flat_and_tiny_planes_give_zero() {
        assert!(estimate_sigma(&Plane::from_data(40, 40, vec![9.0; 1600])) < 1e-4);
        assert_eq!(estimate_sigma(&Plane::new(3, 3)), 0.0);
    }

    #[test]
    fn gaussish_has_unit_variance() {
        let n = 200_000u64;
        let (mut s, mut s2) = (0.0f64, 0.0f64);
        for i in 0..n {
            let v = f64::from(gaussish(i));
            s += v;
            s2 += v * v;
        }
        let mean = s / n as f64;
        let var = s2 / n as f64 - mean * mean;
        assert!(
            mean.abs() < 0.02 && (var - 1.0).abs() < 0.03,
            "moyenne {mean}, variance {var}"
        );
    }
}
