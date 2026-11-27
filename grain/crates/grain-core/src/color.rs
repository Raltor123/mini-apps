//! Conversions sRGB ⇄ lumière linéaire.

use std::sync::OnceLock;

fn lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            *v = srgb_to_linear(i as f32 / 255.0);
        }
        t
    })
}

/// sRGB (0..1) vers linéaire (0..1).
pub fn srgb_to_linear(s: f32) -> f32 {
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Linéaire (0..1) vers sRGB (0..1).
pub fn linear_to_srgb(l: f32) -> f32 {
    if l <= 0.003_130_8 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// Octet sRGB vers linéaire, par table.
#[inline]
pub fn u8_to_linear(v: u8) -> f32 {
    lut()[v as usize]
}

/// Linéaire vers octet sRGB, avec arrondi.
#[inline]
pub fn linear_to_u8(l: f32) -> u8 {
    if l.is_nan() || l <= 0.0 {
        0
    } else if l >= 1.0 {
        255
    } else {
        (linear_to_srgb(l) * 255.0 + 0.5) as u8
    }
}

fn lut_back() -> &'static [u8; 65536] {
    static LUT: OnceLock<Box<[u8; 65536]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = Box::new([0u8; 65536]);
        for (i, v) in t.iter_mut().enumerate() {
            *v = linear_to_u8(i as f32 / 65535.0);
        }
        t
    })
}

/// Comme [`linear_to_u8`], par table de 65 536 entrées (pas de `powf`). L'écart avec la
/// version exacte est d'au plus un niveau, y compris dans les noirs, où une table plus
/// grossière écraserait les tons sombres.
#[inline]
pub fn linear_to_u8_fast(l: f32) -> u8 {
    if l.is_nan() || l <= 0.0 {
        0
    } else if l >= 1.0 {
        255
    } else {
        lut_back()[(l * 65535.0 + 0.5) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_conversion_stays_within_one_level() {
        for i in 0..=20_000 {
            let l = i as f32 / 20_000.0;
            let d = i32::from(linear_to_u8(l)) - i32::from(linear_to_u8_fast(l));
            assert!(d.abs() <= 1, "l = {l}: écart {d}");
        }
    }

    #[test]
    fn eight_bit_round_trip_is_exact() {
        for v in 0..=255u8 {
            assert_eq!(linear_to_u8(u8_to_linear(v)), v);
        }
    }
}
