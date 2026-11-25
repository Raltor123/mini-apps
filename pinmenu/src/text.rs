//! Petits utilitaires de texte : normalisation pour la recherche et
//! déplacements du curseur dans une chaîne UTF-8.

/// Normalise `s` pour la comparaison : minuscules (Unicode complet) et
/// accents latins courants retirés, pour que « ecran » trouve « Écran » et
/// que « Éteindre » s'épingle avec « eteindre ».
///
/// Le résultat sert uniquement à comparer : il n'est jamais affiché et ses
/// indices ne correspondent pas forcément à ceux de `s`.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match strip_accent(c) {
            Some(base) => out.push_str(base),
            None => out.push(c),
        }
    }
    out
}

fn strip_accent(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ľ' | 'ł' | 'ĺ' | 'ļ' => "l",
        'ñ' | 'ń' | 'ň' | 'ņ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ř' | 'ŗ' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' => "s",
        'ť' | 'ţ' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ý' | 'ÿ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// Position (en octets) du caractère qui précède `pos` dans `s`.
pub fn prev_char(s: &str, pos: usize) -> usize {
    s[..pos].char_indices().next_back().map_or(0, |(i, _)| i)
}

/// Position (en octets) juste après le caractère qui commence à `pos`.
pub fn next_char(s: &str, pos: usize) -> usize {
    s[pos..].chars().next().map_or(pos, |c| pos + c.len_utf8())
}

/// Début du mot qui précède `pos` (les espaces juste avant sont sautés),
/// façon readline (Ctrl+W, Alt+B).
pub fn prev_word(s: &str, pos: usize) -> usize {
    let before = &s[..pos];
    let trimmed = before.trim_end_matches(' ');
    trimmed.rfind(' ').map_or(0, |i| i + 1)
}

/// Fin du mot qui suit `pos` (les espaces juste après sont sautés).
pub fn next_word(s: &str, pos: usize) -> usize {
    let after = &s[pos..];
    let skipped = after.len() - after.trim_start_matches(' ').len();
    let rest = &after[skipped..];
    pos + skipped + rest.find(' ').unwrap_or(rest.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_lowercases_and_strips_accents() {
        assert_eq!(fold("Éteindre"), "eteindre");
        assert_eq!(fold("ÇA VA À L'ÉCOLE"), "ca va a l'ecole");
        assert_eq!(fold("Œuvre"), "oeuvre");
        assert_eq!(fold("Firefox"), "firefox");
        assert_eq!(fold("日本"), "日本");
    }

    #[test]
    fn char_navigation_respects_utf8() {
        let s = "aé€b";
        assert_eq!(next_char(s, 0), 1);
        assert_eq!(next_char(s, 1), 3);
        assert_eq!(next_char(s, 3), 6);
        assert_eq!(next_char(s, s.len()), s.len());
        assert_eq!(prev_char(s, 6), 3);
        assert_eq!(prev_char(s, 3), 1);
        assert_eq!(prev_char(s, 0), 0);
    }

    #[test]
    fn word_navigation() {
        let s = "foo  bar baz";
        assert_eq!(prev_word(s, s.len()), 9);
        assert_eq!(prev_word(s, 9), 5);
        assert_eq!(prev_word(s, 5), 0);
        assert_eq!(next_word(s, 0), 3);
        assert_eq!(next_word(s, 3), 8);
        assert_eq!(next_word(s, 8), s.len());
    }
}
