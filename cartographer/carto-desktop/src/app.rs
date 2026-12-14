//! Éditeur de plan : nœuds, passages, notes, orientation du nord ; envoi au
//! téléphone.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Instant, SystemTime};

use carto_core::{Area, Background, EdgeKind, NodeId, Plan};
use carto_ui::plan_view::hit_test;
use carto_ui::{Item, LayerStatus, MapLayer, PlanView, View, i18n, tr, trf};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, PointerButton};

use crate::dialog::Dialog;
use crate::phone::{self, Target};

/// Fenêtre « Envoyer au téléphone » : les téléphones trouvés.
struct Picker {
    phones: Vec<Target>,
    /// Recherche en cours.
    searching: Option<Receiver<Vec<Target>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Node,
    Passage,
    Note,
}

impl Tool {
    fn label(self) -> &'static str {
        match self {
            Tool::Select => tr!("Select", "Sélection"),
            Tool::Node => tr!("Node", "Nœud"),
            Tool::Passage => tr!("Passage", "Passage"),
            Tool::Note => tr!("Note", "Note"),
        }
    }

    fn key(self) -> Key {
        match self {
            Tool::Select => Key::S,
            Tool::Node => Key::N,
            Tool::Passage => Key::P,
            Tool::Note => Key::T,
        }
    }

    fn help(self) -> &'static str {
        match self {
            Tool::Select => tr!(
                "Click: select (Ctrl: add) · Shift+drag: box · double click a passage: the whole path · drag: move.",
                "Clic : sélectionner (Ctrl : ajouter) · Maj+glisser : rectangle · double-clic sur un passage : tout le chemin · glisser : déplacer."
            ),
            Tool::Node => tr!(
                "Click to add a node (on a passage: splits it).",
                "Clic : ajouter un nœud (sur un passage : le coupe en deux)."
            ),
            Tool::Passage => tr!(
                "Click one after another: nodes, empty space, a passage (joins it), a room wall (entrance). Esc or right click to stop.",
                "Cliquez l'un après l'autre : nœuds, vide, un passage (pour le rejoindre), le mur d'une salle (entrée). Échap ou clic droit : arrêter."
            ),
            Tool::Note => tr!("Click to place a note.", "Clic : placer une note."),
        }
    }
}

const ALL_TOOLS: [Tool; 4] = [Tool::Select, Tool::Node, Tool::Passage, Tool::Note];
const UNDO_LIMIT: usize = 200;
/// Distance (points d'écran) pour attraper une poignée.
const HANDLE_RADIUS: f32 = 8.0;
const IMAGE_EXTENSIONS: [&str; 3] = ["png", "jpg", "jpeg"];

/// Découpage en tuiles en cours (dans un fil à part).
struct Tiling {
    image: PathBuf,
    /// Avancement (0 à 1), en bits de `f32`.
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<carto_tiles::writer::Summary, String>>,
    started: Instant,
}

/// Bouton ⚙ des réglages, avec son menu. L'engrenage est dessiné : les
/// polices embarquées d'egui n'ont pas ce symbole.
fn settings_button(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(egui::vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, add_contents);
    let color = ui.style().interact(&response).fg_stroke.color;
    paint_gear(ui.painter(), response.rect.center(), h * 0.36, color);
    response.on_hover_text(tr!("Settings", "Réglages"));
}

/// Engrenage à huit dents de rayon `r`.
fn paint_gear(painter: &egui::Painter, center: egui::Pos2, r: f32, color: egui::Color32) {
    const TEETH: usize = 8;
    let step = std::f32::consts::TAU / TEETH as f32;
    let points = (0..TEETH)
        .flat_map(|i| {
            [(0.0, 0.72), (0.18, 1.0), (0.5, 1.0), (0.68, 0.72)].map(|(frac, radius)| {
                let a = (i as f32 + frac) * step;
                center + egui::vec2(a.cos(), a.sin()) * r * radius
            })
        })
        .collect();
    let stroke = egui::Stroke::new(r * 0.2, color);
    painter.add(egui::Shape::closed_line(points, stroke));
    painter.circle_stroke(center, r * 0.3, stroke);
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Ce que l'on déplace en glissant.
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Item(Item),
    /// Poignée du rayon d'une salle ronde.
    Radius(NodeId),
    /// Sommet du contour d'une salle.
    Vertex(NodeId, usize),
    /// Extrémité du passage `a`–`b` côté `node`, à poser sur un point du
    /// contour de la salle pour en faire l'entrée.
    EdgeEnd {
        a: NodeId,
        b: NodeId,
        node: NodeId,
    },
    /// Toute la sélection (nœuds et notes) à la fois.
    Group,
}

pub struct App {
    plan: Plan,
    path: Option<PathBuf>,
    view: View,
    tool: Tool,
    /// Éléments sélectionnés, le dernier cliqué en dernier.
    selection: Vec<Item>,
    /// Rectangle de sélection en cours (Maj + glisser) : coin de départ.
    rubber_band: Option<egui::Pos2>,
    /// Position (plan) du pointeur au dernier pas d'un déplacement groupé.
    group_drag_last: [f32; 2],
    /// Dernier nœud du tracé en cours (outil Passage).
    chain_from: Option<NodeId>,
    /// Entrée (point du contour) du dernier nœud du tracé, s'il en a une.
    chain_door: Option<usize>,
    /// Type des passages tracés avec l'outil Passage.
    passage_kind: EdgeKind,
    /// Position du pointeur pendant le glisser d'une extrémité de passage.
    edge_end_drag: Option<egui::Pos2>,
    /// Ce qui est déplacé par glisser, et si la vue est en cours de déplacement.
    dragging: Option<Drag>,
    panning: bool,
    /// Contour de salle en cours de tracé : le nœud et les points posés.
    outline: Option<(NodeId, Vec<[f32; 2]>)>,
    map: MapLayer,
    show_background: bool,
    tiling: Option<Tiling>,
    /// Image dont on a vérifié que les tuiles sont à jour.
    tiles_checked: Option<PathBuf>,
    /// Envoyer l'image de fond avec le plan.
    send_image: bool,
    /// Position du pointeur sur le plan, pour la barre d'état.
    cursor_plan: Option<[f32; 2]>,
    /// Dernier état stable du plan (après la fin d'une interaction) :
    /// sert de point d'annulation.
    committed: Plan,
    /// État enregistré sur disque, pour savoir s'il reste des modifications.
    saved: Plan,
    undo: Vec<Plan>,
    redo: Vec<Plan>,
    status: String,
    sending: Option<Receiver<Result<String, String>>>,
    /// Part envoyée au téléphone (bits d'un `f32`, de 0 à 1 ; négatif : en
    /// attente de l'accord du téléphone).
    send_progress: Arc<AtomicU32>,
    /// Choix du téléphone auquel envoyer le plan.
    picker: Option<Picker>,
    lang_file: Option<PathBuf>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>, lang_file: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let plan = Plan::new(tr!("New plan", "Nouveau plan"));
        let mut app = App {
            committed: plan.clone(),
            saved: plan.clone(),
            plan,
            path: None,
            view: View::default(),
            tool: Tool::Select,
            selection: vec![],
            rubber_band: None,
            group_drag_last: [0.0, 0.0],
            chain_from: None,
            chain_door: None,
            passage_kind: EdgeKind::Gallery,
            edge_end_drag: None,
            dragging: None,
            panning: false,
            outline: None,
            map: MapLayer::new(4, 256),
            show_background: true,
            tiling: None,
            tiles_checked: None,
            send_image: true,
            cursor_plan: None,
            undo: vec![],
            redo: vec![],
            status: String::new(),
            sending: None,
            send_progress: Arc::new(AtomicU32::new(0)),
            picker: None,
            lang_file,
        };
        if let Some(path) = initial {
            app.open_path(&path);
        }
        // Aide au développement : vue imposée au démarrage, « x,y,zoom ».
        if let Some([x, y, zoom]) = std::env::var("CARTOGRAPHER_VIEW").ok().and_then(|v| {
            let n: Vec<f32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            <[f32; 3]>::try_from(n).ok()
        }) {
            app.view.look_at([x, y], zoom);
        }
        app
    }

    // --- Historique ---------------------------------------------------------
    //
    // Pas de points d'annulation à poser à la main : dès qu'aucune interaction
    // n'est en cours (souris relâchée, pas de saisie), un plan différent du
    // dernier état stable devient le nouvel état stable, et l'ancien part dans
    // la pile d'annulation. Un glisser ou une saisie = une seule annulation.

    fn settle(&mut self, ctx: &egui::Context) {
        let busy = ctx.egui_wants_keyboard_input() || ctx.input(|i| i.pointer.any_down());
        if !busy && self.plan != self.committed {
            let prev = std::mem::replace(&mut self.committed, self.plan.clone());
            self.undo.push(prev);
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    fn undo(&mut self) {
        if self.plan != self.committed {
            self.plan = self.committed.clone();
        } else if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.committed, prev.clone()));
            self.plan = prev;
        }
        self.after_history_change();
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.committed, next.clone()));
            self.plan = next;
            self.after_history_change();
        }
    }

    fn after_history_change(&mut self) {
        self.chain_from = None;
        self.chain_door = None;
        self.outline = None;
        let exists: Vec<bool> = self.selection.iter().map(|i| self.item_exists(Some(*i))).collect();
        let mut keep = exists.into_iter();
        self.selection.retain(|_| keep.next().unwrap_or(false));
    }

    fn dirty(&self) -> bool {
        self.plan != self.saved
    }

    fn item_exists(&self, item: Option<Item>) -> bool {
        match item {
            None => true,
            Some(Item::Node(id)) => self.plan.node(id).is_some(),
            Some(Item::Edge(a, b)) => self.plan.has_edge(a, b),
            Some(Item::Note(id)) => self.plan.note(id).is_some(),
        }
    }

    // --- Fichiers -----------------------------------------------------------

    fn replace_plan(&mut self, plan: Plan, path: Option<PathBuf>) {
        self.committed = plan.clone();
        self.saved = plan.clone();
        self.plan = plan;
        self.path = path;
        self.undo.clear();
        self.redo.clear();
        self.selection.clear();
        self.chain_from = None;
        self.chain_door = None;
        self.outline = None;
        self.view.needs_fit = true;
    }

    fn open_path(&mut self, path: &Path) {
        match Plan::load(path) {
            Ok(plan) => {
                self.status = trf!("Opened {}", "Ouvert : {}", path.display());
                self.replace_plan(plan, Some(path.to_owned()));
            }
            Err(e) => self.status = trf!("Cannot open {}: {e}", "Impossible d'ouvrir {} : {e}", path.display()),
        }
    }

    fn file_dialog(&self) -> rfd::FileDialog {
        let mut d = rfd::FileDialog::new().add_filter("Cartographer", &[carto_core::plan::EXTENSION]);
        if let Some(dir) = self.path.as_deref().and_then(Path::parent) {
            d = d.set_directory(dir);
        }
        d
    }

    fn open_dialog(&mut self) {
        if let Some(path) = self.file_dialog().pick_file() {
            self.open_path(&path);
        }
    }

    fn save(&mut self, choose: bool) {
        let path = match (&self.path, choose) {
            (Some(p), false) => p.clone(),
            _ => {
                let name = phone::file_name_for(&self.plan.name);
                let Some(p) = self.file_dialog().set_file_name(name).save_file() else { return };
                p
            }
        };
        self.rebase_background(&path);
        match self.plan.save(&path) {
            Ok(()) => {
                self.status = trf!("Saved {}", "Enregistré : {}", path.display());
                self.path = Some(path);
                self.saved = self.plan.clone();
            }
            Err(e) => self.status = trf!("Cannot save: {e}", "Impossible d'enregistrer : {e}"),
        }
    }

    /// Chemin de l'image de fond sur disque.
    fn background_path(&self) -> Option<PathBuf> {
        self.plan.background.as_ref().map(|bg| bg.resolve(self.path.as_deref()))
    }

    /// Choisit l'image de fond du plan.
    fn choose_background(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter(tr!("Images", "Images"), &IMAGE_EXTENSIONS);
        if let Some(dir) = self.path.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        let Some(file) = dialog.pick_file() else { return };
        match carto_ui::background::image_size(&file) {
            Ok(size) => {
                let empty = self.plan.nodes.is_empty() && self.plan.notes.is_empty();
                let (offset, scale) =
                    self.plan.background.as_ref().map(|b| (b.offset, b.scale)).unwrap_or(([0.0, 0.0], 1.0));
                self.plan.background = Some(Background { file: file.display().to_string(), size, offset, scale });
                if let Some(path) = self.path.clone() {
                    self.rebase_background(&path);
                }
                self.show_background = true;
                if empty {
                    self.view.needs_fit = true;
                }
                self.status = trf!("Background: {}×{} px", "Image de fond : {}×{} px", size[0], size[1]);
            }
            Err(e) => self.status = e,
        }
    }

    /// Avant d'enregistrer le plan sous `plan_path` : l'image de fond est
    /// référencée par son seul nom si elle est dans le même dossier, sinon
    /// par son chemin absolu.
    fn rebase_background(&mut self, plan_path: &Path) {
        let Some(abs) = self.background_path() else { return };
        let abs = std::path::absolute(&abs).unwrap_or(abs);
        let target_dir = std::path::absolute(plan_path).ok().and_then(|p| p.parent().map(Path::to_owned));
        let file = match (abs.parent(), abs.file_name()) {
            (Some(dir), Some(name)) if Some(dir) == target_dir.as_deref() => name.to_string_lossy().into_owned(),
            _ => abs.display().to_string(),
        };
        if let Some(bg) = &mut self.plan.background {
            bg.file = file;
        }
    }

    // --- Tuiles ---------------------------------------------------------------

    /// Lance le découpage de l'image de fond si ses tuiles manquent ou sont
    /// plus anciennes qu'elle. Vérifié une fois par image.
    fn ensure_tiles(&mut self, ctx: &egui::Context) {
        let Some(image) = self.background_path() else { return };
        if self.tiling.is_some() || self.tiles_checked.as_deref() == Some(&image) {
            return;
        }
        self.tiles_checked = Some(image.clone());
        let Some(image_time) = modified(&image) else { return };
        let tiles = carto_tiles::tiles_path_for(&image);
        if modified(&tiles).is_some_and(|t| t >= image_time) {
            return;
        }
        self.start_tiling(ctx, image);
    }

    fn start_tiling(&mut self, ctx: &egui::Context, image: PathBuf) {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        {
            let (image, progress, cancel, ctx) = (image.clone(), progress.clone(), cancel.clone(), ctx.clone());
            std::thread::spawn(move || {
                let dst = carto_tiles::tiles_path_for(&image);
                let report = |p: f32| {
                    progress.store(p.to_bits(), Ordering::Relaxed);
                    ctx.request_repaint();
                };
                let result =
                    carto_tiles::writer::build(&image, &dst, carto_tiles::writer::DEFAULT_TILE_SIZE, &report, &cancel);
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        self.tiling = Some(Tiling { image, progress, cancel, rx, started: Instant::now() });
    }

    fn poll_tiling(&mut self) {
        let Some(t) = &self.tiling else { return };
        let Ok(result) = t.rx.try_recv() else { return };
        let secs = t.started.elapsed().as_secs_f32();
        self.status = match result {
            Ok(s) => trf!(
                "Tiles ready: {} levels, {} tiles, {:.0} MB, in {:.1} s.",
                "Tuiles prêtes : {} niveaux, {} tuiles, {:.0} Mo, en {:.1} s.",
                s.levels,
                s.tiles,
                s.bytes as f64 / 1e6,
                secs
            ),
            Err(e) => trf!("Tiling failed: {e}", "Échec du découpage : {e}"),
        };
        self.tiling = None;
        self.map.reload();
    }

    /// Ouvre le choix du téléphone et lance la recherche.
    fn send_to_phone(&mut self, ctx: &egui::Context) {
        if self.sending.is_some() {
            return;
        }
        if self.send_image && self.tiling.is_some() {
            self.status = tr!(
                "The map is still being tiled: wait for it to finish (or untick “with the map”).",
                "La carte est en cours de découpage : attendez la fin (ou décochez « avec la carte »)."
            )
            .to_owned();
            return;
        }
        let phones = self.picker.take().map(|p| p.phones).unwrap_or_default();
        self.picker = Some(Picker { phones, searching: Some(Self::search_phones(ctx)) });
    }

    fn search_phones(ctx: &egui::Context) -> Receiver<Vec<Target>> {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(phone::find_phones());
            ctx.request_repaint();
        });
        rx
    }

    /// Fenêtre du choix du téléphone.
    fn picker_window(&mut self, ctx: &egui::Context) {
        let Some(picker) = &mut self.picker else { return };
        if let Some(rx) = &picker.searching
            && let Ok(phones) = rx.try_recv()
        {
            picker.phones = phones;
            picker.searching = None;
        }
        let mut open = true;
        let mut chosen = None;
        let mut search_again = false;
        let mut escape = false;
        Dialog::new(tr!("Send to phone", "Envoyer au téléphone"))
            .id(egui::Id::unique("send-to-phone"))
            .open(&mut open)
            .fit()
            .default_size([380.0, 240.0])
            .show(ctx, |ui| {
                // Échap dans cette fenêtre, qui a le clavier.
                escape |= ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                ui.set_min_width(340.0);
                for target in &picker.phones {
                    let text = egui::RichText::new(format!("📱 {}", target.name())).size(16.0);
                    let button = egui::Button::new(text).min_size(egui::vec2(ui.available_width(), 36.0));
                    if ui.add(button).on_hover_text(target.via()).clicked() {
                        chosen = Some(target.clone());
                    }
                }
                if picker.searching.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr!("Looking for phones…", "Recherche des téléphones…"));
                    });
                } else if picker.phones.is_empty() {
                    ui.label(tr!("No phone found.", "Aucun téléphone trouvé."));
                }
                ui.add_space(4.0);
                ui.weak(tr!(
                    "On the phone, open Cartographer and turn on Settings → “Visible on the network”, on the same \
                     Wi-Fi as this computer. The phone asks to accept the plan.",
                    "Sur le téléphone, ouvrez Cartographer et activez Réglages → « Visible sur le réseau », sur le \
                     même Wi-Fi que cet ordinateur. Le téléphone demande d'accepter le plan."
                ));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            picker.searching.is_none(),
                            egui::Button::new(tr!("Search again", "Rechercher à nouveau")),
                        )
                        .clicked()
                    {
                        search_again = true;
                    }
                });
            });
        if search_again {
            picker.searching = Some(Self::search_phones(ctx));
        }
        if escape || !open {
            self.picker = None;
        }
        if let Some(target) = chosen {
            self.picker = None;
            self.start_sending(ctx, target);
        }
    }

    fn start_sending(&mut self, ctx: &egui::Context, target: Target) {
        let file_name = match self.path.as_deref().and_then(Path::file_name) {
            Some(n) => n.to_string_lossy().into_owned(),
            None => phone::file_name_for(&self.plan.name),
        };
        let image = self.background_path().filter(|_| self.send_image);
        let (json, image) = phone::prepare(&self.plan, image);
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let progress = self.send_progress.clone();
        progress.store(0f32.to_bits(), Ordering::Relaxed);
        self.status = trf!("Connecting to “{}”…", "Connexion à « {} »…", target.name());
        std::thread::spawn(move || {
            let report = |p: phone::Progress| {
                let p = match p {
                    phone::Progress::Waiting => -1.0,
                    phone::Progress::Sent(p) => p,
                };
                let before = f32::from_bits(progress.swap(p.to_bits(), Ordering::Relaxed));
                if (before * 100.0) as i32 != (p * 100.0) as i32 {
                    ctx.request_repaint();
                }
            };
            let _ = tx.send(phone::send(&target, json, file_name, image, &report));
            ctx.request_repaint();
        });
        self.sending = Some(rx);
    }

    fn poll_sending(&mut self) {
        let Some(rx) = &self.sending else { return };
        let part = f32::from_bits(self.send_progress.load(Ordering::Relaxed));
        if part < 0.0 {
            self.status = tr!("Waiting for the phone to accept…", "En attente de l'accord du téléphone…").to_owned();
        } else if part > 0.0 {
            self.status = trf!("Sending to the phone… {:.0} %", "Envoi au téléphone… {:.0} %", part * 100.0);
        }
        if let Ok(result) = rx.try_recv() {
            self.sending = None;
            self.status = match result {
                Ok(remote) => trf!("Sent: {remote}", "Envoyé : {remote}"),
                Err(e) => trf!("Sending failed: {e}", "Échec de l'envoi : {e}"),
            };
        }
    }

    // --- Modifications ------------------------------------------------------

    fn delete_selected(&mut self) {
        for item in std::mem::take(&mut self.selection) {
            match item {
                Item::Node(id) => {
                    self.plan.remove_node(id);
                    if self.chain_from == Some(id) {
                        self.chain_from = None;
                    }
                }
                Item::Edge(a, b) => self.plan.remove_edge(a, b),
                Item::Note(id) => self.plan.remove_note(id),
            }
        }
    }

    /// L'élément sélectionné s'il est seul.
    fn single(&self) -> Option<Item> {
        match self.selection.as_slice() {
            [item] => Some(*item),
            _ => None,
        }
    }

    /// Remplace la sélection (par rien ou un seul élément).
    fn select(&mut self, item: Option<Item>) {
        self.selection.clear();
        self.selection.extend(item);
    }

    /// L'élément est-il sélectionné ? (Un passage, dans un sens ou l'autre.)
    fn is_selected(&self, item: Item) -> bool {
        self.selection.iter().any(|x| match (x, item) {
            (Item::Edge(a, b), Item::Edge(c, d)) => (*a == c && *b == d) || (*a == d && *b == c),
            _ => *x == item,
        })
    }

    /// Ajoute ou retire un élément de la sélection (Ctrl+clic).
    fn toggle(&mut self, item: Item) {
        let same = |x: &Item| match (x, item) {
            (Item::Edge(a, b), Item::Edge(c, d)) => (*a == c && *b == d) || (*a == d && *b == c),
            _ => *x == item,
        };
        if let Some(i) = self.selection.iter().position(same) {
            self.selection.remove(i);
        } else {
            self.selection.push(item);
        }
    }

    /// Tout le chemin auquel appartient le passage `a`–`b` : on le prolonge
    /// des deux côtés tant que les nœuds traversés ne sont que de simples
    /// points de passage (exactement deux passages, pas une salle).
    fn path_through(&self, a: NodeId, b: NodeId) -> Vec<Item> {
        let mut items = vec![Item::Edge(a, b)];
        let has = |items: &[Item], x: NodeId, y: NodeId| {
            items.iter().any(|i| matches!(i, Item::Edge(p, q) if (*p == x && *q == y) || (*p == y && *q == x)))
        };
        for (mut prev, mut at) in [(a, b), (b, a)] {
            while let Some(node) = self.plan.node(at) {
                let others: Vec<NodeId> = self.plan.edges.iter().filter_map(|e| e.other(at)).collect();
                if node.area.is_some() || others.len() != 2 {
                    break;
                }
                let next = if others[0] == prev { others[1] } else { others[0] };
                if has(&items, at, next) {
                    break; // boucle
                }
                items.push(Item::Edge(at, next));
                (prev, at) = (at, next);
            }
        }
        items
    }

    /// Éléments dont la position d'écran est dans `area` (passages : les
    /// deux extrémités).
    fn items_in(&self, rect: egui::Rect, area: egui::Rect) -> Vec<Item> {
        let inside = |p: [f32; 2]| area.contains(self.view.to_screen(rect, p));
        let nodes = self.plan.nodes.iter().filter(|n| inside(n.pos)).map(|n| Item::Node(n.id));
        let notes = self.plan.notes.iter().filter(|n| inside(n.pos)).map(|n| Item::Note(n.id));
        let edges = self
            .plan
            .edges
            .iter()
            .filter(|e| self.plan.end_pos(e, e.a).is_some_and(inside) && self.plan.end_pos(e, e.b).is_some_and(inside))
            .map(|e| Item::Edge(e.a, e.b));
        nodes.chain(edges).chain(notes).collect()
    }

    /// Déplace tous les nœuds et notes sélectionnés de `d` (unités de plan).
    /// Les nœuds sélectionnés et ceux des passages sélectionnés suivent.
    fn move_selection(&mut self, d: [f32; 2]) {
        let mut nodes = std::collections::BTreeSet::new();
        for item in self.selection.clone() {
            match item {
                Item::Node(id) => {
                    nodes.insert(id);
                }
                Item::Edge(a, b) => {
                    nodes.extend([a, b]);
                }
                Item::Note(id) => {
                    if let Some(n) = self.plan.note_mut(id) {
                        n.pos = [n.pos[0] + d[0], n.pos[1] + d[1]];
                    }
                }
            }
        }
        for id in nodes {
            if let Some(p) = self.plan.node(id).map(|n| n.pos) {
                self.plan.move_node(id, [p[0] + d[0], p[1] + d[1]]);
            }
        }
    }

    fn drag_to(&mut self, drag: Drag, pos: [f32; 2]) {
        match drag {
            Drag::Item(item) => self.set_item_pos(item, pos),
            Drag::Radius(id) => {
                if let Some(n) = self.plan.node_mut(id)
                    && let Some(Area::Circle { radius }) = &mut n.area
                {
                    *radius = (pos[0] - n.pos[0]).hypot(pos[1] - n.pos[1]).max(1.0);
                }
            }
            Drag::Vertex(id, i) => {
                if let Some(n) = self.plan.node_mut(id)
                    && let Some(Area::Polygon { points }) = &mut n.area
                    && let Some(p) = points.get_mut(i)
                {
                    *p = pos;
                }
            }
            // Rien à modifier pendant le glisser : l'entrée est choisie au lâcher.
            Drag::EdgeEnd { .. } => {}
            Drag::Group => {
                let last = self.group_drag_last;
                self.move_selection([pos[0] - last[0], pos[1] - last[1]]);
                self.group_drag_last = pos;
            }
        }
    }

    /// Lâcher d'une extrémité de passage : sur un point du contour de la
    /// salle, il devient l'entrée ; ailleurs, le passage revient au centre.
    fn drop_edge_end(&mut self, a: NodeId, b: NodeId, node: NodeId, screen: egui::Pos2, rect: egui::Rect) {
        let mut door = self.vertex_at(rect, screen, HANDLE_RADIUS * 1.5).filter(|(n, _)| *n == node).map(|(_, i)| i);
        if door.is_none()
            && let Some((i, at)) = self.contour_segment_at(rect, screen, node)
        {
            self.plan.insert_vertex(node, i, at);
            door = Some(i);
        }
        self.plan.set_door(a, b, node, door);
        self.status = match door {
            Some(i) => trf!("Entrance on point {}.", "Entrée sur le point {}.", i + 1),
            None => tr!("Passage attached to the room's centre.", "Passage relié au centre de la salle.").to_owned(),
        };
    }

    /// Point de contour de salle (nœud, numéro) le plus proche du point
    /// d'écran `p`, à moins de `radius`.
    fn vertex_at(&self, rect: egui::Rect, p: egui::Pos2, radius: f32) -> Option<(NodeId, usize)> {
        self.plan
            .nodes
            .iter()
            .filter_map(|n| match &n.area {
                Some(Area::Polygon { points }) => Some((n.id, points)),
                _ => None,
            })
            .flat_map(|(id, points)| {
                points.iter().enumerate().map(move |(i, q)| (id, i, self.view.to_screen(rect, *q).distance(p)))
            })
            .filter(|(_, _, d)| *d <= radius)
            .min_by(|x, y| x.2.total_cmp(&y.2))
            .map(|(id, i, _)| (id, i))
    }

    /// Côté du contour de la salle `id` sous le point d'écran `p` : rang où
    /// insérer un point, et position (plan) de ce point.
    fn contour_segment_at(&self, rect: egui::Rect, p: egui::Pos2, id: NodeId) -> Option<(usize, [f32; 2])> {
        let Some(Area::Polygon { points }) = self.plan.node(id).and_then(|n| n.area.as_ref()) else { return None };
        let n = points.len();
        (0..n)
            .filter_map(|i| {
                let a = self.view.to_screen(rect, points[i]);
                let b = self.view.to_screen(rect, points[(i + 1) % n]);
                let ab = b - a;
                let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
                let q = a + ab * t;
                // Pas trop près d'un sommet : là, on attrape le sommet.
                let near_vertex = q.distance(a) < HANDLE_RADIUS || q.distance(b) < HANDLE_RADIUS;
                (!near_vertex).then(|| (i + 1, q.distance(p), q))
            })
            .filter(|(_, d, _)| *d <= 6.0)
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(i, _, q)| (i, self.view.to_plan(rect, q)))
    }

    /// Salle à contour sélectionnée avec l'outil Sélection.
    fn selected_polygon_room(&self) -> Option<NodeId> {
        match self.single() {
            Some(Item::Node(id)) if self.tool == Tool::Select && self.outline.is_none() => {
                matches!(self.plan.node(id)?.area, Some(Area::Polygon { .. })).then_some(id)
            }
            _ => None,
        }
    }

    /// Poignées de la salle du nœud sélectionné (outil Sélection) : position
    /// d'écran et ce qu'elles déplacent.
    fn handles(&self, rect: egui::Rect) -> Vec<(egui::Pos2, Drag)> {
        if self.tool != Tool::Select {
            return vec![];
        }
        // Passage sélectionné : ses extrémités côté salle à contour.
        if let Some(Item::Edge(a, b)) = self.single() {
            let Some(e) = self.plan.edge(a, b) else { return vec![] };
            return [e.a, e.b]
                .into_iter()
                .filter(|id| matches!(self.plan.node(*id).and_then(|n| n.area.as_ref()), Some(Area::Polygon { .. })))
                .filter_map(|node| {
                    let p = self.plan.end_pos(e, node)?;
                    Some((self.view.to_screen(rect, p), Drag::EdgeEnd { a: e.a, b: e.b, node }))
                })
                .collect();
        }
        let Some(Item::Node(id)) = self.single() else { return vec![] };
        let Some(n) = self.plan.node(id) else { return vec![] };
        match &n.area {
            Some(Area::Circle { radius }) => {
                vec![(self.view.to_screen(rect, [n.pos[0] + radius, n.pos[1]]), Drag::Radius(id))]
            }
            Some(Area::Polygon { points }) => {
                points.iter().enumerate().map(|(i, p)| (self.view.to_screen(rect, *p), Drag::Vertex(id, i))).collect()
            }
            None => vec![],
        }
    }

    /// Pose un point du contour en cours ; le referme si on clique sur le
    /// premier point.
    fn outline_click(&mut self, screen: egui::Pos2, pos: [f32; 2], rect: egui::Rect) {
        let Some((_, points)) = &mut self.outline else { return };
        let closes = points.len() >= 3
            && points.first().is_some_and(|p| self.view.to_screen(rect, *p).distance(screen) <= HANDLE_RADIUS);
        if closes {
            self.finish_outline();
        } else {
            points.push(pos);
        }
    }

    fn finish_outline(&mut self) {
        let Some((id, points)) = self.outline.take() else { return };
        if points.len() < 3 {
            self.status =
                tr!("A room outline needs at least 3 points.", "Un contour de salle demande au moins 3 points.")
                    .to_owned();
            return;
        }
        let center = carto_core::geom::polygon_centroid(&points);
        if let Some(n) = self.plan.node_mut(id) {
            n.area = Some(Area::Polygon { points });
            // Le nœud de la salle va en son milieu.
            if let Some(c) = center {
                n.pos = c;
            }
        }
        self.plan.clear_doors(id);
        self.select(Some(Item::Node(id)));
    }

    fn set_item_pos(&mut self, item: Item, pos: [f32; 2]) {
        match item {
            Item::Node(id) => self.plan.move_node(id, pos),
            Item::Note(id) => {
                if let Some(n) = self.plan.note_mut(id) {
                    n.pos = pos;
                }
            }
            Item::Edge(..) => {}
        }
    }

    fn click(&mut self, hovered: Option<Item>, pos: [f32; 2], screen: egui::Pos2, rect: egui::Rect, ctrl: bool) {
        // Clic sur le contour de la salle sélectionnée : nouveau point.
        if !ctrl
            && let Some(id) = self.selected_polygon_room()
            && let Some((index, at)) = self.contour_segment_at(rect, screen, id)
        {
            self.plan.insert_vertex(id, index, at);
            return;
        }
        match self.tool {
            Tool::Select => match (hovered, ctrl) {
                (Some(item), true) => self.toggle(item),
                (None, true) => {}
                (_, false) => self.select(hovered),
            },
            Tool::Node => match hovered {
                Some(Item::Node(_)) => self.select(hovered),
                // Sur un passage : il est coupé par le nouveau nœud.
                Some(Item::Edge(a, b)) => {
                    let at = self.point_on_edge(a, b, pos);
                    let n = self.plan.split_edge(a, b, at);
                    self.select(n.map(Item::Node));
                }
                _ => {
                    let n = self.plan.add_node(pos);
                    self.select(Some(Item::Node(n)));
                }
            },
            Tool::Passage => {
                let (target, door) = self.passage_target(hovered, pos, screen, rect);
                if let Some(from) = self.chain_from
                    && self.plan.add_edge_of_kind(from, target, self.passage_kind)
                {
                    self.plan.set_door(from, target, from, self.chain_door);
                    self.plan.set_door(from, target, target, door);
                }
                self.chain_from = Some(target);
                self.chain_door = door;
                self.select(Some(Item::Node(target)));
            }
            Tool::Note => match hovered {
                Some(Item::Note(_)) => self.select(hovered),
                _ => {
                    let n = self.plan.add_note(pos, tr!("Note", "Note"));
                    self.select(Some(Item::Note(n)));
                }
            },
        }
    }

    /// Où aboutit un clic de l'outil Passage : un point du contour d'une salle
    /// (entrée), un endroit du mur (nouveau point, entrée), un passage
    /// existant (coupé par un nouveau nœud : les chemins se rejoignent), un
    /// nœud, ou un nouveau nœud. Renvoie le nœud et l'entrée éventuelle.
    fn passage_target(
        &mut self,
        hovered: Option<Item>,
        pos: [f32; 2],
        screen: egui::Pos2,
        rect: egui::Rect,
    ) -> (NodeId, Option<usize>) {
        let on_center = matches!(hovered, Some(Item::Node(id))
            if self.plan.node(id).is_some_and(|n| self.view.to_screen(rect, n.pos).distance(screen) <= HANDLE_RADIUS * 1.5));
        if !on_center {
            if let Some((id, i)) = self.vertex_at(rect, screen, HANDLE_RADIUS) {
                return (id, Some(i));
            }
            if let Some((id, i, at)) = self.wall_at(rect, screen) {
                self.plan.insert_vertex(id, i, at);
                return (id, Some(i));
            }
        }
        match hovered {
            Some(Item::Node(id)) => (id, None),
            Some(Item::Edge(a, b)) => {
                let at = self.point_on_edge(a, b, pos);
                match self.plan.split_edge(a, b, at) {
                    Some(n) => (n, None),
                    None => (self.plan.add_node(pos), None),
                }
            }
            _ => (self.plan.add_node(pos), None),
        }
    }

    /// Projection de `pos` sur le passage `a`–`b` (en coordonnées de plan).
    fn point_on_edge(&self, a: NodeId, b: NodeId, pos: [f32; 2]) -> [f32; 2] {
        let Some(e) = self.plan.edge(a, b) else { return pos };
        let (Some(p), Some(q)) = (self.plan.end_pos(e, e.a), self.plan.end_pos(e, e.b)) else { return pos };
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        let len2 = dx * dx + dy * dy;
        if len2 == 0.0 {
            return p;
        }
        let t = (((pos[0] - p[0]) * dx + (pos[1] - p[1]) * dy) / len2).clamp(0.0, 1.0);
        [p[0] + dx * t, p[1] + dy * t]
    }

    /// Endroit du mur d'une salle (n'importe laquelle) sous le point d'écran
    /// `p` : la salle, le rang où insérer un point et sa position.
    fn wall_at(&self, rect: egui::Rect, p: egui::Pos2) -> Option<(NodeId, usize, [f32; 2])> {
        self.plan
            .nodes
            .iter()
            .filter_map(|n| {
                let (i, at) = self.contour_segment_at(rect, p, n.id)?;
                let d = self.view.to_screen(rect, at).distance(p);
                Some((n.id, i, at, d))
            })
            .min_by(|x, y| x.3.total_cmp(&y.3))
            .map(|(id, i, at, _)| (id, i, at))
    }

    // --- Interface ----------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let cmd = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
        let cmd_shift = |k| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, k);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));

        if pressed(cmd(Key::S)) {
            self.save(false);
        }
        if pressed(cmd_shift(Key::S)) {
            self.save(true);
        }
        if pressed(cmd(Key::O)) {
            self.open_dialog();
        }
        if pressed(cmd(Key::E)) {
            self.send_to_phone(ctx);
        }
        if typing {
            return;
        }
        if pressed(cmd_shift(Key::Z)) || pressed(cmd(Key::Y)) {
            self.redo();
        }
        if pressed(cmd(Key::Z)) {
            self.undo();
        }
        let (del, esc, home) = ctx.input(|i| {
            (
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Home),
            )
        });
        if self.outline.is_some() {
            if ctx.input(|i| i.key_pressed(Key::Enter)) {
                self.finish_outline();
            }
            if esc {
                self.outline = None;
                self.status = tr!("Outline cancelled.", "Contour annulé.").to_owned();
            }
            return;
        }
        if del {
            self.delete_selected();
        }
        // Échap défait une chose à la fois : le tracé en cours, puis la
        // sélection, puis l'outil (retour à Sélection).
        if esc {
            if self.chain_from.is_some() {
                self.chain_from = None;
                self.chain_door = None;
            } else if !self.selection.is_empty() {
                self.selection.clear();
            } else if self.tool != Tool::Select {
                self.set_tool(Tool::Select);
            }
        }
        if home {
            self.view.needs_fit = true;
        }
        for t in ALL_TOOLS {
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(t.key())) {
                self.set_tool(t);
            }
        }
    }

    fn set_tool(&mut self, t: Tool) {
        self.tool = t;
        self.chain_from = None;
        self.chain_door = None;
        self.outline = None;
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!("New", "Nouveau")).clicked() {
                self.replace_plan(Plan::new(tr!("New plan", "Nouveau plan")), None);
            }
            if ui.button(tr!("Open…", "Ouvrir…")).on_hover_text("Ctrl+O").clicked() {
                self.open_dialog();
            }
            if ui.button(tr!("Save", "Enregistrer")).on_hover_text("Ctrl+S").clicked() {
                self.save(false);
            }
            if ui.button(tr!("Save as…", "Enregistrer sous…")).on_hover_text("Ctrl+Shift+S").clicked() {
                self.save(true);
            }
            // Plan d'exemple : pour le développement seulement.
            if cfg!(debug_assertions) && ui.button(tr!("Sample", "Exemple")).clicked() {
                self.replace_plan(Plan::sample(), None);
            }
            ui.separator();
            let sending = self.sending.is_some();
            let send = ui.add_enabled(!sending, egui::Button::new(tr!("📱 Send to phone", "📱 Envoyer au téléphone")));
            if send.on_hover_text("Ctrl+E").clicked() {
                self.send_to_phone(ui.ctx());
            }
            if self.plan.background.is_some() {
                // Taille de ce qui partira : les tuiles, ou la petite image.
                let size = self
                    .background_path()
                    .and_then(|p| phone::map_file_for(&p))
                    .and_then(|(f, _)| std::fs::metadata(f).ok())
                    .map(|m| m.len());
                let label = match size {
                    Some(b) => trf!("with the map ({:.1} MB)", "avec la carte ({:.1} Mo)", b as f64 / 1e6),
                    None => tr!("with the map", "avec la carte").to_owned(),
                };
                ui.checkbox(&mut self.send_image, label).on_hover_text(tr!(
                    "Without it, only the graph (much smaller) is sent.",
                    "Sans elle, seul le graphe (bien plus léger) est envoyé."
                ));
            }
            if sending {
                ui.spinner();
            }
            ui.separator();
            if ui
                .add_enabled(!self.undo.is_empty(), egui::Button::new(tr!("Undo", "Annuler")))
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(!self.redo.is_empty(), egui::Button::new(tr!("Redo", "Rétablir")))
                .on_hover_text("Ctrl+Shift+Z")
                .clicked()
            {
                self.redo();
            }
            if ui.button(tr!("Fit", "Recadrer")).on_hover_text(tr!("Home", "Origine")).clicked() {
                self.view.needs_fit = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                settings_button(ui, |ui| {
                    ui.label(egui::RichText::new(tr!("Language", "Langue")).strong());
                    let current = i18n::current();
                    for lang in i18n::Lang::ALL {
                        if ui.radio(lang == current, lang.native_name()).clicked() && lang != current {
                            i18n::choose(lang, self.lang_file.as_deref());
                        }
                    }
                });
            });
        });
    }

    fn tool_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for t in ALL_TOOLS {
                let key = format!("{:?}", t.key());
                if ui.selectable_label(self.tool == t, t.label()).on_hover_text(key).clicked() {
                    self.set_tool(t);
                }
            }
            ui.separator();
            if self.tool == Tool::Passage && self.outline.is_none() {
                ui.label(tr!("Type", "Type"));
                carto_ui::passage::picker(ui, "passage_kind", &mut self.passage_kind);
                ui.separator();
            }
            let room_help = self.selected_polygon_room().is_some();
            let edge_help = match self.single() {
                Some(Item::Edge(a, b)) if self.tool == Tool::Select => [a, b]
                    .iter()
                    .any(|id| matches!(self.plan.node(*id).and_then(|n| n.area.as_ref()), Some(Area::Polygon { .. }))),
                _ => false,
            };
            match &self.outline {
                None if room_help => ui.weak(tr!(
                    "Click the outline to add a point, right click a point to remove it, drag a point to move it.",
                    "Clic sur le contour : ajouter un point · clic droit sur un point : le retirer · glisser : le déplacer."
                )),
                None if edge_help => ui.weak(tr!(
                    "Drag the passage's end onto a point of the room outline to make it the entrance.",
                    "Glissez l'extrémité du passage sur un point du contour de la salle : ce sera l'entrée."
                )),
                Some((_, points)) => ui.label(
                    egui::RichText::new(trf!(
                        "Room outline: click the points ({} placed). Enter or click the first point to close, Esc to cancel.",
                        "Contour de la salle : cliquez les points ({} posés). Entrée ou clic sur le premier point pour fermer, Échap pour annuler.",
                        points.len()
                    ))
                    .color(ui.visuals().selection.stroke.color),
                ),
                None => ui.weak(self.tool.help()),
            };
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr!("Plan", "Plan"));
        egui::Grid::new("plan").num_columns(2).show(ui, |ui| {
            ui.label(tr!("Name", "Nom"));
            ui.text_edit_singleline(&mut self.plan.name);
            ui.end_row();

            ui.label(tr!("North", "Nord")).on_hover_text(tr!(
                "Direction of magnetic north on the plan, clockwise from the top.",
                "Direction du nord magnétique sur le plan, dans le sens horaire depuis le haut."
            ));
            ui.add(egui::DragValue::new(&mut self.plan.north_deg).range(0.0..=359.9).speed(0.5).suffix("°"));
            ui.end_row();
        });
        self.background_section(ui);
        ui.weak(trf!(
            "{} nodes · {} passages · {} notes",
            "{} nœuds · {} passages · {} notes",
            self.plan.nodes.len(),
            self.plan.edges.len(),
            self.plan.notes.len()
        ));
        ui.separator();

        match self.single() {
            None if self.selection.is_empty() => {
                ui.weak(tr!("Nothing selected.", "Aucune sélection."));
            }
            None => self.multi_panel(ui),
            Some(Item::Node(id)) => self.node_panel(ui, id),
            Some(Item::Edge(a, b)) => self.edge_panel(ui, a, b),
            Some(Item::Note(id)) => {
                ui.heading(tr!("Note", "Note"));
                if let Some(n) = self.plan.note_mut(id) {
                    ui.add(egui::TextEdit::multiline(&mut n.text).desired_rows(4));
                }
            }
        }
        if !self.selection.is_empty() {
            ui.add_space(8.0);
            if ui.button(tr!("🗑 Delete", "🗑 Supprimer")).on_hover_text(tr!("Del", "Suppr")).clicked() {
                self.delete_selected();
            }
        }
    }

    /// Panneau d'une sélection de plusieurs éléments.
    fn multi_panel(&mut self, ui: &mut egui::Ui) {
        let count = |f: fn(&Item) -> bool| self.selection.iter().filter(|i| f(i)).count();
        let (nodes, edges, notes) = (
            count(|i| matches!(i, Item::Node(_))),
            count(|i| matches!(i, Item::Edge(..))),
            count(|i| matches!(i, Item::Note(_))),
        );
        ui.heading(trf!("{} items", "{} éléments", self.selection.len()));
        ui.weak(trf!(
            "{nodes} nodes · {edges} passages · {notes} notes",
            "{nodes} nœuds · {edges} passages · {notes} notes"
        ));
        if edges > 0 {
            // Type commun des passages sélectionnés (le premier s'ils diffèrent).
            let kinds: Vec<EdgeKind> = self
                .selection
                .iter()
                .filter_map(|i| match i {
                    Item::Edge(a, b) => self.plan.edge(*a, *b).map(|e| e.kind),
                    _ => None,
                })
                .collect();
            let mixed = kinds.windows(2).any(|w| w[0] != w[1]);
            let mut kind = kinds.first().copied().unwrap_or_default();
            ui.add_space(6.0);
            ui.label(egui::RichText::new(trf!("Type of the {edges} passages", "Type des {edges} passages")).strong());
            if mixed {
                ui.weak(tr!("(currently mixed)", "(actuellement différents)"));
            }
            let changed = carto_ui::passage::picker(ui, "multi_kind", &mut kind);
            let apply = mixed && ui.small_button(tr!("Apply to all", "Appliquer à tous")).clicked();
            if changed || apply {
                for item in self.selection.clone() {
                    if let Item::Edge(a, b) = item
                        && let Some(e) = self.plan.edge_mut(a, b)
                    {
                        e.kind = kind;
                    }
                }
            }
        }
        ui.add_space(6.0);
        ui.weak(tr!("Drag one of them to move them all.", "Glissez l'un d'eux pour tout déplacer."));
        if ui.button(tr!("Deselect all", "Tout désélectionner")).clicked() {
            self.selection.clear();
        }
    }

    fn background_section(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(tr!("Background image", "Image de fond")).strong());
        let Some(bg) = &mut self.plan.background else {
            if ui.button(tr!("Choose an image…", "Choisir une image…")).clicked() {
                self.choose_background();
            }
            ui.weak(tr!(
                "The map under the graph: plan coordinates are its pixels.",
                "La carte sous le graphe : les coordonnées du plan sont ses pixels."
            ));
            ui.add_space(4.0);
            return;
        };
        let name = Path::new(&bg.file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.label(format!("{name} — {}×{} px", bg.size[0], bg.size[1])).on_hover_text(&bg.file);
        if let Some(t) = &self.tiling {
            let p = f32::from_bits(t.progress.load(Ordering::Relaxed));
            ui.label(tr!("Tiling the map (levels of detail)…", "Découpage de la carte (niveaux de détail)…"));
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(p).show_percentage().desired_width(160.0));
                if ui.button(tr!("Cancel", "Annuler")).clicked() {
                    t.cancel.store(true, Ordering::Relaxed);
                }
            });
        } else {
            match self.map.status() {
                LayerStatus::Failed(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                LayerStatus::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(tr!("Loading…", "Chargement…"));
                    });
                }
                LayerStatus::NeedsTiles => {
                    ui.weak(tr!("Too large to load without tiles.", "Trop grande pour être chargée sans tuiles."));
                }
                LayerStatus::Ready { tiled: true } => {
                    ui.weak(tr!("Tiled: loads at any size.", "Découpée en tuiles : s'affiche à toute taille."));
                }
                _ => {}
            }
        }
        egui::Grid::new("background").num_columns(2).show(ui, |ui| {
            ui.label(tr!("Position", "Position"));
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut bg.offset[0]).prefix("x ").speed(1.0));
                ui.add(egui::DragValue::new(&mut bg.offset[1]).prefix("y ").speed(1.0));
            });
            ui.end_row();
            ui.label(tr!("Scale", "Échelle"))
                .on_hover_text(tr!("Plan units per image pixel.", "Unités de plan par pixel d'image."));
            ui.add(egui::DragValue::new(&mut bg.scale).range(0.001..=1000.0).speed(0.005).max_decimals(4));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.show_background, tr!("Show", "Afficher"));
            if ui.button(tr!("Change…", "Changer…")).clicked() {
                self.choose_background();
            }
            if ui.button(tr!("Remove", "Retirer")).clicked() {
                self.plan.background = None;
            }
        });
        if self.tiling.is_none()
            && let Some(image) = self.background_path().filter(|p| p.is_file())
            && ui
                .small_button(tr!("Re-tile", "Redécouper"))
                .on_hover_text(tr!(
                    "Rebuild the tiles (done automatically when the image changes).",
                    "Refaire les tuiles (fait tout seul quand l'image change)."
                ))
                .clicked()
        {
            self.start_tiling(ui.ctx(), image);
        }
        ui.add_space(4.0);
    }

    fn node_panel(&mut self, ui: &mut egui::Ui, id: NodeId) {
        ui.heading(tr!("Node", "Nœud"));
        let zoom = self.view.zoom;
        let Some(n) = self.plan.node_mut(id) else { return };
        egui::Grid::new("node").num_columns(2).show(ui, |ui| {
            ui.label(tr!("Name", "Nom"));
            ui.text_edit_singleline(&mut n.name);
            ui.end_row();
            ui.label(tr!("Description", "Description"));
            ui.add(egui::TextEdit::multiline(&mut n.description).desired_rows(3));
            ui.end_row();
        });

        // Surface : croisement (aucune), salle ronde ou salle à contour.
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr!("Room", "Salle")).strong());
        let kind = match &n.area {
            None => 0,
            Some(Area::Circle { .. }) => 1,
            Some(Area::Polygon { .. }) => 2,
        };
        let mut new_kind = kind;
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut new_kind, 0, tr!("Crossing", "Croisement"));
            ui.radio_value(&mut new_kind, 1, tr!("Round room", "Salle ronde"));
            ui.radio_value(&mut new_kind, 2, tr!("Outlined room", "Salle à contour"));
        });
        let mut start_outline = false;
        let mut shape_changed = false;
        if new_kind != kind {
            match new_kind {
                0 => n.area = None,
                // Rayon de départ : 40 points d'écran au zoom actuel.
                1 => n.area = Some(Area::Circle { radius: 40.0 / zoom }),
                _ => start_outline = true,
            }
            shape_changed = new_kind != 2;
        }
        match &mut n.area {
            Some(Area::Circle { radius }) => {
                ui.horizontal(|ui| {
                    ui.label(tr!("Radius", "Rayon"));
                    ui.add(egui::DragValue::new(radius).range(1.0..=1e6).speed(0.5));
                });
                ui.weak(tr!("Or drag the handle on the map.", "Ou glissez la poignée sur la carte."));
            }
            Some(Area::Polygon { points }) => {
                ui.label(trf!("{} points", "{} points", points.len()));
                ui.weak(tr!("Drag the points on the map to adjust.", "Glissez les points sur la carte pour ajuster."));
                if ui.button(tr!("Redraw the outline", "Retracer le contour")).clicked() {
                    start_outline = true;
                }
            }
            None => {}
        }
        if start_outline {
            self.outline = Some((id, vec![]));
        }
        if shape_changed {
            self.plan.clear_doors(id);
        }

        let mut exits: Vec<_> = self
            .plan
            .edges
            .iter()
            .filter_map(|e| Some((e.other(id)?, self.plan.edge_bearing(e, id)?, e.kind)))
            .collect();
        exits.sort_by(|x, y| x.1.total_cmp(&y.1));
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr!("Exits (magnetic bearing)", "Sorties (cap magnétique)")).strong());
        if exits.is_empty() {
            ui.weak(tr!("None.", "Aucune."));
        }
        for (other, bearing, kind) in exits {
            let name = self.plan.node(other).map(|n| n.name.as_str()).filter(|s| !s.is_empty());
            let name = name.map(str::to_owned).unwrap_or_else(|| format!("#{}", other.0));
            ui.horizontal(|ui| {
                carto_ui::passage::swatch(ui, kind);
                ui.label(format!("{bearing:>5.0}°  → {name}"));
            });
        }
    }

    fn edge_panel(&mut self, ui: &mut egui::Ui, a: NodeId, b: NodeId) {
        ui.heading(tr!("Passage", "Passage"));
        if let Some(e) = self.plan.edge_mut(a, b) {
            ui.horizontal(|ui| {
                ui.label(tr!("Name", "Nom"));
                ui.text_edit_singleline(&mut e.name);
            });
            ui.horizontal(|ui| {
                ui.label(tr!("Type", "Type"));
                carto_ui::passage::picker(ui, "edge_kind", &mut e.kind);
            });
        }
        // Entrées sur le contour des salles.
        for node in [a, b] {
            let Some(e) = self.plan.edge(a, b) else { break };
            let Some(n) = self.plan.node(node) else { continue };
            if !matches!(n.area, Some(Area::Polygon { .. })) {
                continue;
            }
            let room = if n.name.is_empty() { format!("#{}", node.0) } else { n.name.clone() };
            let door = e.door(node);
            ui.horizontal(|ui| {
                match door {
                    Some(i) => ui.label(trf!("{room}: entrance at point {}", "{room} : entrée au point {}", i + 1)),
                    None => ui.label(trf!("{room}: from the centre", "{room} : depuis le centre")),
                };
                if door.is_some() && ui.small_button(tr!("To centre", "Au centre")).clicked() {
                    self.plan.set_door(a, b, node, None);
                }
            });
        }
        if let (Some(ab), Some(ba)) = (self.plan.bearing(a, b), self.plan.bearing(b, a)) {
            let name = |id: NodeId| {
                self.plan.node(id).map(|n| n.name.clone()).filter(|s| !s.is_empty()).unwrap_or(format!("#{}", id.0))
            };
            ui.label(format!("{} → {} : {ab:.0}°", name(a), name(b)));
            ui.label(format!("{} → {} : {ba:.0}°", name(b), name(a)));
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let background_path = self.background_path();
        // Pendant le découpage, l'image n'est pas encore chargeable.
        let wanted = background_path.filter(|p| self.tiling.as_ref().is_none_or(|t| &t.image != p));
        self.map.sync(ui.ctx(), wanted.as_deref());
        let map = self.show_background.then_some(&mut self.map);
        let resp = PlanView::new(&self.plan, &mut self.view)
            .selected(&self.selection)
            .highlight(self.chain_from.or(self.outline.as_ref().map(|o| o.0)))
            .pan_with_primary(false)
            .map(map)
            .show(ui);
        let r = &resp.response;
        let handles = self.handles(resp.rect);

        // Glisser du bouton principal : une poignée de salle, un élément
        // (outil Sélection) ou, sur le fond, la vue.
        let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        let editing = self.tool == Tool::Select && self.outline.is_none();
        if r.drag_started_by(PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin());
            let handle = origin
                .and_then(|o| handles.iter().filter(|(p, _)| p.distance(o) <= HANDLE_RADIUS).map(|(_, d)| *d).next());
            let grabbed = origin.and_then(|p| hit_test(&self.plan, &self.view, resp.rect, p, 10.0)).or(resp.hovered);
            match (handle, grabbed) {
                (Some(drag), _) if self.outline.is_none() => {
                    self.dragging = Some(drag);
                    self.edge_end_drag = origin;
                }
                // Maj + glisser : rectangle de sélection.
                _ if shift && editing => self.rubber_band = origin,
                // Un élément d'une sélection multiple : on déplace tout.
                (None, Some(item)) if editing && self.selection.len() > 1 && self.is_selected(item) => {
                    self.dragging = Some(Drag::Group);
                    self.group_drag_last = origin.map(|o| self.view.to_plan(resp.rect, o)).unwrap_or([0.0, 0.0]);
                }
                (None, Some(item @ (Item::Node(_) | Item::Note(_)))) if editing => {
                    self.dragging = Some(Drag::Item(item));
                    self.select(Some(item));
                }
                _ => self.panning = true,
            }
        }
        if r.dragged_by(PointerButton::Primary) {
            if let (Some(drag), Some(pos)) = (self.dragging, resp.pointer_plan) {
                self.drag_to(drag, pos);
                self.edge_end_drag = r.interact_pointer_pos();
            } else if self.panning {
                self.view.pan(r.drag_delta());
            }
        }
        if r.drag_stopped() {
            if let (Some(start), Some(end)) = (self.rubber_band.take(), r.interact_pointer_pos()) {
                // Le rectangle ajoute à la sélection (un clic dans le vide la vide).
                let items = self.items_in(resp.rect, egui::Rect::from_two_pos(start, end));
                for item in items {
                    if !self.is_selected(item) {
                        self.selection.push(item);
                    }
                }
            }
            if let (Some(Drag::EdgeEnd { a, b, node }), Some(at)) = (self.dragging, self.edge_end_drag) {
                self.drop_edge_end(a, b, node, at, resp.rect);
            }
            self.dragging = None;
            self.edge_end_drag = None;
            self.panning = false;
        }

        if resp.compass_clicked {
            self.view.rotate_to(0.0);
        } else if r.clicked()
            && let (Some(pos), Some(screen)) = (resp.pointer_plan, r.interact_pointer_pos())
        {
            if self.outline.is_some() {
                self.outline_click(screen, pos, resp.rect);
            } else {
                self.click(resp.hovered, pos, screen, resp.rect, ctrl);
            }
        }
        // Double-clic sur un passage : tout le chemin jusqu'aux carrefours.
        if r.double_clicked()
            && self.tool == Tool::Select
            && let Some(Item::Edge(a, b)) = resp.hovered
        {
            let path = self.path_through(a, b);
            if !ctrl {
                self.selection.clear();
            }
            for item in path {
                if !self.is_selected(item) {
                    self.selection.push(item);
                }
            }
            self.status = trf!("{} passages selected.", "{} passages sélectionnés.", self.selection.len());
        }
        if r.secondary_clicked() {
            // Clic droit sur un point du contour de la salle sélectionnée : le retirer.
            let vertex = self
                .selected_polygon_room()
                .zip(r.interact_pointer_pos())
                .and_then(|(id, p)| self.vertex_at(resp.rect, p, HANDLE_RADIUS).filter(|(n, _)| *n == id));
            if let Some((id, i)) = vertex
                && !self.plan.remove_vertex(id, i)
            {
                self.status = tr!("A room keeps at least 3 points.", "Une salle garde au moins 3 points.").to_owned();
            }
            self.chain_from = None;
            self.chain_door = None;
        }

        let painter = ui.painter_at(resp.rect);
        let accent = ui.visuals().selection.stroke.color;
        if let (Some(start), Some(end)) = (self.rubber_band, r.hover_pos().or(r.interact_pointer_pos())) {
            let area = egui::Rect::from_two_pos(start, end);
            painter.rect(
                area,
                0.0,
                accent.gamma_multiply(0.12),
                egui::Stroke::new(1.0, accent),
                egui::StrokeKind::Middle,
            );
        }
        // Poignées : carrées pour la salle, rondes pour les extrémités de passage.
        for (p, drag) in &handles {
            if matches!(drag, Drag::EdgeEnd { .. }) {
                painter.circle(*p, 6.0, egui::Color32::WHITE, egui::Stroke::new(2.0, accent));
            } else {
                let sq = egui::Rect::from_center_size(*p, egui::Vec2::splat(9.0));
                painter.rect(sq, 1.0, egui::Color32::WHITE, egui::Stroke::new(1.5, accent), egui::StrokeKind::Middle);
            }
        }
        // Extrémité de passage en cours de glisser : ligne et point visé.
        if let (Some(Drag::EdgeEnd { a, b, node }), Some(at)) = (self.dragging, self.edge_end_drag) {
            let other = if node == a { b } else { a };
            if let Some(from) = self.plan.edge(a, b).and_then(|e| self.plan.end_pos(e, other)) {
                painter.line_segment([self.view.to_screen(resp.rect, from), at], egui::Stroke::new(2.0, accent));
            }
            if let Some(Area::Polygon { points }) = self.plan.node(node).and_then(|n| n.area.as_ref()) {
                for q in points {
                    let q = self.view.to_screen(resp.rect, *q);
                    let hot = q.distance(at) <= HANDLE_RADIUS * 1.5;
                    painter.circle(
                        q,
                        if hot { 7.0 } else { 4.0 },
                        accent,
                        egui::Stroke::new(1.0, egui::Color32::WHITE),
                    );
                }
            }
        }
        // Survol du contour de la salle sélectionnée : où le clic ajoutera un point.
        if let (Some(id), Some(h)) = (self.selected_polygon_room(), r.hover_pos())
            && self.dragging.is_none()
            && let Some((_, at)) = self.contour_segment_at(resp.rect, h, id)
        {
            let q = self.view.to_screen(resp.rect, at);
            painter.circle(q, 5.0, egui::Color32::WHITE, egui::Stroke::new(1.5, accent));
            painter.text(q, egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(11.0), accent);
        }
        // Contour en cours de tracé.
        if let Some((_, points)) = &self.outline {
            let mut pts: Vec<egui::Pos2> = points.iter().map(|p| self.view.to_screen(resp.rect, *p)).collect();
            if let Some(h) = r.hover_pos() {
                pts.push(h);
            }
            painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(2.0, accent)));
            for (i, p) in pts.iter().take(points.len()).enumerate() {
                painter.circle(
                    *p,
                    if i == 0 { 6.0 } else { 4.0 },
                    accent,
                    egui::Stroke::new(1.0, egui::Color32::WHITE),
                );
            }
        }

        // Aperçu du passage en cours de tracé.
        let chain_start = self.chain_from.and_then(|id| {
            let n = self.plan.node(id)?;
            match (&n.area, self.chain_door) {
                (Some(Area::Polygon { points }), Some(i)) => points.get(i).copied(),
                _ => Some(n.pos),
            }
        });
        if let (Some(from), Some(p)) = (chain_start, r.hover_pos()) {
            let a = self.view.to_screen(resp.rect, from);
            let color = ui.visuals().selection.stroke.color.gamma_multiply(0.6);
            ui.painter_at(resp.rect).line_segment([a, p], egui::Stroke::new(2.0, color));
        }

        self.cursor_plan = resp.pointer_plan.filter(|_| r.hovered());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // La fenêtre du choix du téléphone prend Échap pour elle.
        self.picker_window(&ctx);
        self.poll_sending();
        self.poll_tiling();
        self.ensure_tiles(&ctx);
        self.shortcuts(&ctx);
        self.settle(&ctx);

        let title = format!(
            "{}{} — Cartographer",
            if self.dirty() { "• " } else { "" },
            self.path
                .as_deref()
                .and_then(Path::file_name)
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.plan.name.clone())
        );
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(2.0);
            self.top_bar(ui);
            self.tool_bar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some([x, y]) = self.cursor_plan {
                        ui.weak(format!("x {x:.0}  y {y:.0}"));
                    }
                });
            });
        });
        egui::Panel::right("side").default_size(280.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.side_panel(ui));
        });
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.canvas(ui));
    }
}
