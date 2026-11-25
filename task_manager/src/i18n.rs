//! Langue de l'interface : anglais ou français.
//!
//! Au démarrage, la langue est celle choisie la dernière fois (fichier
//! `$XDG_CONFIG_HOME/task_manager/language`), sinon celle de la locale du
//! système : français pour une locale `fr*`, anglais sinon. Les textes
//! s'écrivent `tr!("English", "Français")`, ou `trf!` pour une chaîne
//! formatée comme avec `format!`.

use std::env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

const APP: &str = "task_manager";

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

/// Langue de la locale du système (`LANGUAGE`, puis `LC_ALL`,
/// `LC_MESSAGES`, `LANG`) ; anglais si elle n'est ni anglaise ni française.
pub fn system() -> Lang {
    let var = |k: &str| env::var(k).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
    let languages = var("LANGUAGE").unwrap_or_default();
    languages.split(':').chain([locale.as_str()]).find_map(Lang::parse).unwrap_or(Lang::En)
}

fn saved_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join(APP).join("language"))
}

/// Choisit la langue de départ : celle enregistrée, sinon celle du système.
pub fn init() {
    let saved = saved_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| Lang::parse(&s));
    set(saved.unwrap_or_else(system));
}

/// Change de langue et retient le choix pour les prochains lancements.
fn choose(lang: Lang) {
    set(lang);
    let Some(path) = saved_path() else { return };
    let saved = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, lang.code()));
    if let Err(e) = saved {
        eprintln!("{APP}: {}: {e}", path.display());
    }
}

/// Bouton de langue : affiche la langue courante (« EN » ou « FR ») et
/// passe à l'autre d'un clic.
pub fn selector(ui: &mut egui::Ui) {
    let lang = current();
    let other = lang.other();
    let tip = tr!("Passer en français", "Switch to English");
    if ui.button(lang.code().to_uppercase()).on_hover_text(tip).clicked() {
        choose(other);
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(app_name().into()));
    }
}

/// Nom de l'application dans la langue courante.
pub fn app_name() -> &'static str {
    tr!("Task Manager", "Gestionnaire des tâches")
}

/// Traduit les termes que le collecteur produit en anglais (types de
/// disques et de connexions, moteurs GPU) : ils sont calculés une fois,
/// ou servent de clé, et ne dépendent donc pas de la langue.
pub fn term(s: &str) -> &str {
    if !is_fr() {
        return s;
    }
    match s {
        "Virtual" => "Virtuelle",
        "Compute" => "Calcul",
        "Copy" => "Copie",
        "Video decode" => "Décodage vidéo",
        "Video encode" => "Encodage vidéo",
        "zram (compressed RAM)" => "zram (RAM compressée)",
        "SD card/eMMC" => "Carte SD/eMMC",
        _ => s,
    }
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
        assert_eq!(Lang::parse("en"), Some(Lang::En));
        assert_eq!(Lang::parse("EN-us"), Some(Lang::En));
        assert_eq!(Lang::parse("de_DE.UTF-8"), None);
        assert_eq!(Lang::parse("C"), None);
        assert_eq!(Lang::parse(""), None);
    }
}
