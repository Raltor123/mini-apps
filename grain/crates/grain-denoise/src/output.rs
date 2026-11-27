//! Sortie du moteur : image en virgule flottante, relevé des ombres, tramage, grain.
//!
//! Pourquoi rester en flottant : une photo prise de nuit occupe quelques niveaux
//! (0 à 10 sur 255). Si l'on arrondit à 8 bits *avant* d'éclaircir, chaque niveau devient
//! une marche de 20 à 40 niveaux et des bandes apparaissent. Ici le débruitage donne des
//! valeurs intermédiaires, le relevé se fait sur ces valeurs, et l'arrondi final est
//! tramé pour que les dégradés restent lisses.

use grain_core::RgbaImage;
use grain_core::color::{linear_to_srgb, srgb_to_linear};
use rayon::prelude::*;

use crate::noise::{gaussish, mix, uniform2};

/// Image RGB flottante, valeurs sRGB sur l'échelle 0..255 (légèrement hors bornes possible).
#[derive(Clone, Debug)]
pub struct FloatImage {
    pub width: u32,
    pub height: u32,
    /// `width × height × 3` flottants entrelacés.
    pub rgb: Vec<f32>,
    pub alpha: Vec<u8>,
}

/// Réglages de la conversion finale.
#[derive(Clone, Copy, Debug)]
pub struct Post {
    /// Relevé d'exposition en diaphragmes (EV), appliqué en lumière linéaire.
    pub lift_ev: f32,
    /// Grain synthétique, en niveaux 8 bits d'écart-type (0 = aucun).
    pub grain: f32,
    /// Tramage triangulaire de l'arrondi : à activer dès qu'on éclaircit.
    pub dither: bool,
    pub seed: u64,
}

impl Default for Post {
    fn default() -> Self {
        Self {
            lift_ev: 0.0,
            grain: 0.0,
            dither: false,
            seed: 0x5EED,
        }
    }
}

impl Post {
    /// Relevé de `ev` diaphragmes, avec tramage.
    pub fn lifted(ev: f32) -> Self {
        Self {
            lift_ev: ev,
            dither: ev > 0.0,
            ..Self::default()
        }
    }
}

/// Courbe de relevé en lumière linéaire : proportionnelle (donc sans changer les teintes)
/// jusqu'à 60 %, puis un genou doux qui écrase les hautes lumières vers 1 sans écrêter net.
fn lift(x: f32, gain: f32) -> f32 {
    const KNEE: f32 = 0.6;
    let y = x * gain;
    if y <= KNEE {
        y
    } else {
        KNEE + (1.0 - KNEE) * (1.0 - (-(y - KNEE) / (1.0 - KNEE)).exp())
    }
}

impl FloatImage {
    /// Image à comparer ou à éclaircir sans débruitage.
    pub fn from_rgba8(img: &RgbaImage) -> Self {
        let rgb = img
            .data
            .chunks_exact(4)
            .flat_map(|p| [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])])
            .collect();
        let alpha = img.data.chunks_exact(4).map(|p| p[3]).collect();
        Self {
            width: img.width,
            height: img.height,
            rgb,
            alpha,
        }
    }

    /// Valeur finale d'un pixel (échelle 0..255, avant tramage et arrondi).
    fn pixel(&self, i: usize, gain: f32, post: &Post) -> [f32; 3] {
        let mut v = [self.rgb[3 * i], self.rgb[3 * i + 1], self.rgb[3 * i + 2]];
        if gain > 1.0 {
            for c in &mut v {
                let lin = srgb_to_linear((*c / 255.0).clamp(0.0, 1.0));
                *c = linear_to_srgb(lift(lin, gain)) * 255.0;
            }
        }
        if post.grain > 0.0 {
            let g = post.grain * gaussish(mix(post.seed ^ (i as u64).wrapping_mul(0x2545_F491_4F6C_DD1D)));
            for c in &mut v {
                *c += g;
            }
        }
        v
    }

    fn gain(post: &Post) -> f32 {
        2.0f32.powf(post.lift_ev.clamp(-8.0, 12.0))
    }

    /// Convertit en RGBA 8 bits.
    pub fn to_rgba8(&self, post: &Post) -> RgbaImage {
        let n = self.width as usize * self.height as usize;
        let gain = Self::gain(post);
        let mut data = vec![0u8; n * 4];
        data.par_chunks_mut(4096 * 4).enumerate().for_each(|(ci, chunk)| {
            for (k, px) in chunk.chunks_exact_mut(4).enumerate() {
                let i = ci * 4096 + k;
                let v = self.pixel(i, gain, post);
                for (c, o) in px[..3].iter_mut().enumerate() {
                    let dither = if post.dither {
                        let (a, b) = uniform2(mix(post.seed ^ 0xD17E ^ ((i as u64) << 2 | c as u64)));
                        a - b
                    } else {
                        0.0
                    };
                    *o = (v[c] + dither + 0.5).clamp(0.0, 255.0) as u8;
                }
                px[3] = self.alpha[i];
            }
        });
        RgbaImage {
            width: self.width,
            height: self.height,
            data,
        }
    }

    /// Convertit en RGB 16 bits entrelacé (sans alpha), pour enregistrer un PNG 16 bits
    /// qu'on pourra éclaircir ailleurs sans bandes.
    pub fn to_rgb16(&self, post: &Post) -> Vec<u16> {
        let n = self.width as usize * self.height as usize;
        let gain = Self::gain(post);
        let mut out = vec![0u16; n * 3];
        out.par_chunks_mut(4096 * 3).enumerate().for_each(|(ci, chunk)| {
            for (k, px) in chunk.chunks_exact_mut(3).enumerate() {
                let v = self.pixel(ci * 4096 + k, gain, post);
                for (o, c) in px.iter_mut().zip(v) {
                    *o = (c * (65535.0 / 255.0) + 0.5).clamp(0.0, 65535.0) as u16;
                }
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(v: f32, n: u32) -> FloatImage {
        FloatImage {
            width: n,
            height: n,
            rgb: vec![v; (n * n * 3) as usize],
            alpha: vec![255; (n * n) as usize],
        }
    }

    #[test]
    fn plain_conversion_rounds_and_clamps() {
        let mut f = flat(10.4, 4);
        f.rgb[0] = -5.0;
        f.rgb[1] = 300.0;
        let img = f.to_rgba8(&Post::default());
        assert_eq!(&img.data[..4], &[0, 255, 10, 255]);
        assert_eq!(img.pixel(1, 0), [10, 10, 10, 255]);
    }

    #[test]
    fn alpha_is_carried_through() {
        let mut f = flat(50.0, 2);
        f.alpha = vec![0, 64, 128, 255];
        let img = f.to_rgba8(&Post::default());
        assert_eq!(
            [
                img.pixel(0, 0)[3],
                img.pixel(1, 0)[3],
                img.pixel(0, 1)[3],
                img.pixel(1, 1)[3]
            ],
            [0, 64, 128, 255]
        );
    }

    #[test]
    fn lifting_doubles_linear_light_for_shadows() {
        // sRGB 30 → linéaire ≈ 0,0130 ; +1 EV → 0,0260 → sRGB ≈ 45.
        let img = flat(30.0, 4).to_rgba8(&Post {
            lift_ev: 1.0,
            ..Post::default()
        });
        let v = i32::from(img.pixel(0, 0)[0]);
        assert!((43..=47).contains(&v), "{v}");
    }

    #[test]
    fn lift_never_overflows_and_keeps_white() {
        let img = flat(255.0, 4).to_rgba8(&Post::lifted(3.0));
        assert!(img.data.chunks_exact(4).all(|p| p[0] >= 253 && p[3] == 255));
        let black = flat(0.0, 4).to_rgba8(&Post {
            lift_ev: 3.0,
            dither: false,
            ..Post::default()
        });
        assert!(black.data.chunks_exact(4).all(|p| p[0] == 0));
    }

    #[test]
    fn dithering_turns_banding_into_a_smooth_ramp_on_average() {
        // Un dégradé lent entre 20,0 et 21,0 : sans tramage, une seule marche ;
        // avec tramage, la moyenne locale suit la rampe.
        let n = 256u32;
        let mut f = flat(0.0, 1);
        f.width = n;
        f.height = 4;
        f.rgb = (0..n * 4).flat_map(|i| [20.0 + (i % n) as f32 / n as f32; 3]).collect();
        f.alpha = vec![255; (n * 4) as usize];
        let img = f.to_rgba8(&Post {
            dither: true,
            ..Post::default()
        });
        let mean_left: f32 = (0..64)
            .flat_map(|x| (0..4).map(move |y| (x, y)))
            .map(|(x, y)| f32::from(img.pixel(x, y)[0]))
            .sum::<f32>()
            / 256.0;
        let mean_right: f32 = (192..256)
            .flat_map(|x| (0..4).map(move |y| (x, y)))
            .map(|(x, y)| f32::from(img.pixel(x, y)[0]))
            .sum::<f32>()
            / 256.0;
        assert!(mean_right - mean_left > 0.35, "{mean_left} → {mean_right}");
    }

    #[test]
    fn grain_has_the_requested_strength_and_is_reproducible() {
        let post = Post {
            grain: 2.0,
            ..Post::default()
        };
        let f = flat(100.0, 64);
        let a = f.to_rgba8(&post);
        assert_eq!(a, f.to_rgba8(&post));
        let vals: Vec<f32> = a.data.chunks_exact(4).map(|p| f32::from(p[0])).collect();
        let m = vals.iter().sum::<f32>() / vals.len() as f32;
        let sd = (vals.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / vals.len() as f32).sqrt();
        assert!((1.7..2.4).contains(&sd), "écart-type {sd}");
        let other = f.to_rgba8(&Post { seed: 99, ..post });
        assert_ne!(a, other);
    }

    #[test]
    fn sixteen_bit_output_keeps_the_fraction() {
        let f = flat(10.5, 2);
        let v = f.to_rgb16(&Post::default());
        assert_eq!(v.len(), 12);
        assert_eq!(v[0], (10.5f32 * 257.0).round() as u16);
    }
}
