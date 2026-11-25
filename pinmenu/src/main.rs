//! pinmenu : lanceur d'applications Wayland façon dmenu/wmenu, avec des
//! applications épinglées toujours en tête des résultats.

mod app;
mod config;
mod desktop;
mod matcher;
mod pins;
mod render;
mod text;
mod ui;

use std::ffi::OsString;
use std::io;
use std::process::ExitCode;

use config::{CliAction, Config, NAME, VERSION};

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

    let mut items = if cfg.dmenu {
        desktop::load_lines(io::stdin().lock()).map_err(|e| format!("lecture de stdin : {e}"))?
    } else {
        desktop::load_applications()
    };
    cfg.pins.apply(&mut items);

    let code = app::run(cfg, items)?;
    Ok(code as u8)
}
