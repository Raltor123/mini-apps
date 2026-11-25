//! Recherche floue et tri des résultats.

use std::cmp::Ordering;

use crate::desktop::Item;
use crate::text::fold;

fn is_word_separator(c: char) -> bool {
    matches!(c, ' ' | '-' | '_')
}

/// Score de `needle` dans `haystack` (déjà dans la même casse), ou `None`
/// si `needle` n'en est pas une sous-séquence. Une sous-chaîne contiguë
/// est fortement favorisée, avec un bonus en début de chaîne ou de mot ;
/// les cibles courtes passent devant les longues.
pub fn score(needle: &str, haystack: &str) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    let hlen = haystack.chars().count() as i64;

    if let Some(pos) = haystack.find(needle) {
        let mut score = 1000;
        match haystack[..pos].chars().next_back() {
            None => score += 500,
            Some(c) if is_word_separator(c) => score += 200,
            Some(_) => {}
        }
        score += (200 - hlen).max(0);
        return Some(score);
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
    Some(score - hlen / 4)
}

/// Score d'une entrée pour la requête (déjà normalisée si besoin).
fn item_score(item: &Item, query: &str, case_sensitive: bool) -> Option<i64> {
    let (name, extra) = if case_sensitive {
        (&item.display, &item.search_extra)
    } else {
        (&item.display_folded, &item.search_extra_folded)
    };
    score(query, name).or_else(|| {
        // Une correspondance trouvée seulement dans les mots-clés reste
        // utile, mais passe toujours après une correspondance sur le nom.
        score(query, extra.as_deref()?).map(|s| s / 4 - 50)
    })
}

/// Filtre `items` selon `query` et renvoie les indices des entrées
/// retenues, triés :
///   1. les épinglées d'abord, par rang de priorité ;
///   2. puis par score décroissant ;
///   3. à égalité, par ordre alphabétique.
///
/// Une requête vide garde tout : les favoris apparaissent alors en tête dès
/// l'ouverture.
pub fn filter(items: &[Item], query: &str, case_sensitive: bool) -> Vec<usize> {
    let folded;
    let query = if case_sensitive {
        query
    } else {
        folded = fold(query);
        &folded
    };

    let mut scored: Vec<(usize, i64)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| Some((i, item_score(it, query, case_sensitive)?)))
        .collect();

    scored.sort_by(|&(a, sa), &(b, sb)| {
        let (a, b) = (&items[a], &items[b]);
        let by_pin = match (a.pinned, b.pinned) {
            (Some(pa), Some(pb)) => pa.cmp(&pb),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        by_pin
            .then(sb.cmp(&sa))
            .then_with(|| a.display_folded.cmp(&b.display_folded))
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
        assert_eq!(score("", "firefox"), Some(0));
        assert_eq!(score("firefoxes", "firefox"), None);
    }

    #[test]
    fn empty_query_keeps_all_sorted_alphabetically() {
        let it = items(&["Zed", "alpha", "Beta"]);
        assert_eq!(
            names(&it, &filter(&it, "", false)),
            ["alpha", "Beta", "Zed"]
        );
    }

    #[test]
    fn pinned_items_come_first_in_priority_order() {
        let mut it = items(&["Deezer", "Discord", "Disks", "Firefox", "kitty"]);
        let mut pins = PinList::default();
        pins.add_list("kitty, Discord");
        pins.apply(&mut it);

        assert_eq!(
            names(&it, &filter(&it, "", false)),
            ["kitty", "Discord", "Deezer", "Disks", "Firefox"]
        );
        // « dis » : Discord épinglé passe devant Disks, et kitty (qui ne
        // correspond pas) disparaît.
        assert_eq!(names(&it, &filter(&it, "dis", false)), ["Discord", "Disks"]);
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
        assert_eq!(
            names(&it, &filter(&it, "internet", false)),
            ["Navigateur Web Firefox"]
        );
        assert_eq!(
            names(&it, &filter(&it, "web", false)),
            ["Webcam", "Navigateur Web Firefox"]
        );
    }
}
