//! Les opérations de Grain en ligne de commande (`grain <commande>`).
//!
//! Sert aussi de banc d'essai pour le moteur de débruitage (`grain denoise`, `grain lift`)
//! et de test de bout en bout du cœur et des entrées / sorties.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use grain_core::{Document, Rect, RgbaImage};
use grain_denoise::{FloatImage, Hooks, JpegModel, Params, Post, Preset, Stage};
use grain_io::{LoadedImage, SaveOptions, clipboard::Backend, jpeg::JpegInfo};

#[derive(Parser)]
#[command(
    name = "grain",
    version,
    about = "Retouche d'image : recadrer, redimensionner, débruiter",
    after_help = "Sans commande, `grain [FICHIER]` ouvre la fenêtre."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

// Les arguments ne sont analysés qu'une fois par exécution : inutile d'allouer pour équilibrer les variantes.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Cmd {
    /// Affiche les dimensions, le profil, la compression JPEG et la répartition des tons.
    Info { file: PathBuf },
    /// Crée une image X × Y unie.
    New {
        width: u32,
        height: u32,
        /// Couleur « #rrggbb », « #rrggbbaa » ou « transparent ».
        #[arg(long, default_value = "#ffffff")]
        bg: String,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Recadre sur le rectangle X Y L H (pixels).
    Crop {
        file: PathBuf,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Redimensionne (Lanczos3, en lumière linéaire).
    Resize {
        file: PathBuf,
        width: u32,
        height: u32,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Débruite une photo : moteur classique (luminance, chrominance, déblocage JPEG) ou réseau de neurones.
    Denoise(DenoiseArgs),
    /// Liste les modèles de réseaux de neurones, ou prépare l'un d'eux (`grain models install scunet-real`).
    Models {
        #[command(subcommand)]
        action: Option<ModelsCmd>,
    },
    /// Calcul des réseaux sur la carte graphique (Vulkan) : état, ou installation avec `grain gpu install`.
    Gpu {
        #[command(subcommand)]
        action: Option<GpuCmd>,
    },
    /// Éclaircit sans débruiter (pour comparer) : relevé en lumière linéaire, avec tramage.
    Lift {
        file: PathBuf,
        /// Relevé en diaphragmes (EV).
        #[arg(long)]
        ev: f32,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Enregistre l'image du presse-papiers.
    Paste {
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Place une image dans le presse-papiers.
    Copy { file: PathBuf },
}

#[derive(Subcommand)]
enum GpuCmd {
    /// Télécharge ONNX Runtime et son plugin WebGPU (par pip, sans venv ni droits root) dans le dossier de Grain.
    Install,
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// Télécharge les poids officiels et les exporte en ONNX (demande Python avec torch, onnx, timm, einops).
    Install {
        /// Identifiant (voir `grain models`).
        id: String,
        /// Taille de tuile du graphe exporté (multiple de 64).
        #[arg(long, default_value_t = 512)]
        tile: usize,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum PresetArg {
    Light,
    Balanced,
    Strong,
}

#[derive(Args)]
struct DenoiseArgs {
    file: PathBuf,
    #[arg(short, long)]
    out: PathBuf,
    /// « classic » (défaut), un modèle connu (« scunet-real », voir `grain models`) ou un fichier .onnx.
    #[arg(long, default_value = "classic")]
    engine: String,
    /// Réseau : côté des tuiles (ignoré si le modèle impose le sien).
    #[arg(long, default_value_t = 512)]
    tile: usize,
    /// Réseau : recouvrement des tuiles, en pixels.
    #[arg(long, default_value_t = 32)]
    overlap: usize,
    /// Réseau : relevé d'exposition avant le réseau (défait après) : « auto », « off » ou un nombre de diaphragmes.
    #[arg(long, default_value = "auto")]
    pre_lift: String,
    /// Réseau : 0 = image d'origine, 1 = sortie du réseau ; entre les deux, mélange.
    #[arg(long, default_value_t = 1.0)]
    blend: f32,
    /// Réseau : où calculer, « auto » (GPU Vulkan si possible, sinon processeur), « cpu » ou « gpu » (voir `grain gpu`).
    #[arg(long, default_value = "auto")]
    device: String,
    /// Réseau : nombre de fils de calcul sur le processeur (défaut : choix d'ONNX Runtime).
    #[arg(long)]
    threads: Option<usize>,
    /// Réseau : passe classique avant le réseau (« none », « deblock », « light », « balanced », « strong »).
    /// « deblock » (défaut) ne fait que retirer les blocs JPEG, que le réseau prendrait pour du détail ;
    /// les autres valeurs débruitent aussi, et le réseau n'a alors presque plus rien à faire.
    #[arg(long, default_value = "deblock")]
    pre_pass: String,
    #[arg(long, value_enum, default_value = "balanced")]
    preset: PresetArg,
    /// Force de la luminance (remplace le préréglage).
    #[arg(long)]
    strength: Option<f32>,
    /// Force de la chrominance.
    #[arg(long)]
    chroma: Option<f32>,
    /// Part de texture remise (0 à 1).
    #[arg(long)]
    detail: Option<f32>,
    /// Force du déblocage JPEG (0 pour le couper).
    #[arg(long)]
    deblock: Option<f32>,
    /// Grilles décalées par axe pour le déblocage (4 = rapide, 8 = meilleur).
    #[arg(long)]
    shifts: Option<usize>,
    /// Rayon de la fenêtre de recherche NLM (selon le préréglage : 5, 8 ou 12 ; plus grand = plus lent, lisse davantage les plaques).
    #[arg(long)]
    search: Option<usize>,
    /// Rayon des patchs NLM (selon le préréglage : 2 ou 3).
    #[arg(long)]
    patch: Option<usize>,
    /// Niveau de bruit connu, en niveaux 8 bits (sinon estimé).
    #[arg(long)]
    noise: Option<f32>,
    /// Suppose une compression JPEG de ce facteur de qualité (pour un PNG tiré d'un JPEG).
    #[arg(long)]
    assume_qf: Option<u32>,
    /// Ignore les tables JPEG du fichier.
    #[arg(long)]
    no_jpeg_model: bool,
    /// Éclaircit de ce nombre de diaphragmes après débruitage.
    #[arg(long, default_value_t = 0.0)]
    lift: f32,
    /// Grain synthétique ajouté en fin de chaîne (niveaux 8 bits d'écart-type).
    #[arg(long, default_value_t = 0.0)]
    grain: f32,
    /// Écrit un PNG 16 bits : on pourra l'éclaircir ailleurs sans bandes.
    #[arg(long)]
    sixteen_bit: bool,
}

fn parse_color(s: &str) -> Result<[u8; 4]> {
    if s.eq_ignore_ascii_case("transparent") {
        return Ok([0, 0, 0, 0]);
    }
    let h = s.strip_prefix('#').unwrap_or(s);
    let ok = (h.len() == 6 || h.len() == 8) && h.chars().all(|c| c.is_ascii_hexdigit());
    if !ok {
        bail!("couleur « {s} » invalide : attendu #rrggbb, #rrggbbaa ou transparent");
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
    Ok([byte(0), byte(2), byte(4), if h.len() == 8 { byte(6) } else { 255 }])
}

fn load(path: &Path) -> Result<LoadedImage> {
    grain_io::load_image(path).with_context(|| format!("lecture de {}", path.display()))
}

fn save(path: &Path, img: &RgbaImage, icc: Option<Vec<u8>>) -> Result<()> {
    grain_io::save_image(path, img, &SaveOptions { icc, ..SaveOptions::default() })
        .with_context(|| format!("écriture de {}", path.display()))
}

fn model_from_file(info: &JpegInfo) -> Option<JpegModel> {
    Some(JpegModel::from_tables(*info.luma_table()?, info.chroma_table().copied(), info.subsampling() == "4:2:0"))
}

fn cmd_info(file: &Path) -> Result<()> {
    let l = load(file)?;
    let img = &l.image;
    println!("{}", file.display());
    println!(
        "  dimensions : {} × {} ({:.1} Mpx)",
        img.width,
        img.height,
        f64::from(img.width) * f64::from(img.height) / 1e6
    );
    println!("  format     : {}", l.format.map_or("inconnu".into(), |f| format!("{f:?}")));
    println!("  profil ICC : {}", l.icc.as_ref().map_or("aucun".into(), |p| format!("{} octets", p.len())));
    if let Some(j) = &l.jpeg {
        println!("  JPEG       : {}{}", j.subsampling(), if j.progressive { ", progressif" } else { "" });
        for (name, q) in [("luminance", j.luma_quality()), ("chrominance", j.chroma_quality())] {
            if let Some(q) = q {
                let kind = if q.exact {
                    "table IJG exacte".to_string()
                } else {
                    format!("table non standard, écart moyen {:.2}", q.mean_abs_error)
                };
                println!("  qualité {name:<11}: ≈ {} ({kind})", q.quality);
            }
        }
    }
    let n = img.data.len() / 4;
    let mut hist = [0u64; 256];
    let mut dark = 0u64;
    for p in img.data.chunks_exact(4) {
        let y = (0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])).round() as usize;
        hist[y.min(255)] += 1;
        if p[0] < 2 && p[1] < 2 && p[2] < 2 {
            dark += 1;
        }
    }
    let (mut acc, mut median) = (0u64, 0usize);
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if acc * 2 >= n as u64 {
            median = v;
            break;
        }
    }
    println!("  luminance médiane : {median}/255 ; pixels quasi noirs (< 2) : {:.1} %", 100.0 * dark as f64 / n as f64);
    Ok(())
}

fn parse_pre_lift(s: &str) -> Result<grain_nn::PreLift> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "auto" => grain_nn::PreLift::Auto,
        "off" | "non" | "0" => grain_nn::PreLift::Off,
        v => grain_nn::PreLift::Ev(
            v.parse().with_context(|| format!("--pre-lift : « {s} » n'est ni auto, ni off, ni un nombre"))?,
        ),
    })
}

fn jpeg_model_for(a: &DenoiseArgs, l: &LoadedImage) -> Option<JpegModel> {
    match (a.no_jpeg_model, a.assume_qf, l.jpeg.as_ref().and_then(model_from_file)) {
        (true, _, _) => None,
        (false, Some(q), _) => Some(JpegModel::from_quality(q)),
        (false, None, m) => m,
    }
}

fn cmd_denoise_nn(a: &DenoiseArgs, l: &LoadedImage) -> Result<FloatImage> {
    let pre_pass = match a.pre_pass.to_ascii_lowercase().as_str() {
        "none" | "non" => None,
        name => {
            let preset = match name {
                "deblock" => Preset::Light,
                "light" => Preset::Light,
                "balanced" => Preset::Balanced,
                "strong" => Preset::Strong,
                other => bail!("--pre-pass : « {other} » inconnu (none, deblock, light, balanced, strong)"),
            };
            let mut q = Params::preset(preset);
            if name == "deblock" {
                // Seulement le déblocage JPEG : le bruit reste, c'est au réseau de l'enlever.
                q.strength = 0.0;
                q.chroma = 0.0;
            }
            q.jpeg = jpeg_model_for(a, l);
            Some(q)
        }
    };
    let p = grain_nn::NnParams {
        pre_pass,
        model: grain_nn::ModelRef::parse(&a.engine),
        tile: a.tile,
        overlap: a.overlap,
        pre_lift: parse_pre_lift(&a.pre_lift)?,
        strength: a.blend,
        threads: a.threads,
        device: grain_nn::Device::parse(&a.device)
            .with_context(|| format!("--device : « {} » inconnu (auto, cpu, gpu)", a.device))?,
    };
    eprintln!(
        "{} × {} — réseau « {} » (tuiles de {} px, recouvrement {} px, relevé {:?}, passe classique : {})",
        l.image.width,
        l.image.height,
        a.engine,
        p.tile,
        p.overlap,
        p.pre_lift,
        if p.pre_pass.is_some() { a.pre_pass.as_str() } else { "non" }
    );
    let t0 = Instant::now();
    let progress = |done: usize, total: usize| {
        eprintln!("  [{:>6.1} s] tuile {done}/{total}", t0.elapsed().as_secs_f32());
    };
    let backend = |b: &grain_nn::Backend, why: Option<&str>| {
        eprintln!("  calcul sur : {}", b.label());
        if let Some(why) = why {
            eprintln!("  (GPU non utilisé : {why})");
        }
    };
    let hooks =
        grain_nn::NnHooks { progress: Some(&progress), on_backend: Some(&backend), ..grain_nn::NnHooks::default() };
    Ok(grain_nn::denoise(&l.image, &p, &hooks)?)
}

fn cmd_models(action: Option<ModelsCmd>) -> Result<()> {
    match action {
        None => {
            match grain_nn::runtime::init_runtime() {
                Ok((path, version)) => println!("ONNX Runtime {version} : {}", path.display()),
                Err(e) => println!("ONNX Runtime : {e}"),
            }
            println!("Dossier des modèles : {}", grain_nn::models::models_dir().display());
            for (m, path) in grain_nn::models::status() {
                println!(
                    "\n  {}  —  {}\n    {}\n    {}",
                    m.id,
                    m.label,
                    m.notes,
                    match path {
                        Some(p) => format!("installé : {}", p.display()),
                        None => format!("non installé : grain models install {}", m.id),
                    }
                );
            }
            println!(
                "\nTout fichier ONNX d'entrée [1, 3, H, W] (0..1) et de sortie de même forme s'utilise avec --engine fichier.onnx."
            );
            Ok(())
        }
        Some(ModelsCmd::Install { id, tile }) => {
            if grain_nn::models::spec(&id).is_none() {
                bail!("modèle inconnu : {id} (voir `grain models`)");
            }
            let dir = grain_nn::models::models_dir();
            let script = std::env::temp_dir().join(format!("grain_export_onnx_{}.py", std::process::id()));
            std::fs::write(&script, include_str!("../../tools/models/export_onnx.py"))
                .context("écriture du script d'export")?;
            eprintln!("Préparation de « {id} » dans {} (téléchargement des poids puis export ONNX)…", dir.display());
            let status = std::process::Command::new("python3")
                .arg(&script)
                .arg(&id)
                .arg("--tile")
                .arg(tile.to_string())
                .arg("--out")
                .arg(&dir)
                .status();
            let _ = std::fs::remove_file(&script);
            match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => bail!(
                    "l'export a échoué ({s}). Il faut Python 3 avec : pip install torch onnx onnxruntime onnxscript timm einops numpy \
                     (torch n'est nécessaire que pour cette préparation, pas pour utiliser le modèle)."
                ),
                Err(e) => bail!("impossible de lancer python3 : {e}"),
            }
        }
    }
}

fn cmd_gpu(action: Option<GpuCmd>) -> Result<()> {
    if let Some(GpuCmd::Install) = action {
        let dir = grain_nn::runtime::gpu_dir();
        std::fs::create_dir_all(&dir).with_context(|| format!("création de {}", dir.display()))?;
        eprintln!(
            "Installation d'ONNX Runtime et du plugin WebGPU dans {} (pip --target, environ 80 Mo)…",
            dir.display()
        );
        let status = std::process::Command::new("python3")
            .args(["-m", "pip", "install", "--upgrade", "--no-deps", "--target"])
            .arg(&dir)
            .args(["onnxruntime", "onnxruntime-ep-webgpu"])
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => bail!(
                "pip a échoué ({s}). Il faut Python 3 avec pip (Arch : `sudo pacman -S python-pip`). \
                 À défaut : dans un venv, `pip install onnxruntime onnxruntime-ep-webgpu`, puis \
                 ORT_DYLIB_PATH=<venv>/lib/python3.x/site-packages/onnxruntime/capi/libonnxruntime.so.<version>"
            ),
            Err(e) => bail!("impossible de lancer python3 : {e}"),
        }
        eprintln!();
    }
    match grain_nn::runtime::init_runtime() {
        Ok((path, version)) => {
            println!("ONNX Runtime {version} : {}", path.display());
            match grain_nn::runtime::find_plugin(&path) {
                Some(p) => println!("Plugin WebGPU : {}", p.display()),
                None => println!("Plugin WebGPU : introuvable"),
            }
        }
        Err(e) => println!("ONNX Runtime : {e}"),
    }
    match grain_nn::runtime::gpu_check() {
        Ok(()) => println!(
            "GPU : utilisable — `grain denoise --engine scunet-real` l'utilise tout seul (--device cpu pour l'éviter)."
        ),
        Err(e) => println!("GPU : indisponible — {e}"),
    }
    Ok(())
}

fn cmd_denoise(a: DenoiseArgs) -> Result<()> {
    let l = load(&a.file)?;
    if a.engine != "classic" {
        let t0 = Instant::now();
        let f = cmd_denoise_nn(&a, &l)?;
        return finish_denoise(&a, &l, &f, t0);
    }
    let mut p = Params::preset(match a.preset {
        PresetArg::Light => Preset::Light,
        PresetArg::Balanced => Preset::Balanced,
        PresetArg::Strong => Preset::Strong,
    });
    if let Some(v) = a.strength {
        p.strength = v;
    }
    if let Some(v) = a.chroma {
        p.chroma = v;
    }
    if let Some(v) = a.detail {
        p.detail = v;
    }
    if let Some(v) = a.deblock {
        p.deblock = v;
    }
    if let Some(v) = a.shifts {
        p.deblock_shifts = v;
    }
    if let Some(v) = a.search {
        p.search_radius = v;
    }
    if let Some(v) = a.patch {
        p.patch_radius = v;
    }
    p.noise = a.noise;
    p.jpeg = jpeg_model_for(&a, &l);
    eprintln!(
        "{} × {} — modèle JPEG : {}",
        l.image.width,
        l.image.height,
        if p.jpeg.is_some() {
            "oui (déblocage actif)"
        } else {
            "non (déblocage désactivé ; --assume-qf 75 pour un PNG issu d'un JPEG)"
        }
    );

    let t0 = Instant::now();
    let announce = |s: Stage| eprintln!("  [{:>5.1} s] {}", t0.elapsed().as_secs_f32(), s.label());
    let hooks = Hooks { on_stage: Some(&announce), cancel: None };
    let f: FloatImage = grain_denoise::denoise(&l.image, &p, &hooks)?;
    finish_denoise(&a, &l, &f, t0)
}

fn finish_denoise(a: &DenoiseArgs, l: &LoadedImage, f: &FloatImage, t0: Instant) -> Result<()> {
    let post = Post { lift_ev: a.lift, grain: a.grain, dither: a.lift > 0.0, ..Post::default() };
    if a.sixteen_bit {
        let rgb = f.to_rgb16(&post);
        grain_io::save_png16(&a.out, f.width, f.height, &rgb, l.icc.as_deref())
            .with_context(|| format!("écriture de {}", a.out.display()))?;
    } else {
        save(&a.out, &f.to_rgba8(&post), l.icc.clone())?;
    }
    eprintln!("terminé en {:.1} s → {}", t0.elapsed().as_secs_f32(), a.out.display());
    Ok(())
}

/// Le premier argument demande-t-il la ligne de commande plutôt que la fenêtre ?
/// Oui pour une sous-commande, `help`, et les options globales (`--help`, `--version`…) ;
/// non pour un nom de fichier. Un fichier qui porterait le nom d'une commande s'ouvre avec `./nom`.
pub fn is_command_line(first: &std::ffi::OsStr) -> bool {
    let Some(first) = first.to_str() else { return false };
    if first.starts_with('-') {
        return true;
    }
    let cmd = Cli::command();
    first == "help" || cmd.get_subcommands().any(|c| c.get_name() == first || c.get_all_aliases().any(|a| a == first))
}

/// Lance la ligne de commande : le premier argument est une sous-commande, `--help` ou `--version`.
pub fn run() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Info { file } => cmd_info(&file),
        Cmd::New { width, height, bg, out } => {
            let doc = Document::new(width, height, Some(parse_color(&bg)?))?;
            save(&out, &doc.render()?, None)
        }
        Cmd::Crop { file, x, y, width, height, out } => {
            let l = load(&file)?;
            let mut doc = Document::from_image(&l.image, "Image")?;
            doc.crop(Rect::new(x, y, width, height), true).context("recadrage")?;
            save(&out, &doc.render()?, l.icc)
        }
        Cmd::Resize { file, width, height, out } => {
            let l = load(&file)?;
            save(&out, &grain_core::resample::resize(&l.image, width, height)?, l.icc)
        }
        Cmd::Denoise(a) => cmd_denoise(a),
        Cmd::Models { action } => cmd_models(action),
        Cmd::Gpu { action } => cmd_gpu(action),
        Cmd::Lift { file, ev, out } => {
            let l = load(&file)?;
            save(&out, &FloatImage::from_rgba8(&l.image).to_rgba8(&Post::lifted(ev)), l.icc)
        }
        Cmd::Paste { out } => {
            let l = Backend::detect().read_image()?;
            save(&out, &l.image, l.icc)
        }
        Cmd::Copy { file } => Backend::detect().write_image(&load(&file)?.image).map_err(Into::into),
    }
}

#[cfg(test)]
mod tests {
    use super::is_command_line;
    use std::ffi::OsStr;

    #[test]
    fn commands_go_to_the_command_line_and_files_to_the_window() {
        for arg in ["info", "denoise", "models", "gpu", "help", "--help", "-h", "--version", "-V"] {
            assert!(is_command_line(OsStr::new(arg)), "{arg}");
        }
        for arg in ["photo.jpg", "./info", "/tmp/denoise", "Info"] {
            assert!(!is_command_line(OsStr::new(arg)), "{arg}");
        }
    }
}
