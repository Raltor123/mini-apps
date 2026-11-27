//! Durées et instants affichés comme `1:23`, `1:02:03` ou `1:23.5`.

/// `83`, `83.5`, `1:23`, `1:23,5`, `1:02:03` → secondes. `None` si illisible
/// ou négatif.
pub fn parse(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let value: f64 = if last {
            part.parse().ok()?
        } else {
            // Les heures et les minutes sont entières.
            part.parse::<u32>().ok()? as f64
        };
        if !value.is_finite() || value < 0.0 || (i > 0 && value >= 60.0) {
            return None;
        }
        total = total * 60.0 + value;
    }
    Some(total)
}

/// Secondes → `m:ss`, `h:mm:ss`, avec un dixième s'il n'est pas nul.
pub fn format(secs: f64) -> String {
    let secs = secs.max(0.0);
    let tenths = (secs * 10.0).round() as u64;
    let (whole, tenth) = (tenths / 10, tenths % 10);
    let (h, m, s) = (whole / 3600, whole / 60 % 60, whole % 60);
    let mut out = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") };
    if tenth != 0 {
        out.push_str(&format!(".{tenth}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("83"), Some(83.0));
        assert_eq!(parse(" 1:23 "), Some(83.0));
        assert_eq!(parse("1:23,5"), Some(83.5));
        assert_eq!(parse("1:02:03"), Some(3723.0));
        assert_eq!(parse("1:60"), None);
        assert_eq!(parse("a"), None);
        assert_eq!(parse("-3"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn formats() {
        assert_eq!(format(83.0), "1:23");
        assert_eq!(format(3723.0), "1:02:03");
        assert_eq!(format(5.25), "0:05.3");
        assert_eq!(format(59.96), "1:00");
        assert_eq!(parse(&format(4000.5)), Some(4000.5));
    }
}
