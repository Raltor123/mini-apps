//! Recherche floue et tri des résultats.

use std::cmp::Ordering;

use crate::desktop::Item;
use crate::text::fold;

fn is_word_separator(c: char) -> bool {
    matches!(c, ' ' | '-' | '_')
}

/// Qualité d'une correspondance, de la moins bonne à la meilleure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quality {
    /// Lettres dans l'ordre mais éparpillées dans le nom.
    Scattered,
    /// Trouvé seulement dans les mots-clés.
    Keyword,
    /// Au milieu d'un mot du nom.
    Inside,
    /// Au début d'un mot du nom.
    WordStart,
    /// Au début du nom.
    Prefix,
    /// Le nom entier.
    Exact,
}

/// Qualité de la meilleure occurrence contiguë de `needle` dans `haystack`.
fn substring_quality(needle: &str, haystack: &str) -> Option<Quality> {
    if haystack == needle {
        return Some(Quality::Exact);
    }
    haystack
        .match_indices(needle)
        .map(|(pos, _)| match haystack[..pos].chars().next_back() {
            None => Quality::Prefix,
            Some(c) if is_word_separator(c) => Quality::WordStart,
            Some(_) => Quality::Inside,
        })
        .max()
}

/// Score de `needle` dans `haystack` (déjà dans la même casse), ou `None`
/// si `needle` n'en est pas une sous-séquence. La qualité prime ; le nombre
/// départage à qualité égale, les cibles courtes devant les longues.
pub fn score(needle: &str, haystack: &str) -> Option<(Quality, i64)> {
    if needle.is_empty() {
        return Some((Quality::Scattered, 0));
    }
    let hlen = haystack.chars().count() as i64;

    if let Some(quality) = substring_quality(needle, haystack) {
        return Some((quality, -hlen));
    }

    let mut score = 0;
    let mut hay = haystack.chars();
    let mut prev: Option<char> = None;
    let mut contiguous = false;
    for n in needle.chars() {
        loop {
            let h = hay.next()?;
            let at_word_start = prev.is_none_or(is_word_separator);
            prev = Some(h);
            if h == n {
                if at_word_start {
                    score += 15;
                }
                if contiguous {
                    score += 25;
                }
                score += 5;
                contiguous = true;
                break;
            }
            contiguous = false;
        }
    }
    Some((Quality::Scattered, score - hlen / 4))
}

/// Score d'une entrée pour la requête (déjà normalisée si besoin).
fn item_score(item: &Item, query: &str, case_sensitive: bool) -> Option<(Quality, i64)> {
    let (name, extra) = if case_sensitive {
        (&item.display, &item.search_extra)
    } else {
        (&item.display_folded, &item.search_extra_folded)
    };
    let by_name = score(query, name);
    // Dans les mots-clés, seule une correspondance contiguë compte : leur
    // texte est si long que des lettres éparpillées y tombent par hasard.
    let by_keyword = extra
        .as_deref()
        .filter(|_| !query.is_empty())
        .and_then(|extra| substring_quality(query, extra))
        .map(|quality| (Quality::Keyword, quality as i64));
    by_name.max(by_keyword)
}

/// Filtre `items` selon `query` et renvoie les indices des entrées
/// retenues, triés :
///   1. par qualité de correspondance ;
///   2. à qualité égale, les épinglées d'abord, par rang de priorité ;
///   3. puis par score décroissant ;
///   4. à égalité, par ordre alphabétique.
///
/// Une requête vide garde tout, à qualité égale : les favoris apparaissent
/// alors en tête dès l'ouverture.
pub fn filter(items: &[Item], query: &str, case_sensitive: bool) -> Vec<usize> {
    let folded;
    let query = if case_sensitive {
        query
    } else {
        folded = fold(query);
        &folded
    };

    let mut scored: Vec<(usize, (Quality, i64))> =
        items.iter().enumerate().filter_map(|(i, it)| Some((i, item_score(it, query, case_sensitive)?))).collect();

    scored.sort_by(|&(a, (qa, sa)), &(b, (qb, sb))| {
        let (a, b) = (&items[a], &items[b]);
        let by_pin = match (a.pinned, b.pinned) {
            (Some(pa), Some(pb)) => pa.cmp(&pb),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        qb.cmp(&qa).then(by_pin).then(sb.cmp(&sa)).then_with(|| a.display_folded.cmp(&b.display_folded))
    });

    scored.into_iter().map(|(i, _)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pins::PinList;

    fn items(names: &[&str]) -> Vec<Item> {
        names.iter().map(|n| Item::plain(n)).collect()
    }

    fn names<'a>(items: &'a [Item], idx: &[usize]) -> Vec<&'a str> {
        idx.iter().map(|&i| items[i].display.as_str()).collect()
    }

    #[test]
    fn scoring_prefers_prefix_then_word_start_then_scattered() {
        let prefix = score("fire", "firefox").unwrap();
        let word = score("fox", "fire fox").unwrap();
        let inner = score("ref", "firefox").unwrap();
        let scattered = score("ffx", "firefox").unwrap();
        assert!(prefix > word && word > inner && inner > scattered);
        assert_eq!(score("xyz", "firefox"), None);
        assert_eq!(score("", "firefox"), Some((Quality::Scattered, 0)));
        assert_eq!(score("firefoxes", "firefox"), None);
    }

    #[test]
    fn empty_query_keeps_all_sorted_alphabetically() {
        let it = items(&["Zed", "alpha", "Beta"]);
        assert_eq!(names(&it, &filter(&it, "", false)), ["alpha", "Beta", "Zed"]);
    }

    #[test]
    fn pinned_items_come_first_in_priority_order() {
        let mut it = items(&["Deezer", "Discord", "Disks", "Firefox", "kitty"]);
        let mut pins = PinList::default();
        pins.add_list("kitty, Discord");
        pins.apply(&mut it);

        assert_eq!(names(&it, &filter(&it, "", false)), ["kitty", "Discord", "Deezer", "Disks", "Firefox"]);
        // « dis » : Discord épinglé passe devant Disks, et kitty (qui ne
        // correspond pas) disparaît.
        assert_eq!(names(&it, &filter(&it, "dis", false)), ["Discord", "Disks"]);
    }

    #[test]
    fn better_matches_beat_pins() {
        let mut it = items(&["Lutris", "Steam", "System Monitor", "Postes", "Sports Time"]);
        // Contient « s…t…e », mais éparpillé : pas une correspondance.
        it[0].search_extra = Some("games wine runner collections manager".into());
        it[0].search_extra_folded = it[0].search_extra.clone();
        let mut pins = PinList::default();
        pins.add_list("Lutris, Postes, Sports Time, Steam");
        pins.apply(&mut it);

        assert_eq!(names(&it, &filter(&it, "ste", false)), ["Steam", "Postes", "System Monitor", "Sports Time"]);
        // Trouvé par mot-clé, un favori reste derrière un nom qui correspond.
        let mut it = items(&["Lutris", "Wine"]);
        it[0].search_extra_folded = Some("games wine".into());
        pins.apply(&mut it);
        assert_eq!(names(&it, &filter(&it, "win", false)), ["Wine", "Lutris"]);
    }

    #[test]
    fn best_occurrence_counts() {
        assert_eq!(score("st", "custom steam").unwrap().0, Quality::WordStart);
        // Le nom tapé en entier passe devant un favori qui le prolonge.
        let mut it = items(&["Firefox ESR", "Firefox"]);
        let mut pins = PinList::default();
        pins.add_list("Firefox ESR");
        pins.apply(&mut it);
        assert_eq!(names(&it, &filter(&it, "fire", false)), ["Firefox ESR", "Firefox"]);
        assert_eq!(names(&it, &filter(&it, "firefox", false)), ["Firefox", "Firefox ESR"]);
    }

    #[test]
    fn case_and_accents() {
        let it = items(&["Éteindre", "eteindre-bis"]);
        assert_eq!(filter(&it, "ETEIN", false).len(), 2);
        assert_eq!(names(&it, &filter(&it, "É", true)), ["Éteindre"]);
    }

    #[test]
    fn keywords_rank_below_name_matches() {
        let mut it = items(&["Navigateur Web Firefox", "Webcam"]);
        it[0].search_extra = Some("Internet WWW".into());
        it[0].search_extra_folded = Some("internet www".into());
        assert_eq!(names(&it, &filter(&it, "internet", false)), ["Navigateur Web Firefox"]);
        assert_eq!(names(&it, &filter(&it, "web", false)), ["Webcam", "Navigateur Web Firefox"]);
    }
}
