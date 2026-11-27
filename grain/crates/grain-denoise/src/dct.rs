//! DCT 8×8 orthonormale, celle de JPEG : une table de quantification se lit donc
//! directement dans les mêmes unités que les coefficients calculés ici.
//! Les valeurs doivent être décalées de 128 par l'appelant (convention JPEG).

use std::sync::OnceLock;

fn matrix() -> &'static [[f32; 8]; 8] {
    static M: OnceLock<[[f32; 8]; 8]> = OnceLock::new();
    M.get_or_init(|| {
        let mut m = [[0.0f32; 8]; 8];
        for (u, row) in m.iter_mut().enumerate() {
            let a = if u == 0 {
                (1.0f64 / 8.0).sqrt()
            } else {
                (2.0f64 / 8.0).sqrt()
            };
            for (x, v) in row.iter_mut().enumerate() {
                *v = (a * ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 16.0).cos()) as f32;
            }
        }
        m
    })
}

/// Transformée directe : `block` en ordre ligne par ligne.
pub fn fdct8(block: &[f32; 64]) -> [f32; 64] {
    let c = matrix();
    // tmp[r][u] = Σ_x block[r][x] · C[u][x]
    let mut tmp = [0.0f32; 64];
    for r in 0..8 {
        for u in 0..8 {
            let mut s = 0.0;
            for x in 0..8 {
                s += block[r * 8 + x] * c[u][x];
            }
            tmp[r * 8 + u] = s;
        }
    }
    // out[v][u] = Σ_r C[v][r] · tmp[r][u]
    let mut out = [0.0f32; 64];
    for v in 0..8 {
        for r in 0..8 {
            let cv = c[v][r];
            for u in 0..8 {
                out[v * 8 + u] += cv * tmp[r * 8 + u];
            }
        }
    }
    out
}

/// Transformée inverse.
pub fn idct8(coef: &[f32; 64]) -> [f32; 64] {
    let c = matrix();
    // tmp[v][x] = Σ_u coef[v][u] · C[u][x]
    let mut tmp = [0.0f32; 64];
    for v in 0..8 {
        for u in 0..8 {
            let cu = coef[v * 8 + u];
            for x in 0..8 {
                tmp[v * 8 + x] += cu * c[u][x];
            }
        }
    }
    // out[y][x] = Σ_v C[v][y] · tmp[v][x]
    let mut out = [0.0f32; 64];
    for y in 0..8 {
        for v in 0..8 {
            let cv = c[v][y];
            for x in 0..8 {
                out[y * 8 + x] += cv * tmp[v * 8 + x];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> [f32; 64] {
        let mut b = [0.0f32; 64];
        for (i, v) in b.iter_mut().enumerate() {
            *v = ((i * 37 + (i / 8) * 11) % 200) as f32 - 100.0;
        }
        b
    }

    #[test]
    fn round_trip_is_exact() {
        let b = sample();
        let r = idct8(&fdct8(&b));
        for (a, b) in b.iter().zip(&r) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
    }

    #[test]
    fn transform_preserves_energy() {
        let b = sample();
        let c = fdct8(&b);
        let e1: f32 = b.iter().map(|v| v * v).sum();
        let e2: f32 = c.iter().map(|v| v * v).sum();
        assert!((e1 - e2).abs() / e1 < 1e-5);
    }

    #[test]
    fn dc_of_a_flat_block_is_eight_times_the_value() {
        // Convention JPEG : DC = 8 × moyenne pour un bloc plat.
        let c = fdct8(&[10.0; 64]);
        assert!((c[0] - 80.0).abs() < 1e-3);
        assert!(c[1..].iter().all(|v| v.abs() < 1e-3));
    }
}
