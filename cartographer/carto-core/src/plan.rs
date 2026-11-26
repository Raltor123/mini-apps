//! Le plan : nœuds (carrefours, salles, repères), arêtes (couloirs, passages)
//! et notes libres posées sur le plan.
//!
//! Un plan s'enregistre dans un fichier `*.cartograph` (JSON). C'est ce petit
//! fichier qu'on prépare sur l'ordinateur et qu'on envoie au téléphone.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::geom;

/// Extension des fichiers de plan.
pub const EXTENSION: &str = "cartograph";

/// Version du format de fichier ; incrémentée à chaque changement incompatible.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NoteId(pub u32);

/// Un point du graphe : carrefour, salle, escalier, repère...
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub pos: [f32; 2],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Surface du nœud quand c'est une salle plutôt qu'un simple croisement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<Area>,
}

/// Surface d'une salle, en coordonnées de plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    /// Disque centré sur le nœud.
    Circle { radius: f32 },
    /// Contour quelconque (points absolus, au moins trois).
    Polygon { points: Vec<[f32; 2]> },
}

impl Area {
    /// Le point `p` est-il dans la salle d'un nœud situé en `center` ?
    pub fn contains(&self, center: [f32; 2], p: [f32; 2]) -> bool {
        match self {
            Area::Circle { radius } => (p[0] - center[0]).hypot(p[1] - center[1]) <= *radius,
            Area::Polygon { points } => geom::point_in_polygon(p, points),
        }
    }

    /// Emprise (min, max) de la salle d'un nœud situé en `center`.
    pub fn bounds(&self, center: [f32; 2]) -> ([f32; 2], [f32; 2]) {
        match self {
            Area::Circle { radius } => {
                ([center[0] - radius, center[1] - radius], [center[0] + radius, center[1] + radius])
            }
            Area::Polygon { points } => points.iter().fold((center, center), |(lo, hi), p| {
                ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
            }),
        }
    }

    /// Où écrire le nom de la salle d'un nœud situé en `center` : au milieu
    /// de la salle (centre de gravité du contour).
    pub fn label_pos(&self, center: [f32; 2]) -> [f32; 2] {
        match self {
            Area::Circle { .. } => center,
            Area::Polygon { points } => geom::polygon_centroid(points).unwrap_or(center),
        }
    }

    /// Surface approximative (unités de plan au carré), pour préférer la plus
    /// petite salle quand plusieurs se chevauchent.
    pub fn size(&self) -> f32 {
        match self {
            Area::Circle { radius } => std::f32::consts::PI * radius * radius,
            Area::Polygon { points } => geom::polygon_area(points),
        }
    }

    fn translate(&mut self, d: [f32; 2]) {
        if let Area::Polygon { points } = self {
            for p in points {
                p[0] += d[0];
                p[1] += d[1];
            }
        }
    }
}

/// Image de fond du plan (la carte scannée ou dessinée). Les coordonnées du
/// plan sont des pixels de l'image, à `scale` près et décalées de `offset`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Background {
    /// Chemin de l'image, relatif au dossier du fichier de plan (ou absolu).
    pub file: String,
    /// Taille de l'image en pixels.
    pub size: [u32; 2],
    /// Position du coin haut gauche de l'image sur le plan.
    #[serde(default)]
    pub offset: [f32; 2],
    /// Unités de plan par pixel d'image.
    #[serde(default = "one")]
    pub scale: f32,
}

fn one() -> f32 {
    1.0
}

impl Background {
    /// Chemin de l'image sur disque, pour un plan enregistré dans `plan_file`.
    pub fn resolve(&self, plan_file: Option<&Path>) -> std::path::PathBuf {
        let file = Path::new(&self.file);
        match plan_file.and_then(Path::parent) {
            Some(dir) if file.is_relative() => dir.join(file),
            _ => file.to_owned(),
        }
    }

    /// Emprise de l'image sur le plan (min, max).
    pub fn rect(&self) -> ([f32; 2], [f32; 2]) {
        let o = self.offset;
        (o, [o[0] + self.size[0] as f32 * self.scale, o[1] + self.size[1] as f32 * self.scale])
    }
}

/// Nature d'un passage : change son dessin, et dira plus tard s'il est
/// praticable (calcul d'itinéraire).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// Galerie ordinaire. Aussi la valeur d'un type inconnu (fichier écrit
    /// par une version plus récente), voir [`lenient_kind`].
    #[default]
    Gallery,
    /// Passage bas : on avance courbé.
    Low,
    /// Chatière : on passe en rampant.
    Crawl,
    Stairs,
    /// Puits, échelle : passage vertical entre deux niveaux.
    Shaft,
    Flooded,
    /// Muré, effondré ou condamné : infranchissable.
    Blocked,
}

impl EdgeKind {
    pub const ALL: [EdgeKind; 7] = [
        EdgeKind::Gallery,
        EdgeKind::Low,
        EdgeKind::Crawl,
        EdgeKind::Stairs,
        EdgeKind::Shaft,
        EdgeKind::Flooded,
        EdgeKind::Blocked,
    ];

    pub fn is_default(&self) -> bool {
        *self == EdgeKind::Gallery
    }

    /// Nom dans les fichiers.
    pub fn code(self) -> &'static str {
        match self {
            EdgeKind::Gallery => "gallery",
            EdgeKind::Low => "low",
            EdgeKind::Crawl => "crawl",
            EdgeKind::Stairs => "stairs",
            EdgeKind::Shaft => "shaft",
            EdgeKind::Flooded => "flooded",
            EdgeKind::Blocked => "blocked",
        }
    }
}

/// Lit un type de passage ; un type inconnu devient une galerie plutôt que
/// de rendre tout le fichier illisible.
fn lenient_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<EdgeKind, D::Error> {
    let code = String::deserialize(d)?;
    Ok(EdgeKind::ALL.into_iter().find(|k| k.code() == code).unwrap_or_default())
}

/// Un passage entre deux nœuds (couloir, galerie, porte...). Non orienté.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub a: NodeId,
    pub b: NodeId,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "EdgeKind::is_default", deserialize_with = "lenient_kind")]
    pub kind: EdgeKind,
    /// Entrée côté `a` : numéro du point du contour de la salle `a` où le
    /// passage arrive (sinon, au centre du nœud).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_door: Option<u32>,
    /// Entrée côté `b`, comme `a_door`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b_door: Option<u32>,
}

impl Edge {
    pub fn touches(&self, id: NodeId) -> bool {
        self.a == id || self.b == id
    }

    pub fn other(&self, id: NodeId) -> Option<NodeId> {
        if self.a == id {
            Some(self.b)
        } else if self.b == id {
            Some(self.a)
        } else {
            None
        }
    }

    fn same_as(&self, a: NodeId, b: NodeId) -> bool {
        (self.a == a && self.b == b) || (self.a == b && self.b == a)
    }

    /// Entrée du passage côté nœud `id` (numéro de point du contour).
    pub fn door(&self, id: NodeId) -> Option<usize> {
        if self.a == id {
            self.a_door.map(|d| d as usize)
        } else if self.b == id {
            self.b_door.map(|d| d as usize)
        } else {
            None
        }
    }

    fn door_mut(&mut self, id: NodeId) -> Option<&mut Option<u32>> {
        if self.a == id {
            Some(&mut self.a_door)
        } else if self.b == id {
            Some(&mut self.b_door)
        } else {
            None
        }
    }
}

/// Une note libre (légende, avertissement...) posée sur le plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: NoteId,
    pub pos: [f32; 2],
    pub text: String,
    /// Photos jointes (noms de fichiers dans le dossier des photos).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub photos: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub format: u32,
    pub name: String,
    /// Direction du nord magnétique sur le plan, en degrés dans le sens
    /// horaire depuis le haut du plan (voir [`crate::geom`]).
    #[serde(default)]
    pub north_deg: f32,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Background>,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    /// Fichier lisible mais incohérent ou d'une version inconnue.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Json(e) => write!(f, "JSON: {e}"),
            Error::Invalid(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

impl Plan {
    pub fn new(name: impl Into<String>) -> Self {
        Plan {
            format: FORMAT_VERSION,
            name: name.into(),
            north_deg: 0.0,
            nodes: vec![],
            edges: vec![],
            notes: vec![],
            background: None,
        }
    }

    // --- Lecture ------------------------------------------------------------

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn note(&self, id: NoteId) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    pub fn note_mut(&mut self, id: NoteId) -> Option<&mut Note> {
        self.notes.iter_mut().find(|n| n.id == id)
    }

    pub fn has_edge(&self, a: NodeId, b: NodeId) -> bool {
        self.edges.iter().any(|e| e.same_as(a, b))
    }

    /// Cap magnétique pour aller du nœud `from` au nœud `to`.
    pub fn bearing(&self, from: NodeId, to: NodeId) -> Option<f32> {
        match self.edge(from, to) {
            Some(e) => self.edge_bearing(e, from),
            None => geom::bearing(self.node(from)?.pos, self.node(to)?.pos, self.north_deg),
        }
    }

    /// Point où le passage `e` touche le nœud `id` : l'entrée sur le contour
    /// de la salle s'il en a une, sinon le centre du nœud.
    pub fn end_pos(&self, e: &Edge, id: NodeId) -> Option<[f32; 2]> {
        let node = self.node(id)?;
        let door = e.door(id).and_then(|i| match &node.area {
            Some(Area::Polygon { points }) => points.get(i).copied(),
            _ => None,
        });
        Some(door.unwrap_or(node.pos))
    }

    /// Cap du passage `e` quand on le prend depuis le nœud `from`.
    pub fn edge_bearing(&self, e: &Edge, from: NodeId) -> Option<f32> {
        let to = e.other(from)?;
        geom::bearing(self.end_pos(e, from)?, self.end_pos(e, to)?, self.north_deg)
    }

    /// Fixe (ou retire, `None`) l'entrée du passage `a`–`b` côté `node`.
    pub fn set_door(&mut self, a: NodeId, b: NodeId, node: NodeId, door: Option<usize>) {
        let valid = |plan: &Plan, i: usize| matches!(plan.node(node).and_then(|n| n.area.as_ref()), Some(Area::Polygon { points }) if i < points.len());
        let door = door.filter(|&i| valid(self, i));
        if let Some(slot) = self.edge_mut(a, b).and_then(|e| e.door_mut(node)) {
            *slot = door.map(|d| d as u32);
        }
    }

    /// Retire les entrées des passages du nœud `id` (sa salle a changé de forme).
    pub fn clear_doors(&mut self, id: NodeId) {
        for e in &mut self.edges {
            if let Some(slot) = e.door_mut(id) {
                *slot = None;
            }
        }
    }

    /// Insère un point dans le contour de la salle `id`, à la position `index`.
    /// Les entrées des passages suivent leur point.
    pub fn insert_vertex(&mut self, id: NodeId, index: usize, pos: [f32; 2]) -> bool {
        let Some(Area::Polygon { points }) = self.node_mut(id).and_then(|n| n.area.as_mut()) else { return false };
        if index > points.len() {
            return false;
        }
        points.insert(index, pos);
        for e in &mut self.edges {
            if let Some(Some(d)) = e.door_mut(id)
                && *d as usize >= index
            {
                *d += 1;
            }
        }
        true
    }

    /// Retire un point du contour de la salle `id` (il en reste au moins
    /// trois). Un passage dont c'était l'entrée revient au centre.
    pub fn remove_vertex(&mut self, id: NodeId, index: usize) -> bool {
        let Some(Area::Polygon { points }) = self.node_mut(id).and_then(|n| n.area.as_mut()) else { return false };
        if points.len() <= 3 || index >= points.len() {
            return false;
        }
        points.remove(index);
        for e in &mut self.edges {
            if let Some(slot) = e.door_mut(id) {
                *slot = match *slot {
                    Some(d) if d as usize == index => None,
                    Some(d) if d as usize > index => Some(d - 1),
                    other => other,
                };
            }
        }
        true
    }

    /// Voisins d'un nœud avec le cap de chaque passage qui part de lui,
    /// triés par cap croissant.
    pub fn exits(&self, id: NodeId) -> Vec<(NodeId, f32)> {
        let mut out: Vec<_> =
            self.edges.iter().filter_map(|e| Some((e.other(id)?, self.edge_bearing(e, id)?))).collect();
        out.sort_by(|x, y| x.1.total_cmp(&y.1));
        out
    }

    /// Emprise du plan (min, max), `None` s'il est vide.
    pub fn bounds(&self) -> Option<([f32; 2], [f32; 2])> {
        let areas =
            self.nodes.iter().filter_map(|n| n.area.as_ref().map(|a| a.bounds(n.pos))).flat_map(|(a, b)| [a, b]);
        let background = self.background.iter().map(Background::rect).flat_map(|(a, b)| [a, b]);
        let mut pts =
            self.nodes.iter().map(|n| n.pos).chain(self.notes.iter().map(|n| n.pos)).chain(areas).chain(background);
        let first = pts.next()?;
        Some(pts.fold((first, first), |(lo, hi), p| {
            ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
        }))
    }

    // --- Modification -------------------------------------------------------

    fn next_node_id(&self) -> NodeId {
        NodeId(self.nodes.iter().map(|n| n.id.0 + 1).max().unwrap_or(1))
    }

    fn next_note_id(&self) -> NoteId {
        NoteId(self.notes.iter().map(|n| n.id.0 + 1).max().unwrap_or(1))
    }

    pub fn add_node(&mut self, pos: [f32; 2]) -> NodeId {
        let id = self.next_node_id();
        self.nodes.push(Node { id, pos, name: String::new(), description: String::new(), area: None });
        id
    }

    /// Relie deux nœuds existants. Refuse les boucles et les doublons.
    pub fn add_edge(&mut self, a: NodeId, b: NodeId) -> bool {
        self.add_edge_of_kind(a, b, EdgeKind::Gallery)
    }

    /// Comme [`Plan::add_edge`], avec le type du passage.
    pub fn add_edge_of_kind(&mut self, a: NodeId, b: NodeId, kind: EdgeKind) -> bool {
        if a == b || self.node(a).is_none() || self.node(b).is_none() || self.has_edge(a, b) {
            return false;
        }
        self.edges.push(Edge { a, b, name: String::new(), kind, a_door: None, b_door: None });
        true
    }

    pub fn edge(&self, a: NodeId, b: NodeId) -> Option<&Edge> {
        self.edges.iter().find(|e| e.same_as(a, b))
    }

    pub fn edge_mut(&mut self, a: NodeId, b: NodeId) -> Option<&mut Edge> {
        self.edges.iter_mut().find(|e| e.same_as(a, b))
    }

    pub fn add_note(&mut self, pos: [f32; 2], text: impl Into<String>) -> NoteId {
        let id = self.next_note_id();
        self.notes.push(Note { id, pos, text: text.into(), photos: vec![] });
        id
    }

    /// Coupe le passage `a`–`b` par un nouveau nœud en `pos` : deux passages
    /// remplacent l'ancien, avec son type, son nom et ses entrées. Renvoie le
    /// nouveau nœud.
    pub fn split_edge(&mut self, a: NodeId, b: NodeId, pos: [f32; 2]) -> Option<NodeId> {
        let i = self.edges.iter().position(|e| e.same_as(a, b))?;
        let old = self.edges.remove(i);
        let n = self.add_node(pos);
        self.edges.push(Edge { a: old.a, b: n, b_door: None, ..old.clone() });
        self.edges.push(Edge { a: n, b: old.b, a_door: None, ..old });
        Some(n)
    }

    /// Déplace un nœud ; le contour de sa salle suit.
    pub fn move_node(&mut self, id: NodeId, pos: [f32; 2]) {
        if let Some(n) = self.node_mut(id) {
            let d = [pos[0] - n.pos[0], pos[1] - n.pos[1]];
            n.pos = pos;
            if let Some(area) = &mut n.area {
                area.translate(d);
            }
        }
    }

    /// Nœud dont la salle contient `p` (la plus petite si plusieurs).
    pub fn room_at(&self, p: [f32; 2]) -> Option<NodeId> {
        self.nodes
            .iter()
            .filter_map(|n| Some((n.id, n.area.as_ref().filter(|a| a.contains(n.pos, p))?.size())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Supprime un nœud et les passages qui le touchent.
    pub fn remove_node(&mut self, id: NodeId) {
        self.nodes.retain(|n| n.id != id);
        self.edges.retain(|e| !e.touches(id));
    }

    pub fn remove_edge(&mut self, a: NodeId, b: NodeId) {
        self.edges.retain(|e| !e.same_as(a, b));
    }

    pub fn remove_note(&mut self, id: NoteId) {
        self.notes.retain(|n| n.id != id);
    }

    // --- Fichiers -----------------------------------------------------------

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("un plan se sérialise toujours")
    }

    pub fn from_json(s: &str) -> Result<Self, Error> {
        let mut plan: Plan = serde_json::from_str(s)?;
        plan.validate()?;
        // Entrées vers un point qui n'existe pas (contour modifié à la main) :
        // le passage revient au centre plutôt que de rejeter le fichier.
        let edges = std::mem::take(&mut plan.edges);
        plan.edges = edges
            .into_iter()
            .map(|mut e| {
                for (node, door) in [(e.a, &mut e.a_door), (e.b, &mut e.b_door)] {
                    let len = match plan.node(node).and_then(|n| n.area.as_ref()) {
                        Some(Area::Polygon { points }) => points.len(),
                        _ => 0,
                    };
                    if door.is_some_and(|d| d as usize >= len) {
                        *door = None;
                    }
                }
                e
            })
            .collect();
        Ok(plan)
    }

    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::from_json(&fs::read_to_string(path)?)
    }

    /// Enregistre via un fichier temporaire renommé : un plan n'est jamais
    /// laissé à moitié écrit.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        fs::write(&tmp, self.to_json())?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    fn validate(&self) -> Result<(), Error> {
        if self.format == 0 || self.format > FORMAT_VERSION {
            return Err(Error::Invalid(format!(
                "format {} non pris en charge (max {FORMAT_VERSION}) / unsupported format",
                self.format
            )));
        }
        let mut ids: Vec<_> = self.nodes.iter().map(|n| n.id).collect();
        ids.sort();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err(Error::Invalid("identifiant de nœud en double / duplicate node id".into()));
        }
        if let Some(e) =
            self.edges.iter().find(|e| ids.binary_search(&e.a).is_err() || ids.binary_search(&e.b).is_err())
        {
            return Err(Error::Invalid(format!(
                "passage {}–{} vers un nœud inexistant / edge to a missing node",
                e.a.0, e.b.0
            )));
        }
        Ok(())
    }

    /// Petit plan d'exemple : un couloir en T et une salle.
    pub fn sample() -> Self {
        let mut p = Plan::new("Exemple");
        p.north_deg = 20.0;
        let entree = p.add_node([0.0, 400.0]);
        let carrefour = p.add_node([0.0, 100.0]);
        let ouest = p.add_node([-300.0, 100.0]);
        let est = p.add_node([350.0, 100.0]);
        let salle = p.add_node([350.0, -150.0]);
        for (id, name) in [(entree, "Entrée"), (carrefour, "Carrefour"), (ouest, "Puits"), (salle, "Salle")] {
            p.node_mut(id).unwrap().name = name.into();
        }
        p.add_edge(entree, carrefour);
        p.add_edge_of_kind(carrefour, ouest, EdgeKind::Crawl);
        p.add_edge_of_kind(carrefour, est, EdgeKind::Low);
        p.add_edge_of_kind(est, salle, EdgeKind::Stairs);
        p.add_note([180.0, 140.0], "Plafond bas");
        p.node_mut(salle).unwrap().area = Some(Area::Polygon {
            points: vec![[290.0, -230.0], [430.0, -210.0], [450.0, -110.0], [380.0, -80.0], [300.0, -110.0]],
        });
        p.node_mut(ouest).unwrap().area = Some(Area::Circle { radius: 40.0 });
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_unique_and_undirected() {
        let mut p = Plan::new("t");
        let a = p.add_node([0.0, 0.0]);
        let b = p.add_node([10.0, 0.0]);
        assert!(p.add_edge(a, b));
        assert!(!p.add_edge(b, a));
        assert!(!p.add_edge(a, a));
        assert!(!p.add_edge(a, NodeId(99)));
        p.remove_node(a);
        assert!(p.edges.is_empty());
    }

    #[test]
    fn ids_are_not_reused_while_present() {
        let mut p = Plan::new("t");
        let a = p.add_node([0.0, 0.0]);
        let b = p.add_node([0.0, 0.0]);
        assert_ne!(a, b);
        p.remove_node(a);
        let c = p.add_node([0.0, 0.0]);
        assert_ne!(b, c);
    }

    #[test]
    fn exits_sorted_by_bearing() {
        let p = Plan::sample();
        let carrefour = p.nodes.iter().find(|n| n.name == "Carrefour").unwrap().id;
        let exits = p.exits(carrefour);
        assert_eq!(exits.len(), 3);
        // Nord à 20° : vers l'est du plan (90°) → 70°, vers le bas (180°) → 160°,
        // vers l'ouest (270°) → 250°.
        let caps: Vec<_> = exits.iter().map(|e| e.1.round() as i32).collect();
        assert_eq!(caps, [70, 160, 250]);
    }

    #[test]
    fn json_round_trip() {
        let p = Plan::sample();
        let back = Plan::from_json(&p.to_json()).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn rejects_bad_files() {
        let mut p = Plan::sample();
        p.edges.push(Edge {
            a: NodeId(1),
            b: NodeId(1234),
            name: String::new(),
            kind: EdgeKind::Gallery,
            a_door: None,
            b_door: None,
        });
        assert!(matches!(Plan::from_json(&p.to_json()), Err(Error::Invalid(_))));

        let mut p = Plan::sample();
        p.format = FORMAT_VERSION + 1;
        assert!(matches!(Plan::from_json(&p.to_json()), Err(Error::Invalid(_))));

        assert!(matches!(Plan::from_json("{"), Err(Error::Json(_))));
    }

    #[test]
    fn rooms() {
        let mut p = Plan::new("t");
        let a = p.add_node([0.0, 0.0]);
        let b = p.add_node([5.0, 0.0]);
        p.node_mut(a).unwrap().area = Some(Area::Circle { radius: 10.0 });
        p.node_mut(b).unwrap().area =
            Some(Area::Polygon { points: vec![[2.0, -2.0], [8.0, -2.0], [8.0, 2.0], [2.0, 2.0]] });
        // Dans les deux : la plus petite gagne.
        assert_eq!(p.room_at([4.0, 0.0]), Some(b));
        assert_eq!(p.room_at([-5.0, 0.0]), Some(a));
        assert_eq!(p.room_at([50.0, 0.0]), None);
        // Le contour suit le nœud.
        p.move_node(b, [105.0, 10.0]);
        assert_eq!(p.room_at([104.0, 10.0]), Some(b));
        assert_eq!(p.bounds(), Some(([-10.0, -10.0], [108.0, 12.0])));
    }

    #[test]
    fn doors_follow_vertices() {
        let mut p = Plan::new("t");
        let room = p.add_node([0.0, 0.0]);
        let out = p.add_node([100.0, 0.0]);
        p.node_mut(room).unwrap().area =
            Some(Area::Polygon { points: vec![[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]] });
        p.add_edge(out, room);
        // Entrée sur le point 2 (10, 10) : le passage part de là.
        p.set_door(out, room, room, Some(2));
        let e = p.edge(room, out).unwrap().clone();
        assert_eq!(p.end_pos(&e, room), Some([10.0, 10.0]));
        assert_eq!(p.end_pos(&e, out), Some([100.0, 0.0]));
        // Cap depuis la salle : de (10, 10) vers (100, 0), presque plein est.
        let cap = p.bearing(room, out).unwrap();
        assert!((cap - 83.66).abs() < 0.1, "{cap}");
        // Insertion avant l'entrée : elle suit son point.
        assert!(p.insert_vertex(room, 1, [0.0, -15.0]));
        assert_eq!(p.edge(room, out).unwrap().door(room), Some(3));
        let e = p.edge(room, out).unwrap().clone();
        assert_eq!(p.end_pos(&e, room), Some([10.0, 10.0]));
        // Suppression d'un point avant : idem ; de l'entrée : retour au centre.
        assert!(p.remove_vertex(room, 0));
        assert_eq!(p.edge(room, out).unwrap().door(room), Some(2));
        assert!(p.remove_vertex(room, 2));
        assert_eq!(p.edge(room, out).unwrap().door(room), None);
        // Pas moins de trois points.
        assert!(!p.remove_vertex(room, 0));
        // Entrée invalide refusée.
        p.set_door(room, out, room, Some(42));
        assert_eq!(p.edge(room, out).unwrap().door(room), None);
    }

    #[test]
    fn split_keeps_kind_and_doors() {
        let mut p = Plan::new("t");
        let room = p.add_node([0.0, 0.0]);
        let out = p.add_node([100.0, 0.0]);
        p.node_mut(room).unwrap().area =
            Some(Area::Polygon { points: vec![[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]] });
        p.add_edge_of_kind(room, out, EdgeKind::Crawl);
        p.set_door(room, out, room, Some(1));
        let n = p.split_edge(out, room, [50.0, 0.0]).unwrap();
        assert_eq!(p.edges.len(), 2);
        assert!(p.edges.iter().all(|e| e.kind == EdgeKind::Crawl));
        assert_eq!(p.edge(room, n).unwrap().door(room), Some(1));
        assert_eq!(p.edge(n, out).unwrap().door(n), None);
        assert!(!p.has_edge(room, out));
        assert_eq!(p.split_edge(room, out, [0.0, 0.0]), None);
    }

    #[test]
    fn bad_doors_in_files_are_dropped() {
        let json = r#"{"format":1,"name":"t","nodes":[{"id":1,"pos":[0,0]},{"id":2,"pos":[1,0]}],
            "edges":[{"a":1,"b":2,"a_door":3}]}"#;
        assert_eq!(Plan::from_json(json).unwrap().edges[0].a_door, None);
    }

    #[test]
    fn edge_kinds_in_files() {
        let p = Plan::sample();
        let json = p.to_json();
        assert!(json.contains(r#""kind": "crawl""#));
        // Galerie : valeur par défaut, non écrite.
        assert_eq!(json.matches(r#""kind""#).count(), 3);
        assert_eq!(Plan::from_json(&json).unwrap(), p);
        // Type inconnu (version plus récente) : lu comme une galerie.
        let json = r#"{"format":1,"name":"t","nodes":[{"id":1,"pos":[0,0]},{"id":2,"pos":[1,0]}],
            "edges":[{"a":1,"b":2,"kind":"zipline"}]}"#;
        assert_eq!(Plan::from_json(json).unwrap().edges[0].kind, EdgeKind::Gallery);
    }

    #[test]
    fn background_bounds() {
        let mut p = Plan::new("t");
        p.background =
            Some(Background { file: "carte.jpg".into(), size: [200, 100], offset: [-10.0, 0.0], scale: 2.0 });
        assert_eq!(p.bounds(), Some(([-10.0, 0.0], [390.0, 200.0])));
        let back = Plan::from_json(&p.to_json()).unwrap();
        assert_eq!(back, p);
        // Champs facultatifs absents : valeurs par défaut.
        let json = r#"{"format":1,"name":"t","background":{"file":"a.png","size":[1,2]}}"#;
        let bg = Plan::from_json(json).unwrap().background.unwrap();
        assert_eq!((bg.offset, bg.scale), ([0.0, 0.0], 1.0));
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("carto-core-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plan.cartograph");
        let p = Plan::sample();
        p.save(&path).unwrap();
        assert_eq!(Plan::load(&path).unwrap(), p);
        fs::remove_dir_all(&dir).unwrap();
    }
}
