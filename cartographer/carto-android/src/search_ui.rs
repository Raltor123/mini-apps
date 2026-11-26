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
use carto_ui::{Item, tr, trf};
use eframe::egui::{self, Color32, Pos2, Stroke, vec2};

use crate::heading::Heading;

/// Nombre de résultats gardés.
const RESULTS: usize = 5;
/// Un toucher à moins de cet angle d'un couloir le désigne.
const RAY_PICK_DEG: f32 = 14.0;
/// Les directions dessinées sont arrondies à ce pas.
const RAY_STEP_DEG: f32 = 5.0;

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
    /// Les carrefours décrits ; le dernier est celui où l'on est.
    pub observations: Vec<Observation>,
    pub results: Vec<Candidate>,
    /// Résultat dont le chemin est surligné.
    chosen: usize,
    /// Couloir désigné dans le schéma (indice dans le carrefour courant).
    selected_ray: Option<usize>,
    dirty: bool,
    hint: Option<String>,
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
            results: vec![],
            chosen: 0,
            selected_ray: None,
            dirty: false,
            hint: None,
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
        self.results.clear();
        self.selected_ray = None;
        self.hint = None;
        self.chosen = 0;
    }

    pub fn add_bearing(&mut self, deg: f32) {
        if let Some(last) = self.observations.last_mut() {
            last.bearings.push(geom::normalize_deg(deg));
            self.dirty = true;
            self.hint = None;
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
        // Les carrefours en fin de liste encore vides ne comptent pas.
        let n = self.observations.iter().rposition(|o| !o.bearings.is_empty()).map_or(0, |i| i + 1);
        self.results = if n == 0 { vec![] } else { search::search(plan, &self.observations[..n], self.mode, RESULTS) };
    }

    /// Repères à poser sur la carte : le rang de chaque résultat.
    pub fn marks(&self) -> Vec<(NodeId, String)> {
        if !self.open || self.tab != Tab::Graph {
            return vec![];
        }
        self.results.iter().enumerate().map(|(i, c)| (c.here(), format!("{}", i + 1))).collect()
    }

    /// Chemin du résultat choisi, à surligner.
    pub fn path(&self) -> &[NodeId] {
        match self.results.get(self.chosen) {
            Some(c) if self.open && self.tab == Tab::Graph => &c.path,
            _ => &[],
        }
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
            let n = self.observations.len();
            ui.label(if n == 1 {
                tr!("Crossing here", "Carrefour ici").to_owned()
            } else {
                trf!("Crossing {n} (here)", "Carrefour {n} (ici)")
            });
        });

        // Schéma du carrefour courant, à gauche ; commandes à droite.
        ui.horizontal(|ui| {
            let side = (ui.available_width() * 0.5).min(220.0);
            self.sketch(ui, side, heading);
            ui.vertical(|ui| {
                let w = vec2(ui.available_width(), 36.0);
                match self.selected_ray {
                    Some(r) => {
                        let taken = self.observations.last().is_some_and(|o| o.taken == Some(r));
                        let label = if taken {
                            tr!("Not taken", "Pas pris")
                        } else {
                            tr!("I take this one", "Je prends celui-ci")
                        };
                        if ui.add(egui::Button::new(label).min_size(w)).clicked() {
                            if let Some(o) = self.observations.last_mut() {
                                o.taken = if taken { None } else { Some(r) };
                            }
                            self.selected_ray = None;
                        }
                        if ui.add(egui::Button::new(tr!("Remove", "Retirer")).min_size(w)).clicked() {
                            self.remove_ray(r);
                        }
                    }
                    None => {
                        if let Some(h) = heading {
                            let label = trf!("+ heading {:.0}°", "+ cap {:.0}°", h.deg);
                            if ui.add(egui::Button::new(label).min_size(w)).clicked() {
                                self.add_bearing(h.deg);
                            }
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                        }
                        if native && ui.add(egui::Button::new(tr!("Enter…", "Saisir…")).min_size(w)).clicked() {
                            action = SearchAction::AskAngle;
                        }
                    }
                }
                let has = self.observations.last().is_some_and(|o| !o.bearings.is_empty());
                if has && ui.add(egui::Button::new(tr!("Next crossing", "Carrefour suivant")).min_size(w)).clicked() {
                    self.next_crossing();
                }
                if self.observations.len() > 1
                    && ui.add(egui::Button::new(tr!("Previous", "Précédent")).min_size(w)).clicked()
                {
                    self.observations.pop();
                    self.selected_ray = None;
                    self.dirty = true;
                }
                if self.is_active() && ui.add(egui::Button::new(tr!("Start over", "Effacer")).min_size(w)).clicked() {
                    self.clear_graph();
                }
            });
        });
        let hint = self.hint.clone().or_else(|| {
            (!self.is_active()).then(|| {
                tr!(
                    "Tap the sketch in the direction of each corridor (north is up).",
                    "Touchez le schéma dans la direction de chaque couloir (nord en haut)."
                )
                .to_owned()
            })
        });
        if let Some(h) = hint {
            ui.weak(h);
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
        if let Some(o) = self.observations.last_mut()
            && r < o.bearings.len()
        {
            o.bearings.remove(r);
            o.taken = match o.taken {
                Some(t) if t == r => None,
                Some(t) if t > r => Some(t - 1),
                t => t,
            };
        }
        self.selected_ray = None;
        self.dirty = true;
    }

    fn next_crossing(&mut self) {
        if self.observations.last().is_some_and(|o| o.taken.is_some()) {
            self.observations.push(Observation::default());
            self.selected_ray = None;
            self.hint = Some(
                tr!(
                    "Now draw the corridors of the next crossing.",
                    "Dessinez maintenant les couloirs du carrefour suivant."
                )
                .to_owned(),
            );
        } else {
            self.hint = Some(
                tr!(
                    "First tap the corridor you take, then “I take this one”.",
                    "Touchez d'abord le couloir que vous prenez, puis « Je prends celui-ci »."
                )
                .to_owned(),
            );
        }
    }

    /// Le schéma : le carrefour au centre, un rayon par couloir (nord en
    /// haut), le couloir d'arrivée en pointillés. Toucher une direction
    /// ajoute un couloir ; toucher un couloir le désigne.
    fn sketch(&mut self, ui: &mut egui::Ui, side: f32, heading: Option<Heading>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(side, side), egui::Sense::click());
        let painter = ui.painter_at(rect);
        let v = ui.visuals();
        painter.rect_filled(rect, 8.0, v.extreme_bg_color);
        let c = rect.center();
        let r = side * 0.40;
        let dir = |deg: f32| {
            let a = deg.to_radians();
            vec2(a.sin(), -a.cos())
        };
        painter.text(
            c + vec2(0.0, -side * 0.48),
            egui::Align2::CENTER_TOP,
            "N",
            egui::FontId::proportional(12.0),
            v.weak_text_color(),
        );

        // Cap actuel du téléphone : trait fin rouge.
        if let Some(h) = heading {
            painter.line_segment([c, c + dir(h.deg) * r * 1.05], Stroke::new(1.0, Color32::from_rgb(220, 60, 50)));
        }
        // Couloir d'arrivée (celui pris au carrefour précédent, vu d'ici).
        let n = self.observations.len();
        if n > 1 {
            let prev = &self.observations[n - 2];
            if let Some(b) = prev.taken.and_then(|t| prev.bearings.get(t)) {
                let back = dir(b + 180.0);
                let pts: Vec<Pos2> = (0..8).map(|i| c + back * (r * i as f32 / 8.0)).collect();
                for pair in pts.chunks(2) {
                    if let [a, b] = pair {
                        painter.line_segment([*a, *b], Stroke::new(3.0, v.weak_text_color()));
                    }
                }
            }
        }
        let accent = v.selection.stroke.color;
        let path_color = Color32::from_rgb(200, 40, 140);
        if let Some(o) = self.observations.last() {
            for (i, b) in o.bearings.iter().enumerate() {
                let taken = o.taken == Some(i);
                let selected = self.selected_ray == Some(i);
                let color = if selected {
                    accent
                } else if taken {
                    path_color
                } else {
                    v.strong_text_color()
                };
                let end = c + dir(*b) * r;
                painter.line_segment([c, end], Stroke::new(if taken || selected { 5.0 } else { 3.0 }, color));
                painter.text(
                    c + dir(*b) * (r + 10.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{b:.0}°"),
                    egui::FontId::proportional(11.0),
                    color,
                );
            }
        }
        painter.circle(c, 6.0, v.strong_text_color(), Stroke::NONE);

        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let d = p - c;
            if d.length() > 12.0 {
                let deg = geom::normalize_deg(d.x.atan2(-d.y).to_degrees());
                let near = self.observations.last().and_then(|o| {
                    o.bearings
                        .iter()
                        .enumerate()
                        .map(|(i, b)| (i, geom::delta_deg(*b, deg).abs()))
                        .filter(|(_, e)| *e <= RAY_PICK_DEG)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(i, _)| i)
                });
                match near {
                    Some(i) => self.selected_ray = if self.selected_ray == Some(i) { None } else { Some(i) },
                    None => {
                        self.add_bearing((deg / RAY_STEP_DEG).round() * RAY_STEP_DEG);
                        self.selected_ray = None;
                    }
                }
            } else {
                self.selected_ray = None;
            }
        }
    }
}
