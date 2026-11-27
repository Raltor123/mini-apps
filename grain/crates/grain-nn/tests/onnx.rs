//! Essais avec le vrai ONNX Runtime et de minuscules modèles (flou 3×3) rangés dans `tests/data`.
//! Ils sont ignorés (avec un message) quand `libonnxruntime.so` n'est pas installé.

use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

use grain_core::RgbaImage;
use grain_nn::runtime::{OnnxModel, init_runtime};
use grain_nn::tiling::TileModel;
use grain_nn::{Backend, Device, ModelRef, NnHooks, NnParams, PreLift};

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}

fn runtime_or_skip() -> bool {
    match init_runtime() {
        Ok((p, v)) => {
            eprintln!("ONNX Runtime {v} ({})", p.display());
            true
        }
        Err(e) => {
            eprintln!("essai ignoré : {e}");
            false
        }
    }
}

/// Flou 3×3 de référence, bords à zéro, sur une tuile CHW.
fn blur_reference(chw: &[f32], t: usize) -> Vec<f32> {
    let mut out = vec![0.0; chw.len()];
    for c in 0..3 {
        for y in 0..t {
            for x in 0..t {
                let mut s = 0.0;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (yy, xx) = (y as i32 + dy, x as i32 + dx);
                        if (0..t as i32).contains(&yy) && (0..t as i32).contains(&xx) {
                            s += chw[c * t * t + yy as usize * t + xx as usize];
                        }
                    }
                }
                out[c * t * t + y * t + x] = s / 9.0;
            }
        }
    }
    out
}

fn test_tile(t: usize) -> Vec<f32> {
    (0..3 * t * t)
        .map(|i| (((i * 2654435761usize) >> 9) % 997) as f32 / 997.0)
        .collect()
}

#[test]
fn onnx_runtime_runs_a_real_graph_with_the_right_layout() {
    if !runtime_or_skip() {
        return;
    }
    let m = OnnxModel::load(&data("blur3_t64.onnx"), None, Device::Cpu).unwrap();
    assert_eq!(m.static_tile(), Some(64));
    let input = test_tile(64);
    let got = m.infer(&input, 64).unwrap();
    let want = blur_reference(&input, 64);
    let worst = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(worst < 1e-5, "{worst}");
}

#[test]
fn a_graph_with_free_axes_reports_no_fixed_tile_and_accepts_any_size() {
    if !runtime_or_skip() {
        return;
    }
    let m = OnnxModel::load(&data("blur3_dyn.onnx"), None, Device::Cpu).unwrap();
    assert_eq!(m.static_tile(), None);
    let input = test_tile(40);
    let got = m.infer(&input, 40).unwrap();
    let want = blur_reference(&input, 40);
    assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-5));
}

#[test]
fn whole_pipeline_on_a_single_tile_equals_the_reference_blur() {
    if !runtime_or_skip() {
        return;
    }
    let mut img = RgbaImage::new(64, 64).unwrap();
    for y in 0..64u32 {
        for x in 0..64u32 {
            img.set_pixel(x, y, [(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 3) as u8, 255]);
        }
    }
    let p = NnParams {
        model: ModelRef::File(data("blur3_t64.onnx")),
        pre_lift: PreLift::Off,
        ..NnParams::default()
    };
    let done = AtomicUsize::new(0);
    let progress = |d: usize, _t: usize| done.store(d, std::sync::atomic::Ordering::Relaxed);
    let hooks = NnHooks {
        progress: Some(&progress),
        ..NnHooks::default()
    };
    let out = grain_nn::denoise(&img, &p, &hooks).unwrap();
    assert_eq!(done.load(std::sync::atomic::Ordering::Relaxed), 1);

    // Référence : mêmes calculs que le modèle, en 0..1 puis ×255.
    let mut chw = vec![0.0f32; 3 * 64 * 64];
    for (i, px) in img.data.chunks_exact(4).enumerate() {
        for c in 0..3 {
            chw[c * 4096 + i] = f32::from(px[c]) / 255.0;
        }
    }
    let want = blur_reference(&chw, 64);
    let mut worst = 0.0f32;
    for i in 0..4096 {
        for c in 0..3 {
            worst = worst.max((out.rgb[i * 3 + c] - 255.0 * want[c * 4096 + i]).abs());
        }
    }
    assert!(worst < 0.01, "écart {worst} sur 255");
}

#[test]
fn multi_tile_run_stays_close_to_the_global_blur() {
    if !runtime_or_skip() {
        return;
    }
    // Image lisse : le flou ne change presque rien, donc les coutures éventuelles se verraient.
    let (w, h) = (150u32, 100u32);
    let mut img = RgbaImage::new(w, h).unwrap();
    for y in 0..h {
        for x in 0..w {
            img.set_pixel(x, y, [(60 + x / 3) as u8, (60 + y) as u8, 120, 255]);
        }
    }
    let p = NnParams {
        model: ModelRef::File(data("blur3_t64.onnx")),
        pre_lift: PreLift::Off,
        overlap: 16,
        ..NnParams::default()
    };
    let out = grain_nn::denoise(&img, &p, &NnHooks::default()).unwrap();
    // On ignore le cadre d'un pixel de l'image : le flou y voit des zéros hors image, ce qui
    // l'assombrit légitimement ; ce qu'on cherche ici, ce sont les coutures *entre* tuiles.
    let mut worst = 0.0f32;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = (y * w + x) as usize;
            for c in 0..3 {
                worst = worst.max((f32::from(img.data[i * 4 + c]) - out.rgb[i * 3 + c]).abs());
            }
        }
    }
    // Les bords de tuile (zéro hors tuile) sont assombris au plus d'un pixel, puis fondus.
    assert!(worst < 12.0, "couture visible : {worst} sur 255");
}

#[test]
fn errors_name_the_problem() {
    if !runtime_or_skip() {
        return;
    }
    let e = OnnxModel::load(&data("absent.onnx"), None, Device::Cpu)
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("introuvable"), "{e}");
    let bad = std::env::temp_dir().join("grain_not_a_model.onnx");
    std::fs::write(&bad, b"ceci n'est pas un modele").unwrap();
    assert!(OnnxModel::load(&bad, None, Device::Cpu).is_err());
}

#[test]
fn the_device_choice_is_honoured_or_explained() {
    if !runtime_or_skip() {
        return;
    }
    let path = data("blur3_t64.onnx");
    let cpu = OnnxModel::load(&path, None, Device::Cpu).unwrap();
    assert_eq!(*cpu.backend(), Backend::Cpu);
    assert!(cpu.fallback_reason().is_none());

    match grain_nn::runtime::gpu_check() {
        // Pas de GPU utilisable ici (cas du serveur d'intégration) : « auto » se rabat sur le
        // processeur en disant pourquoi, « gpu » refuse en le disant aussi.
        Err(why) => {
            let auto = OnnxModel::load(&path, None, Device::Auto).unwrap();
            assert_eq!(*auto.backend(), Backend::Cpu);
            assert!(auto.fallback_reason().is_some_and(|r| !r.is_empty()), "{why}");
            let e = OnnxModel::load(&path, None, Device::Gpu).err().unwrap().to_string();
            assert!(e.contains("GPU indisponible"), "{e}");
        }
        // Sur une machine avec le plugin et une carte, le même modèle doit donner le même résultat.
        Ok(()) => {
            let gpu = OnnxModel::load(&path, None, Device::Gpu).unwrap();
            assert_eq!(*gpu.backend(), Backend::Gpu);
            let chw: Vec<f32> = (0..3 * 64 * 64).map(|i| ((i * 37) % 255) as f32 / 255.0).collect();
            let (a, b) = (cpu.infer(&chw, 64).unwrap(), gpu.infer(&chw, 64).unwrap());
            let worst = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-3, "écart GPU/CPU : {worst}");
        }
    }
}
