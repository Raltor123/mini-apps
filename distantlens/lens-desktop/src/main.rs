//! Distantlens (bureau) : la caméra du téléphone comme webcam de
//! l'ordinateur, par le Wi-Fi ou par adb.

mod app;
mod decode;
mod frame;
mod ipc;
mod phone;
mod service;
mod tray;
mod v4l2;

use std::env;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use lens_core::Frame;
use lens_ui::i18n::{self, Lang};
use phone::Target;

/// Langue de la locale du système (`LANGUAGE`, puis `LC_ALL`,
/// `LC_MESSAGES`, `LANG`) ; anglais si elle n'est ni anglaise ni française.
fn system_lang() -> Lang {
    let var = |k: &str| env::var(k).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
    let languages = var("LANGUAGE").unwrap_or_default();
    languages.split(':').chain([locale.as_str()]).find_map(Lang::parse).unwrap_or(Lang::En)
}

/// Le téléphone désigné par `to` (nom, adresse, numéro de série adb), ou
/// le seul trouvé.
fn choose_phone(to: Option<&str>) -> Result<Target, String> {
    let phones = phone::find_phones();
    let list = || phones.iter().map(|p| format!("  {} ({})", p.name(), p.via())).collect::<Vec<_>>().join("\n");
    match (to, phones.as_slice()) {
        (_, []) => Err(lens_ui::tr!(
            "No phone found: open Distantlens on the phone (“Visible on the network”), or connect it with adb.",
            "Aucun téléphone trouvé : ouvrez Distantlens sur le téléphone (« Visible sur le réseau »), ou branchez-le avec adb."
        )
        .to_owned()),
        (None, [one]) => Ok(one.clone()),
        (None, _) => Err(format!("--to <nom|adresse|série> :\n{}", list())),
        (Some(q), _) => phones.iter().find(|p| p.matches(q)).cloned().ok_or_else(|| format!("« {q} » ?\n{}", list())),
    }
}

/// `distantlens --list` : téléphones joignables.
fn list_cli() -> i32 {
    for p in phone::find_phones() {
        let note = match &p {
            Target::Adb { listening: false, .. } => " — appli fermée",
            _ => "",
        };
        println!("{}\t{}{note}", p.name(), p.via());
    }
    0
}

/// `distantlens --record fichier.h264 [--to <téléphone>] [--seconds N] [--camera ID]` :
/// enregistre le flux H.264 brut du téléphone (pour vérifier la capture).
fn record_cli(file: Option<PathBuf>, to: Option<String>, seconds: u64, camera: Option<String>) -> i32 {
    let Some(file) = file else {
        eprintln!("usage: distantlens --record <fichier.h264> [--to <téléphone>] [--seconds N]");
        return 2;
    };
    let target = match choose_phone(to.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    eprintln!("→ {} ({}) : en attente de l'accord du téléphone…", target.name(), target.via());
    let mut session = match phone::connect(&target, &phone::me()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let mut out = match std::fs::File::create(&file) {
        Ok(f) => std::io::BufWriter::new(f),
        Err(e) => {
            eprintln!("{}: {e}", file.display());
            return 1;
        }
    };
    let start = Instant::now();
    let (mut packets, mut bytes, mut keys) = (0u64, 0u64, 0u64);
    while start.elapsed() < Duration::from_secs(seconds) {
        match Frame::read(&mut session.reader) {
            Ok(Some(Frame::Cameras(cams))) => {
                for c in &cams {
                    eprintln!(
                        "caméra {} : {} · {} mm · {} définitions · {:?} im/s",
                        c.id,
                        c.facing.code(),
                        c.focal_mm,
                        c.sizes.len(),
                        c.frame_rates()
                    );
                }
            }
            Ok(Some(Frame::Settings(s))) => {
                eprintln!("réglages : caméra {} · {}", s.camera, lens_ui::stream_summary(&s));
                if let Some(id) = camera.as_ref().filter(|id| **id != s.camera) {
                    let wanted = lens_core::StreamSettings { camera: id.clone(), ..s };
                    if Frame::Settings(wanted).write(&mut session.stream).is_err() {
                        return 1;
                    }
                }
            }
            Ok(Some(Frame::Message(m))) => eprintln!("téléphone : {m}"),
            Ok(Some(Frame::Video(p))) => {
                packets += 1;
                bytes += p.data.len() as u64;
                keys += u64::from(p.key);
                if out.write_all(&p.data).is_err() {
                    return 1;
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => {
                eprintln!("connexion fermée par le téléphone");
                break;
            }
            Err(e) => {
                eprintln!("{e}");
                break;
            }
        }
    }
    let _ = out.flush();
    let secs = start.elapsed().as_secs_f64();
    eprintln!(
        "{packets} paquets ({keys} images clés), {:.1} Mo en {secs:.1} s, {:.1} Mbit/s → {}",
        bytes as f64 / 1e6,
        bytes as f64 * 8.0 / 1e6 / secs,
        file.display()
    );
    0
}

fn main() -> eframe::Result {
    let lang_file = phone::config_dir().map(|d| d.join("language"));
    i18n::set(lang_file.as_deref().and_then(i18n::load).unwrap_or_else(system_lang));
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--list") => std::process::exit(list_cli()),
        Some("--service") => std::process::exit(service::run()),
        Some("--record") => {
            let (mut file, mut to, mut seconds, mut camera) = (None, None, 5, None);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--to" => to = args.next(),
                    "--seconds" => seconds = args.next().and_then(|s| s.parse().ok()).unwrap_or(seconds),
                    "--camera" => camera = args.next(),
                    _ => file = Some(PathBuf::from(arg)),
                }
            }
            std::process::exit(record_cli(file, to, seconds, camera));
        }
        _ => {}
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Distantlens")
            .with_app_id("distantlens")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native("Distantlens", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, lang_file)))))
}
