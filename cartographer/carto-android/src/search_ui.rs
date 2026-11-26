//! Panneau de recherche, en bas de la carte (qui reste visible) :
//!
//! - **Mot** : recherche tolérante dans les noms, descriptions et notes
//!   (voir `carto_core::text_search`) ; la carte va au premier résultat ;
//! - **Graphe** : on dessine le carrefour où l'on est (directions des
//!   couloirs, approximatives) puis les suivants ; les endroits du plan qui
//!   correspondent s'affichent en direct sur la carte, avec le chemin
//!   parcouru (voir `carto_core::search`).

use carto_core::search::{self, Candidate, Mode, Observation};
use carto_core::text_search::{self, Hit, Target};
use carto_core::{NodeId, Plan, geom};
use carto_ui::{Highlight, Item, tr, trf};
use eframe::egui::{self, Color32, Pos2, Stroke, vec2};

use crate::heading::Heading;

/// Nombre de résultats gardés.
const RESULTS: usize = 5;
/// Un toucher à moins de cet angle d'un couloir le désigne.
const RAY_PICK_DEG: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Text,
    Graph,
}

pub enum SearchAction {
    None,
    Close,
    /// Aller à cet endroit du plan, et sélectionner éventuellement un élément.
    Goto([f32; 2], Option<Item>),
    /// Demander le texte à chercher (boîte de saisie Android).
    AskQuery,
    /// Demander un angle au clavier.
    AskAngle,
}

pub struct SearchState {
    pub open: bool,
    pub tab: Tab,
    // --- Mot
    query: String,
    hits: Vec<Hit>,
    // --- Graphe
    pub mode: Mode,
    /// Les carrefours décrits, dans l'ordre du trajet.
    pub observations: Vec<Observation>,
    /// Carrefour où l'on est (indice dans `observations`). Revenir en
    /// arrière ne supprime pas les carrefours suivants : on les retrouve en
    /// reprenant le même couloir.
    current: usize,
    pub results: Vec<Candidate>,
    /// Résultat dont le chemin est surligné.
    chosen: usize,
    /// Couloir désigné dans le schéma (indice dans le carrefour courant).
    selected_ray: Option<usize>,
    dirty: bool,
    /// Angle à ajouter sans boîte de saisie Android (aperçu sur ordinateur).
    manual_angle: f32,
}

impl Default for SearchState {
    fn default() -> Self {
        SearchState {
            open: false,
            tab: Tab::Graph,
            query: String::new(),
            hits: vec![],
            mode: Mode::Absolute,
            observations: vec![Observation::default()],
            current: 0,
            results: vec![],
            chosen: 0,
            selected_ray: None,
            dirty: false,
            manual_angle: 0.0,
        }
    }
}

fn target_item(t: Target) -> Item {
    match t {
        Target::Node(id) => Item::Node(id),
        Target::Edge(a, b) => Item::Edge(a, b),
        Target::Note(id) => Item::Note(id),
    }
}

impl SearchState {
    /// Y a-t-il un carrefour décrit (recherche par graphe) ?
    pub fn is_active(&self) -> bool {
        self.observations.iter().any(|o| !o.bearings.is_empty())
    }

    /// Oublie tout (autre plan ouvert).
    pub fn clear(&mut self) {
        *self = SearchState { open: self.open, tab: self.tab, mode: self.mode, ..SearchState::default() };
    }

    fn clear_graph(&mut self) {
        self.observations = vec![Observation::default()];
        self.current = 0;
        self.results.clear();
        self.selected_ray = None;
        self.chosen = 0;
    }

    pub fn add_bearing(&mut self, deg: f32) {
        if let Some(last) = self.observations.get_mut(self.current) {
            last.bearings.push(geom::normalize_deg(deg));
            self.dirty = true;
        }
    }

    /// Nouveau texte à chercher ; renvoie l'endroit du meilleur résultat.
    pub fn set_query(&mut self, plan: &Plan, extra: &[(NodeId, String)], query: &str) -> SearchAction {
        self.query = query.trim().to_owned();
        self.hits = text_search::search(plan, extra, &self.query, RESULTS);
        match self.hits.first() {
            Some(h) => SearchAction::Goto(h.pos, Some(target_item(h.target))),
            None => SearchAction::None,
        }
    }

    /// Recalcule les résultats si la description a changé.
    pub fn update(&mut self, plan: &Plan) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.chosen = 0;
        // Jusqu'au carrefour où l'on est ; ceux de la fin encore vides ne
        // comptent pas.
        let upto = &self.observations[..=self.current.min(self.observations.len() - 1)];
        let n = upto.iter().rposition(|o| !o.bearings.is_empty()).map_or(0, |i| i + 1);
        self.results = if n == 0 { vec![] } else { search::search(plan, &upto[..n], self.mode, RESULTS) };
    }

    /// Repères à poser sur la carte : le rang de chaque résultat.
    pub fn marks(&self) -> Vec<(NodeId, String)> {
        if !self.open || self.tab != Tab::Graph {
            return vec![];
        }
        self.results.iter().enumerate().map(|(i, c)| (c.here(), format!("{}", i + 1))).collect()
    }

    /// Surlignages : pour chaque résultat, le chemin parcouru et les
    /// couloirs du carrefour qui correspondent ; le résultat choisi en fort.
    pub fn highlights(&self) -> Vec<Highlight> {
        if !self.open || self.tab != Tab::Graph {
            return vec![];
        }
        self.results
            .iter()
            .enumerate()
            .map(|(i, c)| Highlight { path: c.path.clone(), corridors: c.corridors.clone(), strong: i == self.chosen })
            .collect()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plan: &Plan, heading: Option<Heading>, native: bool) -> SearchAction {
        let mut action = SearchAction::None;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (tab, label) in [(Tab::Text, tr!("Word", "Mot")), (Tab::Graph, tr!("Graph", "Graphe"))] {
                if ui.add(egui::Button::selectable(self.tab == tab, label).min_size(vec2(90.0, 36.0))).clicked() {
                    self.tab = tab;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("×").min_size(vec2(40.0, 36.0))).clicked() {
                    action = SearchAction::Close;
                }
            });
        });
        ui.add_space(4.0);
        let inner = match self.tab {
            Tab::Text => self.text_ui(ui, plan, native),
            Tab::Graph => self.graph_ui(ui, plan, heading, native),
        };
        if !matches!(inner, SearchAction::None) {
            action = inner;
        }
        action
    }

    fn text_ui(&mut self, ui: &mut egui::Ui, plan: &Plan, native: bool) -> SearchAction {
        let mut action = SearchAction::None;
        let wide = vec2(ui.available_width(), 40.0);
        if native {
            let shown = if self.query.is_empty() {
                egui::RichText::new(tr!("Search a name, a note…", "Chercher un nom, une note…")).weak()
            } else {
                egui::RichText::new(&self.query)
            };
            if ui.add(egui::Button::new(shown).min_size(wide)).clicked() {
                action = SearchAction::AskQuery;
            }
        } else {
            let mut q = self.query.clone();
            let edit = ui.add(
                egui::TextEdit::singleline(&mut q).hint_text(tr!("Search…", "Chercher…")).desired_width(f32::INFINITY),
            );
            if edit.changed() {
                action = self.set_query(plan, &[], &q);
                self.query = q;
            }
        }
        if !self.query.is_empty() && self.hits.is_empty() {
            ui.weak(tr!("Nothing found.", "Rien trouvé."));
        }
        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
            for (i, h) in self.hits.iter().enumerate() {
                let kind = match h.target {
                    Target::Node(_) => tr!("place", "lieu"),
                    Target::Edge(..) => tr!("passage", "passage"),
                    Target::Note(_) => tr!("note", "note"),
                };
                let first_line = h.text.lines().next().unwrap_or("");
                let label = format!("{}. {first_line}  ({kind})", i + 1);
                if ui.add(egui::Button::new(label).min_size(vec2(ui.available_width(), 36.0))).clicked() {
                    action = SearchAction::Goto(h.pos, Some(target_item(h.target)));
                }
            }
        });
        action
    }

    fn graph_ui(&mut self, ui: &mut egui::Ui, plan: &Plan, heading: Option<Heading>, native: bool) -> SearchAction {
        let mut action = SearchAction::None;
        ui.horizontal(|ui| {
            for (mode, label) in
                [(Mode::Absolute, tr!("Compass", "Boussole")), (Mode::Relative, tr!("Relative", "Relatif"))]
            {
                if ui.add(egui::Button::selectable(self.mode == mode, label).min_size(vec2(0.0, 32.0))).clicked()
                    && self.mode != mode
                {
                    self.mode = mode;
                    self.dirty = true;
                }
            }
            let n = self.current + 1;
            ui.label(if self.observations.len() == 1 {
                tr!("Crossing here", "Carrefour ici").to_owned()
            } else {
                trf!("Crossing {n} (here)", "Carrefour {n} (ici)")
            });
        });

        // Schéma à gauche ; commandes à droite.
        ui.horizontal(|ui| {
            let side = (ui.available_width() * 0.5).min(220.0);
            self.sketch(ui, side, heading);
            ui.vertical(|ui| {
                let w = vec2(ui.available_width(), 36.0);
                // Valider le nombre de couloirs du carrefour courant.
                let current = self.current;
                if let Some(o) = self.observations.get_mut(current)
                    && !o.bearings.is_empty()
                {
                    let label = tr!("All corridors are here", "Tous les couloirs sont là");
                    if ui.add(egui::Button::new(label).selected(o.complete).min_size(w)).clicked() {
                        o.complete = !o.complete;
                        self.dirty = true;
                    }
                }
                let complete = self.observations.get(current).is_some_and(|o| o.complete);
                let arrival = self.observations.get(self.current).and_then(|o| o.arrival);
                match self.selected_ray {
                    // Le couloir d'arrivée : on peut revenir en arrière.
                    Some(r) if arrival == Some(r) => {
                        if ui.add(egui::Button::new(tr!("Go back", "Revenir")).min_size(w)).clicked() {
                            self.go_back();
                        }
                    }
                    Some(r) => {
                        if ui.add(egui::Button::new(tr!("Go there", "Y aller")).min_size(w)).clicked() {
                            self.go_along(r);
                        }
                        if ui.add(egui::Button::new(tr!("Delete", "Supprimer")).min_size(w)).clicked() {
                            self.remove_ray(r);
                        }
                    }
                    // Carrefour validé : plus rien à ajouter.
                    None if complete => {}
                    None => {
                        if let Some(h) = heading {
                            let label = trf!("+ heading {:.0}°", "+ cap {:.0}°", h.deg);
                            if ui.add(egui::Button::new(label).min_size(w)).clicked() {
                                self.add_bearing(h.deg);
                            }
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                        }
                        if native {
                            if ui
                                .add(egui::Button::new(tr!("Enter an angle…", "Saisir un angle…")).min_size(w))
                                .clicked()
                            {
                                action = SearchAction::AskAngle;
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.manual_angle).range(0.0..=359.0).suffix("°"));
                                if ui.button(tr!("Add", "Ajouter")).clicked() {
                                    self.add_bearing(self.manual_angle);
                                }
                            });
                        }
                    }
                }
                if self.is_active() && ui.add(egui::Button::new(tr!("Start over", "Effacer")).min_size(w)).clicked() {
                    self.clear_graph();
                }
            });
        });
        if self.selected_ray.is_none() {
            ui.weak(if self.is_active() {
                tr!("Tap a corridor to go there or delete it.", "Touchez un couloir pour y aller ou le supprimer.")
            } else {
                tr!(
                    "Add each corridor: aim with the phone (+ heading) or enter the angle read on a compass.",
                    "Ajoutez chaque couloir : visez avec le téléphone (+ cap) ou saisissez l'angle lu sur une boussole."
                )
            });
        }

        // Résultats : on choisit celui dont le chemin est surligné.
        self.update(plan);
        if self.is_active() {
            if self.results.is_empty() {
                ui.weak(tr!("No place matches.", "Aucun endroit ne correspond."));
            }
            ui.horizontal_wrapped(|ui| {
                for (i, c) in self.results.iter().enumerate() {
                    let name = plan
                        .node(c.here())
                        .map(|n| n.name.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("#{}", c.here().0));
                    let label = format!("{}. {name} {:.0}°", i + 1, c.mean_error_deg);
                    if ui.add(egui::Button::selectable(self.chosen == i, label).min_size(vec2(0.0, 34.0))).clicked() {
                        self.chosen = i;
                        if let Some(n) = plan.node(c.here()) {
                            action = SearchAction::Goto(n.pos, Some(Item::Node(c.here())));
                        }
                    }
                }
            });
        }
        action
    }

    fn remove_ray(&mut self, r: usize) {
        let current = self.current;
        if let Some(o) = self.observations.get_mut(current)
            && r < o.bearings.len()
            && o.arrival != Some(r)
        {
            // Supprimer le couloir pris abandonne la suite du trajet.
            if o.taken == Some(r) {
                self.observations.truncate(current + 1);
            }
            let o = &mut self.observations[current];
            o.bearings.remove(r);
            let shift = |i: Option<usize>| match i {
                Some(t) if t > r => Some(t - 1),
                t => t,
            };
            o.taken = shift(o.taken.filter(|t| *t != r));
            o.arrival = shift(o.arrival);
        }
        self.selected_ray = None;
        self.dirty = true;
    }

    /// Prendre le couloir `r` : on arrive au carrefour suivant, qui a déjà
    /// un couloir, celui par lequel on arrive (dans l'autre sens).
    ///
    /// Si c'est le couloir déjà pris auparavant, on retrouve le carrefour
    /// suivant tel qu'on l'avait décrit ; sinon la suite est remplacée.
    pub fn go_along(&mut self, r: usize) {
        let current = self.current;
        let len = self.observations.len();
        let Some(o) = self.observations.get_mut(current) else { return };
        let Some(&b) = o.bearings.get(r) else { return };
        let known = o.taken == Some(r) && current + 1 < len;
        if !known {
            o.taken = Some(r);
            self.observations.truncate(current + 1);
            self.observations.push(Observation {
                bearings: vec![geom::normalize_deg(b + 180.0)],
                taken: None,
                arrival: Some(0),
                complete: false,
            });
        }
        self.current += 1;
        self.selected_ray = None;
        self.dirty = true;
    }

    /// Retour au carrefour précédent ; celui qu'on quitte est gardé.
    fn go_back(&mut self) {
        self.current = self.current.saturating_sub(1);
        self.selected_ray = None;
        self.dirty = true;
    }

    /// Le schéma : tous les carrefours décrits, reliés par les couloirs
    /// pris, le courant au centre (le centre glisse quand on avance). Nord en
    /// haut. Toucher un couloir du carrefour courant le désigne.
    fn sketch(&mut self, ui: &mut egui::Ui, side: f32, heading: Option<Heading>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(side, side), egui::Sense::click());
        let painter = ui.painter_at(rect);
        let v = ui.visuals();
        painter.rect_filled(rect, 8.0, v.extreme_bg_color);
        // Couloirs courts, liaison un peu plus longue : le carrefour
        // précédent reste visible au bord du schéma.
        let r = side * 0.30;
        let link = r * 1.4;
        let dir = |deg: f32| {
            let a = deg.to_radians();
            vec2(a.sin(), -a.cos())
        };

        // Position de chaque carrefour dans le schéma (le premier en 0).
        let mut spots = vec![Pos2::ZERO];
        for o in &self.observations[..self.observations.len() - 1] {
            let last = *spots.last().unwrap();
            let step = o.taken.and_then(|t| o.bearings.get(t)).map_or(egui::Vec2::ZERO, |b| dir(*b) * link);
            spots.push(last + step);
        }
        // Le courant au centre, avec un glissement animé.
        let here = spots[self.current.min(spots.len() - 1)];
        let id = egui::Id::unique("sketch_center");
        let ctx = ui.ctx().clone();
        let cx = ctx.animate_value_with_time(id.with("x"), here.x, 0.3);
        let cy = ctx.animate_value_with_time(id.with("y"), here.y, 0.3);
        let to_screen = |p: Pos2| rect.center() + (p - Pos2::new(cx, cy));

        painter.text(
            rect.center_top() + vec2(0.0, 4.0),
            egui::Align2::CENTER_TOP,
            "N",
            egui::FontId::proportional(12.0),
            v.weak_text_color(),
        );
        let path_color = Color32::from_rgb(200, 40, 140);
        let accent = v.selection.stroke.color;
        let current = self.current;
        for (k, o) in self.observations.iter().enumerate() {
            let c = to_screen(spots[k]);
            let is_current = k == current;
            for (i, b) in o.bearings.iter().enumerate() {
                let walked = o.taken == Some(i) || o.arrival == Some(i);
                let selected = is_current && self.selected_ray == Some(i);
                let (color, width) = if selected {
                    (accent, 5.0)
                } else if walked {
                    (path_color, 4.0)
                } else if is_current {
                    (v.strong_text_color(), 3.0)
                } else {
                    (v.weak_text_color(), 2.0)
                };
                // Le couloir pris rejoint le carrefour suivant.
                let len = if o.taken == Some(i) { link } else { r };
                painter.line_segment([c, c + dir(*b) * len], Stroke::new(width, color));
                if is_current {
                    painter.text(
                        c + dir(*b) * (r + 10.0),
                        egui::Align2::CENTER_CENTER,
                        format!("{b:.0}°"),
                        egui::FontId::proportional(11.0),
                        color,
                    );
                }
            }
            let dot = if is_current { v.strong_text_color() } else { v.weak_text_color() };
            painter.circle(c, if is_current { 6.0 } else { 4.0 }, dot, Stroke::NONE);
            // Carrefour validé (tous ses couloirs relevés) : un anneau.
            if o.complete {
                painter.circle_stroke(c, if is_current { 11.0 } else { 7.0 }, Stroke::new(2.0, dot));
            }
        }
        // Cap actuel du téléphone : trait fin rouge depuis le carrefour courant.
        if let Some(h) = heading {
            let c = to_screen(here);
            painter.line_segment([c, c + dir(h.deg) * r * 1.05], Stroke::new(1.0, Color32::from_rgb(220, 60, 50)));
        }
        if spots.len() > 1 || (cx, cy) != (here.x, here.y) {
            ui.ctx().request_repaint();
        }

        // Toucher : le couloir le plus proche du carrefour courant (rien
        // n'est ajouté en touchant le vide).
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let d = p - to_screen(here);
            let deg = geom::normalize_deg(d.x.atan2(-d.y).to_degrees());
            let near = self.observations.get(self.current).and_then(|o| {
                o.bearings
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (i, geom::delta_deg(*b, deg).abs()))
                    .filter(|(_, e)| *e <= RAY_PICK_DEG)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            });
            self.selected_ray = match near {
                Some(i) if d.length() > 10.0 && self.selected_ray != Some(i) => Some(i),
                _ => None,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_back_keeps_what_was_described() {
        let plan = Plan::sample();
        let mut s = SearchState::default();
        // À l'entrée : un couloir vers 340°, on y va.
        s.add_bearing(340.0);
        s.go_along(0);
        // Au carrefour : le couloir d'arrivée (160°) est déjà là ; on ajoute
        // les deux autres.
        assert_eq!(s.observations[1].bearings, vec![160.0]);
        s.add_bearing(70.0);
        s.add_bearing(250.0);
        s.update(&plan);
        let carrefour = plan.nodes.iter().find(|n| n.name == "Carrefour").unwrap().id;
        assert_eq!(s.results[0].here(), carrefour);

        // Revenir : le carrefour décrit est gardé, les résultats sont ceux de
        // l'entrée.
        s.go_back();
        assert_eq!(s.observations.len(), 2);
        s.update(&plan);
        let entree = plan.nodes.iter().find(|n| n.name == "Entrée").unwrap().id;
        assert!(s.results.iter().any(|c| c.here() == entree));

        // Reprendre le même couloir : on retrouve le carrefour tel quel.
        s.go_along(0);
        assert_eq!(s.observations[1].bearings, vec![160.0, 70.0, 250.0]);
        s.update(&plan);
        assert_eq!(s.results[0].here(), carrefour);

        // Revenir et prendre un autre couloir : la suite est remplacée.
        s.go_back();
        s.add_bearing(90.0);
        s.go_along(1);
        assert_eq!(s.observations.len(), 2);
        assert_eq!(s.observations[1].bearings, vec![270.0]);
    }

    #[test]
    fn deleting_the_taken_corridor_drops_the_rest() {
        let mut s = SearchState::default();
        s.add_bearing(0.0);
        s.add_bearing(90.0);
        s.go_along(1);
        s.go_back();
        s.remove_ray(1);
        assert_eq!(s.observations.len(), 1);
        assert_eq!(s.observations[0].bearings, vec![0.0]);
        assert_eq!(s.observations[0].taken, None);
    }
}
