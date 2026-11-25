//! Applications épinglées : toujours en tête des résultats qui les
//! concernent, dans l'ordre de priorité déclaré par l'utilisateur.

use crate::desktop::Item;
use crate::text::fold;

/// Liste ordonnée des motifs épinglés (`pinned = a, b, c` dans la config,
/// ou `--pin`). Le premier de la liste est le plus prioritaire.
#[derive(Debug, Clone, Default)]
pub struct PinList {
    patterns: Vec<String>,
}

impl PinList {
    /// Ajoute chaque nom d'une liste séparée par des virgules, en dernière
    /// priorité. Les noms vides sont ignorés.
    pub fn add_list(&mut self, list: &str) {
        self.patterns.extend(
            list.split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(fold),
        );
    }

    /// Rang du premier motif qui désigne `item` : son nom affiché, ou son
    /// identifiant `.desktop` avec ou sans le suffixe (casse et accents
    /// ignorés).
    pub fn find(&self, item: &Item) -> Option<usize> {
        let id = item.desktop_id.as_deref().map(fold);
        let id_short = id.as_deref().and_then(|i| i.strip_suffix(".desktop"));
        self.patterns.iter().position(|p| {
            *p == item.display_folded
                || Some(p.as_str()) == id.as_deref()
                || Some(p.as_str()) == id_short
        })
    }

    /// Renseigne `pinned` sur chaque entrée.
    pub fn apply(&self, items: &mut [Item]) {
        for it in items {
            it.pinned = self.find(it);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str) -> Item {
        Item {
            desktop_id: Some(id.into()),
            ..Item::plain(name)
        }
    }

    #[test]
    fn matches_name_or_id() {
        let mut pins = PinList::default();
        pins.add_list(" Discord , org.mozilla.firefox.desktop,,kitty");
        pins.add_list("Éditeur");
        assert_eq!(pins.find(&app("Discord", "discord.desktop")), Some(0));
        assert_eq!(
            pins.find(&app("Navigateur", "org.mozilla.firefox.desktop")),
            Some(1)
        );
        assert_eq!(pins.find(&app("Terminal", "KITTY.desktop")), Some(2));
        assert_eq!(pins.find(&app("editeur", "x.desktop")), Some(3));
        assert_eq!(pins.find(&app("Disco", "disco.desktop")), None);
    }
}
