//! Protocole entre le téléphone et l'ordinateur, sur TCP. Les messages de
//! contrôle sont des lignes de texte, champs séparés par des tabulations :
//!
//! - téléphone → `DISTANTLENS 1 \t <nom du téléphone>` dès la connexion ;
//! - ordinateur → `CONNECT \t <nom de l'ordinateur>` ;
//! - téléphone → `ACCEPT` ou `REFUSE`, une fois que la personne a répondu
//!   sur le téléphone : rien ne part sans son accord.
//!
//! (La suite — réglages demandés, flux vidéo — viendra avec la caméra.)

/// Port TCP sur lequel le téléphone attend l'ordinateur (celui de
/// cartographer, 38741, plus un).
pub const PORT: u16 = 38742;

/// Début de la première ligne envoyée par le téléphone : reconnaît l'appli
/// parmi les autres services du réseau, et la version du protocole.
pub const HELLO: &str = "DISTANTLENS 1";

/// Ligne d'annonce du téléphone.
pub fn hello_line(phone_name: &str) -> String {
    format!("{HELLO}\t{}\n", clean_name(phone_name))
}

/// Nom du téléphone lu dans sa ligne d'annonce ; `None` si ce n'est pas
/// Distantlens (ou pas cette version du protocole).
pub fn parse_hello(line: &str) -> Option<String> {
    let rest = line.trim_end_matches(['\r', '\n']).strip_prefix(HELLO)?;
    match rest.strip_prefix('\t') {
        Some(name) => Some(clean_name(name)),
        None if rest.is_empty() => Some(String::new()),
        None => None,
    }
}

/// Nom montré à l'autre appareil : une ligne, sans tabulation, raisonnable.
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).take(64).collect();
    name.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_round_trip() {
        let line = hello_line("Pixel 9 du salon");
        assert_eq!(line, "DISTANTLENS 1\tPixel 9 du salon\n");
        assert_eq!(parse_hello(&line).as_deref(), Some("Pixel 9 du salon"));
    }

    #[test]
    fn hello_rejects_other_services() {
        assert_eq!(parse_hello("SSH-2.0-OpenSSH_9.9"), None);
        assert_eq!(parse_hello("DISTANTLENS 10\tx"), None);
        assert_eq!(parse_hello("DISTANTLENS 1").as_deref(), Some(""));
    }

    #[test]
    fn names_stay_on_one_line() {
        assert_eq!(clean_name(" a\tb\nc "), "a b c");
        assert_eq!(clean_name(&"x".repeat(100)).len(), 64);
    }
}
