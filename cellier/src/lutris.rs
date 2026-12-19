//! Import des jeux installés avec Lutris : sa base `pga.db` (nom, dossier,
//! temps de jeu…), la configuration de chaque jeu (`games/<config>.yml` :
//! exécutable, préfixe, version de Wine, variables, DLL…) et ses images.
//! Lutris n'est pas modifié ; les préfixes sont repris tels quels.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::game::{EnvVar, Game, Media, Options, Platform};
use crate::paths;

pub fn data_dir() -> PathBuf {
    paths::data_home().join("lutris")
}

/// Un jeu trouvé dans Lutris, prêt à être importé.
pub struct Found {
    pub game: Game,
    /// Images de Lutris à copier : (sorte, fichier).
    pub media: Vec<(Media, PathBuf)>,
    /// Ce que cellier ne sait pas reprendre (runner non géré…).
    pub problem: Option<String>,
}

/// Jeux installés dans Lutris (lecture seule de `pga.db`).
pub fn scan() -> Result<Vec<Found>, String> {
    let dir = data_dir();
    let db = dir.join("pga.db");
    if !db.exists() {
        return Err(format!("{} : ?", db.display()));
    }
    let conn = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, slug, runner, directory, configpath, year, playtime, lastplayed, installed_at, \
             service, service_id, installer_slug FROM games WHERE installed = 1 ORDER BY name",
        )
        .map_err(|e| e.to_string())?;
    // Lutris n'est pas strict sur les types (une année peut valoir ''), d'où une lecture tolérante.
    let rows = stmt
        .query_map([], |r| {
            Ok(Row {
                id: int(r, 0).unwrap_or_default(),
                name: string(r, 1),
                slug: string(r, 2),
                runner: string(r, 3),
                directory: string(r, 4),
                configpath: string(r, 5),
                year: int(r, 6),
                playtime_h: real(r, 7).unwrap_or(0.0),
                lastplayed: int(r, 8).unwrap_or(0),
                installed_at: int(r, 9).unwrap_or(0),
                service: string(r, 10),
                service_id: string(r, 11),
                installer_slug: string(r, 12),
            })
        })
        .map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    for row in rows.flatten() {
        let config = read_yaml(&dir.join("games").join(format!("{}.yml", row.configpath))).unwrap_or(Value::Null);
        found.push(convert(&row, &config, &dir));
    }
    Ok(found)
}

fn cell(r: &rusqlite::Row, i: usize) -> rusqlite::types::Value {
    r.get(i).unwrap_or(rusqlite::types::Value::Null)
}

fn string(r: &rusqlite::Row, i: usize) -> String {
    use rusqlite::types::Value as V;
    match cell(r, i) {
        V::Text(s) => s,
        V::Integer(n) => n.to_string(),
        V::Real(x) => x.to_string(),
        _ => String::new(),
    }
}

fn int(r: &rusqlite::Row, i: usize) -> Option<i64> {
    use rusqlite::types::Value as V;
    match cell(r, i) {
        V::Integer(n) => Some(n),
        V::Real(x) => Some(x as i64),
        V::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn real(r: &rusqlite::Row, i: usize) -> Option<f64> {
    use rusqlite::types::Value as V;
    match cell(r, i) {
        V::Integer(n) => Some(n as f64),
        V::Real(x) => Some(x),
        V::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

struct Row {
    id: i64,
    name: String,
    slug: String,
    runner: String,
    directory: String,
    configpath: String,
    year: Option<i64>,
    playtime_h: f64,
    lastplayed: i64,
    installed_at: i64,
    service: String,
    service_id: String,
    installer_slug: String,
}

pub fn read_yaml(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).ok()?;
    serde_json::to_value(yaml).ok()
}

/// Texte d'une valeur YAML, qu'elle soit une chaîne, un nombre ou un booléen.
pub fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Booléen Lutris : `true`, `'1'`, `on`…
fn flag(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.to_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        Value::Number(n) => Some(n.as_i64() != Some(0)),
        _ => None,
    }
}

fn path_of(v: &Value) -> Option<PathBuf> {
    text(v).filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Paires clé/valeur d'une table YAML (variables, DLL).
pub fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_object().map_or_else(Vec::new, |m| m.iter().map(|(k, v)| (k.clone(), text(v).unwrap_or_default())).collect())
}

fn convert(row: &Row, config: &Value, lutris_dir: &Path) -> Found {
    let g = &config["game"];
    let wine = &config["wine"];
    let system = &config["system"];
    let mut problem = None;
    let platform = match row.runner.as_str() {
        "wine" => Platform::Windows,
        "linux" => Platform::Linux,
        other => {
            problem = Some(format!("runner “{other}”"));
            Platform::Linux
        }
    };
    let directory = Some(PathBuf::from(&row.directory)).filter(|d| !d.as_os_str().is_empty());
    let prefix = path_of(&g["prefix"]).or_else(|| directory.clone()).unwrap_or_default();
    let mut options = Options::default();
    if let Some(b) = flag(&wine["esync"]) {
        options.esync = b;
    }
    if let Some(b) = flag(&wine["fsync"]) {
        options.fsync = b;
    }
    if let Some(b) = flag(&wine["dxvk"]) {
        options.dxvk = b;
    }
    if let Some(b) = flag(&wine["dxvk_nvapi"]) {
        options.nvapi = b;
    }
    options.wayland = text(&wine["Graphics"]).as_deref() == Some("wayland");
    options.mangohud = flag(&system["mangohud"]).unwrap_or(false);
    options.gamemode = flag(&system["gamemode"]).unwrap_or(false);
    options.gamescope = flag(&system["gamescope"]).unwrap_or(false);
    options.gamescope_args = gamescope_args(system);
    let mut env: Vec<EnvVar> = pairs(&system["env"]).into_iter().map(|(k, v)| EnvVar::new(&k, &v)).collect();
    // Variable que Lutris met pour le pilote Wayland : elle devient l'option.
    if let Some(i) = env.iter().position(|v| v.key == "PROTON_ENABLE_WAYLAND" && v.value == "1") {
        env.remove(i);
        options.wayland = true;
    }
    let game = Game {
        id: String::new(),
        name: row.name.clone(),
        slug: row.slug.clone(),
        year: row.year.and_then(|y| u32::try_from(y).ok()).filter(|&y| y > 0),
        platform,
        exe: path_of(&g["exe"]).unwrap_or_default(),
        args: text(&g["args"]).unwrap_or_default(),
        working_dir: path_of(&g["working_dir"]),
        directory: if platform == Platform::Linux || directory.as_ref() != Some(&prefix) { directory } else { None },
        prefix: if platform == Platform::Windows { prefix } else { PathBuf::new() },
        runner: text(&wine["version"]).unwrap_or_default(),
        env,
        gpu: String::new(),
        dll_overrides: pairs(&wine["overrides"]),
        options,
        service: row.service.clone(),
        service_id: row.service_id.clone(),
        umu_id: String::new(),
        installer_slug: row.installer_slug.clone(),
        playtime_secs: row.playtime_h * 3600.0,
        last_played: row.lastplayed,
        installed_at: row.installed_at,
        lutris_id: Some(row.id),
    };
    let mut media = Vec::new();
    for (kind, folder) in [(Media::Banner, "banners"), (Media::Cover, "coverart")] {
        let file = lutris_dir.join(folder).join(format!("{}.jpg", row.slug));
        if file.is_file() {
            media.push((kind, file));
        }
    }
    // Les icônes de Lutris sont dans le thème d'icônes de l'utilisateur.
    let icon = crate::paths::data_home().join(format!("icons/hicolor/128x128/apps/lutris_{}.png", row.slug));
    if icon.is_file() {
        media.push((Media::Icon, icon));
    }
    Found { game, media, problem }
}

/// Arguments de gamescope tirés des options Lutris.
fn gamescope_args(system: &Value) -> String {
    let mut args = Vec::new();
    let res =
        |key: &str| text(&system[key]).and_then(|r| r.split_once('x').map(|(w, h)| (w.to_string(), h.to_string())));
    if let Some((w, h)) = res("gamescope_game_res") {
        args.extend(["-w".into(), w, "-h".into(), h]);
    }
    if let Some((w, h)) = res("gamescope_output_res") {
        args.extend(["-W".into(), w, "-H".into(), h]);
    }
    if let Some(mode) = text(&system["gamescope_window_mode"]).filter(|m| !m.is_empty()) {
        args.push(mode);
    }
    if let Some(fps) = text(&system["gamescope_fps_limiter"]).filter(|f| !f.is_empty()) {
        args.extend(["-r".into(), fps]);
    }
    if let Some(extra) = text(&system["gamescope_flags"]).filter(|f| !f.is_empty()) {
        args.push(extra);
    }
    args.join(" ")
}

/// Ajoute à la bibliothèque un jeu trouvé dans Lutris.
pub fn import(found: &Found, library: &[Game]) -> std::io::Result<Game> {
    let mut game = found.game.clone();
    game.id = crate::game::new_id(&game.name, library);
    for (kind, file) in &found.media {
        let dest = game.media_path(*kind);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(file, dest)?;
    }
    game.save()?;
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(runner: &str, directory: &str) -> Row {
        Row {
            id: 5,
            name: "Cyberpunk 2077".into(),
            slug: "cyberpunk-2077".into(),
            runner: runner.into(),
            directory: directory.into(),
            configpath: "x".into(),
            year: Some(2020),
            playtime_h: 1.5,
            lastplayed: 10,
            installed_at: 5,
            service: "gog".into(),
            service_id: "1423049311".into(),
            installer_slug: "cyberpunk-2077-gog".into(),
        }
    }

    #[test]
    fn wine_game() {
        let yaml = r#"
game:
  arch: win64
  exe: /g/cp/drive_c/GOG Games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe
  gogid: '1423049311'
  prefix: /g/cp
system:
  env:
    PROTON_ENABLE_WAYLAND: '1'
    VKD3D_CONFIG: dxr11
  gamescope: true
  gamescope_game_res: 1920x1080
  gamescope_window_mode: -b
wine:
  overrides:
    xaudio2_7: native
"#;
        let config: Value =
            serde_json::to_value(serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml).unwrap()).unwrap();
        let f = convert(&row("wine", "/g/cp"), &config, Path::new("/nowhere"));
        let g = f.game;
        assert!(f.problem.is_none());
        assert_eq!(g.platform, Platform::Windows);
        assert_eq!(g.prefix, Path::new("/g/cp"));
        assert_eq!(g.directory, None);
        assert_eq!(g.exe_path(), Path::new("/g/cp/drive_c/GOG Games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe"));
        assert!(g.options.wayland && g.options.gamescope);
        assert_eq!(g.options.gamescope_args, "-w 1920 -h 1080 -b");
        assert_eq!(g.env, vec![EnvVar::new("VKD3D_CONFIG", "dxr11")]);
        assert_eq!(g.dll_overrides, vec![("xaudio2_7".to_string(), "native".to_string())]);
        assert_eq!(g.playtime_secs, 5400.0);
    }

    #[test]
    fn linux_game() {
        let config: Value = serde_json::json!({"game": {"exe": "start.sh"}});
        let g = convert(&row("linux", "/g/hk"), &config, Path::new("/nowhere")).game;
        assert_eq!(g.platform, Platform::Linux);
        assert_eq!(g.exe_path(), Path::new("/g/hk/start.sh"));
    }
}

/// `cargo test scan_installed -- --ignored --nocapture` : ce que donnerait l'import ici.
#[cfg(test)]
#[test]
#[ignore]
fn scan_installed() {
    for f in scan().unwrap() {
        let g = &f.game;
        println!(
            "{} | {:?} | runner={:?} | exe={} ({}) | env={:?} | dll={:?} | wl={} gs={} {:?} | media={} | {:?}",
            g.name,
            g.platform,
            g.runner,
            g.exe_path().display(),
            if g.exe_path().exists() { "ok" } else { "MISSING" },
            g.env,
            g.dll_overrides,
            g.options.wayland,
            g.options.gamescope,
            g.options.gamescope_args,
            f.media.len(),
            f.problem
        );
    }
}
