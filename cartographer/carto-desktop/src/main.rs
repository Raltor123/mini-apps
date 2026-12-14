//! Cartographer (bureau) : préparer des plans hors ligne — graphe des
//! passages, annotations, orientation — et les envoyer au téléphone.

mod app;
mod dialog;
mod phone;

use std::env;
use std::path::PathBuf;

use carto_ui::i18n::{self, Lang};
use eframe::egui;

/// `$XDG_CONFIG_HOME/cartographer`.
fn config_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("cartographer"))
}

/// `$XDG_CONFIG_HOME/cartographer/language`.
fn lang_file() -> Option<PathBuf> {
    Some(config_dir()?.join("language"))
}

/// Langue de la locale du système (`LANGUAGE`, puis `LC_ALL`,
/// `LC_MESSAGES`, `LANG`) ; anglais si elle n'est ni anglaise ni française.
fn system_lang() -> Lang {
    let var = |k: &str| env::var(k).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
    let languages = var("LANGUAGE").unwrap_or_default();
    languages.split(':').chain([locale.as_str()]).find_map(Lang::parse).unwrap_or(Lang::En)
}

/// `cartographer --tile carte.png` : découpe une image en tuiles
/// (`carte.png.cartotiles`) sans ouvrir de fenêtre.
fn tile_cli(image: Option<PathBuf>) -> i32 {
    let Some(image) = image else {
        eprintln!("usage: cartographer --tile <image>");
        return 2;
    };
    let dst = carto_tiles::tiles_path_for(&image);
    let start = std::time::Instant::now();
    let last = std::cell::Cell::new(-1i32);
    let progress = |p: f32| {
        let pct = (p * 100.0) as i32;
        if pct / 10 != last.get() / 10 {
            eprintln!("{pct:>3} %");
            last.set(pct);
        }
    };
    match carto_tiles::writer::build(
        &image,
        &dst,
        carto_tiles::writer::DEFAULT_TILE_SIZE,
        &progress,
        &std::sync::atomic::AtomicBool::new(false),
    ) {
        Ok(s) => {
            println!(
                "{} : {}×{} px, {} niveaux, {} tuiles, {:.0} Mo, {:.1} s",
                dst.display(),
                s.width,
                s.height,
                s.levels,
                s.tiles,
                s.bytes as f64 / 1e6,
                start.elapsed().as_secs_f32()
            );
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `cartographer --send plan.cartograph [--no-image] [--to <téléphone>]` :
/// envoie un plan (et sa carte, sauf `--no-image`) à un téléphone sans
/// ouvrir de fenêtre. Sans `--to`, s'il n'y a qu'un seul téléphone.
fn send_cli(path: Option<PathBuf>, with_image: bool, to: Option<String>) -> i32 {
    let Some(path) = path else {
        eprintln!("usage: cartographer --send <plan.cartograph> [--no-image] [--to <téléphone>]");
        return 2;
    };
    let plan = match carto_core::Plan::load(&path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return 1;
        }
    };
    let name =
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| phone::file_name_for(&plan.name));
    let image = plan.background.as_ref().map(|bg| bg.resolve(Some(&path))).filter(|_| with_image);
    let (json, image) = phone::prepare(&plan, image);
    let phones = phone::find_phones();
    let list = || phones.iter().map(|p| format!("  {} ({})", p.name(), p.via())).collect::<Vec<_>>().join("\n");
    let target = match (&to, phones.as_slice()) {
        (_, []) => {
            eprintln!(
                "{}",
                carto_ui::tr!(
                    "No phone found: on the phone, open Cartographer and turn on “Visible on the network”.",
                    "Aucun téléphone trouvé : sur le téléphone, ouvrez Cartographer et activez « Visible sur le réseau »."
                )
            );
            return 1;
        }
        (None, [one]) => one,
        (None, _) => {
            eprintln!("Plusieurs téléphones, choisir avec --to <nom> :\n{}", list());
            return 2;
        }
        (Some(q), _) => match phones.iter().find(|p| p.matches(q)) {
            Some(p) => p,
            None => {
                eprintln!("« {q} » introuvable parmi :\n{}", list());
                return 1;
            }
        },
    };
    eprintln!("→ {} ({})", target.name(), target.via());
    let last = std::cell::Cell::new(-1i32);
    let progress = |p: phone::Progress| match p {
        phone::Progress::Waiting => eprintln!("en attente de l'accord du téléphone…"),
        phone::Progress::Sent(p) => {
            let pct = (p * 100.0) as i32;
            if pct / 10 != last.get() / 10 {
                eprintln!("{pct:>3} %");
                last.set(pct);
            }
        }
    };
    match phone::send(target, json, name, image, &progress) {
        Ok(remote) => {
            println!("{remote}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn main() -> eframe::Result {
    let lang_file = lang_file();
    i18n::set(lang_file.as_deref().and_then(i18n::load).unwrap_or_else(system_lang));
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--tile".as_ref()) {
        std::process::exit(tile_cli(args.next().map(PathBuf::from)));
    }
    if first.as_deref() == Some("--send".as_ref()) {
        let (mut file, mut to, mut no_image) = (None, None, false);
        while let Some(arg) = args.next() {
            if arg == "--no-image" {
                no_image = true;
            } else if arg == "--to" {
                to = args.next().map(|a| a.to_string_lossy().into_owned());
            } else {
                file = Some(PathBuf::from(arg));
            }
        }
        std::process::exit(send_cli(file, !no_image, to));
    }
    let initial = first.map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cartographer")
            .with_app_id("cartographer")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([700.0, 450.0]),
        ..Default::default()
    };
    eframe::run_native("Cartographer", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial, lang_file)))))
}
