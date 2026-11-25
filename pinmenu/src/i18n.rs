//! Langue de l'interface : anglais ou français.
//!
//! Par défaut, celle de la locale du système : français pour une locale
//! `fr*`, anglais sinon. L'option `language` du fichier de config (que
//! Ctrl+L réécrit) ou `--lang` l'imposent. Les textes s'écrivent
//! `tr!("English", "Français")`, ou `trf!` pour une chaîne formatée comme
//! avec `format!`.

use std::env;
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

/// Locale du système : `LC_ALL`, `LC_MESSAGES` puis `LANG`.
pub fn system_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

/// Langue du système (`LANGUAGE`, puis la locale) ; anglais si elle n'est
/// ni anglaise ni française.
pub fn system() -> Lang {
    let languages = env::var("LANGUAGE").unwrap_or_default();
    let locale = system_locale();
    languages.split(':').chain([locale.as_str()]).find_map(Lang::parse).unwrap_or(Lang::En)
}

/// Texte selon la langue : `tr!("English", "Français")`.
macro_rules! tr {
    ($en:expr, $fr:expr $(,)?) => {
        if $crate::i18n::is_fr() { $fr } else { $en }
    };
}

/// Texte formaté selon la langue, comme `format!` :
/// `trf!("{n} files", "{n} fichiers")`.
macro_rules! trf {
    ($en:literal, $fr:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_fr() { format!($fr $(, $arg)*) } else { format!($en $(, $arg)*) }
    };
}

pub(crate) use {tr, trf};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_locales() {
        assert_eq!(Lang::parse("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(Lang::parse(" EN "), Some(Lang::En));
        assert_eq!(Lang::parse("fr-CA"), Some(Lang::Fr));
        assert_eq!(Lang::parse("de_DE.UTF-8"), None);
        assert_eq!(Lang::parse("C"), None);
        assert_eq!(Lang::parse(""), None);
        assert_eq!(Lang::En.other(), Lang::Fr);
    }
}
