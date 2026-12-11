//! Petites fonctions partagées.

/// Découpe une ligne d'arguments comme le shell : espaces, guillemets
/// simples et doubles, barre oblique inverse.
pub fn split_args(s: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = s.chars();
    let (mut single, mut double) = (false, false);
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double => {
                single = !single;
                has = true;
            }
            '"' if !single => {
                double = !double;
                has = true;
            }
            '\\' if !single => {
                if let Some(n) = chars.next() {
                    // Entre guillemets doubles, `\` ne protège que `"`, `\`, `$`.
                    if double && !matches!(n, '"' | '\\' | '$') {
                        cur.push('\\');
                    }
                    cur.push(n);
                    has = true;
                }
            }
            c if c.is_whitespace() && !single && !double => {
                if has {
                    args.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        args.push(cur);
    }
    args
}

/// Taille d'un dossier, sans suivre les liens symboliques (les préfixes
/// ont `dosdevices/z: -> /` et `pfx -> .`).
pub fn dir_size(path: &std::path::Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).map_or(0, |entries| entries.flatten().map(|e| dir_size(&e.path())).sum())
}

/// Taille lisible : `152,3 Go`, `12 Mo` (`152.3 GB` en anglais).
pub fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    let fr = crate::i18n::is_fr();
    if b >= 1e9 {
        let n = format!("{:.1}", b / 1e9);
        if fr { format!("{} Go", n.replace('.', ",")) } else { format!("{n} GB") }
    } else if b >= 1e6 {
        format!("{:.0} {}", b / 1e6, if fr { "Mo" } else { "MB" })
    } else {
        format!("{:.0} {}", b / 1e3, if fr { "ko" } else { "kB" })
    }
}

/// Durée de jeu lisible : `12 h 47`, `35 min`, `15 s`.
pub fn format_playtime(secs: f64) -> String {
    if secs < 59.5 {
        return format!("{} s", secs.round() as u64);
    }
    let mins = (secs / 60.0).round() as u64;
    if mins < 60 { format!("{mins} min") } else { format!("{} h {:02}", mins / 60, mins % 60) }
}

/// Date (secondes depuis 1970) au format local `AAAA-MM-JJ`.
pub fn format_date(secs: i64) -> String {
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY : localtime_r écrit dans `tm`, que l'on possède.
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        assert_eq!(split_args(r#"/SP- /DIR="C:\GOG Games\X" 'a b'"#), ["/SP-", r"/DIR=C:\GOG Games\X", "a b"]);
        assert_eq!(split_args("  -a   -b "), ["-a", "-b"]);
        assert_eq!(split_args(r#""""#), [""]);
        assert_eq!(split_args(r"a\ b"), ["a b"]);
    }

    #[test]
    fn sizes() {
        crate::i18n::set(crate::i18n::Lang::Fr);
        assert_eq!(format_size(152_300_000_000), "152,3 Go");
        assert_eq!(format_size(12_400_000), "12 Mo");
    }

    #[test]
    fn playtime() {
        assert_eq!(format_playtime(15.2), "15 s");
        assert_eq!(format_playtime(35.0 * 60.0), "35 min");
        assert_eq!(format_playtime(109.95 * 3600.0), "109 h 57");
    }
}
