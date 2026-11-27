//! Débruiteurs à réseau de neurones (ONNX Runtime, sur le processeur ou le GPU via Vulkan).
//!
//! La crate découpe l'image en tuiles, les passe dans un réseau ONNX et recolle le résultat
//! (voir [`tiling`]), avec un relevé d'exposition réversible avant et après le réseau pour les
//! photos très sombres ([`exposure`]). ONNX Runtime est chargé à l'exécution (`libonnxruntime.so`,
//! paquet `onnxruntime` sous Arch) : Grain démarre et fonctionne sans lui, seuls les débruiteurs
//! à réseau signalent son absence.

pub mod exposure;
pub mod models;
pub mod runtime;
pub mod tiling;

use grain_core::{tr, trf};

pub use models::{MODELS, ModelRef, ModelSpec};
pub use runtime::{Backend, Device};

#[derive(Debug)]
pub enum Error {
    Cancelled,
    /// ONNX Runtime absent, trop ancien ou en échec.
    Runtime(String),
    Model(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Cancelled => f.write_str(tr!("operation cancelled", "opération annulée")),
            Error::Runtime(m) | Error::Model(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use grain_core::RgbaImage;
use grain_denoise::FloatImage;

use crate::runtime::OnnxModel;
use crate::tiling::TileModel;

/// Relevé d'exposition appliqué avant le réseau (et défait après).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreLift {
    /// Aucun : le réseau voit l'image telle quelle.
    Off,
    /// Nombre fixe de diaphragmes.
    Ev(f32),
    /// Choisi d'après la médiane de l'image, plafonné à [`AUTO_MAX_EV`].
    Auto,
}

/// Luminance sRGB visée pour la médiane quand le relevé est automatique.
pub const AUTO_TARGET: f32 = 0.25;
/// Plafond du relevé automatique, en diaphragmes.
pub const AUTO_MAX_EV: f32 = 4.0;

#[derive(Clone, Debug)]
pub struct NnParams {
    pub model: ModelRef,
    /// Côté de tuile ; ignoré si le graphe en impose un.
    pub tile: usize,
    /// Recouvrement des tuiles, en pixels.
    pub overlap: usize,
    pub pre_lift: PreLift,
    /// 0 = image d'origine, 1 = sortie du réseau, entre les deux : mélange.
    pub strength: f32,
    /// Fils de calcul sur le processeur (sans effet sur le GPU).
    pub threads: Option<usize>,
    /// Où faire tourner le réseau.
    pub device: Device,
    /// Passe classique avant le réseau (déblocage JPEG + lissage doux). Elle donne au réseau une
    /// entrée sans marches de quantification, qu'il a tendance à prendre pour du détail dans
    /// les noirs profonds ; `strength` mélange alors entre cette entrée et la sortie du réseau.
    pub pre_pass: Option<grain_denoise::Params>,
}

impl Default for NnParams {
    fn default() -> Self {
        Self {
            model: ModelRef::Known("scunet-real"),
            tile: 512,
            overlap: 32,
            pre_lift: PreLift::Auto,
            strength: 1.0,
            threads: None,
            device: Device::Auto,
            pre_pass: None,
        }
    }
}

/// Rappel « sur quoi tourne le modèle » : le périphérique, et la raison du repli sur le processeur.
pub type BackendHook<'a> = dyn Fn(&Backend, Option<&str>) + Sync + 'a;

/// Rappels pour l'interface.
#[derive(Default)]
pub struct NnHooks<'a> {
    /// `(tuiles faites, tuiles au total)` ; `(0, total)` avant la première.
    pub progress: Option<&'a (dyn Fn(usize, usize) + Sync)>,
    pub cancel: Option<&'a AtomicBool>,
    /// Appelé une fois, quand le modèle est chargé : sur quoi il tourne, et pourquoi pas sur le
    /// GPU si `Device::Auto` a dû se rabattre sur le processeur.
    pub on_backend: Option<&'a BackendHook<'a>>,
}

/// Dernier modèle chargé : (fichier, fils de calcul, périphérique demandé, session).
type Loaded = (PathBuf, Option<usize>, Device, Arc<OnnxModel>);

fn load_cache() -> &'static Mutex<Option<Loaded>> {
    static CACHE: Mutex<Option<Loaded>> = Mutex::new(None);
    &CACHE
}

/// Résout un [`ModelRef`] en fichier.
pub fn resolve(model: &ModelRef) -> Result<PathBuf> {
    match model {
        ModelRef::File(p) => Ok(p.clone()),
        ModelRef::Known(id) => {
            let spec =
                models::spec(id).ok_or_else(|| Error::Model(trf!("unknown model: {id}", "modèle inconnu : {id}")))?;
            models::installed_path(spec).ok_or_else(|| {
                Error::Model(trf!(
                    "model “{id}” is not installed (expected: {}). Prepare it with \
                     `grain models install {id}`.",
                    "le modèle « {id} » n'est pas installé (attendu : {}). Préparez-le avec \
                     `grain models install {id}`.",
                    models::models_dir().join(spec.file).display()
                ))
            })
        }
    }
}

/// Charge le modèle (le dernier chargé reste en mémoire : relancer est alors instantané).
pub fn load_model(model: &ModelRef, threads: Option<usize>, device: Device) -> Result<Arc<OnnxModel>> {
    let path = resolve(model)?;
    let mut cache = load_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((p, t, d, m)) = cache.as_ref()
        && *p == path
        && *t == threads
        && *d == device
    {
        return Ok(Arc::clone(m));
    }
    let m = Arc::new(OnnxModel::load(&path, threads, device)?);
    *cache = Some((path, threads, device, Arc::clone(&m)));
    Ok(m)
}

fn from_classic(e: grain_denoise::Error) -> Error {
    match e {
        grain_denoise::Error::Cancelled => Error::Cancelled,
        other => Error::Model(other.to_string()),
    }
}

/// Débruite `img` avec un réseau ONNX.
pub fn denoise(img: &RgbaImage, params: &NnParams, hooks: &NnHooks<'_>) -> Result<FloatImage> {
    let model = load_model(&params.model, params.threads, params.device)?;
    if let Some(f) = hooks.on_backend {
        f(model.backend(), model.fallback_reason());
    }
    let tile = model.static_tile().unwrap_or(params.tile);
    let src = match &params.pre_pass {
        Some(p) => {
            let h = grain_denoise::Hooks { on_stage: None, cancel: hooks.cancel };
            grain_denoise::denoise(img, p, &h).map_err(from_classic)?
        }
        None => FloatImage::from_rgba8(img),
    };
    denoise_float(&*model, tile, &src, params, hooks)
}

/// Comme [`denoise`] avec un [`TileModel`] quelconque et sans passe classique (les tests s'en servent).
pub fn denoise_with(
    model: &dyn TileModel,
    tile: usize,
    img: &RgbaImage,
    params: &NnParams,
    hooks: &NnHooks<'_>,
) -> Result<FloatImage> {
    denoise_float(model, tile, &FloatImage::from_rgba8(img), params, hooks)
}

/// Cœur de la chaîne : relevé, réseau par tuiles, relevé inverse, mélange.
pub fn denoise_float(
    model: &dyn TileModel,
    tile: usize,
    src: &FloatImage,
    params: &NnParams,
    hooks: &NnHooks<'_>,
) -> Result<FloatImage> {
    if tile <= params.overlap || !tile.is_multiple_of(8) {
        return Err(Error::Model(trf!(
            "invalid {tile} px tile (must be a multiple of 8, larger than the {} px overlap)",
            "tuile de {tile} px invalide (multiple de 8, plus grande que le recouvrement de {} px)",
            params.overlap
        )));
    }
    let (w, h) = (src.width as usize, src.height as usize);
    let original: Vec<f32> = src.rgb.iter().map(|v| (v / 255.0).clamp(0.0, 1.0)).collect();

    let gain = match params.pre_lift {
        PreLift::Off => 1.0,
        PreLift::Ev(ev) => exposure::gain_from_ev(ev),
        PreLift::Auto => exposure::auto_gain(&original, AUTO_TARGET, AUTO_MAX_EV),
    };
    let mut lifted = original.clone();
    exposure::apply(&mut lifted, gain);

    let none = |_: usize, _: usize| {};
    let progress: &dyn Fn(usize, usize) = match hooks.progress {
        Some(f) => f,
        None => &none,
    };
    let total = tiling::starts(w, tile, params.overlap).len() * tiling::starts(h, tile, params.overlap).len();
    progress(0, total);
    let tiling = tiling::Tiling { tile, overlap: params.overlap, progress, cancel: hooks.cancel };
    let mut out = tiling::run_tiled(&lifted, w, h, model, &tiling)?;
    if hooks.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(Error::Cancelled);
    }
    exposure::invert(&mut out, gain);

    let s = params.strength.clamp(0.0, 1.0);
    let rgb = out.iter().zip(&original).map(|(&n, &o)| 255.0 * (o + s * (n.clamp(0.0, 1.0) - o))).collect();
    Ok(FloatImage { width: src.width, height: src.height, rgb, alpha: src.alpha.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Identity;
    impl TileModel for Identity {
        fn infer(&self, chw: &[f32], _t: usize) -> Result<Vec<f32>> {
            Ok(chw.to_vec())
        }
    }

    /// Modèle qui rabote tout à une valeur fixe, pour mesurer l'effet du mélange.
    struct Flatten(f32);
    impl TileModel for Flatten {
        fn infer(&self, chw: &[f32], _t: usize) -> Result<Vec<f32>> {
            Ok(vec![self.0; chw.len()])
        }
    }

    fn photo(w: u32, h: u32, level: u8) -> RgbaImage {
        let mut img = RgbaImage::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                let v = level.saturating_add(((x * 7 + y * 13) % 5) as u8);
                img.set_pixel(x, y, [v, v.saturating_add(1), v, 200]);
            }
        }
        img
    }

    fn max_diff(a: &RgbaImage, f: &FloatImage) -> f32 {
        a.data
            .chunks_exact(4)
            .zip(f.rgb.chunks_exact(3))
            .flat_map(|(p, q)| (0..3).map(move |c| (f32::from(p[c]) - q[c]).abs()))
            .fold(0.0, f32::max)
    }

    #[test]
    fn identity_network_with_any_pre_lift_gives_back_the_image() {
        let img = photo(70, 50, 3);
        for lift in [PreLift::Off, PreLift::Ev(3.0), PreLift::Auto] {
            let p = NnParams { pre_lift: lift, ..NnParams::default() };
            let out = denoise_with(&Identity, 64, &img, &p, &NnHooks::default()).unwrap();
            // Le relevé passe par 8 bits flottants sRGB : l'aller-retour doit rester sous 0,1 niveau.
            assert!(max_diff(&img, &out) < 0.1, "{lift:?}: {}", max_diff(&img, &out));
            assert_eq!(out.alpha[0], 200);
            assert_eq!((out.width, out.height), (70, 50));
        }
    }

    #[test]
    fn strength_blends_between_input_and_network_output() {
        let img = photo(40, 40, 100);
        let net = Flatten(0.0);
        let at = |s: f32| {
            let p = NnParams { pre_lift: PreLift::Off, strength: s, ..NnParams::default() };
            denoise_with(&net, 64, &img, &p, &NnHooks::default()).unwrap()
        };
        let (zero, half, full) = (at(0.0), at(0.5), at(1.0));
        assert!(max_diff(&img, &zero) < 1e-3, "force 0 = image d'origine");
        assert!(full.rgb.iter().all(|&v| v.abs() < 1e-3), "force 1 = sortie du réseau");
        let i = 100;
        assert!((half.rgb[i] - zero.rgb[i] / 2.0).abs() < 1e-2, "force 0,5 = moitié");
    }

    #[test]
    fn invalid_tile_and_cancel_are_reported() {
        let img = photo(20, 20, 50);
        let p = NnParams { overlap: 64, ..NnParams::default() };
        assert!(matches!(denoise_with(&Identity, 64, &img, &p, &NnHooks::default()), Err(Error::Model(_))));
        let stop = AtomicBool::new(true);
        let hooks = NnHooks { cancel: Some(&stop), ..NnHooks::default() };
        assert!(matches!(denoise_with(&Identity, 64, &img, &NnParams::default(), &hooks), Err(Error::Cancelled)));
    }

    #[test]
    fn missing_model_explains_how_to_install_it() {
        let p = NnParams { model: ModelRef::Known("scunet-real"), ..NnParams::default() };
        // Dossier des modèles vide : sans toucher à l'environnement global, on ne teste que le message.
        if models::installed_path(models::spec("scunet-real").unwrap()).is_none() {
            let e = resolve(&p.model).unwrap_err().to_string();
            assert!(e.contains("grain models install scunet-real"), "{e}");
        }
        assert!(resolve(&ModelRef::Known("inexistant")).is_err());
    }
}
