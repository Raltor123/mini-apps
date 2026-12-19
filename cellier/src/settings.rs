//! Réglages globaux (`~/.config/cellier/settings.json`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::game::{EnvVar, Options};
use crate::paths;
use crate::runner::{self, Kind, Runner};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Version de Proton/Wine des jeux qui n'en choisissent pas.
    pub default_runner: String,
    /// Dossier où créer les préfixes des nouveaux jeux.
    pub games_dir: PathBuf,
    /// Carte graphique des jeux qui n'en choisissent pas (adresse PCI) ; vide : automatique.
    pub gpu: String,
    /// Variables d'environnement de tous les jeux (celles du jeu passent après).
    pub env: Vec<EnvVar>,
    /// Options proposées pour un nouveau jeu.
    pub new_game: Options,
    /// `umu-run` choisi à la main ; vide : recherche automatique.
    pub umu: Option<PathBuf>,
    /// Supprimer les fichiers téléchargés une fois l'installation finie.
    pub clean_downloads: bool,
    /// Clé d'API de SteamGridDB, pour y chercher des images ; vide : pas de recherche.
    pub steamgriddb_key: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            default_runner: String::new(),
            games_dir: lutris_games_dir().unwrap_or_else(|| paths::home().join("Games")),
            gpu: String::new(),
            env: Vec::new(),
            new_game: Options::default(),
            umu: None,
            clean_downloads: true,
            steamgriddb_key: String::new(),
        }
    }
}

fn file() -> PathBuf {
    paths::config_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        let mut s: Settings =
            std::fs::read(file()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        if s.default_runner.is_empty() {
            s.default_runner = lutris_default_runner().unwrap_or_default();
        }
        s
    }

    pub fn save(&self) {
        let saved = serde_json::to_vec_pretty(self)
            .map_err(std::io::Error::other)
            .and_then(|j| paths::write_atomic(&file(), &j));
        if let Err(e) = saved {
            eprintln!("cellier: {}: {e}", file().display());
        }
    }

    /// La version par défaut si elle est installée, sinon le Proton le plus récent.
    pub fn default_runner<'a>(&self, runners: &'a [Runner]) -> Option<&'a Runner> {
        runners
            .iter()
            .find(|r| r.name == self.default_runner)
            .or_else(|| runners.iter().find(|r| r.kind == Kind::Proton))
            .or_else(|| runners.first())
    }

    pub fn umu(&self) -> Option<PathBuf> {
        self.umu.clone().filter(|p| p.is_file()).or_else(runner::find_umu)
    }
}

/// Valeur `clé: valeur` d'un petit fichier YAML de Lutris.
fn yaml_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let v = l.trim().strip_prefix(key)?.strip_prefix(':')?.trim();
        let v = v.trim_matches(|c| c == '\'' || c == '"');
        (!v.is_empty()).then(|| v.to_string())
    })
}

/// Dossier des jeux choisi dans Lutris (`system.yml`, `game_path`).
fn lutris_games_dir() -> Option<PathBuf> {
    let text = std::fs::read_to_string(paths::data_home().join("lutris/system.yml")).ok()?;
    yaml_value(&text, "game_path").map(PathBuf::from).filter(|p| p.is_dir())
}

/// Version de Wine par défaut de Lutris (`runners/wine.yml`, `version`).
fn lutris_default_runner() -> Option<String> {
    let text = std::fs::read_to_string(paths::data_home().join("lutris/runners/wine.yml")).ok()?;
    yaml_value(&text, "version")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_yaml() {
        let text = "wine:\n  version: DW-Proton Latest\nsystem:\n  game_path: '/run/media/x/Games'\n";
        assert_eq!(yaml_value(text, "version").as_deref(), Some("DW-Proton Latest"));
        assert_eq!(yaml_value(text, "game_path").as_deref(), Some("/run/media/x/Games"));
        assert_eq!(yaml_value(text, "wine"), None);
    }
}
