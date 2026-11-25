//! Arborescence des fichiers analysés, stockée dans une arène (Vec<Node>).

use crate::i18n::tr;
use rayon::prelude::*;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::PathBuf;

pub type NodeId = u32;
pub const NO_NODE: NodeId = u32::MAX;
pub const NO_EXT: u32 = u32::MAX;

#[derive(Debug)]
pub struct Node {
    pub name: Box<OsStr>,
    pub parent: NodeId,
    pub children: Vec<NodeId>,
    /// Taille apparente (octets).
    pub size: u64,
    /// Taille réellement allouée sur le disque (blocs × 512).
    pub alloc: u64,
    /// Nombre de fichiers dans le sous-arbre (1 pour un fichier).
    pub files: u64,
    /// Nombre de dossiers dans le sous-arbre (sans compter celui-ci).
    pub dirs: u64,
    /// Date de modification la plus récente du sous-arbre (secondes Unix).
    pub mtime: i64,
    pub is_dir: bool,
    /// Index dans `Tree::exts` (fichiers uniquement).
    pub ext: u32,
    /// Vrai si une partie du dossier n'a pas pu être lue.
    pub error: bool,
}

impl Node {
    pub fn name_str(&self) -> Cow<'_, str> {
        self.name.to_string_lossy()
    }

    pub fn items(&self) -> u64 {
        self.files + self.dirs
    }
}

#[derive(Debug, Clone)]
pub struct ExtStat {
    pub name: String,
    pub size: u64,
    pub alloc: u64,
    pub count: u64,
    pub color: [u8; 3],
}

impl ExtStat {
    /// Nom affiché : l'extension, ou « (sans extension) » pour le nom vide.
    pub fn label(&self) -> &str {
        if self.name.is_empty() { tr!("(no extension)", "(sans extension)") } else { &self.name }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metric {
    Size,
    Alloc,
}

impl Metric {
    pub fn of(self, n: &Node) -> u64 {
        match self {
            Metric::Size => n.size,
            Metric::Alloc => n.alloc,
        }
    }

    pub fn of_ext(self, e: &ExtStat) -> u64 {
        match self {
            Metric::Size => e.size,
            Metric::Alloc => e.alloc,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Size,
    Alloc,
    Items,
    Files,
    Dirs,
    Modified,
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub exts: Vec<ExtStat>,
    /// Chemin absolu du dossier racine analysé.
    pub root_path: PathBuf,
    /// Incrémenté à chaque modification (pour invalider les caches).
    pub generation: u64,
}

impl Tree {
    pub const ROOT: NodeId = 0;

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    /// Chemin complet d'un nœud.
    pub fn path(&self, id: NodeId) -> PathBuf {
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != Self::ROOT && cur != NO_NODE {
            parts.push(&*self.nodes[cur as usize].name);
            cur = self.nodes[cur as usize].parent;
        }
        let mut p = self.root_path.clone();
        for part in parts.iter().rev() {
            p.push(part);
        }
        p
    }

    /// Liste des ancêtres, de la racine jusqu'au nœud inclus.
    pub fn ancestry(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut cur = id;
        while cur != NO_NODE {
            out.push(cur);
            cur = self.nodes[cur as usize].parent;
        }
        out.reverse();
        out
    }

    pub fn is_ancestor_or_self(&self, ancestor: NodeId, mut id: NodeId) -> bool {
        while id != NO_NODE {
            if id == ancestor {
                return true;
            }
            id = self.nodes[id as usize].parent;
        }
        false
    }

    /// Trie les enfants de chaque dossier selon `key`.
    pub fn sort_children(&mut self, key: SortKey, descending: bool) {
        let mut all: Vec<Vec<NodeId>> = self.nodes.iter_mut().map(|n| std::mem::take(&mut n.children)).collect();
        let nodes = &self.nodes;
        all.par_iter_mut().for_each(|children| {
            children.sort_by(|&a, &b| compare(nodes, a, b, key, descending));
        });
        for (n, c) in self.nodes.iter_mut().zip(all) {
            n.children = c;
        }
        self.generation += 1;
    }

    /// Trie uniquement les enfants directs d'un dossier (utilisé pendant l'analyse).
    pub fn sort_dir(&mut self, id: NodeId, key: SortKey, descending: bool) {
        let mut children = std::mem::take(&mut self.nodes[id as usize].children);
        let nodes = &self.nodes;
        children.sort_by(|&a, &b| compare(nodes, a, b, key, descending));
        self.nodes[id as usize].children = children;
    }

    /// Retire un nœud (et son sous-arbre) de l'arbre après suppression sur le disque.
    pub fn detach(&mut self, id: NodeId) {
        if id == Self::ROOT {
            return;
        }
        let (size, alloc, files, dirs, is_dir) = {
            let n = &self.nodes[id as usize];
            (n.size, n.alloc, n.files, n.dirs, n.is_dir)
        };
        let removed_dirs = dirs + u64::from(is_dir);

        // Mise à jour des statistiques par extension.
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            let n = &self.nodes[cur as usize];
            if !n.is_dir && n.ext != NO_EXT {
                let e = &mut self.exts[n.ext as usize];
                e.size = e.size.saturating_sub(n.size);
                e.alloc = e.alloc.saturating_sub(n.alloc);
                e.count = e.count.saturating_sub(1);
            }
            stack.extend(n.children.iter().copied());
        }

        let parent = self.nodes[id as usize].parent;
        self.nodes[parent as usize].children.retain(|&c| c != id);
        self.nodes[id as usize].parent = NO_NODE;
        let mut cur = parent;
        while cur != NO_NODE {
            let n = &mut self.nodes[cur as usize];
            n.size = n.size.saturating_sub(size);
            n.alloc = n.alloc.saturating_sub(alloc);
            n.files = n.files.saturating_sub(files);
            n.dirs = n.dirs.saturating_sub(removed_dirs);
            cur = n.parent;
        }
        self.generation += 1;
    }
}

fn compare(nodes: &[Node], a: NodeId, b: NodeId, key: SortKey, descending: bool) -> Ordering {
    let (na, nb) = (&nodes[a as usize], &nodes[b as usize]);
    let ord = match key {
        SortKey::Name => natural_cmp(&na.name_str(), &nb.name_str()),
        SortKey::Size => na.size.cmp(&nb.size),
        SortKey::Alloc => na.alloc.cmp(&nb.alloc),
        SortKey::Items => na.items().cmp(&nb.items()),
        SortKey::Files => na.files.cmp(&nb.files),
        SortKey::Dirs => na.dirs.cmp(&nb.dirs),
        SortKey::Modified => na.mtime.cmp(&nb.mtime),
    };
    let ord = if descending { ord.reverse() } else { ord };
    // Départage stable : par taille décroissante puis par nom.
    ord.then_with(|| nb.size.cmp(&na.size)).then_with(|| na.name.cmp(&nb.name))
}

/// Comparaison de noms insensible à la casse.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let la = a.chars().flat_map(char::to_lowercase);
    let lb = b.chars().flat_map(char::to_lowercase);
    la.cmp(lb).then_with(|| a.cmp(b))
}

/// Palette vive pour les extensions qui occupent le plus de place.
const PALETTE: [[u8; 3]; 24] = [
    [230, 120, 20],
    [205, 200, 0],
    [30, 170, 40],
    [160, 50, 200],
    [220, 30, 120],
    [30, 140, 230],
    [130, 110, 255],
    [0, 200, 190],
    [210, 40, 40],
    [120, 200, 60],
    [255, 170, 60],
    [60, 90, 220],
    [190, 120, 70],
    [255, 100, 160],
    [90, 210, 255],
    [170, 170, 40],
    [140, 60, 120],
    [40, 120, 90],
    [255, 210, 120],
    [100, 60, 200],
    [200, 90, 255],
    [80, 160, 160],
    [180, 60, 60],
    [60, 200, 120],
];

/// Couleur dérivée d'un hachage du nom, plus terne, pour les autres extensions.
pub fn hashed_color(name: &str) -> [u8; 3] {
    let mut h: u32 = 2166136261;
    for b in name.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(16777619);
    }
    let hue = (h % 360) as f32;
    hsv_to_rgb(hue, 0.35, 0.55)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8]
}

/// Attribue les couleurs selon le rang de chaque extension (la plus volumineuse
/// reçoit la première couleur de la palette). Les index ne changent pas, ce qui
/// permet de l'appeler pendant l'analyse.
pub fn assign_ext_colors(exts: &mut [ExtStat]) {
    let mut order: Vec<usize> = (0..exts.len()).collect();
    order.sort_by(|&a, &b| exts[b].alloc.cmp(&exts[a].alloc).then_with(|| exts[a].name.cmp(&exts[b].name)));
    for (rank, &i) in order.iter().enumerate() {
        exts[i].color = if rank < PALETTE.len() { PALETTE[rank] } else { hashed_color(&exts[i].name) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(name: &str, parent: NodeId, size: u64) -> Node {
        Node {
            name: OsStr::new(name).into(),
            parent,
            children: vec![],
            size,
            alloc: size,
            files: 1,
            dirs: 0,
            mtime: 0,
            is_dir: false,
            ext: 0,
            error: false,
        }
    }

    fn sample() -> Tree {
        let mut root = leaf("/r", NO_NODE, 30);
        root.is_dir = true;
        root.files = 2;
        root.dirs = 1;
        root.children = vec![1, 2];
        root.ext = NO_EXT;
        let mut sub = leaf("sub", 0, 20);
        sub.is_dir = true;
        sub.children = vec![3];
        sub.ext = NO_EXT;
        Tree {
            nodes: vec![root, sub, leaf("a.txt", 0, 10), leaf("b.txt", 1, 20)],
            exts: vec![ExtStat { name: ".txt".into(), size: 30, alloc: 30, count: 2, color: [0; 3] }],
            root_path: PathBuf::from("/r"),
            generation: 0,
        }
    }

    #[test]
    fn paths_and_detach() {
        let mut t = sample();
        assert_eq!(t.path(3), PathBuf::from("/r/sub/b.txt"));
        t.detach(1);
        let r = t.node(Tree::ROOT);
        assert_eq!((r.size, r.files, r.dirs), (10, 1, 0));
        assert_eq!(r.children, vec![2]);
        assert_eq!(t.exts[0].count, 1);
        assert_eq!(t.exts[0].size, 10);
    }

    #[test]
    fn sorting() {
        let mut t = sample();
        t.sort_children(SortKey::Size, true);
        assert_eq!(t.node(0).children, vec![1, 2]);
        t.sort_children(SortKey::Name, false);
        assert_eq!(t.node(0).children, vec![2, 1]);
    }
}
