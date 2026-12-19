//! Un jeu de la bibliothèque et son enregistrement (`games/<id>.json`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    /// Jeu Windows lancé avec Proton ou Wine dans un préfixe.
    #[default]
    Windows,
    /// Jeu Linux natif.
    Linux,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
    /// Une variable décochée est gardée mais pas transmise.
    pub enabled: bool,
}

impl EnvVar {
    pub fn new(key: &str, value: &str) -> Self {
        EnvVar { key: key.into(), value: value.into(), enabled: true }
    }
}

/// Réglages du lancement d'un jeu Windows et du système.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Pilote Wayland de Proton (`PROTON_ENABLE_WAYLAND`).
    pub wayland: bool,
    /// HDR (`PROTON_ENABLE_HDR`), avec le pilote Wayland.
    pub hdr: bool,
    pub esync: bool,
    pub fsync: bool,
    /// DXVK / VKD3D ; sinon WineD3D (`PROTON_USE_WINED3D`).
    pub dxvk: bool,
    /// NVAPI pour les cartes NVIDIA (DLSS…).
    pub nvapi: bool,
    pub mangohud: bool,
    pub gamemode: bool,
    /// Lance le jeu dans gamescope.
    pub gamescope: bool,
    /// Arguments de gamescope (`-W 1920 -H 1080 -f`…).
    pub gamescope_args: String,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            wayland: false,
            hdr: false,
            esync: true,
            fsync: true,
            dxvk: true,
            nvapi: false,
            mangohud: false,
            gamemode: false,
            gamescope: false,
            gamescope_args: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    /// Nom du fichier de configuration, unique : `baldurs-gate-3`, `baldurs-gate-3-2`…
    pub id: String,
    pub name: String,
    /// Identifiant du jeu sur lutris.net (bannières, scripts d'installation).
    pub slug: String,
    pub year: Option<u32>,
    pub platform: Platform,
    /// Exécutable du jeu : chemin absolu, ou relatif au préfixe (Windows)
    /// ou au dossier du jeu (Linux).
    pub exe: PathBuf,
    pub args: String,
    /// Dossier de travail ; vide : celui de l'exécutable.
    pub working_dir: Option<PathBuf>,
    /// Dossier du jeu (Linux) ; pour Windows, il vaut le préfixe s'il est vide.
    pub directory: Option<PathBuf>,
    /// Préfixe Wine (jeux Windows).
    pub prefix: PathBuf,
    /// Version de Proton/Wine (`DW-Proton Latest`…) ; vide : celle par défaut.
    pub runner: String,
    pub env: Vec<EnvVar>,
    /// Carte graphique du jeu (adresse PCI, `0000:06:00.0`) ; vide : celle des
    /// réglages ; `auto` : choix automatique du système.
    pub gpu: String,
    /// Remplacements de DLL : `xaudio2_7` → `native`…
    pub dll_overrides: Vec<(String, String)>,
    pub options: Options,
    /// Boutique d'origine (`gog`, `steam`…) et identifiant du jeu chez elle.
    pub service: String,
    pub service_id: String,
    /// Identifiant umu (`umu-1086940`) pour les correctifs protonfixes ; vide : automatique.
    pub umu_id: String,
    /// Script lutris.net qui a servi à l'installer.
    pub installer_slug: String,
    pub playtime_secs: f64,
    /// Dates en secondes depuis 1970 ; 0 : jamais.
    pub last_played: i64,
    pub installed_at: i64,
    /// Jeu Lutris importé (son identifiant dans `pga.db`), pour ne pas l'importer deux fois.
    pub lutris_id: Option<i64>,
}

impl Game {
    /// Exécutable avec son chemin complet.
    pub fn exe_path(&self) -> PathBuf {
        if self.exe.is_absolute() || self.exe.as_os_str().is_empty() {
            return self.exe.clone();
        }
        self.base_dir().join(&self.exe)
    }

    /// Dossier auquel l'exécutable relatif se rapporte.
    pub fn base_dir(&self) -> PathBuf {
        match (&self.directory, self.platform) {
            (Some(d), _) if !d.as_os_str().is_empty() => d.clone(),
            (_, Platform::Windows) => self.prefix.clone(),
            (_, Platform::Linux) => PathBuf::new(),
        }
    }

    /// Dossier de travail du lancement.
    pub fn work_dir(&self) -> PathBuf {
        match &self.working_dir {
            Some(d) if !d.as_os_str().is_empty() => d.clone(),
            _ => self.exe_path().parent().map(Path::to_path_buf).unwrap_or_else(paths::home),
        }
    }

    /// Dossier à ouvrir pour « Parcourir les fichiers ».
    pub fn browse_dir(&self) -> PathBuf {
        let exe_dir = self.exe_path().parent().map(Path::to_path_buf);
        exe_dir.filter(|d| d.is_dir()).unwrap_or_else(|| self.base_dir())
    }

    pub fn media_path(&self, kind: Media) -> PathBuf {
        paths::media_dir().join(format!("{}.{}", self.id, kind.file_suffix()))
    }

    pub fn has_media(&self, kind: Media) -> bool {
        self.media_path(kind).is_file()
    }

    /// Variables actives, à passer au lancement.
    pub fn active_env(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.env
            .iter()
            .filter(|v| v.enabled && !v.key.trim().is_empty())
            .map(|v| (v.key.trim().into(), v.value.clone()))
    }

    fn file(&self) -> PathBuf {
        paths::games_dir().join(format!("{}.json", self.id))
    }

    pub fn save(&self) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        paths::write_atomic(&self.file(), &json)
    }

    /// Retire le jeu de la bibliothèque (ses fichiers sur le disque restent).
    pub fn forget(&self) -> std::io::Result<()> {
        for kind in Media::ALL {
            let _ = std::fs::remove_file(self.media_path(kind));
        }
        std::fs::remove_file(self.file())
    }
}

/// Images d'un jeu. Le fichier garde son extension même si son contenu est
/// dans l'autre format (JPEG ou PNG) : il est reconnu à la lecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    /// Bannière horizontale (184×69 sur lutris.net).
    Banner,
    /// Jaquette verticale.
    Cover,
    /// Icône carrée (128×128 sur lutris.net).
    Icon,
}

impl Media {
    pub const ALL: [Media; 3] = [Media::Banner, Media::Cover, Media::Icon];

    fn file_suffix(self) -> &'static str {
        match self {
            Media::Banner => "banner.jpg",
            Media::Cover => "cover.jpg",
            Media::Icon => "icon.png",
        }
    }
}

/// Tous les jeux enregistrés, triés par nom.
pub fn load_all() -> Vec<Game> {
    let mut games = Vec::new();
    let Ok(entries) = std::fs::read_dir(paths::games_dir()) else { return games };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|d| serde_json::from_slice::<Game>(&d).map_err(|e| e.to_string()))
        {
            Ok(mut game) => {
                // Le nom du fichier fait foi.
                game.id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                games.push(game);
            }
            Err(e) => eprintln!("cellier: {}: {e}", path.display()),
        }
    }
    sort(&mut games);
    games
}

pub fn sort(games: &mut [Game]) {
    games.sort_by_cached_key(|g| sort_key(&g.name));
}

/// Clé de tri : sans « The » en tête, sans casse.
fn sort_key(name: &str) -> String {
    let lower = name.to_lowercase();
    lower.strip_prefix("the ").map(str::to_string).unwrap_or(lower)
}

/// Identifiant libre pour un nouveau jeu, tiré de son nom.
pub fn new_id(name: &str, taken: &[Game]) -> String {
    let base = paths::slugify(name);
    let exists = |id: &str| taken.iter().any(|g| g.id == id) || paths::games_dir().join(format!("{id}.json")).exists();
    if !exists(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !exists(id)).unwrap()
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_paths() {
        let mut g = Game {
            prefix: "/games/bg3".into(),
            exe: "drive_c/GOG Games/Baldurs Gate 3/bin/bg3.exe".into(),
            ..Default::default()
        };
        assert_eq!(g.exe_path(), Path::new("/games/bg3/drive_c/GOG Games/Baldurs Gate 3/bin/bg3.exe"));
        assert_eq!(g.work_dir(), Path::new("/games/bg3/drive_c/GOG Games/Baldurs Gate 3/bin"));
        g.platform = Platform::Linux;
        g.directory = Some("/games/hk".into());
        g.exe = "start.sh".into();
        assert_eq!(g.exe_path(), Path::new("/games/hk/start.sh"));
    }

    #[test]
    fn old_files_still_load() {
        let g: Game = serde_json::from_str(r#"{"name":"X","options":{"wayland":true}}"#).unwrap();
        assert!(g.options.wayland && g.options.dxvk);
        assert!(g.gpu.is_empty());
    }
}
