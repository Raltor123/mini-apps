//! Index des fichiers .desktop pour donner un joli nom aux applications.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct DesktopIndex {
    by_key: HashMap<String, String>,
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var("HOME").unwrap_or_default();
    let data_home = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{home}/.local/share"));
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
        let lang = std::env::var("LANG").unwrap_or_default();
        let lang_short = lang.split(['_', '.']).next().unwrap_or("").to_owned();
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
                let mut name_loc = None;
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
                        } else if !lang_short.is_empty() && k == format!("Name[{lang_short}]") {
                            name_loc = Some(v);
                        } else if k == "StartupWMClass" {
                            wm_class = Some(v);
                        } else if k == "Exec" {
                            exec = Some(v);
                        }
                    }
                }
                let Some(n) = name_loc.or(name) else { continue };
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
        self.by_key
            .get(&k)
            .or_else(|| k.rsplit('.').next().and_then(|l| self.by_key.get(l)))
            .map(String::as_str)
    }
}
