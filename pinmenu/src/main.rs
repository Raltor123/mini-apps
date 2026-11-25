//! pinmenu : lanceur d'applications Wayland façon dmenu/wmenu, avec des
//! applications épinglées toujours en tête des résultats.

mod app;
mod config;
mod desktop;
mod i18n;
mod instance;
mod matcher;
mod pins;
mod render;
mod text;
mod ui;

use std::ffi::OsString;
use std::io;
use std::process::ExitCode;

use config::{CliAction, Config, NAME, VERSION};
use i18n::{tr, trf};

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{NAME}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<u8, String> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();

    // Langue du système, sauf `language` dans la config ou `--lang`.
    i18n::set(i18n::system());

    // Défauts, puis fichier de config, puis ligne de commande.
    let mut cfg = Config::default();
    cfg.load_file(config::find_config_arg(&args).as_deref())?;
    match config::parse_args(&mut cfg, args) {
        Ok(CliAction::Run) => {}
        Ok(CliAction::Help) => {
            print!("{}", config::usage());
            return Ok(0);
        }
        Ok(CliAction::Version) => {
            println!("{NAME} {VERSION}");
            return Ok(0);
        }
        Err(e) => {
            eprintln!("{NAME}: {e}\n");
            eprint!("{}", config::usage());
            return Ok(2);
        }
    }

    // Un seul menu à la fois : sinon un second s'empilerait sur le premier,
    // qui réapparaîtrait une fois le second fermé. Le verrou reste détenu
    // jusqu'à la fin de `run`.
    let lock_path = instance::lock_path();
    let _lock = match instance::try_lock(&lock_path) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => {
            eprintln!("{NAME}: {}", tr!("a menu is already open", "un menu est déjà ouvert"));
            return Ok(1);
        }
        Err(e) => {
            // Mieux vaut un menu en double qu'aucun menu du tout.
            eprintln!(
                "{NAME}: {}",
                trf!(
                    "lock {} unavailable ({e}), continuing",
                    "verrou {} indisponible ({e}), on continue",
                    lock_path.display()
                )
            );
            None
        }
    };

    let mut items = if cfg.dmenu {
        desktop::load_lines(io::stdin().lock()).map_err(|e| trf!("reading stdin: {e}", "lecture de stdin : {e}"))?
    } else {
        desktop::load_applications()
    };
    cfg.pins.apply(&mut items);

    let code = app::run(cfg, items)?;
    Ok(code as u8)
}
