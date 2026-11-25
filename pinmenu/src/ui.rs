//! État de l'interface (saisie, résultats, sélection) et raccourcis
//! clavier. Indépendant de Wayland : `app.rs` traduit les événements en
//! [`KeyInput`] et exécute l'[`Action`] renvoyée.

use smithay_client_toolkit::seat::keyboard::Keysym;

use crate::config::Config;
use crate::desktop::Item;
use crate::matcher;
use crate::text;

/// Une touche pressée, avec l'état des modificateurs.
#[derive(Debug, Clone)]
pub struct KeyInput {
    pub sym: Keysym,
    /// Texte produit par la touche selon la disposition clavier.
    pub text: Option<String>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Ce que l'application doit faire après une touche.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Rien n'a changé.
    None,
    /// L'affichage doit être mis à jour.
    Redraw,
    /// Fermer sans rien choisir.
    Cancel,
    /// Lancer/afficher l'entrée `item` (indice dans la liste complète ;
    /// `None` si aucun résultat), puis fermer si `close`.
    Accept { item: Option<usize>, close: bool },
    /// Utiliser le texte tapé tel quel (Maj+Entrée).
    AcceptRaw(String),
    /// Épingler / désépingler l'entrée `usize` (Alt+P).
    TogglePin(usize),
    /// Monter / descendre l'entrée épinglée `item` d'un cran (Alt+↑/↓).
    MovePin { item: usize, up: bool },
    /// Passer de l'anglais au français ou inversement (Ctrl+L).
    ToggleLanguage,
}

#[derive(Debug, Default)]
pub struct Ui {
    pub query: String,
    /// Position du curseur dans `query`, en octets (toujours sur une
    /// frontière de caractère).
    pub cursor: usize,
    /// Indices dans la liste complète des entrées, dans l'ordre affiché.
    pub matches: Vec<usize>,
    pub selected: usize,
    /// Premier résultat visible (mode vertical).
    pub scroll: usize,
}

/// Lettre ASCII minuscule correspondant à `sym`, quelle que soit la casse
/// (Ctrl+Maj+N doit se comporter comme Ctrl+N).
fn letter(sym: Keysym) -> Option<char> {
    char::from_u32(sym.raw()).filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_lowercase())
}

impl Ui {
    pub fn new(items: &[Item], cfg: &Config) -> Self {
        let mut ui = Ui::default();
        ui.refilter(items, cfg);
        ui
    }

    pub fn selected_item(&self) -> Option<usize> {
        self.matches.get(self.selected).copied()
    }

    /// Refiltre après un changement d'épingles, en gardant l'entrée `keep`
    /// sélectionnée là où elle a été déplacée.
    pub fn refresh(&mut self, items: &[Item], cfg: &Config, keep: usize) {
        self.refilter(items, cfg);
        if let Some(pos) = self.matches.iter().position(|&i| i == keep) {
            self.move_selection(pos as isize, cfg.lines);
        }
    }

    pub fn refilter(&mut self, items: &[Item], cfg: &Config) {
        self.matches = matcher::filter(items, &self.query, cfg.case_sensitive);
        self.selected = 0;
        self.scroll = 0;
    }

    fn set_query(&mut self, text: &str) {
        self.query = text.to_owned();
        self.cursor = self.query.len();
    }

    fn delete_range(&mut self, start: usize, end: usize) {
        if start < end {
            self.query.replace_range(start..end, "");
            self.cursor = start;
        }
    }

    fn move_selection(&mut self, delta: isize, lines: u32) {
        let count = self.matches.len() as isize;
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        let lines = lines as usize;
        if lines > 0 {
            if self.selected < self.scroll {
                self.scroll = self.selected;
            } else if self.selected >= self.scroll + lines {
                self.scroll = self.selected + 1 - lines;
            }
        }
    }

    pub fn handle_key(&mut self, key: &KeyInput, items: &[Item], cfg: &Config) -> Action {
        let sym = key.sym;
        let ctrl = |c: char| key.ctrl && letter(sym) == Some(c);
        let alt = |c: char| key.alt && letter(sym) == Some(c);
        let page = cfg.lines.max(1) as isize;

        // Texte modifié : refiltre et redessine.
        let edited = |ui: &mut Ui| {
            ui.refilter(items, cfg);
            Action::Redraw
        };

        if sym == Keysym::Escape || ctrl('c') || ctrl('g') {
            return Action::Cancel;
        }

        if sym == Keysym::Return || sym == Keysym::KP_Enter {
            if key.shift {
                if self.query.is_empty() {
                    return Action::None;
                }
                return Action::AcceptRaw(self.query.clone());
            }
            let item = self.selected_item();
            if key.ctrl {
                self.set_query("");
                self.refilter(items, cfg);
                return Action::Accept { item, close: false };
            }
            return Action::Accept { item, close: true };
        }

        if sym == Keysym::Tab {
            if let Some(i) = self.selected_item() {
                self.set_query(&items[i].display);
                return edited(self);
            }
            return Action::None;
        }

        if alt('p') {
            // Pas d'épingles en mode dmenu : les entrées viennent de stdin.
            return match self.selected_item() {
                Some(i) if !cfg.dmenu => Action::TogglePin(i),
                _ => Action::None,
            };
        }

        if ctrl('l') {
            // En mode dmenu, les entrées viennent de stdin : rien à traduire.
            return if cfg.dmenu { Action::None } else { Action::ToggleLanguage };
        }

        // Alt+↑/↓ réordonne les épingles ; sur une entrée non épinglée (ou en
        // mode dmenu), ce sont des flèches ordinaires.
        let arrow_up = sym == Keysym::Up || sym == Keysym::KP_Up;
        if key.alt
            && (arrow_up || sym == Keysym::Down || sym == Keysym::KP_Down)
            && let Some(i) = self.selected_item().filter(|&i| !cfg.dmenu && items[i].pinned.is_some())
        {
            return Action::MovePin { item: i, up: arrow_up };
        }

        let selection = if sym == Keysym::Down || sym == Keysym::KP_Down || ctrl('n') || alt('l') {
            Some(1)
        } else if sym == Keysym::Up || sym == Keysym::KP_Up || ctrl('p') || alt('h') {
            Some(-1)
        } else if sym == Keysym::Page_Down || alt('j') {
            Some(page)
        } else if sym == Keysym::Page_Up || alt('k') {
            Some(-page)
        } else {
            None
        };
        if let Some(delta) = selection {
            self.move_selection(delta, cfg.lines);
            return Action::Redraw;
        }

        let cursor = self.cursor;
        let len = self.query.len();

        if sym == Keysym::BackSpace || ctrl('h') {
            if cursor == 0 {
                return Action::None;
            }
            self.delete_range(text::prev_char(&self.query, cursor), cursor);
            return edited(self);
        }
        if sym == Keysym::Delete || sym == Keysym::KP_Delete || ctrl('d') {
            if cursor == len {
                return Action::None;
            }
            self.delete_range(cursor, text::next_char(&self.query, cursor));
            return edited(self);
        }
        if ctrl('w') {
            self.delete_range(text::prev_word(&self.query, cursor), cursor);
            return edited(self);
        }
        if ctrl('u') {
            self.delete_range(0, cursor);
            return edited(self);
        }
        if ctrl('k') {
            self.delete_range(cursor, len);
            return edited(self);
        }

        let new_cursor = if (key.ctrl && sym == Keysym::Left) || alt('b') {
            Some(text::prev_word(&self.query, cursor))
        } else if (key.ctrl && sym == Keysym::Right) || alt('f') {
            Some(text::next_word(&self.query, cursor))
        } else if sym == Keysym::Left || sym == Keysym::KP_Left || ctrl('b') {
            Some(text::prev_char(&self.query, cursor))
        } else if sym == Keysym::Right || sym == Keysym::KP_Right || ctrl('f') {
            Some(text::next_char(&self.query, cursor))
        } else if sym == Keysym::Home || sym == Keysym::KP_Home || ctrl('a') {
            Some(0)
        } else if sym == Keysym::End || sym == Keysym::KP_End || ctrl('e') {
            Some(len)
        } else {
            None
        };
        if let Some(c) = new_cursor {
            self.cursor = c;
            return Action::Redraw;
        }

        if !key.ctrl
            && !key.alt
            && let Some(t) = key.text.as_deref().filter(|t| t.chars().all(|c| !c.is_control()))
            && !t.is_empty()
        {
            self.query.insert_str(cursor, t);
            self.cursor += t.len();
            return edited(self);
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        items: Vec<Item>,
        cfg: Config,
        ui: Ui,
    }

    impl Harness {
        fn new(names: &[&str], lines: u32) -> Self {
            let items: Vec<Item> = names.iter().map(|n| Item::plain(n)).collect();
            let cfg = Config { lines, ..Config::default() };
            let ui = Ui::new(&items, &cfg);
            Harness { items, cfg, ui }
        }

        fn press(&mut self, sym: Keysym, ctrl: bool, alt: bool, shift: bool) -> Action {
            let key = KeyInput { sym, text: None, ctrl, alt, shift };
            self.ui.handle_key(&key, &self.items, &self.cfg)
        }

        fn key(&mut self, sym: Keysym) -> Action {
            self.press(sym, false, false, false)
        }

        fn ctrl(&mut self, sym: Keysym) -> Action {
            self.press(sym, true, false, false)
        }

        fn typ(&mut self, s: &str) {
            for c in s.chars() {
                let key = KeyInput {
                    sym: Keysym::from(c as u32),
                    text: Some(c.to_string()),
                    ctrl: false,
                    alt: false,
                    shift: false,
                };
                self.ui.handle_key(&key, &self.items, &self.cfg);
            }
        }

        fn shown(&self) -> Vec<&str> {
            self.ui.matches.iter().map(|&i| self.items[i].display.as_str()).collect()
        }
    }

    #[test]
    fn typing_filters_and_editing_keys() {
        let mut h = Harness::new(&["Firefox", "Fichiers", "Discord"], 8);
        h.typ("fich");
        assert_eq!(h.shown(), ["Fichiers"]);

        h.key(Keysym::BackSpace);
        h.key(Keysym::BackSpace);
        assert_eq!(h.ui.query, "fi");
        // Deux préfixes : le plus court passe devant.
        assert_eq!(h.shown(), ["Firefox", "Fichiers"]);

        h.key(Keysym::Home);
        h.typ("x");
        assert_eq!((h.ui.query.as_str(), h.ui.cursor), ("xfi", 1));
        h.ctrl(Keysym::k);
        assert_eq!(h.ui.query, "x");

        h.typ(" un deux");
        h.ctrl(Keysym::w);
        assert_eq!(h.ui.query, "x un ");
        h.ctrl(Keysym::u);
        assert_eq!(h.ui.query, "");
        assert_eq!(h.shown().len(), 3);
    }

    #[test]
    fn cursor_moves_by_char_and_word() {
        let mut h = Harness::new(&[], 8);
        h.typ("été là");
        h.key(Keysym::Left);
        assert_eq!(&h.ui.query[h.ui.cursor..], "à");
        h.ctrl(Keysym::Left);
        assert_eq!(&h.ui.query[h.ui.cursor..], "là");
        h.key(Keysym::Delete);
        assert_eq!(h.ui.query, "été à");
        h.press(Keysym::f, false, true, false);
        assert_eq!(h.ui.cursor, h.ui.query.len());
    }

    #[test]
    fn selection_wraps_and_scrolls() {
        let mut h = Harness::new(&["a", "b", "c", "d", "e"], 2);
        h.key(Keysym::Down);
        h.key(Keysym::Down);
        assert_eq!((h.ui.selected, h.ui.scroll), (2, 1));
        h.key(Keysym::Up);
        h.key(Keysym::Up);
        h.key(Keysym::Up);
        assert_eq!((h.ui.selected, h.ui.scroll), (4, 3));
        h.key(Keysym::Page_Down);
        assert_eq!(h.ui.selected, 1);
        h.ctrl(Keysym::P); // Ctrl+Maj+P vaut Ctrl+P
        assert_eq!(h.ui.selected, 0);
    }

    #[test]
    fn accept_variants() {
        let mut h = Harness::new(&["alpha", "beta"], 8);
        h.key(Keysym::Down);
        assert_eq!(h.key(Keysym::Return), Action::Accept { item: Some(1), close: true });

        h.typ("bet");
        assert_eq!(h.ctrl(Keysym::Return), Action::Accept { item: Some(1), close: false });
        assert_eq!(h.ui.query, "");

        h.typ("ls -l");
        assert_eq!(h.press(Keysym::Return, false, false, true), Action::AcceptRaw("ls -l".into()));

        h.ctrl(Keysym::u);
        h.typ("zzz");
        assert_eq!(h.key(Keysym::KP_Enter), Action::Accept { item: None, close: true });
        assert_eq!(h.key(Keysym::Escape), Action::Cancel);
        assert_eq!(h.ctrl(Keysym::g), Action::Cancel);
    }

    #[test]
    fn tab_completes_selection() {
        let mut h = Harness::new(&["Firefox", "Fichiers"], 8);
        h.typ("fi");
        h.key(Keysym::Down);
        h.key(Keysym::Tab);
        assert_eq!(h.ui.query, "Fichiers");
        assert_eq!(h.ui.cursor, "Fichiers".len());
        assert_eq!(h.shown(), ["Fichiers"]);
    }

    #[test]
    fn alt_p_toggles_pin_and_selection_follows() {
        let mut h = Harness::new(&["alpha", "beta", "gamma"], 8);
        h.key(Keysym::Down);
        h.key(Keysym::Down);
        assert_eq!(h.press(Keysym::p, false, true, false), Action::TogglePin(2));
        assert_eq!(h.press(Keysym::P, false, true, true), Action::TogglePin(2));

        // Ce que fait l'app : gamma passe en tête, la sélection le suit.
        h.items[2].pinned = Some(0);
        h.ui.refresh(&h.items, &h.cfg, 2);
        assert_eq!(h.shown(), ["gamma", "alpha", "beta"]);
        assert_eq!(h.ui.selected_item(), Some(2));

        // Alt+flèches : réordonne une épingle, sinon déplace la sélection.
        assert_eq!(h.press(Keysym::Up, false, true, false), Action::MovePin { item: 2, up: true });
        assert_eq!(h.press(Keysym::KP_Down, false, true, false), Action::MovePin { item: 2, up: false });
        h.key(Keysym::Down);
        assert_eq!(h.press(Keysym::Down, false, true, false), Action::Redraw);
        assert_eq!(h.shown()[h.ui.selected], "beta");

        h.cfg.dmenu = true;
        assert_eq!(h.press(Keysym::p, false, true, false), Action::None);
        assert_eq!(h.ctrl(Keysym::l), Action::None);
        h.cfg.dmenu = false;
        assert_eq!(h.ctrl(Keysym::L), Action::ToggleLanguage);
        h.cfg.dmenu = true;
        h.ui.refresh(&h.items, &h.cfg, 2);
        assert_eq!(h.press(Keysym::Up, false, true, false), Action::Redraw);
    }

    #[test]
    fn control_text_is_ignored() {
        let mut h = Harness::new(&[], 8);
        let key = KeyInput {
            sym: Keysym::from(0xff1bu32),
            text: Some("\u{1b}".into()),
            ctrl: false,
            alt: false,
            shift: false,
        };
        assert_eq!(h.ui.handle_key(&key, &h.items, &h.cfg), Action::Cancel);
        let key = KeyInput { sym: Keysym::NoSymbol, text: Some("\u{7f}".into()), ..key };
        assert_eq!(h.ui.handle_key(&key, &h.items, &h.cfg), Action::None);
    }
}
