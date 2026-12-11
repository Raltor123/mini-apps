//! Trouver le bon exécutable en fin d'installation : celui du script s'il
//! existe, ceux des raccourcis `.lnk` créés par l'installateur (menu
//! Démarrer, bureau), puis les `.exe` du dossier, classés.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Un raccourci Windows (`.lnk`) lu.
#[derive(Debug, Default, PartialEq)]
pub struct Shortcut {
    /// Chemin Windows de la cible (`C:\GOG Games\X\x.exe`).
    pub target: Option<String>,
    pub relative: Option<String>,
    pub working_dir: Option<String>,
    pub args: String,
}

fn u16_at(d: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?) as usize)
}

fn u32_at(d: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?) as usize)
}

fn cstr(d: &[u8], i: usize) -> Option<String> {
    let rest = d.get(i..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    // Page de code Windows : Latin-1 suffit pour les chemins courants.
    Some(rest[..end].iter().map(|&b| b as char).collect())
}

fn wstr(d: &[u8], i: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut j = i;
    loop {
        let u = u16_at(d, j)? as u16;
        if u == 0 {
            break;
        }
        units.push(u);
        j += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

/// Lit un fichier `.lnk` (format MS-SHLLINK).
pub fn parse_lnk(d: &[u8]) -> Option<Shortcut> {
    if u32_at(d, 0)? != 0x4C {
        return None;
    }
    let flags = u32_at(d, 0x14)?;
    let unicode = flags & 0x80 != 0;
    let mut pos = 0x4C;
    if flags & 0x01 != 0 {
        pos += 2 + u16_at(d, pos)?;
    }
    let mut s = Shortcut::default();
    if flags & 0x02 != 0 {
        let start = pos;
        let size = u32_at(d, start)?;
        let header = u32_at(d, start + 4)?;
        let info_flags = u32_at(d, start + 8)?;
        if info_flags & 1 != 0 {
            let base = if header >= 0x24 {
                u32_at(d, start + 0x1C).filter(|&o| o != 0).and_then(|o| wstr(d, start + o))
            } else {
                None
            }
            .or_else(|| cstr(d, start + u32_at(d, start + 0x10)?));
            let suffix = if header >= 0x24 {
                u32_at(d, start + 0x20).filter(|&o| o != 0).and_then(|o| wstr(d, start + o))
            } else {
                None
            }
            .or_else(|| cstr(d, start + u32_at(d, start + 0x18)?))
            .unwrap_or_default();
            s.target = base.map(|b| b + &suffix).filter(|t| !t.is_empty());
        }
        pos = start + size;
    }
    let mut read = |pos: &mut usize| -> Option<String> {
        let count = u16_at(d, *pos)?;
        *pos += 2;
        let text = if unicode {
            let units: Vec<u16> = (0..count).filter_map(|k| u16_at(d, *pos + 2 * k).map(|u| u as u16)).collect();
            *pos += 2 * count;
            String::from_utf16_lossy(&units)
        } else {
            let t = d.get(*pos..*pos + count)?.iter().map(|&b| b as char).collect();
            *pos += count;
            t
        };
        Some(text)
    };
    if flags & 0x04 != 0 {
        read(&mut pos)?;
    }
    if flags & 0x08 != 0 {
        s.relative = read(&mut pos);
    }
    if flags & 0x10 != 0 {
        s.working_dir = read(&mut pos);
    }
    if flags & 0x20 != 0 {
        s.args = read(&mut pos).unwrap_or_default();
    }
    Some(s)
}

/// Retrouve un chemin en ignorant la casse, comme Windows.
pub fn find_case_insensitive(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for part in rel.split(['\\', '/']).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            cur.pop();
            continue;
        }
        let exact = cur.join(part);
        if exact.exists() {
            cur = exact;
            continue;
        }
        let lower = part.to_lowercase();
        let found = std::fs::read_dir(&cur)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().to_lowercase() == lower)?;
        cur = found.path();
    }
    Some(cur)
}

/// `C:\GOG Games\X\x.exe` → `<préfixe>/drive_c/GOG Games/X/x.exe` (s'il existe).
pub fn windows_to_unix(prefix: &Path, path: &str) -> Option<PathBuf> {
    let path = path.trim().trim_matches('"');
    let (drive, rest) = path.split_once(':')?;
    let drive = drive.to_lowercase();
    let root = match drive.as_str() {
        "c" => prefix.join("drive_c"),
        "z" => PathBuf::from("/"),
        d if d.len() == 1 => prefix.join("dosdevices").join(format!("{d}:")),
        _ => return None,
    };
    find_case_insensitive(&root, rest)
}

/// Un exécutable proposé.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub path: PathBuf,
    pub args: String,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Indiqué par le script d'installation.
    Script,
    /// Cible d'un raccourci créé par l'installateur.
    Shortcut,
    /// Trouvé en parcourant les fichiers.
    Found,
}

/// Noms d'exécutables qui ne sont pas le jeu.
fn is_junk(name: &str) -> bool {
    let n = name.to_lowercase();
    const WORDS: [&str; 22] = [
        "unins",
        "uninst",
        "setup",
        "install",
        "redist",
        "vcredist",
        "vc_redist",
        "dxsetup",
        "dxwebsetup",
        "directx",
        "crash",
        "report",
        "dotnet",
        "ndp4",
        "oalinst",
        "physx",
        "ue4prereq",
        "prereq",
        "update",
        "helper",
        "cefsharp",
        "easyanticheat_setup",
    ];
    WORDS.iter().any(|w| n.contains(w)) || n == "unitycrashhandler64.exe" || n == "unitycrashhandler32.exe"
}

/// Dossiers de Wine et de Windows à ne pas parcourir.
fn skip_dir(name: &str) -> bool {
    let n = name.to_lowercase();
    matches!(
        n.as_str(),
        "windows"
            | "programdata"
            | "common files"
            | "internet explorer"
            | "windows media player"
            | "windows nt"
            | "microsoft"
            | "microsoft.net"
            | "redist"
            | "_commonredist"
            | "directx"
            | "__installer"
            | "dosdevices"
            | "users"
            | "shadercache"
            | "gstreamer-1.0"
    )
}

/// Ressemblance entre le nom du fichier et celui du jeu (mots en commun).
fn name_score(file: &str, game: &str) -> i64 {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(String::from).collect()
    };
    let file_words = words(file.trim_end_matches(".exe"));
    let joined = file_words.join("");
    let game_words = words(game);
    let mut score = 0;
    for w in &game_words {
        if file_words.contains(w) || joined.contains(w.as_str()) {
            score += 10;
        }
    }
    // Initiales : bg3 pour Baldur's Gate 3.
    let initials: String = game_words.iter().filter_map(|w| w.chars().next()).collect();
    if initials.len() >= 2 && joined.starts_with(&initials) {
        score += 15;
    }
    score
}

/// Exécutables et scripts trouvés sous `dir` (profondeur limitée).
fn scan(dir: &Path, windows: bool, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 || out.len() > 2000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() {
            if !skip_dir(&name) {
                scan(&e.path(), windows, depth - 1, out);
            }
        } else if ty.is_file() {
            let lower = name.to_lowercase();
            let wanted = if windows {
                lower.ends_with(".exe")
            } else {
                lower.ends_with(".sh")
                    || lower.ends_with(".x86_64")
                    || lower.ends_with(".x86")
                    || crate::runner::is_executable(&e.path())
            };
            if wanted && !is_junk(&name) {
                out.push(e.path());
            }
        }
    }
}

/// Raccourcis `.lnk` du préfixe (bureau, menu Démarrer).
fn shortcuts(prefix: &Path) -> Vec<PathBuf> {
    let mut roots = vec![prefix.join("drive_c/ProgramData/Microsoft/Windows/Start Menu")];
    if let Ok(users) = std::fs::read_dir(prefix.join("drive_c/users")) {
        for u in users.flatten() {
            roots.push(u.path().join("Desktop"));
            roots.push(u.path().join("AppData/Roaming/Microsoft/Windows/Start Menu"));
            roots.push(u.path().join("Start Menu"));
        }
    }
    let mut found = Vec::new();
    fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() && depth > 0 {
                walk(&p, depth - 1, found);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                found.push(p);
            }
        }
    }
    for r in roots {
        walk(&r, 4, &mut found);
    }
    found
}

/// Résout un raccourci du préfixe en (exécutable, arguments).
pub fn resolve_lnk(prefix: &Path, lnk: &Path) -> Option<(PathBuf, String)> {
    let s = parse_lnk(&std::fs::read(lnk).ok()?)?;
    let target = s
        .target
        .as_deref()
        .and_then(|t| windows_to_unix(prefix, t))
        .or_else(|| s.relative.as_deref().and_then(|r| find_case_insensitive(lnk.parent()?, r)))?;
    target.is_file().then_some((target, s.args))
}

/// Exécutables proposés, les plus probables d'abord.
/// `script_exe` : celui que donne le script, déjà complété.
pub fn candidates(
    game_name: &str,
    target: &Path,
    prefix: Option<&Path>,
    script_exe: Option<PathBuf>,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |c: Candidate, out: &mut Vec<Candidate>| {
        let key = c.path.canonicalize().unwrap_or_else(|_| c.path.clone());
        if seen.insert(key) {
            out.push(c);
        }
    };
    if let Some(exe) = script_exe {
        let is_lnk = exe.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
        let resolved = match (is_lnk, prefix) {
            (true, Some(p)) => resolve_lnk(p, &exe),
            _ => exe.is_file().then(|| (exe.clone(), String::new())),
        };
        if let Some((path, args)) = resolved {
            push(Candidate { path, args, source: Source::Script }, &mut out);
        }
    }
    if let Some(prefix) = prefix {
        let mut from_lnk: Vec<(PathBuf, String)> = shortcuts(prefix)
            .iter()
            .filter_map(|l| resolve_lnk(prefix, l))
            .filter(|(p, _)| {
                let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
                n.ends_with(".exe") && !is_junk(&n)
            })
            .collect();
        from_lnk.sort_by_key(|(p, _)| -name_score(&p.file_name().unwrap_or_default().to_string_lossy(), game_name));
        for (path, args) in from_lnk {
            push(Candidate { path, args, source: Source::Shortcut }, &mut out);
        }
    }
    let windows = prefix.is_some();
    let mut files = Vec::new();
    let root = match prefix {
        Some(p) if p == target => p.join("drive_c"),
        _ => target.to_path_buf(),
    };
    scan(&root, windows, 7, &mut files);
    let mut scored: Vec<(i64, PathBuf)> = files
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let size = p.metadata().map_or(0, |m| m.len());
            // Les gros exécutables, au nom proche de celui du jeu, peu enfouis.
            let depth = p
                .strip_prefix(&root)
                .map_or(10, |r| r.components().filter(|c| matches!(c, Component::Normal(_))).count());
            let score = name_score(&name, game_name) * 1000 + (size / 1_000_000).min(200) as i64 * 5 - depth as i64 * 3;
            (score, p)
        })
        .collect();
    scored.sort_by_key(|(s, _)| -s);
    for (_, path) in scored.into_iter().take(30) {
        push(Candidate { path, args: String::new(), source: Source::Found }, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Raccourci minimal : en-tête + LinkInfo (chemin local ANSI) + arguments Unicode.
    fn lnk(target: &str, args: &str) -> Vec<u8> {
        let mut d = vec![0u8; 0x4C];
        d[0] = 0x4C;
        let flags: u32 = 0x02 | 0x20 | 0x80;
        d[0x14..0x18].copy_from_slice(&flags.to_le_bytes());
        let header = 0x1Cu32;
        let base = header as usize;
        let suffix = base + target.len() + 1;
        let size = suffix + 1;
        let mut info = Vec::new();
        for v in [size as u32, header, 1, 0, base as u32, 0, suffix as u32] {
            info.extend(v.to_le_bytes());
        }
        info.extend(target.bytes());
        info.push(0);
        info.push(0);
        d.extend(info);
        d.extend((args.encode_utf16().count() as u16).to_le_bytes());
        for u in args.encode_utf16() {
            d.extend(u.to_le_bytes());
        }
        d
    }

    #[test]
    fn reads_shortcuts() {
        let s = parse_lnk(&lnk(r"C:\GOG Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe", "--launcher-skip")).unwrap();
        assert_eq!(s.target.as_deref(), Some(r"C:\GOG Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe"));
        assert_eq!(s.args, "--launcher-skip");
        assert_eq!(parse_lnk(b"nope"), None);
    }

    #[test]
    fn finds_the_game() {
        let dir = std::env::temp_dir().join(format!("cellier-exe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let game = dir.join("drive_c/GOG Games/Baldurs Gate 3/bin");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(dir.join("drive_c/windows/system32")).unwrap();
        for f in ["bg3.exe", "bg3_dx11.exe", "unins000.exe"] {
            std::fs::write(game.join(f), b"MZ").unwrap();
        }
        std::fs::write(dir.join("drive_c/windows/system32/notepad.exe"), b"MZ").unwrap();
        let start = dir.join("drive_c/users/steamuser/Desktop");
        std::fs::create_dir_all(&start).unwrap();
        std::fs::write(start.join("BG3.lnk"), lnk(r"c:\gog games\baldurs gate 3\bin\BG3.EXE", "")).unwrap();

        assert_eq!(windows_to_unix(&dir, r"C:\GOG GAMES\baldurs gate 3\BIN\bg3.exe"), Some(game.join("bg3.exe")));
        let c = candidates("Baldur's Gate 3", &dir, Some(&dir), None);
        assert_eq!(c[0], Candidate { path: game.join("bg3.exe"), args: String::new(), source: Source::Shortcut });
        assert!(c.iter().any(|c| c.path == game.join("bg3_dx11.exe")));
        assert!(!c.iter().any(|c| c.path.ends_with("unins000.exe") || c.path.ends_with("notepad.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
