//! Applications épinglées : toujours en tête des résultats qui les
//! concernent, dans l'ordre de priorité déclaré par l'utilisateur.
//!
//! Les épingles se déclarent dans le fichier de config (`pinned = ...`) ou
//! se basculent et se réordonnent depuis le menu (Alt+P, Alt+↑/↓), qui
//! réécrit alors ces lignes.

use std::fs;
use std::io;
use std::path::Path;

use crate::desktop::Item;
use crate::text::fold;

/// Liste ordonnée des motifs épinglés (`pinned = a, b, c` dans la config,
/// ou `--pin`). Le premier de la liste est le plus prioritaire.
#[derive(Debug, Clone, Default)]
pub struct PinList {
    patterns: Vec<String>,
}

impl PinList {
    /// Ajoute un nom en dernière priorité. Un nom vide est ignoré.
    pub fn add(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty() {
            self.patterns.push(fold(name));
        }
    }

    /// Ajoute chaque nom d'une liste séparée par des virgules, en dernière
    /// priorité. Les noms vides sont ignorés.
    pub fn add_list(&mut self, list: &str) {
        list.split(',').for_each(|n| self.add(n));
    }

    /// Rang du premier motif qui désigne `item` : son nom affiché, ou son
    /// identifiant `.desktop` avec ou sans le suffixe (casse et accents
    /// ignorés).
    pub fn find(&self, item: &Item) -> Option<usize> {
        self.patterns.iter().position(|p| designates(p, item))
    }

    /// Renseigne `pinned` sur chaque entrée.
    pub fn apply(&self, items: &mut [Item]) {
        for it in items {
            it.pinned = self.find(it);
        }
    }
}

/// Vrai si le motif replié `pattern` désigne `item`.
fn designates(pattern: &str, item: &Item) -> bool {
    let id = item.desktop_id.as_deref().map(fold);
    let id_short = id.as_deref().and_then(|i| i.strip_suffix(".desktop"));
    pattern == item.display_folded
        || item.aliases_folded.iter().any(|a| a == pattern)
        || Some(pattern) == id.as_deref()
        || Some(pattern) == id_short
}

// ---------------------------------------------------------------------------
// Épingler / désépingler depuis le menu
// ---------------------------------------------------------------------------

/// Valeur d'une ligne `pinned = ...` du fichier de config, sinon `None`.
fn pinned_value(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    (key.trim() == "pinned").then(|| value.trim())
}

/// Noms épinglés par le fichier de config, dans l'ordre (toutes les lignes
/// `pinned` bout à bout).
pub fn names_in_config(content: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(pinned_value)
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect()
}

/// Remplace les épingles du fichier de config par `names` : la première
/// ligne `pinned` reçoit toute la liste, les suivantes disparaissent, et
/// une ligne est ajoutée à la fin s'il n'y en avait aucune. Le reste du
/// fichier (commentaires, autres options) est conservé tel quel.
pub fn set_names_in_config(content: &str, names: &[String]) -> String {
    let new_line = (!names.is_empty()).then(|| format!("pinned = {}\n", names.join(", ")));
    let mut out = String::with_capacity(content.len() + 64);
    let mut placed = false;
    for line in content.split_inclusive('\n') {
        if pinned_value(line).is_none() {
            out.push_str(line);
        } else if !placed {
            placed = true;
            out.push_str(new_line.as_deref().unwrap_or(""));
        }
    }
    if !placed && let Some(line) = new_line {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
    }
    out
}

/// Nom sous lequel épingler `item` : son nom affiché, ou son identifiant
/// `.desktop` si le nom contient une virgule (séparateur de la liste).
fn pin_name(item: &Item) -> String {
    match item.desktop_id.as_deref() {
        Some(id) if item.display.contains(',') || item.display.trim().is_empty() => {
            id.strip_suffix(".desktop").unwrap_or(id).to_owned()
        }
        _ => item.display.trim().to_owned(),
    }
}

/// Épingle `item` en dernière priorité si `pin`, sinon retire tous les noms
/// qui le désignent.
pub fn toggle(names: &mut Vec<String>, item: &Item, pin: bool) {
    if pin {
        names.push(pin_name(item));
    } else {
        names.retain(|n| !designates(&fold(n.trim()), item));
    }
}

/// Monte (`up`) ou descend `item` d'un cran dans la priorité : il échange
/// sa place avec la prochaine épingle qui désigne une autre application de
/// `items`. Les noms sans application installée sont sautés, sinon le
/// déplacement ne se verrait pas. Renvoie `false` si rien n'a bougé.
pub fn move_pin(names: &mut Vec<String>, items: &[Item], item: &Item, up: bool) -> bool {
    let folded: Vec<String> = names.iter().map(|n| fold(n.trim())).collect();
    let Some(from) = folded.iter().position(|p| designates(p, item)) else {
        return false;
    };
    let other_app = |i: &usize| {
        let p = &folded[*i];
        !designates(p, item) && items.iter().any(|it| designates(p, it))
    };
    let to = if up { (0..from).rev().find(other_app) } else { (from + 1..folded.len()).find(other_app) };
    let Some(to) = to else {
        return false;
    };
    let name = names.remove(from);
    names.insert(to, name);
    true
}

/// Remplace la valeur de `key` dans un fichier de config : la première
/// ligne `key = ...` reçoit la nouvelle valeur, les suivantes
/// disparaissent, et une ligne est ajoutée à la fin s'il n'y en avait
/// aucune. Le reste du fichier est conservé tel quel.
pub fn set_key_in_config(content: &str, key: &str, value: &str) -> String {
    let is_key = |line: &str| {
        let line = line.trim();
        !line.starts_with('#') && line.split_once('=').is_some_and(|(k, _)| k.trim() == key)
    };
    let new_line = format!("{key} = {value}\n");
    let mut out = String::with_capacity(content.len() + new_line.len());
    let mut placed = false;
    for line in content.split_inclusive('\n') {
        if !is_key(line) {
            out.push_str(line);
        } else if !placed {
            placed = true;
            out.push_str(&new_line);
        }
    }
    if !placed {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&new_line);
    }
    out
}

/// Écrit `key = value` dans le fichier de config `path` (créé s'il
/// n'existe pas).
pub fn set_key_in_file(path: &Path, key: &str, value: &str) -> io::Result<()> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let updated = set_key_in_config(&content, key, value);
    if updated != content { replace_file(path, &updated) } else { Ok(()) }
}

/// Applique `edit` aux épingles du fichier de config `path` (créé s'il
/// n'existe pas) et réécrit le fichier si la liste a changé. Renvoie la
/// nouvelle liste.
pub fn edit_in_file(path: &Path, edit: impl FnOnce(&mut Vec<String>)) -> io::Result<Vec<String>> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut names = names_in_config(&content);
    edit(&mut names);
    let updated = set_names_in_config(&content, &names);
    if updated != content {
        replace_file(path, &updated)?;
    }
    Ok(names)
}

/// Écrit dans un fichier temporaire puis le renomme : le fichier n'est
/// jamais à moitié écrit. Un lien symbolique (dotfiles) est suivi, pour
/// remplacer sa cible et non le lien lui-même.
fn replace_file(path: &Path, content: &str) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    let file_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{file_name}.tmp"));
    fs::write(&tmp, content)?;
    if let Ok(meta) = fs::metadata(&target) {
        fs::set_permissions(&tmp, meta.permissions())?;
    }
    fs::rename(&tmp, &target).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str) -> Item {
        Item { desktop_id: Some(id.into()), ..Item::plain(name) }
    }

    #[test]
    fn set_key_replaces_first_line_and_keeps_the_rest() {
        let content = "# language = fr\nlanguage = fr\nfont = Sans 13\nlanguage=de\n";
        assert_eq!(set_key_in_config(content, "language", "en"), "# language = fr\nlanguage = en\nfont = Sans 13\n");
        assert_eq!(set_key_in_config("font = x", "language", "fr"), "font = x\nlanguage = fr\n");
        assert_eq!(set_key_in_config("", "language", "fr"), "language = fr\n");
    }

    #[test]
    fn pin_survives_language_switch() {
        // Épinglé sous son nom français, retrouvé sous son nom anglais.
        let files = Item { aliases_folded: vec!["fichiers".into()], ..app("Files", "org.gnome.Nautilus.desktop") };
        let mut pins = PinList::default();
        pins.add("Fichiers");
        assert_eq!(pins.find(&files), Some(0));
    }

    #[test]
    fn matches_name_or_id() {
        let mut pins = PinList::default();
        pins.add_list(" Discord , org.mozilla.firefox.desktop,,kitty");
        pins.add_list("Éditeur");
        assert_eq!(pins.find(&app("Discord", "discord.desktop")), Some(0));
        assert_eq!(pins.find(&app("Navigateur", "org.mozilla.firefox.desktop")), Some(1));
        assert_eq!(pins.find(&app("Terminal", "KITTY.desktop")), Some(2));
        assert_eq!(pins.find(&app("editeur", "x.desktop")), Some(3));
        assert_eq!(pins.find(&app("Disco", "disco.desktop")), None);
    }

    const CONFIG: &str = "# pinned = Commentaire\n\
                          font = Sans 13\n\
                          pinned = Discord, Firefox\n\
                          lines = 8\n\
                          pinned      = kitty\n";

    #[test]
    fn reads_pinned_lines() {
        assert_eq!(names_in_config(CONFIG), ["Discord", "Firefox", "kitty"]);
        assert!(names_in_config("font = x").is_empty());
    }

    #[test]
    fn rewrites_first_pinned_line_only() {
        let names = vec!["A".to_owned(), "B".to_owned()];
        assert_eq!(
            set_names_in_config(CONFIG, &names),
            "# pinned = Commentaire\nfont = Sans 13\npinned = A, B\nlines = 8\n"
        );
        assert_eq!(set_names_in_config(CONFIG, &[]), "# pinned = Commentaire\nfont = Sans 13\nlines = 8\n");
        assert_eq!(set_names_in_config("font = x", &names), "font = x\npinned = A, B\n");
        assert_eq!(set_names_in_config("", &names), "pinned = A, B\n");
    }

    #[test]
    fn toggle_adds_last_and_removes_every_alias() {
        let firefox = app("Firefox", "org.mozilla.firefox.desktop");
        let mut names = names_in_config(CONFIG);
        toggle(&mut names, &firefox, false);
        assert_eq!(names, ["Discord", "kitty"]);
        toggle(&mut names, &firefox, true);
        assert_eq!(names, ["Discord", "kitty", "Firefox"]);

        let mut names = vec!["firefox".to_owned(), "org.mozilla.firefox".to_owned(), "Discord".to_owned()];
        toggle(&mut names, &firefox, false);
        assert_eq!(names, ["Discord"]);

        let mut names = Vec::new();
        toggle(&mut names, &app("Moi, toi", "nous.desktop"), true);
        assert_eq!(names, ["nous"]);
    }

    #[test]
    fn move_swaps_with_next_installed_pin() {
        let installed = [app("A", "a.desktop"), app("B", "b.desktop"), app("C", "c.desktop")];
        let [a, b, c] = &installed;
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();

        let mut names = list(&["A", "B", "C"]);
        assert!(move_pin(&mut names, &installed, c, true));
        assert_eq!(names, ["A", "C", "B"]);
        assert!(move_pin(&mut names, &installed, a, false));
        assert_eq!(names, ["C", "A", "B"]);
        assert!(!move_pin(&mut names, &installed, c, true), "déjà en tête");
        assert!(!move_pin(&mut names, &installed, b, false), "déjà en dernier");

        // « X » n'est pas installé et « b.desktop » est un alias de B : sautés.
        let mut names = list(&["A", "X", "B", "b.desktop", "C"]);
        assert!(move_pin(&mut names, &installed, b, true));
        assert_eq!(names, ["B", "A", "X", "b.desktop", "C"]);
        assert!(move_pin(&mut names, &installed, b, false));
        assert_eq!(names, ["A", "B", "X", "b.desktop", "C"]);
        assert!(move_pin(&mut names, &installed, b, false));
        assert_eq!(names, ["A", "X", "b.desktop", "C", "B"]);

        assert!(!move_pin(&mut names, &installed, &app("Z", "z.desktop"), true), "pas épinglé");
    }

    #[test]
    fn edit_in_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("pinmenu-test-pins-{}", std::process::id()));
        let path = dir.join("config");
        let mut steam = app("Steam", "steam.desktop");

        assert_eq!(edit_in_file(&path, |n| toggle(n, &steam, true)).unwrap(), ["Steam"]);
        assert_eq!(fs::read_to_string(&path).unwrap(), "pinned = Steam\n");

        steam.pinned = Some(0);
        assert!(edit_in_file(&path, |n| toggle(n, &steam, false)).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        fs::remove_dir_all(&dir).unwrap();
    }
}
