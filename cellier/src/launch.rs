//! Lancement des jeux et des outils Wine, suivi du temps de jeu.

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Instant;

use crate::game::{Game, Options, Platform};
use crate::gpu;
use crate::i18n::{tr, trf};
use crate::paths;
use crate::runner::{Kind, Launch, Program, Runner};
use crate::settings::Settings;
use crate::util::split_args;

/// La version de Proton/Wine d'un jeu (ou celle par défaut).
pub fn runner_for<'a>(name: &str, settings: &Settings, runners: &'a [Runner]) -> Result<&'a Runner, String> {
    if name.is_empty() {
        return settings
            .default_runner(runners)
            .ok_or_else(|| tr!("No Proton or Wine found", "Aucun Proton ni Wine trouvé").into());
    }
    runners
        .iter()
        .find(|r| r.name == name)
        .ok_or_else(|| trf!("“{name}” is not installed", "« {name} » n'est pas installé"))
}

/// Variables tirées des options : Wayland, esync, DXVK…
pub fn options_env(o: &Options, kind: Kind) -> Vec<(String, String)> {
    let mut env = Vec::new();
    let mut set = |k: &str, v: &str| env.push((k.to_string(), v.to_string()));
    if kind == Kind::Proton {
        if o.wayland {
            set("PROTON_ENABLE_WAYLAND", "1");
            if o.hdr {
                set("PROTON_ENABLE_HDR", "1");
            }
        }
        if !o.esync {
            set("PROTON_NO_ESYNC", "1");
        }
        if !o.fsync {
            set("PROTON_NO_FSYNC", "1");
        }
        if !o.dxvk {
            set("PROTON_USE_WINED3D", "1");
        }
        if o.nvapi {
            set("PROTON_ENABLE_NVAPI", "1");
        }
    } else {
        set("WINEESYNC", if o.esync { "1" } else { "0" });
        set("WINEFSYNC", if o.fsync { "1" } else { "0" });
    }
    if o.nvapi {
        set("DXVK_ENABLE_NVAPI", "1");
    }
    if o.hdr {
        set("DXVK_HDR", "1");
    }
    env
}

/// Variables qui envoient le jeu sur sa carte graphique (celle du jeu, sinon
/// celle des réglages) ; aucune pour le choix automatique.
pub fn gpu_env(game: &Game, settings: &Settings) -> Vec<(String, String)> {
    let slot = gpu::effective(&game.gpu, &settings.gpu);
    if slot.is_empty() {
        return Vec::new();
    }
    gpu::env_for(slot, &gpu::scan())
}

/// `xaudio2_7=n,b;d3d9=b` pour `WINEDLLOVERRIDES`.
pub fn dll_overrides_env(overrides: &[(String, String)]) -> Option<String> {
    let parts: Vec<String> = overrides
        .iter()
        .filter(|(dll, _)| !dll.trim().is_empty())
        .map(|(dll, mode)| {
            let mode = match mode.trim() {
                "native" => "n",
                "builtin" => "b",
                "native,builtin" | "native, builtin" => "n,b",
                "builtin,native" | "builtin, native" => "b,n",
                "disabled" => "",
                m => m,
            };
            format!("{}={mode}", dll.trim())
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(";"))
}

/// Contexte Wine d'un jeu : sa version, son préfixe, son environnement complet.
pub fn wine_context(game: &Game, settings: &Settings, runners: &[Runner], busy: bool) -> Result<Launch, String> {
    let runner = runner_for(&game.runner, settings, runners)?.clone();
    // La carte graphique d'abord : les variables des réglages et du jeu peuvent la remplacer.
    let mut env = gpu_env(game, settings);
    env.extend(options_env(&game.options, runner.kind));
    if let Some(o) = dll_overrides_env(&game.dll_overrides) {
        env.push(("WINEDLLOVERRIDES".into(), o));
    }
    env.extend(
        settings.env.iter().filter(|v| v.enabled && !v.key.is_empty()).map(|v| (v.key.clone(), v.value.clone())),
    );
    env.extend(game.active_env());
    let umu_id = if game.umu_id.is_empty() { umu_id_for(game) } else { game.umu_id.clone() };
    Ok(Launch {
        runner,
        prefix: game.prefix.clone(),
        env,
        umu: settings.umu(),
        game_id: umu_id,
        store: game.service.clone(),
        prefix_busy: busy,
    })
}

/// Identifiant umu (base umu-database fournie avec Lutris) pour la boutique
/// et l'identifiant du jeu ; `umu-default` si le jeu n'y est pas.
fn umu_id_for(game: &Game) -> String {
    let fallback = String::new();
    if game.service.is_empty() || game.service_id.is_empty() {
        return fallback;
    }
    let path = paths::data_home().join("lutris/runtime/umu-games/umu-games.json");
    let Ok(data) = std::fs::read(path) else { return fallback };
    let Ok(serde_json::Value::Array(list)) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return fallback;
    };
    list.iter()
        .find(|e| e["store"].as_str() == Some(&game.service) && e["appid"].as_str() == Some(&game.service_id))
        .and_then(|e| e["umu_id"].as_str())
        .map_or(fallback, str::to_string)
}

/// Commande complète du jeu, enveloppes comprises (gamemode, MangoHud, gamescope).
pub fn game_command(game: &Game, settings: &Settings, runners: &[Runner], busy: bool) -> Result<Command, String> {
    let exe = game.exe_path();
    if game.exe.as_os_str().is_empty() {
        return Err(tr!("No executable chosen", "Aucun exécutable choisi").into());
    }
    if !exe.exists() {
        return Err(trf!("{} does not exist", "{} n'existe pas", exe.display()));
    }
    let args = split_args(&game.args);
    let mut cmd = match game.platform {
        Platform::Windows => wine_context(game, settings, runners, busy)?.command(&Program::File(exe, args))?,
        Platform::Linux => {
            let mut cmd = Command::new(&exe);
            cmd.args(args);
            cmd.envs(gpu_env(game, settings));
            cmd.envs(settings.env.iter().filter(|v| v.enabled && !v.key.is_empty()).map(|v| (&v.key, &v.value)));
            cmd.envs(game.active_env());
            cmd
        }
    };
    cmd.current_dir(game.work_dir());
    Ok(wrap(cmd, &game.options))
}

/// Ajoute gamemoderun, mangohud et gamescope devant la commande.
fn wrap(cmd: Command, o: &Options) -> Command {
    let mut argv: Vec<std::ffi::OsString> = Vec::new();
    if o.gamemode && crate::runner::find_in_path("gamemoderun").is_some() {
        argv.push("gamemoderun".into());
    }
    if o.gamescope {
        argv.push("gamescope".into());
        argv.extend(split_args(&o.gamescope_args).into_iter().map(Into::into));
        argv.push("--".into());
    }
    if o.mangohud {
        argv.push("mangohud".into());
    }
    if argv.is_empty() {
        return cmd;
    }
    argv.push(cmd.get_program().to_owned());
    argv.extend(cmd.get_args().map(ToOwned::to_owned));
    let mut wrapped = Command::new(&argv[0]);
    wrapped.args(&argv[1..]);
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => wrapped.env(k, v),
            None => wrapped.env_remove(k),
        };
    }
    if let Some(dir) = cmd.get_current_dir() {
        wrapped.current_dir(dir);
    }
    wrapped
}

/// Lance une commande dans son propre groupe de processus, sorties vers `log`.
pub fn spawn_logged(mut cmd: Command, log: &Path) -> std::io::Result<Child> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let out = File::create(log)?;
    let err = out.try_clone()?;
    cmd.stdin(Stdio::null()).stdout(out).stderr(err).process_group(0);
    cmd.spawn()
}

pub fn log_path(game_id: &str) -> PathBuf {
    paths::logs_dir().join(format!("{game_id}.log"))
}

/// Fin d'un jeu : son identifiant, la durée de la partie, le code de sortie.
pub struct Ended {
    pub game_id: String,
    pub seconds: f64,
    pub status: Option<i32>,
}

/// Jeux en cours d'exécution, lancés depuis cette fenêtre.
#[derive(Default)]
pub struct Running {
    /// Identifiant du jeu → (groupe de processus, préfixe, début).
    pub games: HashMap<String, (u32, PathBuf, Instant)>,
}

impl Running {
    pub fn is_running(&self, id: &str) -> bool {
        self.games.contains_key(id)
    }

    pub fn prefix_busy(&self, prefix: &Path) -> bool {
        self.games.values().any(|(_, p, _)| p == prefix)
    }

    /// Lance le jeu ; un fil attend sa fin et l'annonce sur `done`.
    pub fn start(
        &mut self,
        game: &Game,
        settings: &Settings,
        runners: &[Runner],
        done: Sender<Ended>,
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        let busy = game.platform == Platform::Windows && self.prefix_busy(&game.prefix);
        let cmd = game_command(game, settings, runners, busy)?;
        let mut child = spawn_logged(cmd, &log_path(&game.id)).map_err(|e| e.to_string())?;
        let started = Instant::now();
        self.games.insert(game.id.clone(), (child.id(), game.prefix.clone(), started));
        let id = game.id.clone();
        std::thread::spawn(move || {
            let status = child.wait().ok().and_then(|s| s.code());
            let _ = done.send(Ended { game_id: id, seconds: started.elapsed().as_secs_f64(), status });
            wake();
        });
        Ok(())
    }

    /// Arrête le jeu : signal au groupe de processus, puis `wineserver -k`.
    pub fn stop(&self, game: &Game, settings: &Settings, runners: &[Runner]) {
        if let Some(&(pgid, _, _)) = self.games.get(&game.id) {
            // SAFETY : simple envoi de signal à un groupe de processus que l'on a créé.
            unsafe { libc::kill(-(pgid as i32), libc::SIGTERM) };
        }
        if game.platform == Platform::Windows
            && let Ok(ctx) = wine_context(game, settings, runners, true)
        {
            let _ = ctx.kill_command().stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }

    pub fn finished(&mut self, id: &str) {
        self.games.remove(id);
    }
}

/// Lance un outil Wine (winecfg, regedit, winetricks…) dans le préfixe du jeu, sans attendre.
pub fn run_tool(launch: &Launch, program: &Program, log_name: &str) -> Result<(), String> {
    let mut cmd = launch.command(program)?;
    cmd.current_dir(if launch.prefix.is_dir() { launch.prefix.clone() } else { paths::home() });
    let mut child = spawn_logged(cmd, &paths::logs_dir().join(format!("{log_name}.log"))).map_err(|e| e.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides() {
        let o = vec![("xaudio2_7".to_string(), "native".to_string()), ("d3d9".into(), "n,b".into())];
        assert_eq!(dll_overrides_env(&o).as_deref(), Some("xaudio2_7=n;d3d9=n,b"));
        assert_eq!(dll_overrides_env(&[]), None);
    }

    #[test]
    fn no_card_chosen_adds_no_variables() {
        let settings = Settings::default();
        assert!(gpu_env(&Game::default(), &settings).is_empty());
        let auto = Game { gpu: gpu::AUTO.into(), ..Default::default() };
        let forced = Settings { gpu: "0000:03:00.0".into(), ..Default::default() };
        assert!(gpu_env(&auto, &forced).is_empty());
    }

    #[test]
    fn wrappers_keep_env() {
        let mut cmd = Command::new("umu-run");
        cmd.arg("game.exe").env("WINEPREFIX", "/p");
        let o =
            Options { gamescope: true, gamescope_args: "-W 1920 -H 1080".into(), mangohud: true, ..Default::default() };
        let w = wrap(cmd, &o);
        assert_eq!(w.get_program(), "gamescope");
        let args: Vec<_> = w.get_args().collect();
        assert_eq!(args, ["-W", "1920", "-H", "1080", "--", "mangohud", "umu-run", "game.exe"]);
        assert_eq!(w.get_envs().count(), 1);
    }
}
