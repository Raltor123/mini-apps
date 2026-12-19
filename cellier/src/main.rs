//! Cellier : bibliothèque de jeux Windows lancés avec Proton ou Wine, un
//! préfixe par jeu, installés depuis un setup.exe ou un script Lutris.

mod api;
mod artwork;
mod game;
mod gpu;
mod i18n;
mod installer;
mod launch;
mod lutris;
mod paths;
mod picture;
mod runner;
mod settings;
mod ui;
mod util;

use std::process::ExitCode;

const USAGE: &str = "\
cellier                 ouvre la bibliothèque / opens the library
cellier list            liste les jeux / lists the games
cellier run <jeu>       lance un jeu (identifiant ou nom) / runs a game (id or name)
cellier runners         versions de Proton/Wine trouvées / Proton/Wine versions found
cellier gpus            cartes graphiques trouvées / graphics cards found
cellier import-lutris   importe les jeux de Lutris / imports the Lutris games
cellier <setup.exe>     installe depuis ce programme / installs from this setup";

fn main() -> ExitCode {
    i18n::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => window(None),
        Some(file) if args.len() == 1 && is_setup(file) => window(Some(std::path::PathBuf::from(file))),
        Some("list") => {
            for g in game::load_all() {
                println!("{}\t{}", g.id, g.name);
            }
            ExitCode::SUCCESS
        }
        Some("runners") => {
            let settings = settings::Settings::load();
            let default = settings.default_runner(&runner::detect()).map(|r| r.name.clone());
            for r in runner::detect() {
                let mark = if Some(&r.name) == default.as_ref() { "*" } else { " " };
                println!("{mark} {:<28} {:?}\t{}\t{}", r.name, r.kind, r.source, r.dir.display());
            }
            match settings.umu() {
                Some(u) => println!("umu-run : {}", u.display()),
                None => println!("umu-run : —"),
            }
            ExitCode::SUCCESS
        }
        Some("gpus") => {
            let settings = settings::Settings::load();
            let gpus = gpu::detect();
            for g in &gpus {
                let mark = if g.slot == settings.gpu { "*" } else { " " };
                let boot = if g.boot { "\tboot" } else { "" };
                println!(
                    "{mark} {}\t{:04x}:{:04x}\t{}\t{}{boot}",
                    g.slot,
                    g.vendor_id,
                    g.device_id,
                    g.driver,
                    g.model()
                );
            }
            if gpus.is_empty() {
                println!("{}", gpu::none_found());
            }
            ExitCode::SUCCESS
        }
        Some("run") if args.len() == 2 => run(&args[1]),
        Some("import-lutris") => import_lutris(),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Un programme d'installation Windows existant (`.exe`, `.msi`).
fn is_setup(arg: &str) -> bool {
    let p = std::path::Path::new(arg);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    p.is_file() && matches!(ext.as_str(), "exe" | "msi")
}

fn window(setup: Option<std::path::PathBuf>) -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Cellier")
            .with_app_id("cellier")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    match eframe::run_native("Cellier", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc, setup))))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cellier: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Lance un jeu sans fenêtre (raccourcis), attend sa fin et compte le temps de jeu.
fn run(which: &str) -> ExitCode {
    let games = game::load_all();
    let lower = which.to_lowercase();
    let Some(mut g) =
        games.iter().find(|g| g.id == which).or_else(|| games.iter().find(|g| g.name.to_lowercase() == lower)).cloned()
    else {
        eprintln!("cellier: {which} ?");
        return ExitCode::from(2);
    };
    let settings = settings::Settings::load();
    let runners = runner::detect();
    let cmd = match launch::game_command(&g, &settings, &runners, false) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cellier: {e}");
            return ExitCode::FAILURE;
        }
    };
    let started = std::time::Instant::now();
    let status = launch::spawn_logged(cmd, &launch::log_path(&g.id)).and_then(|mut c| c.wait());
    g.playtime_secs += started.elapsed().as_secs_f64();
    g.last_played = game::now();
    if let Err(e) = g.save() {
        eprintln!("cellier: {e}");
    }
    match status {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cellier: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Importe les jeux de Lutris pas encore dans la bibliothèque.
fn import_lutris() -> ExitCode {
    let found = match lutris::scan() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("cellier: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut library = game::load_all();
    for f in found {
        if let Some(p) = &f.problem {
            println!("- {} : {p}", f.game.name);
        } else if library.iter().any(|g| g.lutris_id.is_some() && g.lutris_id == f.game.lutris_id) {
            println!("= {}", f.game.name);
        } else {
            match lutris::import(&f, &library) {
                Ok(g) => {
                    println!("+ {} ({})", g.name, g.id);
                    library.push(g);
                }
                Err(e) => eprintln!("cellier: {} : {e}", f.game.name),
            }
        }
    }
    ExitCode::SUCCESS
}
