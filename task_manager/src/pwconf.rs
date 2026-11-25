//! Lecture / écriture des paramètres d'horloge PipeWire (quantum, fréquence)
//! dans ~/.config/pipewire/pipewire.conf.d/ et redémarrage des démons.

use crate::i18n::{tr, trf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const RATES: [u32; 6] = [44100, 48000, 88200, 96000, 176400, 192000];
pub const QUANTA: [u32; 10] = [16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192];

#[derive(Clone, PartialEq, Debug)]
pub struct Clock {
    pub rate: u32,
    pub allowed: Vec<u32>,
    pub quantum: u32,
    pub min: u32,
    pub max: u32,
    pub limit: u32,
}

impl Default for Clock {
    fn default() -> Self {
        Clock { rate: 48000, allowed: vec![48000], quantum: 1024, min: 32, max: 2048, limit: 8192 }
    }
}

impl Clock {
    /// (erreurs bloquantes, avertissements non bloquants)
    pub fn validate(&self) -> (Vec<String>, Vec<String>) {
        let mut e = Vec::new();
        let mut w = Vec::new();
        if self.min > self.quantum {
            e.push(
                tr!(
                    "The minimum quantum exceeds the default quantum.",
                    "Le quantum minimum dépasse le quantum par défaut."
                )
                .into(),
            );
        }
        if self.quantum > self.max {
            e.push(
                tr!(
                    "The default quantum exceeds the maximum quantum.",
                    "Le quantum par défaut dépasse le quantum maximum."
                )
                .into(),
            );
        }
        if self.max > self.limit {
            w.push(trf!(
                "The maximum quantum ({}) exceeds the limit ({}): PipeWire will cap it at {}.",
                "Le quantum maximum ({}) dépasse la limite ({}) : PipeWire le plafonnera à {}.",
                self.max,
                self.limit,
                self.limit
            ));
        }
        if !self.allowed.contains(&self.rate) {
            e.push(
                tr!(
                    "The default sample rate must be one of the allowed sample rates.",
                    "La fréquence par défaut doit faire partie des fréquences autorisées."
                )
                .into(),
            );
        }
        if self.allowed.is_empty() {
            e.push(
                tr!("At least one sample rate must be allowed.", "Au moins une fréquence doit être autorisée.").into(),
            );
        }
        (e, w)
    }

    fn value_of(&self, key: &str) -> String {
        match key {
            "rate" => self.rate.to_string(),
            "allowed-rates" => {
                let v: Vec<String> = self.allowed.iter().map(u32::to_string).collect();
                format!("[ {} ]", v.join(" "))
            }
            "quantum" => self.quantum.to_string(),
            "min-quantum" => self.min.to_string(),
            "max-quantum" => self.max.to_string(),
            _ => self.limit.to_string(),
        }
    }

    fn set(&mut self, key: &str, value: &str) {
        let n = || value.trim().parse::<u32>().ok();
        match key {
            "rate" => self.rate = n().unwrap_or(self.rate),
            "allowed-rates" => {
                let v: Vec<u32> = value.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse().ok()).collect();
                if !v.is_empty() {
                    self.allowed = v;
                }
            }
            "quantum" => self.quantum = n().unwrap_or(self.quantum),
            "min-quantum" => self.min = n().unwrap_or(self.min),
            "max-quantum" => self.max = n().unwrap_or(self.max),
            "quantum-limit" => self.limit = n().unwrap_or(self.limit),
            _ => {}
        }
    }
}

const KEYS: [&str; 6] = ["rate", "allowed-rates", "quantum", "min-quantum", "max-quantum", "quantum-limit"];

pub fn conf_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("pipewire/pipewire.conf.d")
}

/// Une entrée `default.clock.X = valeur` trouvée dans un fichier : lignes [start, end].
struct Entry {
    key: String,
    value: String,
    start: usize,
    end: usize,
}

fn parse_entries(lines: &[&str]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if let Some(rest) = t.strip_prefix("default.clock.")
            && let Some((key, val)) = rest.split_once('=')
        {
            let key = key.trim().to_owned();
            let mut value = val.split('#').next().unwrap_or("").trim().to_owned();
            let start = i;
            // Tableau sur plusieurs lignes.
            if value.starts_with('[') && !value.contains(']') {
                while i + 1 < lines.len() {
                    i += 1;
                    let l = lines[i].split('#').next().unwrap_or("");
                    value.push(' ');
                    value.push_str(l.trim());
                    if l.contains(']') {
                        break;
                    }
                }
            }
            if KEYS.contains(&key.as_str()) {
                out.push(Entry { key, value, start, end: i });
            }
        }
        i += 1;
    }
    out
}

fn conf_files() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(conf_dir())
        .map(|rd| {
            rd.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf")).collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Valeurs actives du serveur (pw-metadata -n settings).
pub fn runtime() -> HashMap<String, String> {
    let mut m = HashMap::new();
    let Ok(out) = std::process::Command::new("pw-metadata").args(["-n", "settings"]).output() else {
        return m;
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let (Some(k), Some(v)) = (line.split("key:'").nth(1), line.split("value:'").nth(1)) else { continue };
        m.insert(k.split('\'').next().unwrap_or("").to_owned(), v.split('\'').next().unwrap_or("").to_owned());
    }
    m
}

/// Charge la configuration utilisateur. Retourne (valeurs, fichier cible).
/// Le fichier cible est le dernier (ordre alphabétique) définissant une clé d'horloge,
/// pour que nos valeurs gagnent ; sinon un nouveau fichier dédié.
pub fn load(rt: &HashMap<String, String>) -> (Clock, PathBuf) {
    let mut c = Clock::default();
    // Valeurs de départ : celles du serveur en cours d'exécution.
    for (key, rk) in [
        ("rate", "clock.rate"),
        ("allowed-rates", "clock.allowed-rates"),
        ("quantum", "clock.quantum"),
        ("min-quantum", "clock.min-quantum"),
        ("max-quantum", "clock.max-quantum"),
    ] {
        if let Some(v) = rt.get(rk) {
            c.set(key, v);
        }
    }
    let mut target = None;
    for f in conf_files() {
        let Ok(content) = std::fs::read_to_string(&f) else { continue };
        let lines: Vec<&str> = content.lines().collect();
        let entries = parse_entries(&lines);
        if !entries.is_empty() {
            target = Some(f.clone());
        }
        for e in entries {
            c.set(&e.key, &e.value);
        }
    }
    (c, target.unwrap_or_else(|| conf_dir().join("99-task-manager-clock.conf")))
}

/// Écrit les valeurs dans `path` en conservant le reste du fichier (sauvegarde .bak).
pub fn save(path: &Path, c: &Clock) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let original = std::fs::read_to_string(path).unwrap_or_default();
    if !original.is_empty() {
        std::fs::write(path.with_extension("conf.bak"), &original)?;
    }
    let lines: Vec<&str> = original.lines().collect();
    let entries = parse_entries(&lines);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some(e) = entries.iter().find(|e| e.start == i) {
            let indent: String = lines[i].chars().take_while(|ch| ch.is_whitespace()).collect();
            let comment = lines[e.end].split_once('#').map(|(_, c)| format!(" #{c}")).unwrap_or_default();
            out.push(format!("{indent}default.clock.{} = {}{comment}", e.key, c.value_of(&e.key)));
            i = e.end + 1;
            continue;
        }
        out.push(lines[i].to_owned());
        i += 1;
    }
    let missing: Vec<&str> = KEYS.iter().copied().filter(|k| !entries.iter().any(|e| e.key == *k)).collect();
    if !missing.is_empty() {
        let new_lines: Vec<String> =
            missing.iter().map(|k| format!("    default.clock.{k} = {}", c.value_of(k))).collect();
        // Insertion dans le bloc context.properties existant, sinon nouveau bloc.
        let block = out.iter().position(|l| l.trim_start().starts_with("context.properties"));
        let close = block.and_then(|b| out.iter().skip(b).position(|l| l.trim() == "}").map(|p| p + b));
        match close {
            Some(ci) => {
                for (k, l) in new_lines.into_iter().enumerate() {
                    out.insert(ci + k, l);
                }
            }
            None => {
                if !out.is_empty() {
                    out.push(String::new());
                }
                out.push(tr!("# Generated by Task Manager", "# Généré par le Gestionnaire des tâches").into());
                out.push("context.properties = {".into());
                out.extend(new_lines);
                out.push("}".into());
            }
        }
    }
    let mut text = out.join("\n");
    text.push('\n');
    std::fs::write(path, text)
}

/// Redémarre PipeWire (et pipewire-pulse / wireplumber) pour appliquer la configuration.
pub fn restart() -> Result<(), String> {
    let out = std::process::Command::new("systemctl")
        .args(["--user", "restart", "pipewire.service", "pipewire-pulse.service", "wireplumber.service"])
        .output()
        .map_err(|e| trf!("systemctl not found: {e}", "systemctl introuvable : {e}"))?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_preserves_and_updates() {
        let dir = std::env::temp_dir().join(format!("pwconf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("profile.conf");
        std::fs::write(
            &f,
            "context.properties = {\n    # Set default quantum (buffer size)\n    default.clock.quantum = 2048\n    default.clock.min-quantum = 128 # min\n    default.clock.allowed-rates = [ 44100\n        48000 ]\n}\n",
        )
        .unwrap();
        let c = Clock { rate: 96000, allowed: vec![48000, 96000], quantum: 256, min: 64, max: 4096, limit: 8192 };
        save(&f, &c).unwrap();
        let out = std::fs::read_to_string(&f).unwrap();
        println!("{out}");
        assert!(out.contains("# Set default quantum"));
        assert!(out.contains("    default.clock.quantum = 256\n"));
        assert!(out.contains("default.clock.min-quantum = 64 # min"));
        assert!(out.contains("default.clock.allowed-rates = [ 48000 96000 ]"));
        assert!(!out.contains("44100"));
        assert!(out.contains("    default.clock.rate = 96000\n"));
        assert!(out.trim_end().ends_with('}'));
        assert_eq!(out.matches('}').count(), 1);
        let lines: Vec<&str> = out.lines().collect();
        let mut back = Clock::default();
        for e in parse_entries(&lines) {
            back.set(&e.key, &e.value);
        }
        assert_eq!(back, c);
        assert!(dir.join("profile.conf.bak").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
