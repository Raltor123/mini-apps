//! Les opérations de Grain en ligne de commande (`grain <commande>`).
//!
//! Sert aussi de banc d'essai pour le moteur de débruitage (`grain denoise`, `grain lift`)
//! et de test de bout en bout du cœur et des entrées / sorties.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use grain_core::{Document, Rect, RgbaImage, Transform, tr, trf};
use grain_denoise::{FloatImage, Hooks, JpegModel, Params, Post, Preset, Stage};
use grain_io::{LoadedImage, SaveOptions, clipboard::Backend, jpeg::JpegInfo};

#[derive(Parser)]
#[command(
    name = "grain",
    version,
    about = tr!("Image editing: crop, resize, denoise", "Retouche d'image : recadrer, redimensionner, débruiter"),
    after_help = tr!("Without a command, `grain [FILE]` opens the window.", "Sans commande, `grain [FICHIER]` ouvre la fenêtre.")
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

// Les arguments ne sont analysés qu'une fois par exécution : inutile d'allouer pour équilibrer les variantes.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Cmd {
    #[command(about = tr!("Show the size, profile, JPEG compression and tone distribution.", "Affiche les dimensions, le profil, la compression JPEG et la répartition des tons."))]
    Info { file: PathBuf },
    #[command(about = tr!("Create a plain X × Y image.", "Crée une image X × Y unie."))]
    New {
        width: u32,
        height: u32,
        #[arg(help = tr!("Color “#rrggbb”, “#rrggbbaa” or “transparent”.", "Couleur « #rrggbb », « #rrggbbaa » ou « transparent »."), long, default_value = "#ffffff")]
        bg: String,
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Crop to the rectangle X Y W H (pixels).", "Recadre sur le rectangle X Y L H (pixels)."))]
    Crop {
        file: PathBuf,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Resize (Lanczos3, in linear light).", "Redimensionne (Lanczos3, en lumière linéaire)."))]
    Resize {
        file: PathBuf,
        width: u32,
        height: u32,
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Rotate by a quarter or half turn (lossless).", "Tourne d'un quart ou d'un demi-tour (sans perte)."))]
    Rotate {
        file: PathBuf,
        #[arg(help = tr!("“cw” (clockwise), “ccw” (counter-clockwise) or “180”.", "« cw » (horaire), « ccw » (antihoraire) ou « 180 »."))]
        turn: TurnArg,
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Mirror the image (lossless).", "Retourne l'image en miroir (sans perte)."))]
    Flip {
        file: PathBuf,
        #[arg(help = tr!("“horizontal” (left-right) or “vertical” (top-bottom).", "« horizontal » (gauche-droite) ou « vertical » (haut-bas)."))]
        axis: AxisArg,
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Denoise a photo: classic engine (luminance, chrominance, JPEG deblocking) or neural network.", "Débruite une photo : moteur classique (luminance, chrominance, déblocage JPEG) ou réseau de neurones."))]
    Denoise(DenoiseArgs),
    #[command(about = tr!("List the neural network models, or prepare one (`grain models install scunet-real`).", "Liste les modèles de réseaux de neurones, ou prépare l'un d'eux (`grain models install scunet-real`)."))]
    Models {
        #[command(subcommand)]
        action: Option<ModelsCmd>,
    },
    #[command(about = tr!("Running networks on the graphics card (Vulkan): status, or setup with `grain gpu install`.", "Calcul des réseaux sur la carte graphique (Vulkan) : état, ou installation avec `grain gpu install`."))]
    Gpu {
        #[command(subcommand)]
        action: Option<GpuCmd>,
    },
    #[command(about = tr!("Brighten without denoising (to compare): lift in linear light, with dithering.", "Éclaircit sans débruiter (pour comparer) : relevé en lumière linéaire, avec tramage."))]
    Lift {
        file: PathBuf,
        #[arg(help = tr!("Lift in stops (EV).", "Relevé en diaphragmes (EV)."), long)]
        ev: f32,
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Save the clipboard image.", "Enregistre l'image du presse-papiers."))]
    Paste {
        #[arg(short, long)]
        out: PathBuf,
    },
    #[command(about = tr!("Put an image on the clipboard.", "Place une image dans le presse-papiers."))]
    Copy { file: PathBuf },
}

#[derive(Subcommand)]
enum GpuCmd {
    #[command(about = tr!("Download ONNX Runtime and its WebGPU plugin (with pip, no venv, no root) into Grain's folder.", "Télécharge ONNX Runtime et son plugin WebGPU (par pip, sans venv ni droits root) dans le dossier de Grain."))]
    Install,
}

#[derive(Subcommand)]
enum ModelsCmd {
    #[command(about = tr!("Download the official weights and export them to ONNX (needs Python with torch, onnx, timm, einops).", "Télécharge les poids officiels et les exporte en ONNX (demande Python avec torch, onnx, timm, einops)."))]
    Install {
        #[arg(help = tr!("Identifier (see `grain models`).", "Identifiant (voir `grain models`)."))]
        id: String,
        #[arg(help = tr!("Tile size of the exported graph (multiple of 64).", "Taille de tuile du graphe exporté (multiple de 64)."), long, default_value_t = 512)]
        tile: usize,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum TurnArg {
    Cw,
    Ccw,
    #[value(name = "180")]
    Half,
}

#[derive(Clone, Copy, ValueEnum)]
enum AxisArg {
    #[value(alias = "h")]
    Horizontal,
    #[value(alias = "v")]
    Vertical,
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
    #[arg(help = tr!("“classic” (default), a known model (“scunet-real”, see `grain models`) or an .onnx file.", "« classic » (défaut), un modèle connu (« scunet-real », voir `grain models`) ou un fichier .onnx."), long, default_value = "classic")]
    engine: String,
    #[arg(help = tr!("Network: tile side (ignored if the model imposes its own).", "Réseau : côté des tuiles (ignoré si le modèle impose le sien)."), long, default_value_t = 512)]
    tile: usize,
    #[arg(help = tr!("Network: tile overlap, in pixels.", "Réseau : recouvrement des tuiles, en pixels."), long, default_value_t = 32)]
    overlap: usize,
    #[arg(help = tr!("Network: exposure lift before the network (undone after): “auto”, “off” or a number of stops.", "Réseau : relevé d'exposition avant le réseau (défait après) : « auto », « off » ou un nombre de diaphragmes."), long, default_value = "auto")]
    pre_lift: String,
    #[arg(help = tr!("Network: 0 = original image, 1 = network output; in between, a blend.", "Réseau : 0 = image d'origine, 1 = sortie du réseau ; entre les deux, mélange."), long, default_value_t = 1.0)]
    blend: f32,
    #[arg(help = tr!("Network: where to compute, “auto” (Vulkan GPU if possible, else processor), “cpu” or “gpu” (see `grain gpu`).", "Réseau : où calculer, « auto » (GPU Vulkan si possible, sinon processeur), « cpu » ou « gpu » (voir `grain gpu`)."), long, default_value = "auto")]
    device: String,
    #[arg(help = tr!("Network: number of processor threads (default: ONNX Runtime's choice).", "Réseau : nombre de fils de calcul sur le processeur (défaut : choix d'ONNX Runtime)."), long)]
    threads: Option<usize>,
    #[arg(help = tr!("Network: classic pass before the network (“none”, “deblock”, “light”, “balanced”, “strong”). “deblock” (default) only removes the JPEG blocks, which the network would take for detail; the other values also denoise, leaving the network almost nothing to do.", "Réseau : passe classique avant le réseau (« none », « deblock », « light », « balanced », « strong »). « deblock » (défaut) ne fait que retirer les blocs JPEG, que le réseau prendrait pour du détail ; les autres valeurs débruitent aussi, et le réseau n'a alors presque plus rien à faire."), long, default_value = "deblock")]
    pre_pass: String,
    #[arg(long, value_enum, default_value = "balanced")]
    preset: PresetArg,
    #[arg(help = tr!("Luminance strength (overrides the preset).", "Force de la luminance (remplace le préréglage)."), long)]
    strength: Option<f32>,
    #[arg(help = tr!("Chrominance strength.", "Force de la chrominance."), long)]
    chroma: Option<f32>,
    #[arg(help = tr!("Share of texture put back (0 to 1).", "Part de texture remise (0 à 1)."), long)]
    detail: Option<f32>,
    #[arg(help = tr!("JPEG deblocking strength (0 turns it off).", "Force du déblocage JPEG (0 pour le couper)."), long)]
    deblock: Option<f32>,
    #[arg(help = tr!("Shifted grids per axis for deblocking (4 = fast, 8 = best).", "Grilles décalées par axe pour le déblocage (4 = rapide, 8 = meilleur)."), long)]
    shifts: Option<usize>,
    #[arg(help = tr!("NLM search window radius (by preset: 5, 8 or 12; larger = slower, smooths blotches more).", "Rayon de la fenêtre de recherche NLM (selon le préréglage : 5, 8 ou 12 ; plus grand = plus lent, lisse davantage les plaques)."), long)]
    search: Option<usize>,
    #[arg(help = tr!("NLM patch radius (by preset: 2 or 3).", "Rayon des patchs NLM (selon le préréglage : 2 ou 3)."), long)]
    patch: Option<usize>,
    #[arg(help = tr!("Known noise level, in 8-bit levels (estimated otherwise).", "Niveau de bruit connu, en niveaux 8 bits (sinon estimé)."), long)]
    noise: Option<f32>,
    #[arg(help = tr!("Assume JPEG compression with this quality factor (for a PNG made from a JPEG).", "Suppose une compression JPEG de ce facteur de qualité (pour un PNG tiré d'un JPEG)."), long)]
    assume_qf: Option<u32>,
    #[arg(help = tr!("Ignore the file's JPEG tables.", "Ignore les tables JPEG du fichier."), long)]
    no_jpeg_model: bool,
    #[arg(help = tr!("Brighten by this many stops after denoising.", "Éclaircit de ce nombre de diaphragmes après débruitage."), long, default_value_t = 0.0)]
    lift: f32,
    #[arg(help = tr!("Synthetic grain added at the end (standard deviation in 8-bit levels).", "Grain synthétique ajouté en fin de chaîne (niveaux 8 bits d'écart-type)."), long, default_value_t = 0.0)]
    grain: f32,
    #[arg(help = tr!("Write a 16-bit PNG, to brighten elsewhere without banding.", "Écrit un PNG 16 bits : on pourra l'éclaircir ailleurs sans bandes."), long)]
    sixteen_bit: bool,
}

fn parse_color(s: &str) -> Result<[u8; 4]> {
    if s.eq_ignore_ascii_case("transparent") {
        return Ok([0, 0, 0, 0]);
    }
    let h = s.strip_prefix('#').unwrap_or(s);
    let ok = (h.len() == 6 || h.len() == 8) && h.chars().all(|c| c.is_ascii_hexdigit());
    if !ok {
        bail!(trf!(
            "invalid color “{s}”: expected #rrggbb, #rrggbbaa or transparent",
            "couleur « {s} » invalide : attendu #rrggbb, #rrggbbaa ou transparent"
        ));
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
    Ok([byte(0), byte(2), byte(4), if h.len() == 8 { byte(6) } else { 255 }])
}

fn load(path: &Path) -> Result<LoadedImage> {
    grain_io::load_image(path).with_context(|| trf!("reading {}", "lecture de {}", path.display()))
}

fn save(path: &Path, img: &RgbaImage, icc: Option<Vec<u8>>) -> Result<()> {
    grain_io::save_image(path, img, &SaveOptions { icc, ..SaveOptions::default() })
        .with_context(|| trf!("writing {}", "écriture de {}", path.display()))
}

fn model_from_file(info: &JpegInfo) -> Option<JpegModel> {
    Some(JpegModel::from_tables(*info.luma_table()?, info.chroma_table().copied(), info.subsampling() == "4:2:0"))
}

fn cmd_info(file: &Path) -> Result<()> {
    let l = load(file)?;
    let img = &l.image;
    println!("{}", file.display());
    let mpx = f64::from(img.width) * f64::from(img.height) / 1e6;
    let (w, h) = (img.width, img.height);
    println!("{}", trf!("  size       : {w} × {h} ({mpx:.1} Mpx)", "  dimensions : {w} × {h} ({mpx:.1} Mpx)"));
    let format = l.format.map_or(tr!("unknown", "inconnu").into(), |f| format!("{f:?}"));
    println!("  format     : {format}");
    let icc = l.icc.as_ref().map_or(tr!("none", "aucun").into(), |p| trf!("{} bytes", "{} octets", p.len()));
    println!("{}", trf!("  ICC profile: {icc}", "  profil ICC : {icc}"));
    if let Some(j) = &l.jpeg {
        let progressive = if j.progressive { tr!(", progressive", ", progressif") } else { "" };
        println!("  JPEG       : {}{progressive}", j.subsampling());
        for (name, q) in [("luminance", j.luma_quality()), ("chrominance", j.chroma_quality())] {
            if let Some(q) = q {
                let kind = if q.exact {
                    tr!("exact IJG table", "table IJG exacte").to_string()
                } else {
                    trf!(
                        "non-standard table, mean deviation {:.2}",
                        "table non standard, écart moyen {:.2}",
                        q.mean_abs_error
                    )
                };
                let quality = q.quality;
                println!(
                    "{}",
                    trf!("  quality {name:<11}: ≈ {quality} ({kind})", "  qualité {name:<11}: ≈ {quality} ({kind})")
                );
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
    let dark = 100.0 * dark as f64 / n as f64;
    println!(
        "{}",
        trf!(
            "  median luminance: {median}/255; near-black pixels (< 2): {dark:.1} %",
            "  luminance médiane : {median}/255 ; pixels quasi noirs (< 2) : {dark:.1} %"
        )
    );
    Ok(())
}

fn parse_pre_lift(s: &str) -> Result<grain_nn::PreLift> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "auto" => grain_nn::PreLift::Auto,
        "off" | "non" | "0" => grain_nn::PreLift::Off,
        v => grain_nn::PreLift::Ev(v.parse().with_context(|| {
            trf!(
                "--pre-lift: “{s}” is neither auto, nor off, nor a number",
                "--pre-lift : « {s} » n'est ni auto, ni off, ni un nombre"
            )
        })?),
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
                other => bail!(trf!(
                    "--pre-pass: unknown “{other}” (none, deblock, light, balanced, strong)",
                    "--pre-pass : « {other} » inconnu (none, deblock, light, balanced, strong)"
                )),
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
        device: grain_nn::Device::parse(&a.device).with_context(|| {
            trf!("--device: unknown “{}” (auto, cpu, gpu)", "--device : « {} » inconnu (auto, cpu, gpu)", a.device)
        })?,
    };
    let (w, h, engine, tile, overlap, lift) = (l.image.width, l.image.height, &a.engine, p.tile, p.overlap, p.pre_lift);
    let pre_pass = if p.pre_pass.is_some() { a.pre_pass.as_str() } else { tr!("no", "non") };
    eprintln!(
        "{}",
        trf!(
            "{w} × {h} — network “{engine}” ({tile} px tiles, {overlap} px overlap, lift {lift:?}, classic pass: {pre_pass})",
            "{w} × {h} — réseau « {engine} » (tuiles de {tile} px, recouvrement {overlap} px, relevé {lift:?}, passe classique : {pre_pass})"
        )
    );
    let t0 = Instant::now();
    let progress = |done: usize, total: usize| {
        let t = t0.elapsed().as_secs_f32();
        eprintln!("{}", trf!("  [{t:>6.1} s] tile {done}/{total}", "  [{t:>6.1} s] tuile {done}/{total}"));
    };
    let backend = |b: &grain_nn::Backend, why: Option<&str>| {
        eprintln!("{}", trf!("  running on: {}", "  calcul sur : {}", b.label()));
        if let Some(why) = why {
            eprintln!("{}", trf!("  (GPU not used: {why})", "  (GPU non utilisé : {why})"));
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
            println!(
                "{}",
                trf!("Models folder: {}", "Dossier des modèles : {}", grain_nn::models::models_dir().display())
            );
            for (m, path) in grain_nn::models::status() {
                println!(
                    "\n  {}  —  {}\n    {}\n    {}",
                    m.id,
                    m.label(),
                    m.notes(),
                    match path {
                        Some(p) => trf!("installed: {}", "installé : {}", p.display()),
                        None => trf!(
                            "not installed: grain models install {}",
                            "non installé : grain models install {}",
                            m.id
                        ),
                    }
                );
            }
            println!(
                "\n{}",
                tr!(
                    "Any ONNX file with a [1, 3, H, W] input (0..1) and an output of the same shape works with --engine file.onnx.",
                    "Tout fichier ONNX d'entrée [1, 3, H, W] (0..1) et de sortie de même forme s'utilise avec --engine fichier.onnx."
                )
            );
            Ok(())
        }
        Some(ModelsCmd::Install { id, tile }) => {
            if grain_nn::models::spec(&id).is_none() {
                bail!(trf!("unknown model: {id} (see `grain models`)", "modèle inconnu : {id} (voir `grain models`)"));
            }
            let dir = grain_nn::models::models_dir();
            let script = std::env::temp_dir().join(format!("grain_export_onnx_{}.py", std::process::id()));
            std::fs::write(&script, include_str!("../../tools/models/export_onnx.py"))
                .context(tr!("writing the export script", "écriture du script d'export"))?;
            eprintln!(
                "{}",
                trf!(
                    "Preparing “{id}” in {} (downloading the weights, then exporting to ONNX)…",
                    "Préparation de « {id} » dans {} (téléchargement des poids puis export ONNX)…",
                    dir.display()
                )
            );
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
                Ok(s) => bail!(trf!(
                    "the export failed ({s}). It needs Python 3 with: pip install torch onnx onnxruntime onnxscript timm einops numpy \
                     (torch is only needed for this preparation, not to use the model).",
                    "l'export a échoué ({s}). Il faut Python 3 avec : pip install torch onnx onnxruntime onnxscript timm einops numpy \
                     (torch n'est nécessaire que pour cette préparation, pas pour utiliser le modèle)."
                )),
                Err(e) => bail!(trf!("cannot run python3: {e}", "impossible de lancer python3 : {e}")),
            }
        }
    }
}

fn cmd_gpu(action: Option<GpuCmd>) -> Result<()> {
    if let Some(GpuCmd::Install) = action {
        let dir = grain_nn::runtime::gpu_dir();
        std::fs::create_dir_all(&dir).with_context(|| trf!("creating {}", "création de {}", dir.display()))?;
        eprintln!(
            "{}",
            trf!(
                "Installing ONNX Runtime and the WebGPU plugin into {} (pip --target, about 80 MB)…",
                "Installation d'ONNX Runtime et du plugin WebGPU dans {} (pip --target, environ 80 Mo)…",
                dir.display()
            )
        );
        let status = std::process::Command::new("python3")
            .args(["-m", "pip", "install", "--upgrade", "--no-deps", "--target"])
            .arg(&dir)
            .args(["onnxruntime", "onnxruntime-ep-webgpu"])
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => bail!(trf!(
                "pip failed ({s}). It needs Python 3 with pip (Arch: `sudo pacman -S python-pip`). \
                 Otherwise: in a venv, `pip install onnxruntime onnxruntime-ep-webgpu`, then \
                 ORT_DYLIB_PATH=<venv>/lib/python3.x/site-packages/onnxruntime/capi/libonnxruntime.so.<version>",
                "pip a échoué ({s}). Il faut Python 3 avec pip (Arch : `sudo pacman -S python-pip`). \
                 À défaut : dans un venv, `pip install onnxruntime onnxruntime-ep-webgpu`, puis \
                 ORT_DYLIB_PATH=<venv>/lib/python3.x/site-packages/onnxruntime/capi/libonnxruntime.so.<version>"
            )),
            Err(e) => bail!(trf!("cannot run python3: {e}", "impossible de lancer python3 : {e}")),
        }
        eprintln!();
    }
    match grain_nn::runtime::init_runtime() {
        Ok((path, version)) => {
            println!("ONNX Runtime {version} : {}", path.display());
            match grain_nn::runtime::find_plugin(&path) {
                Some(p) => println!("{}", trf!("WebGPU plugin: {}", "Plugin WebGPU : {}", p.display())),
                None => println!("{}", tr!("WebGPU plugin: not found", "Plugin WebGPU : introuvable")),
            }
        }
        Err(e) => println!("ONNX Runtime : {e}"),
    }
    match grain_nn::runtime::gpu_check() {
        Ok(()) => println!(
            "{}",
            tr!(
                "GPU: usable — `grain denoise --engine scunet-real` uses it by itself (--device cpu to avoid it).",
                "GPU : utilisable — `grain denoise --engine scunet-real` l'utilise tout seul (--device cpu pour l'éviter)."
            )
        ),
        Err(e) => println!("{}", trf!("GPU: unavailable — {e}", "GPU : indisponible — {e}")),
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
    let (w, h) = (l.image.width, l.image.height);
    let model = if p.jpeg.is_some() {
        tr!("yes (deblocking on)", "oui (déblocage actif)")
    } else {
        tr!(
            "no (deblocking off; --assume-qf 75 for a PNG made from a JPEG)",
            "non (déblocage désactivé ; --assume-qf 75 pour un PNG issu d'un JPEG)"
        )
    };
    eprintln!("{}", trf!("{w} × {h} — JPEG model: {model}", "{w} × {h} — modèle JPEG : {model}"));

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
            .with_context(|| trf!("writing {}", "écriture de {}", a.out.display()))?;
    } else {
        save(&a.out, &f.to_rgba8(&post), l.icc.clone())?;
    }
    eprintln!(
        "{}",
        trf!("done in {:.1} s → {}", "terminé en {:.1} s → {}", t0.elapsed().as_secs_f32(), a.out.display())
    );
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
            let mut doc = Document::from_image(&l.image, tr!("Image", "Image"))?;
            doc.crop(Rect::new(x, y, width, height), true).context(tr!("cropping", "recadrage"))?;
            save(&out, &doc.render()?, l.icc)
        }
        Cmd::Resize { file, width, height, out } => {
            let l = load(&file)?;
            save(&out, &grain_core::resample::resize(&l.image, width, height)?, l.icc)
        }
        Cmd::Rotate { file, turn, out } => {
            let t = match turn {
                TurnArg::Cw => Transform::RotateCw,
                TurnArg::Ccw => Transform::RotateCcw,
                TurnArg::Half => Transform::Rotate180,
            };
            let l = load(&file)?;
            save(&out, &l.image.transformed(t), l.icc)
        }
        Cmd::Flip { file, axis, out } => {
            let t = match axis {
                AxisArg::Horizontal => Transform::FlipHorizontal,
                AxisArg::Vertical => Transform::FlipVertical,
            };
            let l = load(&file)?;
            save(&out, &l.image.transformed(t), l.icc)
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
