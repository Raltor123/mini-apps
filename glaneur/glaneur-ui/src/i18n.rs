//! Langue de l'interface : anglais ou français (comme dans cartographer).
//!
//! Les textes s'écrivent `tr!("English", "Français")`, ou `trf!` pour une
//! chaîne formatée comme avec `format!`. Chaque plateforme choisit la langue
//! de départ (locale du système, choix enregistré) puis appelle [`set`].

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Fr,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fr => "fr",
        }
    }

    /// Nom de la langue, dans cette langue.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Fr => "Français",
        }
    }

    pub const ALL: [Lang; 2] = [Lang::Fr, Lang::En];

    pub fn other(self) -> Lang {
        match self {
            Lang::En => Lang::Fr,
            Lang::Fr => Lang::En,
        }
    }

    /// `en`, `fr_FR.UTF-8`, `fr-CA`… ; `None` pour une autre langue.
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase();
        match s.split(['_', '-', '.', '@']).next() {
            Some("en") => Some(Lang::En),
            Some("fr") => Some(Lang::Fr),
            _ => None,
        }
    }
}

static FRENCH: AtomicBool = AtomicBool::new(false);

pub fn current() -> Lang {
    if is_fr() { Lang::Fr } else { Lang::En }
}

pub fn is_fr() -> bool {
    FRENCH.load(Ordering::Relaxed)
}

pub fn set(lang: Lang) {
    FRENCH.store(lang == Lang::Fr, Ordering::Relaxed);
}

/// Langue enregistrée dans `file`, s'il existe et est lisible.
pub fn load(file: &Path) -> Option<Lang> {
    fs::read_to_string(file).ok().as_deref().and_then(Lang::parse)
}

/// Choisit la langue et retient le choix dans `file` (au mieux).
pub fn choose(lang: Lang, file: Option<&Path>) {
    set(lang);
    if let Some(file) = file {
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(file, lang.code());
    }
}

#[macro_export]
macro_rules! tr {
    ($en:expr, $fr:expr $(,)?) => {
        if $crate::i18n::is_fr() { $fr } else { $en }
    };
}

#[macro_export]
macro_rules! trf {
    ($en:literal, $fr:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_fr() { format!($fr $(, $arg)*) } else { format!($en $(, $arg)*) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_locales() {
        assert_eq!(Lang::parse("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(Lang::parse("fr-CA"), Some(Lang::Fr));
        assert_eq!(Lang::parse("en"), Some(Lang::En));
        assert_eq!(Lang::parse("de_DE"), None);
    }
}
