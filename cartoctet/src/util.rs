//! Petites fonctions utilitaires : formatage des tailles, des dates, des nombres.

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["octets", "Ko", "Mo", "Go", "To", "Po"];
    if bytes < 1024 {
        return format!("{bytes} octets");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Formate un entier avec des espaces comme séparateurs de milliers.
pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// Formate un horodatage Unix (secondes) en date locale.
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
        format!(
            "{:02}/{:02}/{:04} {:02}:{:02}",
            tm.tm_mday,
            tm.tm_mon + 1,
            tm.tm_year + 1900,
            tm.tm_hour,
            tm.tm_min
        )
    }
}

pub fn percent(part: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (part as f64 / total as f64 * 100.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0 octets");
        assert_eq!(format_size(1023), "1023 octets");
        assert_eq!(format_size(1024), "1.0 Ko");
        assert_eq!(format_size(1536 * 1024 * 1024), "1.5 Go");
    }

    #[test]
    fn counts() {
        assert_eq!(format_count(12), "12");
        assert_eq!(format_count(1234), "1\u{202f}234");
        assert_eq!(format_count(1234567), "1\u{202f}234\u{202f}567");
    }
}
