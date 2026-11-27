//! Pile annuler / rétablir bornée en mémoire.
//!
//! Générique sur le contenu des entrées pour pouvoir être testée seule. Chaque entrée
//! déclare son coût en octets (les tuiles qu'elle est seule à retenir) ; quand le total
//! dépasse la limite, les plus anciennes entrées sont oubliées. La dernière entrée est
//! toujours conservée, même si elle dépasse la limite à elle seule.

use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Entry<T> {
    pub name: String,
    pub item: T,
    pub cost: usize,
}

#[derive(Debug)]
pub struct History<T> {
    undo: VecDeque<Entry<T>>,
    redo: Vec<Entry<T>>,
    bytes: usize,
    limit: usize,
}

/// Limite par défaut : 1 Gio (une édition pleine d'un calque de 12 Mpx coûte ≈ 48 Mio).
pub const DEFAULT_LIMIT: usize = 1 << 30;

impl<T> History<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
            limit,
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        self.trim();
    }

    /// Mémoire estimée retenue par l'historique.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Dernière entrée de la pile « annuler », pour la fusionner avec une modification qui la prolonge.
    pub fn top_mut(&mut self) -> Option<&mut Entry<T>> {
        self.undo.back_mut()
    }

    pub fn undo_name(&self) -> Option<&str> {
        self.undo.back().map(|e| e.name.as_str())
    }

    pub fn redo_name(&self) -> Option<&str> {
        self.redo.last().map(|e| e.name.as_str())
    }

    /// Nouvelle action de l'utilisateur : la pile « rétablir » est abandonnée.
    pub fn push(&mut self, entry: Entry<T>) {
        for e in self.redo.drain(..) {
            self.bytes -= e.cost;
        }
        self.bytes += entry.cost;
        self.undo.push_back(entry);
        self.trim();
    }

    pub fn pop_undo(&mut self) -> Option<Entry<T>> {
        let e = self.undo.pop_back()?;
        self.bytes -= e.cost;
        Some(e)
    }

    /// Place une entrée qui vient d'être annulée sur la pile « rétablir ».
    pub fn push_redo(&mut self, entry: Entry<T>) {
        self.bytes += entry.cost;
        self.redo.push(entry);
    }

    pub fn pop_redo(&mut self) -> Option<Entry<T>> {
        let e = self.redo.pop()?;
        self.bytes -= e.cost;
        Some(e)
    }

    /// Place une entrée qui vient d'être rétablie sur la pile « annuler », sans toucher à « rétablir ».
    pub fn push_undo_keep_redo(&mut self, entry: Entry<T>) {
        self.bytes += entry.cost;
        self.undo.push_back(entry);
        self.trim();
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.bytes = 0;
    }

    fn trim(&mut self) {
        while self.bytes > self.limit && self.undo.len() > 1 {
            if let Some(e) = self.undo.pop_front() {
                self.bytes -= e.cost;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, cost: usize) -> Entry<u32> {
        Entry {
            name: name.into(),
            item: 0,
            cost,
        }
    }

    #[test]
    fn push_undo_redo_cycle() {
        let mut h = History::new(1000);
        h.push(e("a", 10));
        h.push(e("b", 10));
        assert_eq!(h.undo_name(), Some("b"));
        let b = h.pop_undo().unwrap();
        h.push_redo(b);
        assert_eq!((h.undo_len(), h.redo_len()), (1, 1));
        assert_eq!(h.redo_name(), Some("b"));
        let b = h.pop_redo().unwrap();
        h.push_undo_keep_redo(b);
        assert_eq!((h.undo_len(), h.redo_len()), (2, 0));
        assert_eq!(h.bytes(), 20);
    }

    #[test]
    fn new_action_drops_redo_stack() {
        let mut h = History::new(1000);
        h.push(e("a", 10));
        let a = h.pop_undo().unwrap();
        h.push_redo(a);
        h.push(e("c", 5));
        assert!(!h.can_redo());
        assert_eq!(h.bytes(), 5);
    }

    #[test]
    fn oldest_entries_are_forgotten_over_the_limit() {
        let mut h = History::new(100);
        for i in 0..10 {
            h.push(e(&format!("e{i}"), 30));
        }
        assert_eq!(h.undo_len(), 3);
        assert_eq!(h.undo_name(), Some("e9"));
        assert_eq!(h.bytes(), 90);
    }

    #[test]
    fn the_last_entry_survives_even_if_huge() {
        let mut h = History::new(100);
        h.push(e("a", 10));
        h.push(e("énorme", 10_000));
        assert_eq!(h.undo_len(), 1);
        assert_eq!(h.undo_name(), Some("énorme"));
    }
}
