//! Treemap « squarifiée » avec en-têtes de dossiers et ombrage en coussin.

use crate::tree::{Metric, NO_NODE, NodeId, Tree};
use crate::util::format_size;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{Color32, FontId, Galley, Mesh, Painter, Pos2, Rect, Vec2, pos2, vec2};
use std::sync::Arc;

pub const HEADER_HEIGHT: f32 = 14.0;
/// En dessous de cette surface (px²), les éléments sont regroupés en un seul bloc.
const MIN_AREA: f64 = 3.0;
/// Taille minimale d'un bloc (hors marges) pour y écrire son nom.
const NAME_MIN_WIDTH: f32 = 30.0;
const NAME_MIN_HEIGHT: f32 = 13.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind {
    /// Dossier dessiné avec cadre (et éventuellement un en-tête).
    Dir,
    /// Dossier trop petit pour afficher son contenu.
    SmallDir,
    File,
    /// Regroupement de nombreux éléments minuscules.
    Rest,
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub rect: Rect,
    pub node: NodeId,
    pub kind: ItemKind,
}

#[derive(Clone, PartialEq, Debug)]
struct Key {
    root: NodeId,
    rect: Rect,
    generation: u64,
    metric: Metric,
    highlight_ext: Option<u32>,
}

pub struct Layout {
    key: Option<Key>,
    pub items: Vec<Item>,
    pub labels: Vec<(Rect, NodeId)>,
    pub mesh: Arc<Mesh>,
}

impl Default for Layout {
    fn default() -> Self {
        Self { key: None, items: Vec::new(), labels: Vec::new(), mesh: Arc::new(Mesh::default()) }
    }
}

impl Layout {
    pub fn invalidate(&mut self) {
        self.key = None;
    }

    /// Recalcule la disposition si nécessaire.
    pub fn update(&mut self, tree: &Tree, root: NodeId, rect: Rect, metric: Metric, highlight_ext: Option<u32>) {
        let key = Key { root, rect, generation: tree.generation, metric, highlight_ext };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        self.items.clear();
        self.labels.clear();
        let mut builder = LayoutBuilder { tree, metric, items: &mut self.items, labels: &mut self.labels };
        builder.layout_node(root, rect);
        self.mesh = Arc::new(build_mesh(tree, &self.items, highlight_ext));
        self.key = Some(key);
    }

    /// Écrit le nom des fichiers (et des petits dossiers) dans les blocs assez grands,
    /// avec leur taille en dessous s'il reste de la place.
    pub fn paint_names(&self, painter: &Painter, tree: &Tree) {
        let Some(key) = &self.key else { return };
        let name_font = FontId::proportional(11.0);
        let size_font = FontId::proportional(10.0);
        for it in &self.items {
            if !matches!(it.kind, ItemKind::File | ItemKind::SmallDir) {
                continue;
            }
            let r = it.rect.shrink2(vec2(3.0, 1.0));
            if r.width() < NAME_MIN_WIDTH || r.height() < NAME_MIN_HEIGHT {
                continue;
            }
            let n = tree.node(it.node);
            let color = text_color(tree, it, key.highlight_ext);
            let name = fit_text(painter, n.name_str().into_owned(), name_font.clone(), color, r.width());
            let mut height = name.size().y;
            let size = (r.height() >= height * 2.0 + 2.0).then(|| {
                let g = fit_text(
                    painter,
                    format_size(key.metric.of(n)),
                    size_font.clone(),
                    color.gamma_multiply(0.75),
                    r.width(),
                );
                height += g.size().y;
                g
            });
            let mut y = r.center().y - height / 2.0;
            for g in std::iter::once(name).chain(size) {
                let h = g.size().y;
                painter.galley(pos2(r.center().x - g.size().x / 2.0, y), g, color);
                y += h;
            }
        }
    }

    /// L'élément le plus profond sous `pos`.
    pub fn hit(&self, pos: Pos2) -> Option<&Item> {
        self.items.iter().rev().find(|it| it.rect.contains(pos))
    }

    /// Le rectangle affiché pour `node` (ou pour son plus proche ancêtre visible).
    pub fn rect_of(&self, tree: &Tree, node: NodeId) -> Option<Rect> {
        let mut cur = node;
        while cur != NO_NODE {
            if let Some(it) = self.items.iter().find(|it| it.node == cur && it.kind != ItemKind::Rest) {
                return Some(it.rect);
            }
            cur = tree.node(cur).parent;
        }
        None
    }
}

struct LayoutBuilder<'a> {
    tree: &'a Tree,
    metric: Metric,
    items: &'a mut Vec<Item>,
    labels: &'a mut Vec<(Rect, NodeId)>,
}

impl LayoutBuilder<'_> {
    fn layout_node(&mut self, id: NodeId, rect: Rect) {
        let node = self.tree.node(id);
        if !node.is_dir {
            self.items.push(Item { rect, node: id, kind: ItemKind::File });
            return;
        }
        if rect.width() < 4.0 || rect.height() < 4.0 || node.children.is_empty() {
            self.items.push(Item { rect, node: id, kind: ItemKind::SmallDir });
            return;
        }
        self.items.push(Item { rect, node: id, kind: ItemKind::Dir });

        let mut inner = rect.shrink(1.0);
        if rect.width() >= 40.0 && rect.height() >= HEADER_HEIGHT + 16.0 {
            let header = Rect::from_min_max(inner.min, pos2(inner.max.x, inner.min.y + HEADER_HEIGHT));
            self.labels.push((header, id));
            inner.min.y += HEADER_HEIGHT;
        }
        if inner.width() < 1.0 || inner.height() < 1.0 {
            return;
        }

        let mut children: Vec<(NodeId, f64)> = node
            .children
            .iter()
            .map(|&c| (c, self.metric.of(self.tree.node(c)) as f64))
            .filter(|&(_, v)| v > 0.0)
            .collect();
        if children.is_empty() {
            return;
        }
        children.sort_by(|a, b| b.1.total_cmp(&a.1));

        // Les éléments trop petits pour être visibles sont regroupés.
        let total: f64 = children.iter().map(|c| c.1).sum();
        let scale = f64::from(inner.area()) / total;
        if let Some(cut) = children.iter().position(|c| c.1 * scale < MIN_AREA) {
            let rest: f64 = children[cut..].iter().map(|c| c.1).sum();
            children.truncate(cut);
            children.push((NO_NODE, rest));
        }

        let mut placed = Vec::with_capacity(children.len());
        squarify(&children, inner, &mut placed);
        for (child, r) in placed {
            if child == NO_NODE {
                self.items.push(Item { rect: r, node: id, kind: ItemKind::Rest });
            } else {
                self.layout_node(child, r);
            }
        }
    }
}

/// Algorithme « squarified treemap » (Bruls, Huizing, van Wijk).
/// `items` doit être trié par valeur décroissante.
pub fn squarify(items: &[(NodeId, f64)], rect: Rect, out: &mut Vec<(NodeId, Rect)>) {
    let total: f64 = items.iter().map(|i| i.1).sum();
    if total <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let scale = f64::from(rect.width()) * f64::from(rect.height()) / total;
    let (mut x0, mut y0) = (f64::from(rect.min.x), f64::from(rect.min.y));
    let (x1, y1) = (f64::from(rect.max.x), f64::from(rect.max.y));

    let mut i = 0;
    while i < items.len() {
        let (w, h) = (x1 - x0, y1 - y0);
        if w <= 0.0 || h <= 0.0 {
            break;
        }
        let short = w.min(h);
        let mut j = i;
        let mut row_sum = 0.0;
        let mut best = f64::INFINITY;
        while j < items.len() {
            let a = items[j].1 * scale;
            let s = row_sum + a;
            let max = items[i].1 * scale;
            let worst = f64::max(short * short * max / (s * s), s * s / (short * short * a));
            if worst > best {
                break;
            }
            best = worst;
            row_sum = s;
            j += 1;
        }
        let last_row = j == items.len();
        let thickness = if last_row { if w >= h { w } else { h } } else { row_sum / short };
        let mut offset = 0.0;
        for (k, item) in items.iter().enumerate().take(j).skip(i) {
            let len = if k + 1 == j { short - offset } else { item.1 * scale / thickness.max(1e-9) };
            let r = if w >= h {
                // Colonne verticale à gauche.
                Rect::from_min_max(
                    pos2(x0 as f32, (y0 + offset) as f32),
                    pos2((x0 + thickness) as f32, (y0 + offset + len) as f32),
                )
            } else {
                // Ligne horizontale en haut.
                Rect::from_min_max(
                    pos2((x0 + offset) as f32, y0 as f32),
                    pos2((x0 + offset + len) as f32, (y0 + thickness) as f32),
                )
            };
            out.push((item.0, r));
            offset += len;
        }
        if w >= h {
            x0 += thickness;
        } else {
            y0 += thickness;
        }
        i = j;
    }
}

fn scale_color(c: [u8; 3], f: f32) -> Color32 {
    let s = |v: u8| (f32::from(v) * f).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(s(c[0]), s(c[1]), s(c[2]))
}

const DIR_BG: [u8; 3] = [38, 38, 42];
const SMALL_DIR: [u8; 3] = [95, 95, 100];
const REST: [u8; 3] = [70, 70, 74];

/// Couleur de base d'un bloc, s'il est ombré en coussin, et son facteur d'assombrissement
/// (les blocs d'autres extensions sont estompés quand une extension est mise en évidence).
fn item_color(tree: &Tree, it: &Item, highlight_ext: Option<u32>) -> ([u8; 3], bool, f32) {
    let n = tree.node(it.node);
    let (color, cushion) = match it.kind {
        ItemKind::Dir => (DIR_BG, false),
        ItemKind::SmallDir => (SMALL_DIR, true),
        ItemKind::Rest => (REST, false),
        ItemKind::File => {
            let base = tree.exts.get(n.ext as usize).map_or(SMALL_DIR, |e| e.color);
            (base, true)
        }
    };
    let dim = match (highlight_ext, it.kind) {
        (Some(e), ItemKind::File) if n.ext != e => 0.25,
        (Some(_), ItemKind::SmallDir | ItemKind::Rest) => 0.4,
        _ => 1.0,
    };
    (color, cushion, dim)
}

/// Texte foncé sur les blocs clairs, clair sur les blocs foncés.
fn text_color(tree: &Tree, it: &Item, highlight_ext: Option<u32>) -> Color32 {
    let (c, _, dim) = item_color(tree, it, highlight_ext);
    let luma = (0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])) * dim;
    let text = if luma > 125.0 { Color32::from_gray(15) } else { Color32::from_gray(240) };
    if dim < 1.0 { text.gamma_multiply(0.45) } else { text }
}

/// Texte sur une ligne, tronqué avec « … » s'il dépasse `max_width`.
fn fit_text(painter: &Painter, text: String, font: FontId, color: Color32, max_width: f32) -> std::sync::Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text, font, color);
    job.wrap = TextWrapping { max_width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    painter.layout_job(job)
}

fn build_mesh(tree: &Tree, items: &[Item], highlight_ext: Option<u32>) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(items.len() * 4);
    mesh.indices.reserve(items.len() * 6);
    for it in items {
        let (color, cushion, dim) = item_color(tree, it, highlight_ext);
        let r = if cushion && it.rect.width() > 2.0 && it.rect.height() > 2.0 {
            // Un léger espace entre les fichiers pour les distinguer.
            Rect::from_min_max(it.rect.min, it.rect.max - Vec2::splat(0.5))
        } else {
            it.rect
        };
        if cushion {
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(r.left_top(), scale_color(color, 1.35 * dim));
            mesh.colored_vertex(r.right_top(), scale_color(color, 1.0 * dim));
            mesh.colored_vertex(r.left_bottom(), scale_color(color, 1.0 * dim));
            mesh.colored_vertex(r.right_bottom(), scale_color(color, 0.55 * dim));
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        } else {
            mesh.add_colored_rect(r, scale_color(color, dim));
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_rect() {
        let items: Vec<(NodeId, f64)> = vec![(0, 6.0), (1, 6.0), (2, 4.0), (3, 3.0), (4, 2.0), (5, 2.0), (6, 1.0)];
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(600.0, 400.0));
        let mut out = Vec::new();
        squarify(&items, rect, &mut out);
        assert_eq!(out.len(), items.len());
        let area: f32 = out.iter().map(|(_, r)| r.area()).sum();
        assert!((area - rect.area()).abs() < 1.0, "area {area}");
        for (id, r) in &out {
            let expected = items[*id as usize].1 as f32 / 24.0 * rect.area();
            assert!((r.area() - expected).abs() < 2.0, "item {id}: {} vs {expected}", r.area());
            assert!(rect.expand(0.01).contains_rect(*r));
        }
    }
}
