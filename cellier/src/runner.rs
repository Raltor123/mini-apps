//! Versions de Proton et de Wine installées, et commandes pour lancer un
//! programme Windows dans un préfixe.
//!
//! Comme Lutris, un Proton (DW-Proton, GE-Proton, Proton de Steam…) est
//! lancé par umu (`umu-run`), qui fournit le runtime Steam et applique les
//! correctifs de protonfixes ; le préfixe donné est utilisé tel quel (umu y
//! met un lien `pfx -> .`), ce qui le rend compatible avec ceux de Lutris.
//! Sans umu, le `wine` du Proton est lancé directement (moins fiable).
//! Un Wine classique (système ou build Lutris) est lancé directement.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Proton,
    Wine,
}

#[derive(Clone, Debug)]
pub struct Runner {
    /// Identifiant retenu dans la configuration des jeux : le nom du
    /// dossier (`DW-Proton Latest`, `GE-Proton10-25`…) ou `system`.
    pub name: String,
    pub kind: Kind,
    /// Proton : le dossier qui contient le script `proton`. Wine : le
    /// dossier qui contient `bin/wine`.
    pub dir: PathBuf,
    /// D'où vient cette version : `Steam`, `Lutris`, `système`.
    pub source: &'static str,
}

/// Nom de la version « Wine du système ».
pub const SYSTEM: &str = "system";

impl Runner {
    /// Dossier des exécutables wine (`files/bin` ou `dist/bin` dans un Proton).
    pub fn bin_dir(&self) -> PathBuf {
        match self.kind {
            Kind::Wine => self.dir.join("bin"),
            Kind::Proton => ["files", "dist"]
                .iter()
                .map(|d| self.dir.join(d).join("bin"))
                .find(|p| p.join("wine").exists())
                .unwrap_or_else(|| self.dir.join("files/bin")),
        }
    }

    pub fn wine(&self) -> PathBuf {
        self.bin_dir().join("wine")
    }

    pub fn wineserver(&self) -> PathBuf {
        self.bin_dir().join("wineserver")
    }

    /// Version précise, lue dans le fichier `version` d'un Proton
    /// (`1796092967 dwproton-11.0-18` → `dwproton-11.0-18`).
    pub fn version(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.dir.join("version")).ok()?;
        let v = text.split_whitespace().last()?.to_string();
        (v != self.name).then_some(v)
    }

    pub fn label(&self) -> String {
        match self.version() {
            Some(v) => format!("{} ({v})", self.name),
            None => self.name.clone(),
        }
    }
}

/// Toutes les versions trouvées, Proton d'abord, les plus récentes en tête,
/// la version du système en dernier.
pub fn detect() -> Vec<Runner> {
    let data = paths::data_home();
    let home = paths::home();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |dir: &Path, source: &'static str, found: &mut Vec<Runner>| {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        // Dans chaque dossier, les versions les plus récentes d'abord.
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by(|a, b| natural_cmp(&b.file_name().to_string_lossy(), &a.file_name().to_string_lossy()));
        for entry in entries {
            let path = entry.path();
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = if path.join("proton").is_file() {
                Kind::Proton
            } else if path.join("bin/wine").is_file() {
                Kind::Wine
            } else {
                continue;
            };
            if seen.insert(canonical) && !found.iter().any(|r: &Runner| r.name == name) {
                found.push(Runner { name, kind, dir: path, source });
            }
        }
    };
    for dir in [
        data.join("Steam/compatibilitytools.d"),
        home.join(".steam/root/compatibilitytools.d"),
        home.join(".steam/steam/compatibilitytools.d"),
    ] {
        add(&dir, "Steam", &mut found);
    }
    for lib in steam_libraries() {
        add(&lib.join("steamapps/common"), "Steam", &mut found);
    }
    add(&data.join("lutris/runners/proton"), "Lutris", &mut found);
    add(&data.join("lutris/runners/wine"), "Lutris", &mut found);
    // Proton d'abord ; sinon l'ordre des dossiers : versions ajoutées à la main
    // (compatibilitytools.d), puis celles de Steam, puis celles de Lutris.
    found.sort_by_key(|r| r.kind != Kind::Proton);
    if let Some(wine) = find_in_path("wine")
        && let Some(root) = wine.parent().and_then(Path::parent)
    {
        found.push(Runner { name: SYSTEM.into(), kind: Kind::Wine, dir: root.to_path_buf(), source: "system" });
    }
    found
}

/// Bibliothèques Steam (`steamapps/libraryfolders.vdf`), pour leurs Proton.
fn steam_libraries() -> Vec<PathBuf> {
    let steam = paths::data_home().join("Steam");
    let mut libs = vec![steam.clone()];
    if let Ok(text) = std::fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")) {
        for line in text.lines() {
            let parts: Vec<&str> = line.split('"').collect();
            // Ligne `"path"		"/chemin"` : ["\t\t", "path", "\t\t", "/chemin", ""].
            if parts.len() >= 4 && parts[1] == "path" {
                let p = PathBuf::from(parts[3].replace("\\\\", "\\"));
                if !libs.contains(&p) {
                    libs.push(p);
                }
            }
        }
    }
    libs
}

/// Compare `GE-Proton10-9` et `GE-Proton10-25` en tenant compte des nombres.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn chunks(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((d, chunk)) if *d == digit => chunk.push(c),
                _ => out.push((digit, c.to_string())),
            }
        }
        out
    }
    let (ca, cb) = (chunks(a), chunks(b));
    for (x, y) in ca.iter().zip(&cb) {
        let ord = match (x.0, y.0) {
            (true, true) => {
                let (nx, ny) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
                nx.len().cmp(&ny.len()).then_with(|| nx.cmp(ny))
            }
            _ => x.1.to_lowercase().cmp(&y.1.to_lowercase()),
        };
        if ord.is_ne() {
            return ord;
        }
    }
    ca.len().cmp(&cb.len())
}

pub fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(program)).find(|p| is_executable(p))
}

pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `umu-run` : celui du système, sinon celui que Lutris télécharge.
pub fn find_umu() -> Option<PathBuf> {
    if let Some(p) = find_in_path("umu-run") {
        return Some(p);
    }
    let mut candidates: Vec<PathBuf> =
        ["/usr/share", "/usr/local/share", "/opt"].iter().map(|d| Path::new(d).join("umu/umu-run")).collect();
    candidates.push(paths::data_home().join("lutris/runtime/umu/umu-run"));
    candidates.into_iter().find(|p| p.is_file())
}

/// `winetricks` : celui du système, sinon celui de Lutris.
pub fn find_winetricks() -> Option<PathBuf> {
    find_in_path("winetricks")
        .or_else(|| Some(paths::data_home().join("lutris/runtime/winetricks/winetricks")).filter(|p| p.is_file()))
}

/// Ce qu'on lance dans le préfixe.
#[derive(Clone, Debug)]
pub enum Program {
    /// Un fichier Windows (`.exe`, `.msi`, `.bat`) avec ses arguments.
    File(PathBuf, Vec<String>),
    /// Un programme fourni par Wine : `winecfg`, `regedit`, `cmd`, `explorer`…
    Builtin(String, Vec<String>),
    /// Winetricks avec ses arguments (sans argument : son interface).
    Winetricks(Vec<String>),
    /// Crée (ou met à jour) le préfixe.
    CreatePrefix,
}

/// Contexte de lancement : quelle version, quel préfixe, quel environnement.
#[derive(Clone, Debug)]
pub struct Launch {
    pub runner: Runner,
    pub prefix: PathBuf,
    /// Variables d'environnement en plus (réglages globaux puis du jeu).
    pub env: Vec<(String, String)>,
    /// `umu-run` ; `None` : Proton est lancé sans umu.
    pub umu: Option<PathBuf>,
    /// Identifiant umu du jeu (`umu-1086940`…), pour les correctifs de protonfixes.
    pub game_id: String,
    /// Boutique d'origine pour umu (`gog`, `egs`…), facultatif.
    pub store: String,
    /// Un autre programme tourne déjà dans ce préfixe : ne pas le réinitialiser.
    pub prefix_busy: bool,
}

impl Launch {
    /// Commande qui lance `program` ; les variables d'environnement sont
    /// déjà en place, il reste à choisir le dossier de travail et les sorties.
    pub fn command(&self, program: &Program) -> Result<Command, String> {
        let mut cmd;
        let mut env: Vec<(String, OsString)> = vec![("WINEPREFIX".into(), self.prefix.clone().into())];
        match (self.runner.kind, &self.umu) {
            (Kind::Proton, Some(umu)) => {
                cmd = Command::new(umu);
                env.push(("PROTONPATH".into(), self.runner.dir.clone().into()));
                env.push(("WINEARCH".into(), "win64".into()));
                let game_id = if self.game_id.is_empty() { "umu-default" } else { &self.game_id };
                env.push(("GAMEID".into(), game_id.into()));
                if !self.store.is_empty() {
                    env.push(("STORE".into(), self.store.clone().into()));
                }
                let verb = match program {
                    Program::CreatePrefix => "run",
                    _ if self.prefix_busy => "runinprefix",
                    // Applique protonfixes et attend la fin de tous les processus du préfixe.
                    _ => "waitforexitandrun",
                };
                env.push(("PROTON_VERB".into(), verb.into()));
                match program {
                    Program::File(file, args) => {
                        add_file_args(&mut cmd, file);
                        cmd.args(args);
                    }
                    Program::Builtin(name, args) => {
                        cmd.arg(name).args(args);
                    }
                    Program::Winetricks(args) => {
                        cmd.arg("winetricks").args(args);
                    }
                    Program::CreatePrefix => {
                        cmd.arg("createprefix");
                    }
                }
            }
            _ => {
                let wine = self.runner.wine();
                if !wine.exists() {
                    return Err(format!("{} : {}", self.runner.name, wine.display()));
                }
                env.push(("WINE".into(), wine.clone().into()));
                env.push(("WINESERVER".into(), self.runner.wineserver().into()));
                if self.runner.kind == Kind::Proton {
                    env.push(("WINEARCH".into(), "win64".into()));
                }
                match program {
                    Program::File(file, args) => {
                        cmd = Command::new(&wine);
                        add_file_args(&mut cmd, file);
                        cmd.args(args);
                    }
                    Program::Builtin(name, args) => {
                        cmd = Command::new(&wine);
                        cmd.arg(name).args(args);
                    }
                    Program::Winetricks(args) => {
                        let wt = find_winetricks().ok_or("winetricks")?;
                        cmd = Command::new(wt);
                        cmd.args(args);
                    }
                    Program::CreatePrefix => {
                        cmd = Command::new(self.runner.bin_dir().join("wineboot"));
                        cmd.arg("-u");
                    }
                }
            }
        }
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        // Les valeurs propres au lancement passent après celles de l'utilisateur.
        for (k, v) in env {
            cmd.env(k, v);
        }
        Ok(cmd)
    }

    /// `wineserver -k` : arrête tout ce qui tourne dans le préfixe.
    pub fn kill_command(&self) -> Command {
        let mut cmd = Command::new(self.runner.wineserver());
        cmd.arg("-k").env("WINEPREFIX", &self.prefix);
        cmd
    }

    /// `wineserver -w` : attend que tout ce qui tourne dans le préfixe s'arrête.
    pub fn wait_command(&self) -> Command {
        let mut cmd = Command::new(self.runner.wineserver());
        cmd.arg("-w").env("WINEPREFIX", &self.prefix);
        cmd
    }

    /// Avec Wine (sans umu), `wine` rend la main avant la fin des processus
    /// lancés par le programme : il faut attendre `wineserver -w` en plus.
    pub fn needs_wait(&self) -> bool {
        !(self.runner.kind == Kind::Proton && self.umu.is_some())
    }
}

/// Ajoute le fichier à lancer : `msiexec /i` pour un `.msi`, `cmd /c` pour
/// un `.bat`, `start /unix` pour un raccourci `.lnk`.
fn add_file_args(cmd: &mut Command, file: &Path) {
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "msi" => cmd.args(["msiexec", "/i"]).arg(file),
        "bat" | "cmd" => cmd.args(["cmd", "/c"]).arg(file),
        "lnk" => cmd.args(["start", "/wait", "/unix"]).arg(file),
        _ => cmd.arg(file),
    };
}

/// Le préfixe existe déjà (Wine l'a initialisé).
pub fn prefix_exists(prefix: &Path) -> bool {
    prefix.join("system.reg").is_file() && prefix.join("user.reg").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("GE-Proton10-9", "GE-Proton10-25"), Ordering::Less);
        assert_eq!(natural_cmp("Proton 9.0", "Proton 10.0"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ABC"), Ordering::Equal);
    }

    fn launch(kind: Kind, umu: Option<&str>) -> Launch {
        Launch {
            runner: Runner { name: "P".into(), kind, dir: "/p".into(), source: "Steam" },
            prefix: "/games/x".into(),
            env: vec![("PROTON_VERB".into(), "user".into()), ("A".into(), "1".into())],
            umu: umu.map(PathBuf::from),
            game_id: String::new(),
            store: "gog".into(),
            prefix_busy: false,
        }
    }

    fn envs(cmd: &Command) -> Vec<(String, String)> {
        cmd.get_envs()
            .map(|(k, v)| (k.to_string_lossy().into(), v.unwrap_or_default().to_string_lossy().into()))
            .collect()
    }

    #[test]
    fn proton_goes_through_umu() {
        let cmd = launch(Kind::Proton, Some("/u/umu-run"))
            .command(&Program::File("/g/setup.msi".into(), vec!["/q".into()]))
            .unwrap();
        assert_eq!(cmd.get_program(), "/u/umu-run");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["msiexec", "/i", "/g/setup.msi", "/q"]);
        let env = envs(&cmd);
        assert!(env.contains(&("PROTONPATH".into(), "/p".into())));
        assert!(env.contains(&("WINEPREFIX".into(), "/games/x".into())));
        assert!(env.contains(&("GAMEID".into(), "umu-default".into())));
        assert!(env.contains(&("STORE".into(), "gog".into())));
        assert!(env.contains(&("A".into(), "1".into())));
        // La valeur calculée l'emporte sur celle de l'utilisateur.
        assert!(env.contains(&("PROTON_VERB".into(), "waitforexitandrun".into())));
    }
}
