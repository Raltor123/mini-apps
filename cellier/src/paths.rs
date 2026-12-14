//! Emplacements des fichiers de cellier (convention XDG) :
//!
//! - `$XDG_CONFIG_HOME/cellier/` : réglages et langue ;
//! - `$XDG_DATA_HOME/cellier/games/` : un fichier JSON par jeu ;
//! - `$XDG_DATA_HOME/cellier/installs/` : installations en cours (reprenables) ;
//! - `$XDG_DATA_HOME/cellier/media/` : bannières, jaquettes et icônes ;
//! - `$XDG_CACHE_HOME/cellier/` : téléchargements des installateurs, journaux.

use std::env;
use std::path::{Path, PathBuf};

const APP: &str = "cellier";

pub fn home() -> PathBuf {
    env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
}

/// `~/.local/share`, ou `$XDG_DATA_HOME`.
pub fn data_home() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join(APP)
}

pub fn data_dir() -> PathBuf {
    data_home().join(APP)
}

pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join(APP)
}

pub fn games_dir() -> PathBuf {
    data_dir().join("games")
}

pub fn installs_dir() -> PathBuf {
    data_dir().join("installs")
}

pub fn media_dir() -> PathBuf {
    data_dir().join("media")
}

pub fn logs_dir() -> PathBuf {
    cache_dir().join("logs")
}

/// Écrit un fichier en passant par un fichier temporaire, pour ne jamais
/// laisser un fichier à moitié écrit (coupure, plantage).
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Remplace le dossier personnel en tête de chemin par `~`, pour l'affichage.
pub fn display(path: &Path) -> String {
    let home = home();
    match path.strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// Nom de fichier sûr tiré d'un nom de jeu : `Baldur's Gate 3` → `baldurs-gate-3`.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars().flat_map(char::to_lowercase).map(unaccent) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if c == '\'' || c == '’' {
            // « Baldur's » → « baldurs », comme sur lutris.net.
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() { "game".into() } else { slug }
}

fn unaccent(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' | 'í' | 'ì' => 'i',
        'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
        'ù' | 'û' | 'ü' | 'ú' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'ÿ' | 'ý' => 'y',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slugify("Baldur's Gate 3"), "baldurs-gate-3");
        assert_eq!(
            slugify("Divinity: Original Sin 2 - Definitive Edition"),
            "divinity-original-sin-2-definitive-edition"
        );
        assert_eq!(slugify("  ??  "), "game");
        assert_eq!(slugify("Élan vital"), "elan-vital");
    }
}
