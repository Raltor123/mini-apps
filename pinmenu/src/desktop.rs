//! Entrées du menu : applications issues des fichiers `.desktop` (spec XDG)
//! ou simples lignes lues sur l'entrée standard (mode `--dmenu`), plus le
//! lancement des commandes.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, BufRead};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::i18n::{self, Lang, tr};
use crate::text::fold;

/// Une entrée sélectionnable dans la liste.
#[derive(Debug, Clone, Default)]
pub struct Item {
    /// Texte affiché, aussi utilisé pour le tri alphabétique.
    pub display: String,
    pub display_folded: String,
    /// Autres noms de l'application (`Name=` et ses traductions anglaises
    /// et françaises), repliés : une épingle posée dans une langue la
    /// désigne encore dans l'autre.
    pub aliases_folded: Vec<String>,
    /// Nom générique et mots-clés, consultés si le nom ne correspond pas.
    pub search_extra: Option<String>,
    pub search_extra_folded: Option<String>,
    /// Ligne `Exec=` brute ; `None` en mode `--dmenu`.
    pub exec: Option<String>,
    /// Identifiant XDG, ex. `org.mozilla.firefox.desktop`.
    pub desktop_id: Option<String>,
    pub desktop_path: Option<PathBuf>,
    pub terminal: bool,
    /// Rang d'épinglage (0 = le plus prioritaire), renseigné par
    /// [`crate::pins::PinList::apply`].
    pub pinned: Option<usize>,
}

impl Item {
    /// Entrée en texte simple (mode `--dmenu`).
    pub fn plain(text: &str) -> Self {
        Item { display: text.to_owned(), display_folded: fold(text), ..Default::default() }
    }
}

// ---------------------------------------------------------------------------
// Chargement
// ---------------------------------------------------------------------------

/// Répertoires `applications/` à parcourir, par ordre de priorité :
/// `$XDG_DATA_HOME` puis chaque entrée de `$XDG_DATA_DIRS`.
pub fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => {
            if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        }
    }
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    dirs.extend(data_dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    dirs.into_iter().map(|d| d.join("applications")).collect()
}

/// Langue préférée pour les clés localisées (`Name[fr_FR]`, `Name[fr]`) :
/// celle de l'interface, avec le pays de la locale du système s'il s'agit
/// de la même langue.
#[derive(Debug, Clone, Default)]
pub struct Locale {
    lang: String,
    country: Option<String>,
}

impl Locale {
    pub fn for_lang(lang: Lang) -> Self {
        let system = Self::parse(&i18n::system_locale());
        if system.lang == lang.code() { system } else { Locale { lang: lang.code().to_owned(), country: None } }
    }

    /// `fr_FR.UTF-8@euro` → langue `fr`, pays `FR`.
    pub fn parse(s: &str) -> Self {
        let s = s.split(['.', '@']).next().unwrap_or("");
        if s == "C" || s == "POSIX" {
            return Self::default();
        }
        let mut parts = s.splitn(2, '_');
        Locale { lang: parts.next().unwrap_or("").to_owned(), country: parts.next().map(str::to_owned) }
    }

    /// Priorité d'une clé localisée `[xx_YY]` : 2 pour langue+pays exacts,
    /// 1 pour la langue seule, `None` si elle ne correspond pas.
    fn rank(&self, tag: &str) -> Option<u8> {
        if self.lang.is_empty() {
            return None;
        }
        let tag = tag.split(['.', '@']).next().unwrap_or("");
        let mut parts = tag.splitn(2, '_');
        if parts.next() != Some(self.lang.as_str()) {
            return None;
        }
        match (parts.next(), &self.country) {
            (None, _) => Some(1),
            (Some(c), Some(mine)) if c == mine => Some(2),
            _ => None,
        }
    }
}

/// Charge toutes les applications installées, nommées dans la langue de
/// l'interface.
pub fn load_applications() -> Vec<Item> {
    load_from_dirs(&application_dirs(), &Locale::for_lang(i18n::current()))
}

/// Parcourt `dirs` (dans l'ordre de priorité) et charge les `.desktop`
/// valides. Un identifiant déjà vu dans un répertoire plus prioritaire est
/// ignoré, conformément à la spec XDG.
pub fn load_from_dirs(dirs: &[PathBuf], locale: &Locale) -> Vec<Item> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for dir in dirs {
        scan_directory(dir, "", locale, &mut items, &mut seen);
    }
    items
}

fn scan_directory(dir: &Path, id_prefix: &str, locale: &Locale, items: &mut Vec<Item>, seen: &mut HashSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        // `metadata` suit les liens symboliques, contrairement à `file_type`.
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            scan_directory(&path, &format!("{id_prefix}{name}-"), locale, items, seen);
        } else if meta.is_file() && name.ends_with(".desktop") {
            let id = format!("{id_prefix}{name}");
            if seen.insert(id.clone())
                && let Ok(content) = fs::read_to_string(&path)
            {
                items.extend(parse_desktop_entry(&content, &id, &path, locale));
            }
        }
    }
}

/// Valeur d'une clé éventuellement localisée, en gardant la meilleure
/// correspondance avec la langue de l'utilisateur.
#[derive(Default)]
struct Localized {
    value: Option<String>,
    rank: u8,
}

impl Localized {
    fn offer(&mut self, value: String, rank: u8) {
        if self.value.is_none() || rank >= self.rank {
            self.value = Some(value);
            self.rank = rank;
        }
    }
}

/// Analyse le groupe `[Desktop Entry]` d'un fichier `.desktop`. Renvoie
/// `None` si l'entrée ne doit pas apparaître (pas une application, cachée,
/// sans `Exec=`, ou dont le `TryExec=` est introuvable).
pub fn parse_desktop_entry(content: &str, id: &str, path: &Path, locale: &Locale) -> Option<Item> {
    let mut name = Localized::default();
    let mut aliases = Vec::new();
    let mut generic = Localized::default();
    let mut keywords = Localized::default();
    let mut exec = None;
    let mut try_exec = None;
    let mut terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut is_application = true;
    let mut in_group = false;

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_group {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        let (base, tag) = match key.split_once('[') {
            Some((b, rest)) => (b, rest.strip_suffix(']')),
            None => (key, None),
        };
        if base == "Name" && tag.is_none_or(|t| Lang::parse(t).is_some()) {
            aliases.push(fold(&unescape_value(value)));
        }
        let rank = match tag {
            None => 0,
            Some(t) => match locale.rank(t) {
                Some(r) => r,
                None => continue,
            },
        };

        match base {
            "Name" => name.offer(unescape_value(value), rank),
            "GenericName" => generic.offer(unescape_value(value), rank),
            "Keywords" => keywords.offer(unescape_value(value), rank),
            "Exec" if tag.is_none() => exec = Some(unescape_value(value)),
            "TryExec" if tag.is_none() => try_exec = Some(unescape_value(value)),
            "Terminal" => terminal = value == "true",
            "NoDisplay" => no_display = value == "true",
            "Hidden" => hidden = value == "true",
            "Type" => is_application = value == "Application",
            _ => {}
        }
    }

    let exec = exec?;
    if !is_application || no_display || hidden {
        return None;
    }
    if let Some(t) = try_exec.filter(|t| !t.is_empty())
        && !executable_in_path(&t)
    {
        return None;
    }

    let display = name.value.filter(|n| !n.is_empty()).unwrap_or_else(|| id.trim_end_matches(".desktop").to_owned());

    let extra: Vec<String> = [generic.value, keywords.value].into_iter().flatten().filter(|s| !s.is_empty()).collect();
    let search_extra = (!extra.is_empty()).then(|| extra.join(" ").replace(';', " "));

    let display_folded = fold(&display);
    aliases.retain(|a| !a.is_empty() && *a != display_folded);
    aliases.sort_unstable();
    aliases.dedup();
    Some(Item {
        display_folded,
        aliases_folded: aliases,
        display,
        search_extra_folded: search_extra.as_deref().map(fold),
        search_extra,
        exec: Some(exec),
        desktop_id: Some(id.to_owned()),
        desktop_path: Some(path.to_owned()),
        terminal,
        pinned: None,
    })
}

/// Dé-échappe `\s \n \t \r \\ \;` (échappement générique du format,
/// distinct des règles de citation propres à `Exec=`).
fn unescape_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(';') => out.push(';'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Vrai si `cmd` est un chemin exécutable, ou un nom trouvé exécutable dans
/// un répertoire de `$PATH`.
fn executable_in_path(cmd: &str) -> bool {
    fn is_executable(p: &Path) -> bool {
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    if cmd.contains('/') {
        return is_executable(Path::new(cmd));
    }
    let path =
        env::var("PATH").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".to_owned());
    path.split(':').filter(|d| !d.is_empty()).any(|d| is_executable(&Path::new(d).join(cmd)))
}

/// Lit une entrée par ligne sur `input` ; les lignes vides sont ignorées.
pub fn load_lines(input: impl BufRead) -> io::Result<Vec<Item>> {
    let mut items = Vec::new();
    for line in input.lines() {
        let line = line?;
        let line = line.trim();
        if !line.is_empty() {
            items.push(Item::plain(line));
        }
    }
    Ok(items)
}

// ---------------------------------------------------------------------------
// Lancement
// ---------------------------------------------------------------------------

/// Découpe une ligne `Exec=` en argv : gère les guillemets et leurs
/// échappements, retire `%f %F %u %U %i` (aucun fichier n'est jamais
/// transmis), remplace `%c` par le nom affiché, `%k` par le chemin du
/// `.desktop` et `%%` par `%`.
pub fn tokenize_exec(exec: &str, display_name: &str, desktop_path: &str) -> Vec<String> {
    let mut argv = Vec::new();
    let mut chars = exec.chars().peekable();

    let field_code = |code: Option<char>, tok: &mut String| match code {
        Some('c') => tok.push_str(display_name),
        Some('k') => tok.push_str(desktop_path),
        Some('%') => tok.push('%'),
        _ => {}
    };

    loop {
        while chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
        let Some(&first) = chars.peek() else { break };

        let mut tok = String::new();
        if first == '"' {
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                        tok.push(chars.next().unwrap());
                    }
                    '%' if chars.peek().is_some() => field_code(chars.next(), &mut tok),
                    _ => tok.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ' ' && *c != '\t') {
                if c == '%' && chars.peek().is_some() {
                    field_code(chars.next(), &mut tok);
                } else {
                    tok.push(c);
                }
            }
        }
        if !tok.is_empty() {
            argv.push(tok);
        }
    }
    argv
}

/// Entoure `s` d'apostrophes pour `sh`, en échappant celles qu'il contient.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Enveloppe `argv` dans `TERMINAL -e sh -c '...'`.
fn wrap_in_terminal(argv: &[String], terminal: &str) -> Vec<String> {
    let joined = argv.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
    vec![terminal.to_owned(), "-e".to_owned(), "sh".to_owned(), "-c".to_owned(), joined]
}

/// Commande à lancer pour une application.
pub fn item_argv(item: &Item, terminal: &str) -> Option<Vec<String>> {
    let exec = item.exec.as_deref()?;
    let path = item.desktop_path.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let argv = tokenize_exec(exec, &item.display, &path);
    if argv.is_empty() {
        return None;
    }
    Some(if item.terminal { wrap_in_terminal(&argv, terminal) } else { argv })
}

/// Commande tapée telle quelle (Maj+Entrée) : passée à `sh -c` pour
/// permettre pipes, redirections et variables.
pub fn shell_argv(command: &str) -> Vec<String> {
    vec!["sh".to_owned(), "-c".to_owned(), command.to_owned()]
}

/// Lance `argv` en arrière-plan, dans une nouvelle session (détaché du
/// terminal éventuel), sans attendre la fin du processus.
pub fn spawn(argv: &[String]) -> io::Result<()> {
    let (prog, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, tr!("empty command", "commande vide")))?;
    let mut cmd = Command::new(prog);
    cmd.args(args).stdin(Stdio::null());
    // SAFETY : setsid() est async-signal-safe et n'alloue rien.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    // Récupère le processus à sa fin pour ne pas laisser de zombie si le
    // menu reste ouvert (Ctrl+Entrée).
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fr() -> Locale {
        Locale::parse("fr_FR.UTF-8")
    }

    fn parse(content: &str) -> Option<Item> {
        parse_desktop_entry(content, "test.desktop", Path::new("/x/test.desktop"), &fr())
    }

    #[test]
    fn locale_parsing() {
        let l = fr();
        assert_eq!(l.rank("fr"), Some(1));
        assert_eq!(l.rank("fr_FR"), Some(2));
        assert_eq!(l.rank("fr_CA"), None);
        assert_eq!(l.rank("de"), None);
        assert_eq!(Locale::parse("C").rank("fr"), None);
        assert_eq!(Locale::for_lang(Lang::En).rank("en"), Some(1));
    }

    #[test]
    fn prefers_localized_name() {
        let it = parse(
            "[Desktop Entry]\nType=Application\nName=Firefox Web Browser\n\
             Name[fr]=Navigateur Web Firefox\nName[de]=Firefox-Webbrowser\n\
             GenericName=Web Browser\nGenericName[fr]=Navigateur Web\n\
             Keywords=Internet;WWW;Browser;\nExec=firefox %u\n",
        )
        .unwrap();
        assert_eq!(it.display, "Navigateur Web Firefox");
        // Noms anglais et français gardés pour les épingles, pas l'allemand.
        assert_eq!(it.aliases_folded, ["firefox web browser"]);
        assert_eq!(it.search_extra.as_deref(), Some("Navigateur Web Internet WWW Browser "));
        assert_eq!(it.exec.as_deref(), Some("firefox %u"));
    }

    #[test]
    fn filters_hidden_and_invalid_entries() {
        assert!(parse("[Desktop Entry]\nName=A\nExec=a\nNoDisplay=true\n").is_none());
        assert!(parse("[Desktop Entry]\nName=A\nExec=a\nHidden=true\n").is_none());
        assert!(parse("[Desktop Entry]\nType=Link\nName=A\nExec=a\n").is_none());
        assert!(parse("[Desktop Entry]\nName=A\n").is_none());
        assert!(parse("[Desktop Entry]\nName=A\nExec=a\nTryExec=/n-existe/pas\n").is_none());
        assert!(parse("[Desktop Entry]\nName=A\nExec=a\nTryExec=sh\n").is_some());
        // Les clés hors du groupe [Desktop Entry] sont ignorées.
        let it = parse("[Desktop Entry]\nName=A\nExec=a\n[Desktop Action new]\nName=B\nExec=b --new\n").unwrap();
        assert_eq!(it.display, "A");
        assert_eq!(it.exec.as_deref(), Some("a"));
    }

    #[test]
    fn falls_back_to_id_without_name() {
        let it = parse("[Desktop Entry]\nExec=a\n").unwrap();
        assert_eq!(it.display, "test");
    }

    #[test]
    fn exec_tokenization() {
        assert_eq!(
            tokenize_exec("/usr/bin/discord --enable-features=Vulkan %U", "D", "/p"),
            ["/usr/bin/discord", "--enable-features=Vulkan"]
        );
        assert_eq!(
            tokenize_exec(r#"sh -c "echo \"a b\" \$HOME" %c %k 100%%"#, "Nom", "/p.desktop"),
            ["sh", "-c", r#"echo "a b" $HOME"#, "Nom", "/p.desktop", "100%"]
        );
        assert_eq!(tokenize_exec("  app\t%f  ", "", ""), ["app"]);
        assert!(tokenize_exec("%F", "", "").is_empty());
    }

    #[test]
    fn terminal_wrapping() {
        let item =
            Item { display: "Htop".into(), exec: Some("htop --tree".into()), terminal: true, ..Default::default() };
        assert_eq!(item_argv(&item, "foot").unwrap(), ["foot", "-e", "sh", "-c", "'htop' '--tree'"]);
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn stdin_lines() {
        let items = load_lines("Verrouiller\n\n  Éteindre  \n".as_bytes()).unwrap();
        let names: Vec<_> = items.iter().map(|i| i.display.as_str()).collect();
        assert_eq!(names, ["Verrouiller", "Éteindre"]);
        assert_eq!(items[1].display_folded, "eteindre");
    }

    #[test]
    fn scan_dedups_by_id_and_recurses() {
        let base = env::temp_dir().join(format!("pinmenu-test-{}", std::process::id()));
        let high = base.join("high");
        let low = base.join("low");
        fs::create_dir_all(high.join("sub")).unwrap();
        fs::create_dir_all(&low).unwrap();
        let entry = |name: &str| format!("[Desktop Entry]\nName={name}\nExec=true\n");
        fs::write(high.join("app.desktop"), entry("Haute")).unwrap();
        fs::write(low.join("app.desktop"), entry("Basse")).unwrap();
        fs::write(high.join("sub/tool.desktop"), entry("Outil")).unwrap();
        fs::write(high.join("readme.txt"), "x").unwrap();

        let items = load_from_dirs(&[high, low], &fr());
        fs::remove_dir_all(&base).unwrap();

        let mut found: Vec<_> = items.iter().map(|i| (i.display.as_str(), i.desktop_id.as_deref().unwrap())).collect();
        found.sort();
        assert_eq!(found, [("Haute", "app.desktop"), ("Outil", "sub-tool.desktop")]);
    }
}
