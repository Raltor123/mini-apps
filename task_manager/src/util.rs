use std::path::Path;

use crate::i18n::tr;

pub fn read_str(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

pub fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read_str(path)?.parse().ok()
}

pub fn read_i64(path: impl AsRef<Path>) -> Option<i64> {
    read_str(path)?.parse().ok()
}

pub fn fmt_bytes(b: f64) -> String {
    const UNITS_EN: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    const UNITS_FR: [&str; 6] = ["o", "Ko", "Mo", "Go", "To", "Po"];
    let units = tr!(UNITS_EN, UNITS_FR);
    let mut v = b;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 100.0 { format!("{v:.0} {}", units[i]) } else { format!("{v:.1} {}", units[i]) }
}

pub fn fmt_rate(b: f64) -> String {
    format!("{}/s", fmt_bytes(b))
}

pub fn fmt_bits(bytes_per_s: f64) -> String {
    let bits = bytes_per_s * 8.0;
    if bits >= 1e9 {
        format!("{:.1} Gbit/s", bits / 1e9)
    } else if bits >= 1e6 {
        format!("{:.1} Mbit/s", bits / 1e6)
    } else if bits >= 1e3 {
        format!("{:.0} Kbit/s", bits / 1e3)
    } else {
        format!("{bits:.0} bit/s")
    }
}

pub fn fmt_duration(secs: u64) -> String {
    let d = secs / 86400;
    let h = (secs % 86400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if d > 0 { format!("{d}:{h:02}:{m:02}:{s:02}") } else { format!("{h}:{m:02}:{s:02}") }
}

pub fn fmt_mhz(mhz: f64) -> String {
    if mhz >= 1000.0 { format!("{:.2} GHz", mhz / 1000.0) } else { format!("{mhz:.0} MHz") }
}

pub fn clk_tck() -> f64 {
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

pub fn page_size() -> u64 {
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 { v as u64 } else { 4096 }
}

/// Table uid -> nom d'utilisateur depuis /etc/passwd.
pub fn users() -> std::collections::HashMap<u32, String> {
    let mut m = std::collections::HashMap::new();
    if let Ok(s) = std::fs::read_to_string("/etc/passwd") {
        for line in s.lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() > 2
                && let Ok(uid) = f[2].parse()
            {
                m.insert(uid, f[0].to_owned());
            }
        }
    }
    m
}
