//! Affichage interactif d'un plan : déplacement, zoom (molette, pincement),
//! rotation de la vue, sélection, caps des sorties du nœud sélectionné et
//! indicateur du nord.

use carto_core::{Area, NodeId, NoteId, Plan};
use egui::{Align2, Color32, FontId, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};

/// Passages à surligner (ex. un résultat de recherche) : un chemin de nœuds
/// successifs et des passages isolés.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Highlight {
    pub path: Vec<NodeId>,
    pub corridors: Vec<(NodeId, NodeId)>,
    /// Bien visible (sinon, pâle).
    pub strong: bool,
}

/// Un élément du plan désignable à l'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Node(NodeId),
    Edge(NodeId, NodeId),
    Note(NoteId),
}

/// Cadrage de la vue : quel point du plan est au centre, à quelle échelle,
/// avec quelle rotation.
#[derive(Clone, Debug)]
pub struct View {
    /// Point du plan affiché au centre de la zone.
    pub center: [f32; 2],
    /// Points d'écran par unité de plan.
    pub zoom: f32,
    /// Rotation de l'affichage, en degrés dans le sens horaire.
    pub rotation_deg: f32,
    /// Recadrer sur tout le plan au prochain affichage.
    pub needs_fit: bool,
    /// Tant que l'utilisateur n'a ni déplacé ni zoomé la vue, elle reste
    /// cadrée sur tout le plan quand la zone d'affichage change de taille.
    auto_fit: bool,
    fitted_size: Vec2,
    /// Geste à deux doigts en cours : avant le seuil, rotation cumulée ;
    /// après, rotation « libre » (avant aimantation aux crans), et si le
    /// seuil à partir duquel la vue tourne est passé (évite de tourner en
    /// zoomant).
    gesture_rotation: f32,
    gesture_rotating: bool,
    /// Déplacement animé en cours (voir [`View::fly_to`]).
    flight: Option<Flight>,
    /// Animer les déplacements et rotations (sinon : immédiats).
    pub animate: bool,
    /// Aimanter la rotation à deux doigts sur les crans de 45° (voir
    /// [`snap_rotation`]).
    pub snap: bool,
    /// Taille de la zone d'affichage à la dernière image.
    last_size: Vec2,
}

/// Déplacement animé de la vue : centre, rotation et, pour les longs
/// trajets, un léger dézoom à mi-parcours.
#[derive(Clone, Debug)]
struct Flight {
    from: [f32; 2],
    to: [f32; 2],
    from_rotation: f32,
    /// Rotation à ajouter (plus court chemin).
    turn: f32,
    zoom: f32,
    /// Zoom à mi-parcours (égal à `zoom` pour un trajet court).
    mid_zoom: f32,
    /// Début (temps d'egui, secondes), fixé à la première image.
    start: Option<f64>,
}

/// Durée d'un déplacement animé, en secondes.
const FLIGHT_SECS: f64 = 0.45;

impl Default for View {
    fn default() -> Self {
        View {
            center: [0.0, 0.0],
            zoom: 1.0,
            rotation_deg: 0.0,
            needs_fit: true,
            auto_fit: true,
            fitted_size: Vec2::ZERO,
            gesture_rotation: 0.0,
            gesture_rotating: false,
            flight: None,
            animate: true,
            snap: true,
            last_size: Vec2::ZERO,
        }
    }
}

const MIN_ZOOM: f32 = 1e-4;
const MAX_ZOOM: f32 = 1e3;
/// Angle (degrés) à dépasser avec deux doigts avant que la vue tourne.
const ROTATION_THRESHOLD_DEG: f32 = 12.0;
/// Crans de rotation : le nord du plan s'aimante sur les huit directions
/// (tous les 45°) quand il en passe à moins de ce nombre de degrés.
const SNAP_STEP_DEG: f32 = 45.0;
const SNAP_WITHIN_DEG: f32 = 6.0;

/// Rotation de vue aimantée : si le nord du plan (`north_deg`) tombe près
/// d'une des huit directions de l'écran, la rotation s'y cale.
pub fn snap_rotation(rotation_deg: f32, north_deg: f32) -> f32 {
    let screen_north = north_deg + rotation_deg;
    let nearest = (screen_north / SNAP_STEP_DEG).round() * SNAP_STEP_DEG;
    if (screen_north - nearest).abs() <= SNAP_WITHIN_DEG {
        carto_core::geom::normalize_deg(nearest - north_deg)
    } else {
        carto_core::geom::normalize_deg(rotation_deg)
    }
}

impl View {
    /// Rotation visée par le geste : aimantée sur les crans si `snap`.
    fn gesture_target(&self, north_deg: f32) -> f32 {
        if self.snap {
            snap_rotation(self.gesture_rotation, north_deg)
        } else {
            carto_core::geom::normalize_deg(self.gesture_rotation)
        }
    }

    fn sin_cos(&self) -> (f32, f32) {
        self.rotation_deg.to_radians().sin_cos()
    }

    pub fn to_screen(&self, rect: Rect, p: [f32; 2]) -> Pos2 {
        let (s, c) = self.sin_cos();
        let dx = (p[0] - self.center[0]) * self.zoom;
        let dy = (p[1] - self.center[1]) * self.zoom;
        rect.center() + vec2(dx * c - dy * s, dx * s + dy * c)
    }

    pub fn to_plan(&self, rect: Rect, p: Pos2) -> [f32; 2] {
        let (s, c) = self.sin_cos();
        let d = p - rect.center();
        let x = (d.x * c + d.y * s) / self.zoom;
        let y = (-d.x * s + d.y * c) / self.zoom;
        [self.center[0] + x, self.center[1] + y]
    }

    /// Déplace la vue d'un vecteur exprimé en points d'écran.
    pub fn pan(&mut self, screen_delta: Vec2) {
        let (s, c) = self.sin_cos();
        let x = (screen_delta.x * c + screen_delta.y * s) / self.zoom;
        let y = (-screen_delta.x * s + screen_delta.y * c) / self.zoom;
        self.auto_fit = false;
        self.flight = None;
        self.center[0] -= x;
        self.center[1] -= y;
    }

    /// Zoome d'un facteur en gardant fixe le point d'écran `anchor`.
    pub fn zoom_about(&mut self, rect: Rect, anchor: Pos2, factor: f32) {
        self.auto_fit = false;
        self.flight = None;
        let before = self.to_plan(rect, anchor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_plan(rect, anchor);
        self.center[0] += before[0] - after[0];
        self.center[1] += before[1] - after[1];
    }

    /// Tourne la vue de `delta_deg` (sens horaire) en gardant fixe le point
    /// d'écran `anchor`.
    pub fn rotate_about(&mut self, rect: Rect, anchor: Pos2, delta_deg: f32) {
        self.flight = None;
        let before = self.to_plan(rect, anchor);
        self.rotation_deg = carto_core::geom::normalize_deg(self.rotation_deg + delta_deg);
        let after = self.to_plan(rect, anchor);
        self.center[0] += before[0] - after[0];
        self.center[1] += before[1] - after[1];
    }

    /// Centre la vue sur `center` (coordonnées de plan) à l'échelle `zoom`,
    /// sans recadrage automatique ensuite.
    pub fn look_at(&mut self, center: [f32; 2], zoom: f32) {
        self.center = center;
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.needs_fit = false;
        self.auto_fit = false;
    }

    /// Amène en douceur le centre de la vue sur `center` (coordonnées de
    /// plan), sans changer le zoom. Un déplacement à la main l'interrompt.
    pub fn fly_to(&mut self, center: [f32; 2]) {
        self.needs_fit = false;
        self.auto_fit = false;
        if !self.animate {
            self.flight = None;
            self.center = center;
            return;
        }
        // Long trajet (plus que la diagonale de l'écran) : on dézoome un peu
        // à mi-parcours pour voir où l'on va (au plus d'un facteur 4).
        let distance = (center[0] - self.center[0]).hypot(center[1] - self.center[1]) * self.zoom;
        let diagonal = self.last_size.length().max(1.0) * 0.8;
        let mid_zoom = if distance > diagonal { self.zoom * (diagonal / distance).max(0.25) } else { self.zoom };
        // Une rotation déjà en cours va jusqu'à son terme.
        let target_rotation = self.flight.as_ref().map_or(self.rotation_deg, |f| f.from_rotation + f.turn);
        self.flight = Some(Flight {
            from: self.center,
            to: center,
            from_rotation: self.rotation_deg,
            turn: carto_core::geom::delta_deg(self.rotation_deg, target_rotation),
            zoom: self.zoom,
            mid_zoom,
            start: None,
        });
    }

    /// Tourne en douceur la vue jusqu'à `rotation_deg` (plus court chemin).
    pub fn rotate_to(&mut self, rotation_deg: f32) {
        let turn = carto_core::geom::delta_deg(self.rotation_deg, rotation_deg);
        if !self.animate || turn.abs() < 0.1 {
            self.flight = None;
            self.rotation_deg = carto_core::geom::normalize_deg(rotation_deg);
            return;
        }
        // Un déplacement déjà en cours va jusqu'à son terme.
        let to = self.flight.as_ref().map_or(self.center, |f| f.to);
        self.flight = Some(Flight {
            from: self.center,
            to,
            from_rotation: self.rotation_deg,
            turn,
            zoom: self.zoom,
            mid_zoom: self.zoom,
            start: None,
        });
    }

    /// Fait avancer le déplacement animé ; vrai s'il continue.
    fn advance_flight(&mut self, now: f64) -> bool {
        let Some(f) = &mut self.flight else { return false };
        let start = *f.start.get_or_insert(now);
        let t = ((now - start) / FLIGHT_SECS).clamp(0.0, 1.0) as f32;
        let e = t * t * (3.0 - 2.0 * t); // départ et arrivée en douceur
        self.center = [f.from[0] + (f.to[0] - f.from[0]) * e, f.from[1] + (f.to[1] - f.from[1]) * e];
        self.rotation_deg = carto_core::geom::normalize_deg(f.from_rotation + f.turn * e);
        // Zoom : de `zoom` à `mid_zoom` à mi-parcours, puis retour (échelle
        // logarithmique, pour un mouvement régulier).
        let arc = (std::f32::consts::PI * t).sin();
        self.zoom = f.zoom * (f.mid_zoom / f.zoom).powf(arc);
        if t >= 1.0 {
            self.zoom = f.zoom;
            self.flight = None;
        }
        self.flight.is_some()
    }

    /// La vue est-elle tournée (à un demi-degré près) ?
    pub fn is_rotated(&self) -> bool {
        carto_core::geom::delta_deg(0.0, self.rotation_deg).abs() > 0.5
    }

    /// Cadre tout le plan dans `rect`.
    pub fn fit(&mut self, plan: &Plan, rect: Rect) {
        self.needs_fit = false;
        self.auto_fit = true;
        self.fitted_size = rect.size();
        let Some((lo, hi)) = plan.bounds() else {
            self.center = [0.0, 0.0];
            self.zoom = 1.0;
            return;
        };
        self.center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let (mut w, mut h) = (hi[0] - lo[0], hi[1] - lo[1]);
        if self.rotation_deg.rem_euclid(180.0) != 0.0 {
            // Vue tournée : on prend large plutôt que de calculer l'emprise exacte.
            let m = w.hypot(h);
            (w, h) = (m, m);
        }
        let margin = 160.0;
        let zx = (rect.width() - margin).max(1.0) / w.max(1.0);
        let zy = (rect.height() - margin).max(1.0) / h.max(1.0);
        self.zoom = zx.min(zy).clamp(MIN_ZOOM, MAX_ZOOM);
    }
}

/// Réglages et état d'un affichage du plan, à construire à chaque image.
pub struct PlanView<'a> {
    plan: &'a Plan,
    view: &'a mut View,
    selected: &'a [Item],
    highlight: Option<NodeId>,
    pan_with_primary: bool,
    touch: bool,
    device_heading: Option<f32>,
    compass_active: bool,
    marks: &'a [(NodeId, String)],
    highlights: &'a [Highlight],
    badges: &'a [NodeId],
    pin: Option<[f32; 2]>,
    show_graph: bool,
    show_labels: bool,
    show_notes: bool,
    map: Option<&'a mut crate::MapLayer>,
}

pub struct PlanViewResponse {
    pub response: Response,
    pub rect: Rect,
    /// Élément sous le pointeur (ou sous le doigt au moment du toucher).
    pub hovered: Option<Item>,
    /// Position du pointeur en coordonnées de plan.
    pub pointer_plan: Option<[f32; 2]>,
    /// La rose des vents a été touchée (le clic ne vaut pas pour le plan).
    pub compass_clicked: bool,
    /// Appui long sur la rose des vents (écran tactile).
    pub compass_long_pressed: bool,
    /// L'utilisateur a tourné la vue (deux doigts) pendant cette image.
    pub user_rotated: bool,
}

impl<'a> PlanView<'a> {
    pub fn new(plan: &'a Plan, view: &'a mut View) -> Self {
        PlanView {
            plan,
            view,
            selected: &[],
            highlight: None,
            pan_with_primary: true,
            touch: false,
            device_heading: None,
            compass_active: false,
            marks: &[],
            highlights: &[],
            badges: &[],
            pin: None,
            show_graph: true,
            show_labels: true,
            show_notes: true,
            map: None,
        }
    }

    /// Éléments sélectionnés (mis en évidence).
    pub fn selected(mut self, items: &'a [Item]) -> Self {
        self.selected = items;
        self
    }

    /// Nœud à mettre en évidence (par ex. début d'un passage en cours de tracé).
    pub fn highlight(mut self, node: Option<NodeId>) -> Self {
        self.highlight = node;
        self
    }

    /// Le glisser du bouton principal (ou d'un doigt) déplace la vue. Sinon,
    /// seuls les boutons du milieu et droit la déplacent.
    pub fn pan_with_primary(mut self, yes: bool) -> Self {
        self.pan_with_primary = yes;
        self
    }

    /// Écran tactile : cibles et textes plus grands.
    pub fn touch(mut self, yes: bool) -> Self {
        self.touch = yes;
        self
    }

    /// Cap de l'appareil (direction du haut de l'écran, en degrés depuis le
    /// nord magnétique), s'il a une boussole : la rose montre alors le vrai
    /// nord, et un repère montre le nord du plan.
    pub fn device_heading(mut self, heading: Option<f32>) -> Self {
        self.device_heading = heading;
        self
    }

    /// Carte (image de fond du plan) à dessiner sous le graphe, si le plan
    /// en a une.
    pub fn map(mut self, layer: Option<&'a mut crate::MapLayer>) -> Self {
        self.map = layer;
        self
    }

    /// Repères à poser sur des nœuds (par ex. résultats d'une recherche) :
    /// une pastille avec un court texte.
    pub fn marks(mut self, marks: &'a [(NodeId, String)]) -> Self {
        self.marks = marks;
        self
    }

    /// Passages à surligner (ex. résultats d'une recherche).
    pub fn highlights(mut self, highlights: &'a [Highlight]) -> Self {
        self.highlights = highlights;
        self
    }

    /// Nœuds portant une pastille « note » (notes de terrain rattachées).
    pub fn badges(mut self, nodes: &'a [NodeId]) -> Self {
        self.badges = nodes;
        self
    }

    /// Afficher le graphe : salles, passages et nœuds (avec leurs noms).
    /// Masqué, il ne se touche plus ; les surlignages et repères d'une
    /// recherche restent visibles.
    pub fn graph(mut self, show: bool) -> Self {
        self.show_graph = show;
        self
    }

    /// Afficher les textes : noms des nœuds et des passages.
    pub fn labels(mut self, show: bool) -> Self {
        self.show_labels = show;
        self
    }

    /// Afficher les annotations : notes (et leurs pastilles sur les nœuds).
    /// Masquées, elles ne se touchent pas non plus.
    pub fn notes(mut self, show: bool) -> Self {
        self.show_notes = show;
        self
    }

    /// Épingle posée à cet endroit du plan.
    pub fn pin(mut self, pos: Option<[f32; 2]>) -> Self {
        self.pin = pos;
        self
    }

    /// Met la rose en évidence (par ex. carte orientée selon la boussole).
    pub fn compass_active(mut self, yes: bool) -> Self {
        self.compass_active = yes;
        self
    }

    pub fn show(self, ui: &mut Ui) -> PlanViewResponse {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let view = self.view;
        if view.needs_fit || (view.auto_fit && view.fitted_size != rect.size()) {
            view.fit(self.plan, rect);
        }
        view.last_size = rect.size();
        if view.advance_flight(ui.input(|i| i.time)) {
            ui.ctx().request_repaint();
        }

        // --- Navigation ---------------------------------------------------
        let (scroll, zoom_delta, multi_touch) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.multi_touch()));
        if response.contains_pointer() || multi_touch.is_some() {
            let anchor = multi_touch
                .as_ref()
                .map(|t| t.center_pos)
                .or_else(|| response.hover_pos())
                .unwrap_or_else(|| rect.center());
            let mut factor = zoom_delta;
            if factor == 1.0 && scroll.y != 0.0 {
                factor = (scroll.y * 0.002).exp();
            }
            if factor != 1.0 {
                view.zoom_about(rect, anchor, factor);
            }
        }
        let mut user_rotated = false;
        if let Some(t) = &multi_touch {
            // Deux doigts : le pincement zoome (ci-dessus), le glissé déplace,
            // la rotation tourne la vue une fois le seuil dépassé.
            view.pan(t.translation_delta);
            let delta = t.rotation_delta.to_degrees();
            let north = self.plan.north_deg;
            if view.gesture_rotating {
                view.gesture_rotation += delta;
                let target = view.gesture_target(north);
                view.rotate_about(rect, t.center_pos, carto_core::geom::delta_deg(view.rotation_deg, target));
                user_rotated = delta != 0.0;
            } else {
                view.gesture_rotation += delta;
                if view.gesture_rotation.abs() >= ROTATION_THRESHOLD_DEG {
                    view.gesture_rotating = true;
                    view.gesture_rotation += view.rotation_deg;
                    let target = view.gesture_target(north);
                    view.rotate_about(rect, t.center_pos, carto_core::geom::delta_deg(view.rotation_deg, target));
                    user_rotated = true;
                }
            }
        } else {
            view.gesture_rotation = 0.0;
            view.gesture_rotating = false;
            if response.dragged_by(PointerButton::Middle)
                || response.dragged_by(PointerButton::Secondary)
                || (self.pan_with_primary && response.dragged_by(PointerButton::Primary))
            {
                view.pan(response.drag_delta());
            }
        }

        // --- Dessin -------------------------------------------------------
        let plan = self.plan;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
        let on_image = match (self.map, &plan.background) {
            (Some(layer), Some(bg)) => layer.paint(ui.ctx(), &painter, view, rect, bg),
            _ => false,
        };
        let mut style = Style::new(ui, self.touch, on_image);
        // Vue d'ensemble : quand les passages deviennent courts à l'écran,
        // nœuds et traits s'amincissent pour que les chemins restent visibles,
        // et les noms des simples croisements s'effacent.
        let scale = detail_scale(plan, view.zoom);
        style.node_radius = (style.node_radius * scale).max(2.0);
        style.edge_width = (style.edge_width * (scale * 1.3).min(1.0)).max(1.2);
        let compact = scale < 0.5;
        let screen = |p: [f32; 2]| view.to_screen(rect, p);
        let is_selected = |item: Item| self.selected.contains(&item);
        let node_selected = |id: NodeId| is_selected(Item::Node(id));
        // Un seul nœud sélectionné : on montre les caps de ses sorties.
        let selected_node = match self.selected {
            [Item::Node(id)] => Some(*id),
            _ => None,
        };

        let graph = self.show_graph;
        // Salles, sous les passages.
        for n in plan.nodes.iter().filter(|_| graph) {
            let Some(area) = &n.area else { continue };
            let sel = node_selected(n.id);
            let stroke = Stroke::new(if sel { 3.0 } else { 1.5 }, if sel { style.accent } else { style.room_stroke });
            draw_area(&painter, area, n.pos, view.zoom, &screen, style.room_fill, stroke);
        }

        // Surlignages, sous les passages : les pâles d'abord.
        let ends = |a: NodeId, b: NodeId| match plan.edge(a, b) {
            Some(e) => plan.end_pos(e, a).zip(plan.end_pos(e, b)),
            None => plan.node(a).map(|n| n.pos).zip(plan.node(b).map(|n| n.pos)),
        };
        // Couloirs des carrefours en rose clair, chemins pris en rose foncé
        // par-dessus ; les résultats non choisis en pâle.
        for h in self.highlights.iter().filter(|h| !h.strong).chain(self.highlights.iter().filter(|h| h.strong)) {
            let (corridor_alpha, path_alpha, width) = if h.strong { (150, 190, 4.5) } else { (40, 60, 3.0) };
            let light =
                Stroke::new(style.edge_width * width, Color32::from_rgba_unmultiplied(245, 150, 205, corridor_alpha));
            let dark = Stroke::new(style.edge_width * width, Color32::from_rgba_unmultiplied(185, 25, 115, path_alpha));
            for &(a, b) in &h.corridors {
                if let Some((pa, pb)) = ends(a, b) {
                    painter.line_segment([screen(pa), screen(pb)], light);
                }
            }
            for w in h.path.windows(2) {
                if let Some((pa, pb)) = ends(w[0], w[1]) {
                    painter.line_segment([screen(pa), screen(pb)], dark);
                }
            }
        }

        for e in plan.edges.iter().filter(|_| graph) {
            let (Some(a), Some(b)) = (plan.end_pos(e, e.a), plan.end_pos(e, e.b)) else { continue };
            let (a, b) = (screen(a), screen(b));
            let sel = is_selected(Item::Edge(e.a, e.b)) || is_selected(Item::Edge(e.b, e.a));
            let touches_sel = selected_node.is_some_and(|id| e.touches(id));
            let color = if sel || touches_sel { style.accent } else { crate::passage::color(e.kind, style.edge) };
            crate::passage::draw(&painter, a, b, e.kind, color, style.edge_width * if sel { 1.5 } else { 1.0 });
            // Entrées sur le contour d'une salle : petit carré.
            for (id, end) in [(e.a, a), (e.b, b)] {
                if e.door(id).is_some() {
                    let sq = Rect::from_center_size(end, Vec2::splat(style.node_radius * 1.3));
                    painter.rect(sq, 1.0, color, Stroke::new(1.0, style.node_outline), egui::StrokeKind::Middle);
                }
            }
            if !e.name.is_empty() && self.show_labels {
                painter.text(
                    a + (b - a) / 2.0,
                    Align2::CENTER_BOTTOM,
                    &e.name,
                    style.small_font.clone(),
                    style.text_dim,
                );
            }
        }

        // Caps des sorties du nœud sélectionné, à mi-chemin du rayon d'affichage.
        if let Some(id) = selected_node.filter(|_| graph) {
            for e in plan.edges.iter().filter(|e| e.touches(id)) {
                let Some(other) = e.other(id) else { continue };
                let (Some(from), Some(to), Some(bearing)) =
                    (plan.end_pos(e, id), plan.end_pos(e, other), plan.edge_bearing(e, id))
                else {
                    continue;
                };
                let (origin, to) = (screen(from), screen(to));
                let dir = (to - origin).normalized();
                // Sur le passage lui-même, entre le nœud et le milieu : l'étiquette
                // ne gêne ni le nom du nœud ni celles des autres sorties.
                let dist = ((to - origin).length() * 0.5).min(style.node_radius * 7.0);
                let at = origin + dir * dist;
                let label = format!("{:.0}°", bearing);
                let galley = painter.layout_no_wrap(label, style.small_font.clone(), style.accent);
                let r = Align2::CENTER_CENTER.anchor_size(at, galley.size()).expand(3.0);
                painter.rect_filled(r, 4.0, style.label_bg);
                painter.galley(r.min + vec2(3.0, 3.0), galley, style.accent);
            }
        }

        for n in plan.nodes.iter().filter(|_| graph) {
            let p = screen(n.pos);
            let sel = node_selected(n.id);
            let hl = self.highlight == Some(n.id);
            let r = style.node_radius;
            painter.circle(
                p,
                r,
                if sel || hl { style.accent } else { style.node },
                Stroke::new(1.5, style.node_outline),
            );
            if hl {
                painter.circle_stroke(p, r * 1.8, Stroke::new(2.0, style.accent));
            }
            let show_name = !compact || n.area.is_some() || sel || hl;
            if !n.name.is_empty() && show_name && self.show_labels {
                // Salle : nom au milieu de la salle ; croisement : en haut à droite.
                let (at, align) = if let Some(area) = &n.area {
                    (screen(area.label_pos(n.pos)) + vec2(0.0, r + 2.0), Align2::CENTER_TOP)
                } else {
                    (p + vec2(r * 0.7, -r * 0.7), Align2::LEFT_BOTTOM)
                };
                if style.on_image {
                    let galley = painter.layout_no_wrap(n.name.clone(), style.font.clone(), style.text);
                    let bg = align.anchor_size(at, galley.size()).expand(2.0);
                    painter.rect_filled(bg, 3.0, style.label_bg);
                    painter.galley(bg.min + vec2(2.0, 2.0), galley, style.text);
                } else {
                    painter.text(at, align, &n.name, style.font.clone(), style.text);
                }
            }
        }

        let mut note_rects = Vec::with_capacity(plan.notes.len());
        for n in plan.notes.iter().filter(|_| self.show_notes) {
            let p = screen(n.pos);
            let sel = is_selected(Item::Note(n.id));
            let text = if n.text.is_empty() { "…" } else { n.text.as_str() };
            let galley = painter.layout(text.to_owned(), style.small_font.clone(), style.text, 220.0);
            let r = Rect::from_min_size(p + vec2(6.0, -galley.size().y / 2.0), galley.size()).expand(4.0);
            painter.rect_filled(r, 4.0, style.note_bg);
            if sel {
                painter.rect_stroke(r, 4.0, Stroke::new(2.0, style.accent), egui::StrokeKind::Outside);
            }
            painter.galley(r.min + vec2(4.0, 4.0), galley, style.text);
            // Petit losange qui marque le point exact de la note.
            let d = style.node_radius * 0.7;
            painter.add(Shape::convex_polygon(
                vec![p + vec2(0.0, -d), p + vec2(d, 0.0), p + vec2(0.0, d), p + vec2(-d, 0.0)],
                style.note_mark,
                Stroke::NONE,
            ));
            if !n.photos.is_empty() {
                // Petit appareil photo à droite de la note.
                let c = pos2(r.right() + style.node_radius * 1.4, r.center().y);
                let body = Rect::from_center_size(c, vec2(style.node_radius * 2.0, style.node_radius * 1.4));
                painter.rect_filled(body, 2.0, style.note_mark);
                painter.circle_filled(c, style.node_radius * 0.4, style.note_bg);
            }
            note_rects.push((n.id, r.union(Rect::from_center_size(p, Vec2::splat(2.0 * d)))));
        }

        // Pastille « note » : petit carré en bas à gauche du nœud.
        for id in self.badges.iter().filter(|_| self.show_notes && graph) {
            let Some(n) = plan.node(*id) else { continue };
            let p = screen(n.pos) + vec2(-style.node_radius * 1.6, style.node_radius * 1.2);
            let r = Rect::from_center_size(p, Vec2::splat(style.node_radius * 1.4));
            painter.rect(r, 2.0, style.note_mark, Stroke::new(1.0, style.node_outline), egui::StrokeKind::Middle);
        }

        // Épingle : une tête ronde au-dessus de la pointe.
        if let Some(pos) = self.pin {
            let tip = screen(pos);
            let r = style.node_radius * 1.3;
            let head = tip - vec2(0.0, r * 2.6);
            painter.line_segment([tip, head], Stroke::new(2.5, Color32::from_rgb(220, 60, 50)));
            painter.circle(head, r, Color32::from_rgb(220, 60, 50), Stroke::new(1.5, Color32::WHITE));
            painter.circle_filled(tip, 2.5, Color32::from_rgb(220, 60, 50));
        }

        // Repères (résultats de recherche) : pastille au-dessus à gauche du nœud.
        for (id, label) in self.marks {
            let Some(n) = plan.node(*id) else { continue };
            let p = screen(n.pos);
            let galley = painter.layout_no_wrap(label.clone(), style.font.clone(), Color32::WHITE);
            let size = galley.size() + vec2(10.0, 4.0);
            let at = p + vec2(-style.node_radius, -style.node_radius) - size;
            let badge = Rect::from_min_size(at, vec2(size.x.max(size.y), size.y));
            painter.rect_filled(badge, size.y / 2.0, Color32::from_rgb(200, 40, 140));
            painter.galley(badge.center() - galley.size() / 2.0, galley, Color32::WHITE);
            painter.circle_stroke(p, style.node_radius * 2.0, Stroke::new(2.5, Color32::from_rgb(200, 40, 140)));
        }

        let (rose_center, rose_radius) = compass_geometry(rect, &style);
        draw_compass(
            &painter,
            rose_center,
            rose_radius,
            &style,
            plan.north_deg + view.rotation_deg,
            self.device_heading,
            self.compass_active,
        );

        // --- Désignation ----------------------------------------------------
        let pointer = response.interact_pointer_pos().or_else(|| response.hover_pos());
        let on_compass = pointer.is_some_and(|p| p.distance(rose_center) <= rose_radius + style.hit_radius * 0.5);
        let compass_clicked = on_compass && response.clicked();
        let compass_long_pressed = on_compass && response.long_touched();
        let hovered = pointer.filter(|_| !on_compass).and_then(|p| {
            hit_test(plan, view, rect, p, style.hit_radius)
                .filter(|_| graph)
                .or_else(|| note_rects.iter().rev().find(|(_, r)| r.contains(p)).map(|(id, _)| Item::Note(*id)))
                .or_else(|| plan.room_at(view.to_plan(rect, p)).filter(|_| graph).map(Item::Node))
        });
        let pointer_plan = pointer.map(|p| view.to_plan(rect, p));

        PlanViewResponse { response, rect, hovered, pointer_plan, compass_clicked, compass_long_pressed, user_rotated }
    }
}

/// Facteur de taille des nœuds et des traits (0,25 à 1) selon la longueur
/// à l'écran des passages (médiane) : 1 quand ils font 60 points ou plus.
fn detail_scale(plan: &Plan, zoom: f32) -> f32 {
    let mut lens: Vec<f32> = plan
        .edges
        .iter()
        .filter_map(|e| {
            let (a, b) = (plan.end_pos(e, e.a)?, plan.end_pos(e, e.b)?);
            Some((b[0] - a[0]).hypot(b[1] - a[1]) * zoom)
        })
        .collect();
    if lens.is_empty() {
        return 1.0;
    }
    let mid = lens.len() / 2;
    let (_, median, _) = lens.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    (*median / 60.0).clamp(0.25, 1.0)
}

/// Nœud, sinon passage, situé à moins de `radius` points du point d'écran `p`.
/// Les notes ne sont pas testées ici (leur emprise dépend du texte affiché).
pub fn hit_test(plan: &Plan, view: &View, rect: Rect, p: Pos2, radius: f32) -> Option<Item> {
    let screen = |q: [f32; 2]| view.to_screen(rect, q);
    let node = plan
        .nodes
        .iter()
        .map(|n| (n.id, screen(n.pos).distance(p)))
        .filter(|(_, d)| *d <= radius)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((id, _)) = node {
        return Some(Item::Node(id));
    }
    plan.edges
        .iter()
        .filter_map(|e| {
            let a = screen(plan.end_pos(e, e.a)?);
            let b = screen(plan.end_pos(e, e.b)?);
            Some((Item::Edge(e.a, e.b), segment_distance(p, a, b)))
        })
        .filter(|(_, d)| *d <= radius * 0.6)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(item, _)| item)
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Dessine la surface d'une salle.
fn draw_area(
    painter: &egui::Painter,
    area: &Area,
    center: [f32; 2],
    zoom: f32,
    screen: &dyn Fn([f32; 2]) -> Pos2,
    fill: Color32,
    stroke: Stroke,
) {
    match area {
        Area::Circle { radius } => {
            painter.circle(screen(center), radius * zoom, fill, stroke);
        }
        Area::Polygon { points } => {
            let pts: Vec<Pos2> = points.iter().map(|p| screen(*p)).collect();
            // Remplissage par triangles : egui ne remplit bien que les
            // polygones convexes.
            let mut mesh = egui::Mesh::default();
            for p in &pts {
                mesh.colored_vertex(*p, fill);
            }
            for [a, b, c] in carto_core::geom::triangulate(points) {
                mesh.add_triangle(a as u32, b as u32, c as u32);
            }
            painter.add(Shape::mesh(mesh));
            painter.add(Shape::closed_line(pts, stroke));
        }
    }
}

/// Position et rayon de la rose des vents (coin haut droit).
fn compass_geometry(rect: Rect, style: &Style) -> (Pos2, f32) {
    let r = if style.touch { 30.0 } else { 22.0 };
    (pos2(rect.right() - r - 20.0, rect.top() + r + 24.0), r)
}

/// Direction d'écran (vecteur unitaire) d'un angle compté dans le sens
/// horaire depuis le haut de l'écran.
fn screen_dir(deg: f32) -> Vec2 {
    let a = deg.to_radians();
    vec2(a.sin(), -a.cos())
}

/// Rose des vents. L'aiguille rouge montre le nord magnétique : le vrai si
/// l'appareil a une boussole (`device_heading`), sinon celui du plan. Avec
/// une boussole, un repère sur le bord montre en plus le nord du plan : quand
/// les deux coïncident, le plan est orienté comme la réalité. Le cap de
/// l'appareil est écrit sous la rose.
fn draw_compass(
    painter: &egui::Painter,
    c: Pos2,
    r: f32,
    style: &Style,
    plan_north_screen_deg: f32,
    device_heading: Option<f32>,
    active: bool,
) {
    let ring = if active { Stroke::new(3.0, style.accent) } else { Stroke::new(1.0, style.edge) };
    painter.circle(c, r, style.label_bg, ring);

    // Nord réel à l'écran : le haut de l'écran pointe vers `heading`, donc le
    // nord est à `-heading` du haut.
    let needle_deg = device_heading.map(|h| -h).unwrap_or(plan_north_screen_deg);
    let dir = screen_dir(needle_deg);
    let side = dir.rot90() * r * 0.26;
    let (tip, tail) = (c + dir * r * 0.78, c - dir * r * 0.78);
    painter.add(Shape::convex_polygon(vec![tip, c + side, c - side], Color32::from_rgb(220, 60, 50), Stroke::NONE));
    painter.add(Shape::convex_polygon(vec![tail, c - side, c + side], style.edge, Stroke::NONE));
    painter.text(c + dir * (r + 10.0), Align2::CENTER_CENTER, "N", style.small_font.clone(), style.text);

    if let Some(heading) = device_heading {
        // Repère du nord du plan : petit triangle sur le bord, pointant vers l'intérieur.
        let d = screen_dir(plan_north_screen_deg);
        let s = d.rot90() * r * 0.16;
        let outer = c + d * (r + 1.0);
        let inner = c + d * (r * 0.72);
        painter.add(Shape::convex_polygon(vec![inner, outer + s, outer - s], style.accent, Stroke::NONE));

        let label = format!("{:.0}°", carto_core::geom::normalize_deg(heading));
        painter.text(c + vec2(0.0, r + 6.0), Align2::CENTER_TOP, label, style.small_font.clone(), style.text);
    }
}

struct Style {
    touch: bool,
    on_image: bool,
    node_outline: Color32,
    room_fill: Color32,
    room_stroke: Color32,
    edge: Color32,
    node: Color32,
    accent: Color32,
    text: Color32,
    text_dim: Color32,
    label_bg: Color32,
    note_bg: Color32,
    note_mark: Color32,
    font: FontId,
    small_font: FontId,
    node_radius: f32,
    edge_width: f32,
    hit_radius: f32,
}

impl Style {
    /// `on_image` : le graphe est dessiné sur l'image de fond (souvent noir
    /// sur blanc), avec une couleur vive qui s'en détache.
    fn new(ui: &Ui, touch: bool, on_image: bool) -> Self {
        let v = ui.visuals();
        let dark = v.dark_mode;
        let vivid = Color32::from_rgb(232, 118, 0);
        let edge = match (on_image, dark) {
            (true, _) => vivid,
            (false, true) => Color32::from_gray(150),
            (false, false) => Color32::from_gray(110),
        };
        Style {
            touch,
            on_image,
            node_outline: if on_image { Color32::WHITE } else { v.extreme_bg_color },
            room_fill: if on_image { vivid.gamma_multiply(0.25) } else { edge.gamma_multiply(0.18) },
            room_stroke: edge,
            edge,
            node: match (on_image, dark) {
                (true, _) => vivid,
                (false, true) => Color32::from_gray(225),
                (false, false) => Color32::from_gray(40),
            },
            accent: v.selection.stroke.color,
            text: v.strong_text_color(),
            text_dim: v.weak_text_color(),
            label_bg: v.panel_fill.gamma_multiply(0.92),
            note_bg: if dark { Color32::from_rgb(70, 62, 30) } else { Color32::from_rgb(255, 244, 190) },
            note_mark: Color32::from_rgb(230, 170, 30),
            font: FontId::proportional(if touch { 16.0 } else { 14.0 }),
            small_font: FontId::proportional(if touch { 14.0 } else { 12.0 }),
            node_radius: if touch { 8.0 } else { 6.0 },
            edge_width: if touch { 4.0 } else { 3.0 },
            hit_radius: if touch { 28.0 } else { 10.0 },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_plan_round_trip() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(800.0, 600.0));
        let view = View { center: [5.0, -3.0], zoom: 2.5, rotation_deg: 33.0, ..Default::default() };
        let p = [123.0, -45.0];
        let back = view.to_plan(rect, view.to_screen(rect, p));
        assert!((back[0] - p[0]).abs() < 1e-3 && (back[1] - p[1]).abs() < 1e-3);
    }

    #[test]
    fn zoom_keeps_anchor() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let mut view = View { center: [0.0, 0.0], zoom: 1.0, rotation_deg: 15.0, ..Default::default() };
        let anchor = pos2(100.0, 450.0);
        let before = view.to_plan(rect, anchor);
        view.zoom_about(rect, anchor, 3.0);
        let after = view.to_plan(rect, anchor);
        assert!((before[0] - after[0]).abs() < 1e-3 && (before[1] - after[1]).abs() < 1e-3);
    }

    #[test]
    fn rotation_keeps_anchor() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let mut view = View { center: [3.0, 4.0], zoom: 1.5, rotation_deg: 10.0, ..Default::default() };
        let anchor = pos2(600.0, 150.0);
        let before = view.to_plan(rect, anchor);
        view.rotate_about(rect, anchor, 75.0);
        let after = view.to_plan(rect, anchor);
        assert!((before[0] - after[0]).abs() < 1e-3 && (before[1] - after[1]).abs() < 1e-3);
        assert!((view.rotation_deg - 85.0).abs() < 1e-3);
        view.rotate_about(rect, anchor, -85.0);
        assert!(!view.is_rotated());
    }

    #[test]
    fn rotation_snaps_to_eight_directions() {
        // Nord du plan à 20° : il s'aimante sur 0°, 45°, 90°... de l'écran.
        assert!((snap_rotation(-17.0, 20.0) - 340.0).abs() < 1e-3); // nord à 3° → 0°
        assert!((snap_rotation(30.0, 20.0) - 25.0).abs() < 1e-3); // nord à 50° → 45°
        assert!((snap_rotation(10.0, 20.0) - 10.0).abs() < 1e-3); // nord à 30° : libre
        assert!((snap_rotation(-110.0, 20.0) - 250.0).abs() < 1e-3); // nord à -90° → 270°
    }

    #[test]
    fn rotation_is_clockwise_on_screen() {
        // Tourner la vue de 90° : un point à droite du centre passe en dessous.
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let mut view = View { center: [0.0, 0.0], zoom: 1.0, ..Default::default() };
        view.rotation_deg = 90.0;
        let s = view.to_screen(rect, [100.0, 0.0]);
        assert!((s - (rect.center() + vec2(0.0, 100.0))).length() < 1e-3);
    }

    #[test]
    fn flight_eases_to_target() {
        let mut view = View { center: [0.0, 0.0], zoom: 1.0, ..Default::default() };
        view.fly_to([100.0, -50.0]);
        assert!(view.advance_flight(10.0)); // départ
        assert_eq!(view.center, [0.0, 0.0]);
        assert!(view.advance_flight(10.0 + FLIGHT_SECS / 2.0));
        assert!((view.center[0] - 50.0).abs() < 1e-3); // à mi-temps, à mi-chemin
        assert!(!view.advance_flight(10.0 + FLIGHT_SECS));
        assert_eq!(view.center, [100.0, -50.0]);
        // Un déplacement à la main interrompt l'animation.
        view.fly_to([0.0, 0.0]);
        view.pan(vec2(1.0, 0.0));
        assert!(!view.advance_flight(20.0));
    }

    #[test]
    fn long_flights_zoom_out_midway() {
        let mut view = View { center: [0.0, 0.0], zoom: 1.0, ..Default::default() };
        view.last_size = vec2(400.0, 300.0); // diagonale 500 → seuil 400
        view.fly_to([4000.0, 0.0]);
        view.advance_flight(0.0);
        view.advance_flight(FLIGHT_SECS / 2.0);
        assert!((view.zoom - 0.25).abs() < 1e-3, "{}", view.zoom); // dézoom à mi-parcours (plafonné à ×4)
        view.advance_flight(FLIGHT_SECS);
        assert_eq!(view.zoom, 1.0);
        assert_eq!(view.center, [4000.0, 0.0]);
    }

    #[test]
    fn rotation_back_to_north_is_smooth_unless_disabled() {
        let mut view = View { rotation_deg: 350.0, ..Default::default() };
        view.rotate_to(0.0);
        view.advance_flight(0.0);
        view.advance_flight(FLIGHT_SECS / 2.0);
        assert!((view.rotation_deg - 355.0).abs() < 1e-3, "{}", view.rotation_deg); // plus court chemin
        view.advance_flight(FLIGHT_SECS);
        assert!(view.rotation_deg.abs() < 1e-3 || (view.rotation_deg - 360.0).abs() < 1e-3);
        // Animations coupées : tout est immédiat.
        view.animate = false;
        view.rotate_to(90.0);
        assert_eq!(view.rotation_deg, 90.0);
        view.fly_to([5.0, 5.0]);
        assert_eq!(view.center, [5.0, 5.0]);
        assert!(!view.advance_flight(1.0));
    }

    #[test]
    fn nodes_shrink_when_passages_are_short() {
        let plan = Plan::sample(); // passages de 250 à 350 unités
        assert_eq!(detail_scale(&plan, 1.0), 1.0);
        assert!(detail_scale(&plan, 0.05) < 0.5);
        assert_eq!(detail_scale(&plan, 0.001), 0.25);
    }

    #[test]
    fn pan_moves_content_with_pointer() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let mut view = View { center: [0.0, 0.0], zoom: 2.0, rotation_deg: 40.0, ..Default::default() };
        let p = [10.0, 20.0];
        let s0 = view.to_screen(rect, p);
        view.pan(vec2(30.0, -12.0));
        let s1 = view.to_screen(rect, p);
        assert!(((s1 - s0) - vec2(30.0, -12.0)).length() < 1e-3);
    }
}
