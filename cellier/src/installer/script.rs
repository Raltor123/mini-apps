//! Lecture des scripts d'installation Lutris : fichiers demandés,
//! substitution des variables (`$GAMEDIR`, `$CACHE`, `$INPUT`…),
//! description lisible de chaque étape.

use std::collections::HashMap;

use serde_json::Value;

use crate::i18n::{tr, trf};
use crate::lutris::text;

/// Remplace `$nom` et `${nom}` par leur valeur, comme `string.Template` en
/// Python (utilisé par Lutris) : les noms inconnus restent tels quels, `$$`
/// donne `$`, les tirets des noms valent des soulignés.
pub fn substitute(template: &str, vars: &HashMap<String, String>) -> String {
    let norm = |k: &str| k.replace('-', "_").to_lowercase();
    let vars: HashMap<String, &String> = vars.iter().map(|(k, v)| (norm(k), v)).collect();
    if let Some(v) = vars.get(&norm(template)).filter(|_| !template.is_empty() && !template.contains(['$', '/', ' '])) {
        // Une valeur qui est exactement un nom (identifiant de fichier) vaut ce qu'il désigne.
        return (*v).clone();
    }
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let is_start = |c: char| c == '_' || c.is_ascii_alphabetic();
    let is_ident = |c: char| c == '_' || c == '-' || c.is_ascii_alphanumeric();
    while i < chars.len() {
        let c = chars[i];
        if c != '$' {
            out.push(c);
            i += 1;
            continue;
        }
        if chars.get(i + 1) == Some(&'$') {
            out.push('$');
            i += 2;
            continue;
        }
        let (name, end) = if chars.get(i + 1) == Some(&'{') {
            match chars[i + 2..].iter().position(|&c| c == '}') {
                Some(len) => (chars[i + 2..i + 2 + len].iter().collect::<String>(), i + 3 + len),
                None => (String::new(), i + 1),
            }
        } else if chars.get(i + 1).is_some_and(|&c| is_start(c)) {
            let len = chars[i + 1..].iter().take_while(|&&c| is_ident(c)).count();
            // Le plus long nom connu qui commence ici ($GAMEDIR_x → GAMEDIR si GAMEDIR_x est inconnu).
            let word: String = chars[i + 1..i + 1 + len].iter().collect();
            let mut best = None;
            for l in (1..=len).rev() {
                let cand: String = word.chars().take(l).collect();
                if vars.contains_key(&norm(&cand)) {
                    best = Some((cand, i + 1 + l));
                    break;
                }
            }
            best.unwrap_or((String::new(), i + 1))
        } else {
            (String::new(), i + 1)
        };
        match vars.get(&norm(&name)) {
            Some(v) if !name.is_empty() => {
                out.push_str(v);
                i = end;
            }
            _ => {
                out.push('$');
                i += 1;
            }
        }
    }
    out
}

/// Un fichier demandé par le script (`files:`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FileItem {
    pub id: String,
    /// Adresse à télécharger, chemin local, ou `N/A:message` (à fournir).
    pub url: String,
    pub filename: String,
    /// Fichier retenu (choisi par l'utilisateur ou téléchargé).
    pub path: Option<std::path::PathBuf>,
}

impl FileItem {
    /// L'utilisateur doit fournir le fichier (installateur GOG hors ligne…).
    pub fn is_user_provided(&self) -> bool {
        let u = self.url.trim();
        u.is_empty() || u.starts_with("N/A")
    }

    pub fn is_download(&self) -> bool {
        self.url.starts_with("http://") || self.url.starts_with("https://")
    }

    /// Message du script pour un fichier à fournir (`N/A:Select the setup`).
    pub fn prompt(&self) -> String {
        let msg = self.url.trim().strip_prefix("N/A").unwrap_or("").trim_start_matches([':', ' ']).trim();
        if !msg.is_empty() {
            msg.to_string()
        } else if self.id == "setup" {
            tr!("Setup program", "Programme d'installation").to_string()
        } else {
            trf!("File “{}”", "Fichier « {} »", self.id)
        }
    }
}

/// Fichiers de la section `files` du script.
pub fn files(script: &Value) -> Vec<FileItem> {
    let mut out = Vec::new();
    for entry in script["files"].as_array().into_iter().flatten() {
        let Some(map) = entry.as_object() else { continue };
        for (id, v) in map {
            let (url, filename) = match v {
                Value::Object(o) => (
                    o.get("url").and_then(text).unwrap_or_default(),
                    o.get("filename").and_then(text).unwrap_or_default(),
                ),
                other => (text(other).unwrap_or_default(), String::new()),
            };
            let filename = if filename.is_empty() { file_name_of(&url) } else { filename };
            // Un chemin local donné directement (installation depuis un .exe).
            let path = (url.starts_with('/') && std::path::Path::new(&url).exists()).then(|| url.clone().into());
            out.push(FileItem { id: id.clone(), url, filename, path });
        }
    }
    out
}

fn file_name_of(url: &str) -> String {
    let no_query = url.split(['?', '#']).next().unwrap_or("");
    let name = no_query.rsplit('/').next().unwrap_or("");
    // Lien GOG `…download?path=/open/galaxy/client/setup.exe` : le nom est dans la requête.
    let name = if name.contains('.') { name } else { url.rsplit('/').next().unwrap_or(name) };
    name.chars().filter(|c| !matches!(c, '?' | '&' | '=' | '\\')).collect()
}

/// Nom et paramètres d'une étape : `{"task": {...}}` → `("task", {...})`.
pub fn directive(step: &Value) -> (String, Value) {
    match step.as_object().and_then(|o| o.iter().next()) {
        Some((name, params)) => (name.clone(), params.clone()),
        None => (String::new(), Value::Null),
    }
}

/// Description lisible d'une étape, pour la liste de l'installateur.
pub fn describe(step: &Value) -> String {
    let (name, p) = directive(step);
    if let Some(d) = p.get("description").and_then(text) {
        return d;
    }
    let s = |k: &str| p.get(k).and_then(text).unwrap_or_default();
    match name.as_str() {
        "task" => {
            let task = s("name");
            let task = task.rsplit('.').next().unwrap_or("").to_string();
            match task.as_str() {
                "create_prefix" => tr!("Create the Wine prefix", "Créer le préfixe Wine").into(),
                "wineexec" => trf!("Run {}", "Lancer {}", s("executable")),
                "winetricks" => trf!("Winetricks: {}", "Winetricks : {}", s("app")),
                "set_regedit" => trf!("Registry: {}\\{}", "Registre : {}\\{}", s("path"), s("key")),
                "set_regedit_file" => trf!("Registry: import {}", "Registre : importer {}", s("filename")),
                "delete_registry_key" => trf!("Registry: delete {}", "Registre : supprimer {}", s("key")),
                "winekill" => tr!("Stop the prefix's programs", "Arrêter les programmes du préfixe").into(),
                "winecfg" => "winecfg".into(),
                _ => trf!("Task {task}", "Tâche {task}"),
            }
        }
        "execute" => match p.as_str() {
            Some(cmd) => trf!("Command: {cmd}", "Commande : {cmd}"),
            None if !s("command").is_empty() => trf!("Command: {}", "Commande : {}", s("command")),
            None => trf!("Run {}", "Lancer {}", s("file")),
        },
        "extract" => {
            let f = if s("file").is_empty() { s("src") } else { s("file") };
            trf!("Extract {f}", "Extraire {f}")
        }
        "merge" | "copy" => trf!("Copy {} → {}", "Copier {} → {}", s("src"), s("dst")),
        "move" => trf!("Move {} → {}", "Déplacer {} → {}", s("src"), s("dst")),
        "rename" => trf!("Rename {} → {}", "Renommer {} → {}", s("src"), s("dst")),
        "mkdir" => trf!("Create folder {}", "Créer le dossier {}", text(&p).unwrap_or_default()),
        "chmodx" => trf!("Make {} executable", "Rendre {} exécutable", text(&p).unwrap_or_default()),
        "write_file" => trf!("Write {}", "Écrire {}", s("file")),
        "write_json" => trf!("Write {}", "Écrire {}", s("file")),
        "write_config" => trf!("Write {}", "Écrire {}", s("file")),
        "substitute_vars" => trf!("Fill in {}", "Compléter {}", s("file")),
        "input_menu" => tr!("Choice", "Choix").into(),
        "insert-disc" | "insert_disc" => tr!("Insert the disc", "Insérer le disque").into(),
        "autosetup_gog_game" => trf!("Install {}", "Installer {}", text(&p).unwrap_or_default()),
        "install_or_extract" | "extract_or_run" => trf!("Install {}", "Installer {}", text(&p).unwrap_or_default()),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> HashMap<String, String> {
        [("GAMEDIR", "/g/x"), ("CACHE", "/c"), ("setup", "/dl/setup.exe"), ("INPUT_lang", "fr"), ("my-var", "v")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn substitution() {
        let v = vars();
        assert_eq!(substitute("$GAMEDIR/drive_c", &v), "/g/x/drive_c");
        assert_eq!(substitute("${GAMEDIR}x", &v), "/g/xx");
        assert_eq!(substitute("$CACHE/data/noarch/", &v), "/c/data/noarch/");
        assert_eq!(substitute("setup", &v), "/dl/setup.exe");
        assert_eq!(substitute("lang=$INPUT_lang $$5 $UNKNOWN", &v), "lang=fr $5 $UNKNOWN");
        assert_eq!(substitute("$my-var", &v), "v");
        assert_eq!(substitute("price: 5$", &v), "price: 5$");
    }

    #[test]
    fn script_files() {
        let script = serde_json::json!({"files": [
            {"setup": "N/A: Please select the setup.exe downloaded from GOG.com"},
            {"galaxy": "https://content-system.gog.com/open_link/download?path=/open/galaxy/client/setup_galaxy_1.2.67.58.exe"},
            {"patch": {"url": "https://x.org/p.zip?dl=1", "filename": "patch.zip"}}
        ]});
        let f = files(&script);
        assert!(f[0].is_user_provided());
        assert_eq!(f[0].prompt(), "Please select the setup.exe downloaded from GOG.com");
        assert!(f[1].is_download());
        assert_eq!(f[1].filename, "setup_galaxy_1.2.67.58.exe");
        assert_eq!(f[2].filename, "patch.zip");
    }

    #[test]
    fn descriptions() {
        let step = serde_json::json!({"task": {"name": "winetricks", "app": "mfc140"}});
        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!(describe(&step), "Winetricks: mfc140");
    }
}
