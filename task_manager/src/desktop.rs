//! Index des fichiers .desktop pour donner un joli nom aux applications.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::i18n::{self, Lang};

/// Nom d'une application : `Name=`, et ses traductions `Name[en…]` /
/// `Name[fr…]` si elles existent.
#[derive(Clone, Default)]
struct Names {
    default: String,
    en: Option<String>,
    fr: Option<String>,
}

impl Names {
    fn get(&self, lang: Lang) -> &str {
        let localized = match lang {
            Lang::En => &self.en,
            Lang::Fr => &self.fr,
        };
        localized.as_deref().unwrap_or(&self.default)
    }
}

#[derive(Default)]
pub struct DesktopIndex {
    by_key: HashMap<String, Names>,
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var("HOME").unwrap_or_default();
    let data_home =
        std::env::var("XDG_DATA_HOME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{home}/.local/share"));
    dirs.push(PathBuf::from(data_home));
    let sys = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(sys.split(':').map(PathBuf::from));
    dirs.push(PathBuf::from(format!("{home}/.local/share/flatpak/exports/share")));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    dirs
}

impl DesktopIndex {
    pub fn load() -> Self {
        let mut idx = DesktopIndex::default();
        // Ordre inverse : les répertoires prioritaires écrasent les autres.
        for dir in data_dirs().into_iter().rev() {
            let Ok(rd) = std::fs::read_dir(dir.join("applications")) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(content) = std::fs::read_to_string(&p) else {
                    continue;
                };
                let mut in_entry = false;
                let mut name = None;
                let mut name_en = None;
                let mut name_fr = None;
                let mut wm_class = None;
                let mut exec = None;
                for line in content.lines() {
                    let line = line.trim();
                    if line.starts_with('[') {
                        in_entry = line == "[Desktop Entry]";
                        continue;
                    }
                    if !in_entry {
                        continue;
                    }
                    if let Some((k, v)) = line.split_once('=') {
                        let k = k.trim();
                        let v = v.trim().to_owned();
                        if k == "Name" {
                            name = Some(v);
                        } else if let Some(tag) = k.strip_prefix("Name[").and_then(|t| t.strip_suffix(']')) {
                            // `Name[fr]` passe devant `Name[fr_CA]`.
                            let slot = match Lang::parse(tag) {
                                Some(Lang::En) => &mut name_en,
                                Some(Lang::Fr) => &mut name_fr,
                                None => continue,
                            };
                            if slot.is_none() || !tag.contains('_') {
                                *slot = Some(v);
                            }
                        } else if k == "StartupWMClass" {
                            wm_class = Some(v);
                        } else if k == "Exec" {
                            exec = Some(v);
                        }
                    }
                }
                let Some(default) = name.or_else(|| name_en.clone()) else { continue };
                let n = Names { default, en: name_en, fr: name_fr };
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
                idx.by_key.insert(stem.clone(), n.clone());
                // "org.gnome.Nautilus" -> "nautilus"
                if let Some(last) = stem.rsplit('.').next() {
                    idx.by_key.entry(last.to_owned()).or_insert_with(|| n.clone());
                }
                if let Some(c) = wm_class {
                    idx.by_key.insert(c.to_lowercase(), n.clone());
                }
                if let Some(e) = exec
                    && let Some(bin) = e.split_whitespace().next()
                {
                    let bin = bin.rsplit('/').next().unwrap_or(bin).to_lowercase();
                    idx.by_key.entry(bin).or_insert(n);
                }
            }
        }
        idx
    }

    pub fn name_for(&self, key: &str) -> Option<&str> {
        if key.is_empty() {
            return None;
        }
        let k = key.to_lowercase();
        let names = self.by_key.get(&k).or_else(|| k.rsplit('.').next().and_then(|l| self.by_key.get(l)))?;
        Some(names.get(i18n::current()))
    }
}
