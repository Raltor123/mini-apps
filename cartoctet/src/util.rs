//! Petites fonctions utilitaires : formatage des tailles, des dates, des nombres.

use crate::i18n::{self, Lang};

pub fn format_size(bytes: u64) -> String {
    format_size_in(i18n::current(), bytes)
}

fn format_size_in(lang: Lang, bytes: u64) -> String {
    let units: [&str; 6] = match lang {
        Lang::En => ["bytes", "KB", "MB", "GB", "TB", "PB"],
        Lang::Fr => ["octets", "Ko", "Mo", "Go", "To", "Po"],
    };
    if bytes < 1024 {
        return format!("{bytes} {}", units[0]);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", units[unit])
}

/// Formate un entier avec un séparateur de milliers : espace fine en
/// français, virgule en anglais.
pub fn format_count(n: u64) -> String {
    format_count_in(i18n::current(), n)
}

fn format_count_in(lang: Lang, n: u64) -> String {
    let sep = match lang {
        Lang::En => ',',
        Lang::Fr => '\u{202f}',
    };
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// Formate un horodatage Unix (secondes) en date locale : `jj/mm/aaaa hh:mm`
/// en français, `aaaa-mm-jj hh:mm` en anglais.
pub fn format_time(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    // SAFETY: localtime_r écrit uniquement dans `tm`, que nous possédons.
    unsafe {
        let t: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        let (y, m, d) = (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
        match i18n::current() {
            Lang::En => format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", tm.tm_hour, tm.tm_min),
            Lang::Fr => format!("{d:02}/{m:02}/{y:04} {:02}:{:02}", tm.tm_hour, tm.tm_min),
        }
    }
}

pub fn percent(part: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (part as f64 / total as f64 * 100.0) as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(format_size_in(Lang::Fr, 0), "0 octets");
        assert_eq!(format_size_in(Lang::Fr, 1023), "1023 octets");
        assert_eq!(format_size_in(Lang::Fr, 1024), "1.0 Ko");
        assert_eq!(format_size_in(Lang::Fr, 1536 * 1024 * 1024), "1.5 Go");
        assert_eq!(format_size_in(Lang::En, 1023), "1023 bytes");
        assert_eq!(format_size_in(Lang::En, 1536 * 1024 * 1024), "1.5 GB");
    }

    #[test]
    fn counts() {
        assert_eq!(format_count_in(Lang::Fr, 12), "12");
        assert_eq!(format_count_in(Lang::Fr, 1234), "1\u{202f}234");
        assert_eq!(format_count_in(Lang::Fr, 1234567), "1\u{202f}234\u{202f}567");
        assert_eq!(format_count_in(Lang::En, 1234567), "1,234,567");
    }
}
