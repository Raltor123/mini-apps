//! Le moteur : enchaîne déblocage, luminance, chrominance.

use std::sync::atomic::{AtomicBool, Ordering};

use grain_core::RgbaImage;
use grain_core::quant::{STD_CHROMA, STD_LUMA, scaled_table};
use rayon::prelude::*;

use crate::chroma::{ChromaParams, bilateral};
use crate::deblock::requantize_average;
use crate::nlm::{NlmParams, nlm};
use crate::noise::estimate_sigma;
use crate::output::FloatImage;
use crate::plane::Plane;
use crate::{Error, Result};

/// Ce que l'on sait de la compression JPEG subie par l'image.
#[derive(Clone, Debug)]
pub struct JpegModel {
    pub luma: [u16; 64],
    pub chroma: [u16; 64],
    /// 2 si la chrominance a la moitié de la résolution (4:2:0), 1 sinon.
    pub chroma_factor: u8,
}

impl JpegModel {
    /// Modèle tiré des tables lues dans un fichier. Sans table de chrominance propre, la
    /// luminance sert de repli ; `chroma_subsampled` vaut vrai pour du 4:2:0.
    pub fn from_tables(luma: [u16; 64], chroma: Option<[u16; 64]>, chroma_subsampled: bool) -> Self {
        Self {
            luma,
            chroma: chroma.unwrap_or(luma),
            chroma_factor: if chroma_subsampled { 2 } else { 1 },
        }
    }

    /// Tables IJG standard à la qualité `quality`, en 4:2:0 : le cas d'une image dont on sait
    /// seulement « elle vient d'un JPEG à qualité 75 ».
    pub fn from_quality(quality: u32) -> Self {
        Self {
            luma: scaled_table(&STD_LUMA, quality),
            chroma: scaled_table(&STD_CHROMA, quality),
            chroma_factor: 2,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Params {
    /// Force du débruitage de luminance (0 = aucun, 1 = normal).
    pub strength: f32,
    /// Force du lissage de chrominance.
    pub chroma: f32,
    /// Part de la texture retirée que l'on remet (0 = lisse, 0,3 = naturel).
    pub detail: f32,
    /// Force du déblocage JPEG (sans effet sans `jpeg`).
    pub deblock: f32,
    /// Grilles décalées par axe pour le déblocage : 8 (64 grilles, le meilleur) ou 4 (16, plus rapide).
    pub deblock_shifts: usize,
    /// Écart-type du bruit en niveaux 8 bits ; `None` pour l'estimer.
    pub noise: Option<f32>,
    pub patch_radius: usize,
    pub search_radius: usize,
    pub jpeg: Option<JpegModel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Light,
    Balanced,
    Strong,
}

impl Params {
    pub fn preset(p: Preset) -> Self {
        // (force, chrominance, détail remis, rayon des patchs, rayon de recherche)
        let (strength, chroma, detail, patch_radius, search_radius) = match p {
            Preset::Light => (0.6, 0.7, 0.25, 2, 5),
            Preset::Balanced => (1.0, 1.0, 0.15, 3, 8),
            // Fenêtre large : c'est elle qui aplatit les plaques de basse fréquence que
            // le bruit laisse dans les zones presque noires (constaté sur les photos d'essai).
            Preset::Strong => (1.3, 1.4, 0.05, 3, 12),
        };
        Self {
            strength,
            chroma,
            detail,
            deblock: 1.0,
            deblock_shifts: 4,
            noise: None,
            patch_radius,
            search_radius,
            jpeg: None,
        }
    }
}

impl Default for Params {
    fn default() -> Self {
        Self::preset(Preset::Balanced)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Convert,
    Deblock,
    Luma,
    Chroma,
    Finish,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Convert => "Conversion",
            Stage::Deblock => "Déblocage JPEG",
            Stage::Luma => "Luminance",
            Stage::Chroma => "Chrominance",
            Stage::Finish => "Finalisation",
        }
    }
}

/// Rappels pour l'interface : progression par étape et annulation.
#[derive(Default)]
pub struct Hooks<'a> {
    pub on_stage: Option<&'a (dyn Fn(Stage) + Sync)>,
    pub cancel: Option<&'a AtomicBool>,
}

impl Hooks<'_> {
    fn enter(&self, s: Stage) -> Result<()> {
        if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Error::Cancelled);
        }
        if let Some(f) = self.on_stage {
            f(s);
        }
        Ok(())
    }
}

// Réglages internes issus de la calibration sur paires synthétiques (voir README).
const NLM_H_FACTOR: f32 = 1.0;
const NLM_SIGMA_FACTOR: f32 = 1.0;
const MIN_SIGMA: f32 = 0.8;
const CHROMA_RADIUS: usize = 5;

#[inline]
fn rgb_to_ycc(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    (
        0.299 * r + 0.587 * g + 0.114 * b,
        -0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0,
        0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0,
    )
}

#[inline]
fn ycc_to_rgb(y: f32, cb: f32, cr: f32) -> [f32; 3] {
    let (cb, cr) = (cb - 128.0, cr - 128.0);
    [y + 1.402 * cr, y - 0.344_136 * cb - 0.714_136 * cr, y + 1.772 * cb]
}

/// Débruite `img` et rend le résultat en virgule flottante.
pub fn denoise(img: &RgbaImage, params: &Params, hooks: &Hooks<'_>) -> Result<FloatImage> {
    let (w, h) = (img.width as usize, img.height as usize);

    hooks.enter(Stage::Convert)?;
    let (mut y, mut cb, mut cr) = (Plane::new(w, h), Plane::new(w, h), Plane::new(w, h));
    y.data
        .par_chunks_mut(w)
        .zip(cb.data.par_chunks_mut(w))
        .zip(cr.data.par_chunks_mut(w))
        .enumerate()
        .for_each(|(row, ((yr, cbr), crr))| {
            let src = &img.data[row * w * 4..(row + 1) * w * 4];
            for (x, px) in src.chunks_exact(4).enumerate() {
                let (a, b, c) = rgb_to_ycc(f32::from(px[0]), f32::from(px[1]), f32::from(px[2]));
                yr[x] = a;
                cbr[x] = b;
                crr[x] = c;
            }
        });
    let factor = params
        .jpeg
        .as_ref()
        .map_or(2, |j| usize::from(j.chroma_factor.clamp(1, 2)));
    let (mut cbn, mut crn) = if factor == 2 {
        (cb.downsample2(), cr.downsample2())
    } else {
        (cb, cr)
    };

    hooks.enter(Stage::Deblock)?;
    if let (Some(j), true) = (&params.jpeg, params.deblock > 0.0) {
        y = requantize_average(&y, &j.luma, params.deblock_shifts, params.deblock);
        cbn = requantize_average(&cbn, &j.chroma, params.deblock_shifts, params.deblock);
        crn = requantize_average(&crn, &j.chroma, params.deblock_shifts, params.deblock);
    }

    hooks.enter(Stage::Luma)?;
    let sigma = params.noise.unwrap_or_else(|| estimate_sigma(&y)).max(MIN_SIGMA);
    let y_deblocked = y;
    let y_clean = if params.strength > 0.0 {
        let p = NlmParams {
            h: params.strength * NLM_H_FACTOR * sigma,
            sigma: sigma * NLM_SIGMA_FACTOR,
            patch_radius: params.patch_radius.max(1),
            search_radius: params.search_radius.max(1),
        };
        let mut out = nlm(&y_deblocked, &p, hooks.cancel);
        let d = params.detail.clamp(0.0, 1.0);
        if d > 0.0 {
            for (o, &i) in out.data.iter_mut().zip(&y_deblocked.data) {
                *o += d * (i - *o);
            }
        }
        out
    } else {
        y_deblocked
    };

    hooks.enter(Stage::Chroma)?;
    if params.chroma > 0.0 {
        let guide = if factor == 2 {
            y_clean.downsample2()
        } else {
            y_clean.clone()
        };
        let c = params.chroma;
        let p = ChromaParams {
            radius: CHROMA_RADIUS,
            sigma_s: 3.0 * c.clamp(0.5, 2.0),
            sigma_y: 10.0 + 4.0 * sigma,
            sigma_c: 4.0 + 3.0 * sigma * c,
        };
        (cbn, crn) = bilateral(&cbn, &crn, &guide, &p, hooks.cancel);
    }

    hooks.enter(Stage::Finish)?;
    let (cbf, crf) = if factor == 2 {
        (cbn.upsample2(w, h), crn.upsample2(w, h))
    } else {
        (cbn, crn)
    };
    let mut rgb = vec![0.0f32; w * h * 3];
    rgb.par_chunks_mut(w * 3).enumerate().for_each(|(row, out)| {
        for x in 0..w {
            let i = row * w + x;
            let v = ycc_to_rgb(y_clean.data[i], cbf.data[i], crf.data[i]);
            out[3 * x..3 * x + 3].copy_from_slice(&v);
        }
    });
    if hooks.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(Error::Cancelled);
    }
    let alpha = img.data.chunks_exact(4).map(|p| p[3]).collect();
    Ok(FloatImage {
        width: img.width,
        height: img.height,
        rgb,
        alpha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::{gaussish, mix};
    use crate::output::Post;

    /// Image synthétique : dégradés, formes nettes et texture fine.
    fn scene(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                let mut v = 60.0 + 80.0 * fx + 30.0 * fy;
                if ((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt() < 0.2 {
                    v += 60.0;
                }
                if (x / 16 + y / 16) % 2 == 0 && fx > 0.7 {
                    v -= 40.0;
                }
                let r = (v + 10.0 * (fx - 0.5)).clamp(0.0, 255.0) as u8;
                let g = v.clamp(0.0, 255.0) as u8;
                let b = (v - 10.0 * (fy - 0.5)).clamp(0.0, 255.0) as u8;
                img.set_pixel(x, y, [r, g, b, 255]);
            }
        }
        img
    }

    fn add_noise(img: &RgbaImage, sigma: f32, chroma_sigma: f32) -> RgbaImage {
        let mut out = img.clone();
        for (i, px) in out.data.chunks_exact_mut(4).enumerate() {
            let l = sigma * gaussish(mix(i as u64 ^ 0xAB));
            let c1 = chroma_sigma * gaussish(mix(i as u64 ^ 0xCD));
            let c2 = chroma_sigma * gaussish(mix(i as u64 ^ 0xEF));
            px[0] = (f32::from(px[0]) + l + c1).round().clamp(0.0, 255.0) as u8;
            px[1] = (f32::from(px[1]) + l - c1 - c2).round().clamp(0.0, 255.0) as u8;
            px[2] = (f32::from(px[2]) + l + c2).round().clamp(0.0, 255.0) as u8;
        }
        out
    }

    fn rmse(a: &RgbaImage, b: &RgbaImage) -> f32 {
        let s: f32 = a
            .data
            .chunks_exact(4)
            .zip(b.data.chunks_exact(4))
            .map(|(p, q)| (0..3).map(|c| (f32::from(p[c]) - f32::from(q[c])).powi(2)).sum::<f32>())
            .sum();
        (s / (a.data.len() / 4 * 3) as f32).sqrt()
    }

    #[test]
    fn zero_strength_is_close_to_identity() {
        let img = scene(40, 30);
        let p = Params {
            strength: 0.0,
            chroma: 0.0,
            jpeg: None,
            ..Params::default()
        };
        let out = denoise(&img, &p, &Hooks::default()).unwrap().to_rgba8(&Post::default());
        assert!(rmse(&img, &out) < 0.6, "{}", rmse(&img, &out));
    }

    #[test]
    fn reduces_the_error_on_a_noisy_scene() {
        let clean = scene(96, 80);
        let noisy = add_noise(&clean, 4.0, 3.0);
        let out = denoise(&noisy, &Params::default(), &Hooks::default())
            .unwrap()
            .to_rgba8(&Post::default());
        let (before, after) = (rmse(&noisy, &clean), rmse(&out, &clean));
        assert!(after < before * 0.7, "{before} → {after}");
    }

    #[test]
    fn stronger_presets_remove_more_noise() {
        let clean = scene(96, 80);
        let noisy = add_noise(&clean, 5.0, 3.0);
        let run = |p| {
            denoise(&noisy, &Params::preset(p), &Hooks::default())
                .unwrap()
                .to_rgba8(&Post::default())
        };
        let (l, s) = (rmse(&run(Preset::Light), &clean), rmse(&run(Preset::Strong), &clean));
        assert!(s < l, "léger {l}, fort {s}");
    }

    #[test]
    fn works_with_jpeg_model_and_odd_sizes() {
        let img = add_noise(&scene(37, 21), 3.0, 2.0);
        let p = Params {
            jpeg: Some(JpegModel::from_quality(75)),
            ..Params::default()
        };
        let out = denoise(&img, &p, &Hooks::default()).unwrap();
        assert_eq!((out.width, out.height), (37, 21));
        assert!(out.rgb.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn alpha_survives() {
        let mut img = scene(16, 16);
        img.set_pixel(3, 3, [10, 10, 10, 77]);
        let out = denoise(&img, &Params::default(), &Hooks::default())
            .unwrap()
            .to_rgba8(&Post::default());
        assert_eq!(out.pixel(3, 3)[3], 77);
    }

    #[test]
    fn cancellation_returns_an_error() {
        let flag = AtomicBool::new(true);
        let hooks = Hooks {
            on_stage: None,
            cancel: Some(&flag),
        };
        assert_eq!(
            denoise(&scene(16, 16), &Params::default(), &hooks).unwrap_err(),
            Error::Cancelled
        );
    }

    #[test]
    fn reports_every_stage_in_order() {
        use std::sync::Mutex;
        let seen = Mutex::new(Vec::new());
        let cb = |s: Stage| seen.lock().unwrap().push(s);
        let hooks = Hooks {
            on_stage: Some(&cb),
            cancel: None,
        };
        denoise(&scene(16, 16), &Params::default(), &hooks).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                Stage::Convert,
                Stage::Deblock,
                Stage::Luma,
                Stage::Chroma,
                Stage::Finish
            ]
        );
    }

    #[test]
    fn colour_conversion_round_trips() {
        for &(r, g, b) in &[
            (0.0, 0.0, 0.0),
            (255.0, 255.0, 255.0),
            (12.0, 200.0, 90.0),
            (255.0, 0.0, 0.0),
        ] {
            let (y, cb, cr) = rgb_to_ycc(r, g, b);
            let back = ycc_to_rgb(y, cb, cr);
            assert!((back[0] - r).abs() < 0.01 && (back[1] - g).abs() < 0.01 && (back[2] - b).abs() < 0.01);
        }
    }
}
