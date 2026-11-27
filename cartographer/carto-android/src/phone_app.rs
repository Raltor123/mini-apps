//! Interface du téléphone : choisir un plan parmi ceux envoyés depuis
//! l'ordinateur, le parcourir, consulter les nœuds et les caps des sorties,
//! prendre des notes et des photos sur le terrain, chercher où l'on est.
//!
//! Indépendante d'Android : elle tourne aussi sur ordinateur (aperçu).

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use carto_core::field::{FieldNotes, PHOTOS_SUBDIR, notes_path_for};
use carto_core::transfer::{Decision, Offer};
use carto_core::{NodeId, Plan};
use carto_ui::{Item, LayerStatus, MapLayer, PlanView, View, i18n, tr, trf};
use eframe::egui;

use crate::heading::{Heading, HeadingSource};
use crate::import::{self, Import};
use crate::native::{NativeResult, NativeUi, Outcome, opened_file};
use crate::photos::{FULL_SIDE, PhotoCache, THUMB_SIDE};
use crate::receive::{Event, Reception};
use crate::search_ui::{SearchAction, SearchState};

/// Fréquence à laquelle on regarde si de nouveaux plans sont arrivés.
const SCAN_EVERY: Duration = Duration::from_secs(2);

struct PlanFile {
    path: PathBuf,
    modified: SystemTime,
}

struct Opened {
    path: PathBuf,
    modified: SystemTime,
    plan: Plan,
    /// Notes de terrain du plan (fichier à part).
    notes: FieldNotes,
    /// Le plan tel qu'affiché : avec les notes de terrain.
    display: Plan,
}

impl Opened {
    fn new(path: PathBuf, modified: SystemTime, plan: Plan) -> Self {
        let notes = match Self::notes_file(&path) {
            Some(f) => FieldNotes::load(&f).unwrap_or_else(|e| {
                log::warn!("{}: {e}", f.display());
                FieldNotes::default()
            }),
            None => FieldNotes::default(),
        };
        let mut o = Opened { path, modified, display: plan.clone(), plan, notes };
        o.refresh();
        o
    }

    /// Fichier des notes de terrain (aucun pour le plan d'exemple).
    fn notes_file(path: &Path) -> Option<PathBuf> {
        (!path.as_os_str().is_empty()).then(|| notes_path_for(path))
    }

    fn refresh(&mut self) {
        self.display = self.plan.clone();
        self.display.notes.extend(self.notes.as_plan_notes());
    }

    /// Enregistre les notes de terrain et met l'affichage à jour.
    fn save_notes(&mut self) -> Result<(), String> {
        self.refresh();
        match Self::notes_file(&self.path) {
            Some(f) => self.notes.save(&f).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }
}

/// Ce que la plateforme (Android) fournit à l'interface.
#[derive(Default)]
pub struct Platform {
    /// Zone de la fenêtre non couverte par les barres système, en pixels
    /// (gauche, haut, droite, bas).
    pub content_rect: Option<Box<dyn Fn() -> [i32; 4]>>,
    /// Quitter l'écran (bouton retour sur la carte). Par défaut, l'appli se ferme.
    pub leave: Option<Box<dyn Fn()>>,
    /// Boussole de l'appareil, s'il en a une.
    pub compass: Option<Arc<dyn HeadingSource>>,
    /// Boîtes de saisie et photos (Java).
    pub native: Option<Arc<dyn NativeUi>>,
}

/// Réglages de l'appli, enregistrés à côté du choix de la langue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    /// Déplacements et rotations animés.
    animations: bool,
    /// À l'ouverture d'un plan, afficher sa carte (image de fond).
    map_on_open: bool,
    /// Rotation à deux doigts aimantée tous les 45°.
    snap_rotation: bool,
    /// Visible sur le réseau : l'ordinateur peut proposer des plans.
    visible: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { animations: true, map_on_open: true, snap_rotation: true, visible: false }
    }
}

impl Settings {
    /// Lit « clé=0|1 » ligne par ligne ; ce qui manque garde sa valeur par défaut.
    fn load(path: &Path) -> Self {
        let mut s = Settings::default();
        for line in fs::read_to_string(path).unwrap_or_default().lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let on = value.trim() == "1";
            match key.trim() {
                "animations" => s.animations = on,
                "map_on_open" => s.map_on_open = on,
                "snap_rotation" => s.snap_rotation = on,
                "visible" => s.visible = on,
                _ => {}
            }
        }
        s
    }

    fn save(&self, path: &Path) {
        let text = format!(
            "animations={}\nmap_on_open={}\nsnap_rotation={}\nvisible={}\n",
            u8::from(self.animations),
            u8::from(self.map_on_open),
            u8::from(self.snap_rotation),
            u8::from(self.visible)
        );
        if let Err(e) = fs::write(path, text) {
            log::warn!("{}: {e}", path.display());
        }
    }
}

/// Fréquence de rafraîchissement de l'écran quand la boussole est active.
const COMPASS_FRAME: Duration = Duration::from_millis(40);
/// Au-delà de cette imprécision (degrés), on propose de calibrer la boussole.
const POOR_ACCURACY_DEG: f32 = 30.0;
/// Durée d'affichage des messages brefs.
const TOAST_FOR: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Map,
    Settings,
    /// Une note de terrain.
    Note(u32),
    /// Une photo d'une note de terrain (note, rang de la photo).
    Photo(u32, usize),
}

pub struct PhoneApp {
    screen: Screen,
    dir: PathBuf,
    platform: Platform,
    lang_file: Option<PathBuf>,
    settings: Settings,
    /// Fichier des réglages (à côté de celui de la langue).
    settings_file: Option<PathBuf>,
    files: Vec<PlanFile>,
    /// Date du plus récent fichier vu : un fichier plus récent vient d'être
    /// envoyé, on l'ouvre directement.
    newest_seen: Option<SystemTime>,
    last_scan: Option<Instant>,
    opened: Option<Opened>,
    error: Option<String>,
    view: View,
    selected: Option<Item>,
    /// Carte orientée en continu selon la boussole du téléphone.
    follow_compass: bool,
    map: MapLayer,
    /// Afficher l'image de fond du plan (si elle est sur le téléphone).
    show_background: bool,
    /// Afficher le graphe (nœuds, passages, salles).
    show_graph: bool,
    /// Afficher les textes (noms des nœuds et des passages).
    show_labels: bool,
    /// Afficher les annotations (notes).
    show_notes: bool,
    /// Message bref affiché en bas de la carte.
    toast: Option<(String, Instant)>,
    /// Endroit choisi sur la carte (toucher dans le vide) : le « + » y pose
    /// une note. Toucher ailleurs le déplace, le toucher l'annule.
    pin: Option<[f32; 2]>,
    /// Demande de suppression de la note en attente de confirmation.
    confirm_delete: bool,
    photos: PhotoCache,
    search: SearchState,
    /// Réponses attendues de Java (saisie, photo).
    pending_native: usize,
    /// Carte ouverte sur le téléphone, en cours de découpage.
    import: Option<Import>,
    /// Réception des plans envoyés par l'ordinateur sur le Wi-Fi (quand le
    /// téléphone est visible sur le réseau).
    reception: Option<Reception>,
    /// Nom du téléphone, tel que l'ordinateur le voit.
    device_name: Arc<Mutex<String>>,
    /// Fichier où il est enregistré (absent : le nom de l'appareil).
    name_file: Option<PathBuf>,
    /// Envois proposés, en attente de réponse.
    offers: VecDeque<PendingOffer>,
    /// Plan en cours de réception : nom, part reçue.
    receiving: Option<(String, f32)>,
    /// Plan dont la suppression attend confirmation.
    confirm_remove: Option<PathBuf>,
    ctx: egui::Context,
}

/// Envoi proposé par l'ordinateur, affiché jusqu'à la réponse.
struct PendingOffer {
    offer: Offer,
    reply: SyncSender<Decision>,
    since: Instant,
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn display_name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Taille lisible : « 5,5 Mo », « 1,2 Go »...
fn size_text(bytes: u64) -> String {
    let (value, en, fr) = if bytes >= 1 << 30 {
        (bytes as f64 / (1u64 << 30) as f64, "GB", "Go")
    } else if bytes >= 1 << 20 {
        (bytes as f64 / (1u64 << 20) as f64, "MB", "Mo")
    } else {
        return trf!("{} KB", "{} Ko", bytes.div_ceil(1024));
    };
    match i18n::current() {
        i18n::Lang::Fr => format!("{} {fr}", format!("{value:.1}").replace('.', ",")),
        i18n::Lang::En => format!("{value:.1} {en}"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn node_name(plan: &Plan, id: NodeId) -> String {
    plan.node(id).map(|n| n.name.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("#{}", id.0))
}

impl PhoneApp {
    pub fn new(cc: &eframe::CreationContext<'_>, dir: PathBuf, lang_file: Option<PathBuf>, platform: Platform) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        if let Err(e) = fs::create_dir_all(&dir) {
            log::warn!("{}: {e}", dir.display());
        }
        log::info!("plans: {}", dir.display());
        import::remove_leftovers(&dir);
        carto_core::transfer::remove_leftovers(&dir);
        let settings_file = lang_file.as_deref().and_then(Path::parent).map(|d| d.join("settings"));
        let settings = settings_file.as_deref().map(Settings::load).unwrap_or_default();
        let name_file = lang_file.as_deref().and_then(Path::parent).map(|d| d.join("name"));
        let saved_name = name_file.as_deref().and_then(|f| fs::read_to_string(f).ok());
        let device_name = saved_name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .or_else(|| platform.native.as_ref().and_then(|n| n.device_name()))
            .unwrap_or_else(|| "Cartographer".to_owned());
        let mut app = PhoneApp {
            screen: Screen::Map,
            photos: PhotoCache::new(dir.join(PHOTOS_SUBDIR)),
            dir,
            platform,
            settings,
            settings_file,
            lang_file,
            files: vec![],
            newest_seen: None,
            last_scan: None,
            opened: None,
            error: None,
            view: View::default(),
            selected: None,
            follow_compass: false,
            toast: None,
            // 2 fils de décodage, 96 tuiles (~96 Mo) en mémoire graphique.
            map: MapLayer::new(2, 96),
            show_background: settings.map_on_open,
            show_graph: true,
            show_labels: true,
            show_notes: true,
            pin: None,
            confirm_delete: false,
            search: SearchState::default(),
            pending_native: 0,
            import: None,
            reception: None,
            device_name: Arc::new(Mutex::new(device_name)),
            name_file,
            offers: VecDeque::new(),
            receiving: None,
            confirm_remove: None,
            ctx: cc.egui_ctx.clone(),
        };
        app.set_visible(app.settings.visible);
        app
    }

    /// Visible sur le réseau ou non : ouvre ou ferme l'écoute.
    fn set_visible(&mut self, on: bool) {
        if !on {
            self.reception = None;
            return;
        }
        if self.reception.is_none() {
            let ctx = self.ctx.clone();
            self.reception =
                Some(Reception::start(self.dir.clone(), self.device_name.clone(), move || ctx.request_repaint()));
        }
    }

    fn scan(&mut self) {
        self.last_scan = Some(Instant::now());
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) => {
                self.error = Some(format!("{}: {e}", self.dir.display()));
                return;
            }
        };
        let mut files: Vec<PlanFile> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == carto_core::plan::EXTENSION))
            .filter_map(|path| Some(PlanFile { modified: modified(&path)?, path }))
            .collect();
        files.sort_by_key(|f| display_name(&f.path).to_lowercase());

        let newest = files.iter().max_by_key(|f| f.modified);
        let arrived = newest.filter(|f| self.newest_seen.is_none_or(|seen| f.modified > seen));
        let to_open = match (&self.opened, arrived) {
            (_, Some(f)) => Some(f.path.clone()),
            (Some(o), None) if o.path.as_os_str().is_empty() => None, // plan d'exemple
            (Some(o), None) => {
                // Le plan ouvert a été remplacé (même nom) ou supprimé.
                match files.iter().find(|f| f.path == o.path) {
                    Some(f) if f.modified != o.modified => Some(f.path.clone()),
                    Some(_) => None,
                    None => {
                        self.opened = None;
                        None
                    }
                }
            }
            (None, None) => None,
        };
        self.newest_seen = newest.map(|f| f.modified).max(self.newest_seen);
        self.files = files;
        if let Some(path) = to_open {
            self.open(&path);
        }
    }

    fn open(&mut self, path: &Path) {
        let same = self.opened.as_ref().is_some_and(|o| o.path == path);
        match Plan::load(path) {
            Ok(plan) => {
                let modified = modified(path).unwrap_or(SystemTime::UNIX_EPOCH);
                self.opened = Some(Opened::new(path.to_owned(), modified, plan));
                self.error = None;
                // Le plan a pu être renvoyé avec une nouvelle image du même nom.
                self.map.reload();
                if !same {
                    self.view = View::default();
                    self.show_background = self.settings.map_on_open;
                    self.selected = None;
                    self.search.clear();
                    self.screen = Screen::Map;
                }
            }
            Err(e) => self.error = Some(format!("{}: {e}", display_name(path))),
        }
    }

    /// Hauteurs (en points egui) des barres système en haut et en bas.
    fn system_bars(&self, ctx: &egui::Context) -> (f32, f32) {
        let Some(content_rect) = &self.platform.content_rect else { return (0.0, 0.0) };
        let [_, top, _, bottom] = content_rect();
        let ppp = ctx.pixels_per_point();
        let height_px = ctx.viewport_rect().height() * ppp;
        if bottom <= top {
            return (0.0, 0.0); // pas encore connue
        }
        ((top as f32 / ppp).max(0.0), ((height_px - bottom as f32) / ppp).max(0.0))
    }

    // --- Java : saisie de texte, photos -------------------------------------

    fn ask_text(&mut self, tag: &str, title: &str, initial: &str, numeric: bool, multiline: bool) {
        if let Some(native) = &self.platform.native {
            native.edit_text(tag, title, initial, numeric, multiline);
            self.pending_native += 1;
        }
    }

    fn ask_photo(&mut self, note: u32, camera: bool) {
        if let Some(native) = &self.platform.native {
            let tag = format!("photo:{note}");
            if camera {
                native.take_photo(&tag, self.photos.dir());
            } else {
                native.pick_photo(&tag, self.photos.dir());
            }
            self.pending_native += 1;
        }
    }

    fn poll_native(&mut self, ctx: &egui::Context) {
        if self.pending_native == 0 {
            return;
        }
        // Une boîte de dialogue ou l'appareil photo est ouvert : on regarde
        // régulièrement si la réponse est arrivée.
        ctx.request_repaint_after(Duration::from_millis(150));
        let Some(native) = self.platform.native.clone() else { return };
        while let Some(result) = native.poll() {
            self.pending_native = self.pending_native.saturating_sub(1);
            self.handle_native(result);
        }
    }

    fn handle_native(&mut self, r: NativeResult) {
        let value = match r.outcome {
            Outcome::Ok(v) => v,
            Outcome::Cancel => return,
            Outcome::Error(e) => {
                log::error!("{}: {e}", r.tag);
                self.toast(&trf!("Failed: {e}", "Échec : {e}"));
                return;
            }
        };
        let (kind, arg) = r.tag.split_once(':').unwrap_or((r.tag.as_str(), ""));
        match kind {
            "query" => {
                let Some(o) = self.opened.as_ref() else { return };
                let extra = Self::node_texts(o);
                let action = self.search.set_query(&o.display, &extra, &value);
                self.search_action(action);
            }
            "angle" => match value.trim().replace(',', ".").parse::<f32>() {
                Ok(deg) => self.search.add_bearing(deg),
                Err(_) => self.toast(tr!("Not a number.", "Ce n'est pas un nombre.")),
            },
            "device-name" => {
                let name = carto_core::transfer::field(&value);
                if name.is_empty() {
                    return;
                }
                if let Some(f) = &self.name_file
                    && let Err(e) = fs::write(f, &name)
                {
                    log::warn!("{}: {e}", f.display());
                }
                *self.device_name.lock().unwrap() = name;
            }
            "map" => match opened_file(&value) {
                Ok((file, bytes, name)) => self.start_import(file, &name, bytes),
                Err(e) => self.toast(&trf!("Failed: {e}", "Échec : {e}")),
            },
            "note-text" | "photo" => {
                let (Ok(id), Some(o)) = (arg.parse::<u32>(), self.opened.as_mut()) else { return };
                let Some(note) = o.notes.get_mut(id) else { return };
                if kind == "photo" {
                    note.photos.push(value);
                } else {
                    note.text = value;
                }
                if let Err(e) = o.save_notes() {
                    self.toast(&e);
                }
            }
            _ => {}
        }
    }

    // --- Carte ouverte sur le téléphone ------------------------------------

    /// Demande à Android de choisir une image de carte.
    fn ask_map(&mut self) {
        if let Some(native) = &self.platform.native {
            native.open_map("map");
            self.pending_native += 1;
        }
    }

    fn start_import(&mut self, file: fs::File, name: &str, bytes: u64) {
        if self.import.is_some() {
            self.toast(tr!("A map is already being prepared.", "Une carte est déjà en préparation."));
            return;
        }
        let ctx = self.ctx.clone();
        self.import = Some(Import::start(file, name, bytes, &self.dir, move || ctx.request_repaint()));
        if let Some(native) = &self.platform.native {
            native.keep_screen_on(true);
        }
        self.screen = Screen::Map;
    }

    /// Aperçu : ouvre une image du disque comme si elle avait été choisie.
    #[doc(hidden)]
    pub fn demo_import(&mut self, path: &Path) {
        match fs::File::open(path) {
            Ok(f) => {
                let bytes = f.metadata().map_or(0, |m| m.len());
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.start_import(f, &name, bytes);
            }
            Err(e) => self.error = Some(format!("{}: {e}", path.display())),
        }
    }

    fn poll_import(&mut self) {
        let Some(job) = &self.import else { return };
        let Some(result) = job.poll() else {
            self.ctx.request_repaint_after(Duration::from_millis(300));
            return;
        };
        let cancelled = job.is_cancelled();
        self.import = None;
        if let Some(native) = &self.platform.native {
            native.keep_screen_on(false);
        }
        match result {
            Ok(path) => {
                self.scan();
                self.open(&path);
                self.toast(tr!("Map ready", "Carte prête"));
            }
            Err(_) if cancelled => self.toast(tr!("Map preparation cancelled", "Préparation de la carte annulée")),
            Err(e) => self.error = Some(trf!("Could not open the map: {e}", "Impossible d'ouvrir la carte : {e}")),
        }
    }

    /// Bandeau de la carte en préparation : avancement, temps restant, annuler.
    fn import_panel(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.import else { return };
        ui.add_space(4.0);
        let size = match job.bytes {
            0 => String::new(),
            b if b >= 1 << 30 => format!(" ({:.1} Go)", b as f64 / (1u64 << 30) as f64),
            b => format!(" ({} Mo)", b >> 20),
        };
        ui.label(egui::RichText::new(trf!("Preparing “{}”{size}", "Préparation de « {} »{size}", job.name)).strong());
        let p = job.progress();
        let text = match job.remaining() {
            Some(d) if d.as_secs() >= 90 => {
                trf!(
                    "{:.0} % — about {} min left",
                    "{:.0} % — encore {} min environ",
                    p * 100.0,
                    d.as_secs().div_ceil(60)
                )
            }
            Some(d) => {
                trf!("{:.0} % — about {} s left", "{:.0} % — encore {} s environ", p * 100.0, d.as_secs().max(1))
            }
            None => format!("{:.0} %", p * 100.0),
        };
        let mut cancel = false;
        ui.horizontal(|ui| {
            let bar = egui::ProgressBar::new(p).text(text).desired_width(ui.available_width() - 90.0);
            ui.add(bar);
            cancel = ui.add_enabled(!job.is_cancelled(), egui::Button::new(tr!("Cancel", "Annuler"))).clicked();
        });
        ui.weak(tr!(
            "Keep the app open: the map is cut into tiles once, then opens instantly.",
            "Gardez l'appli ouverte : la carte est découpée une fois pour toutes, elle s'ouvrira ensuite tout de suite."
        ));
        if cancel {
            job.cancel();
        }
    }

    // --- Notes de terrain ---------------------------------------------------

    /// Nouvelle note : rattachée au nœud `node`, ou posée en `pos`.
    fn add_note(&mut self, pos: [f32; 2], node: Option<NodeId>) {
        let Some(o) = self.opened.as_mut() else { return };
        let id = o.notes.add(pos, node, now_secs());
        self.pin = None;
        if let Err(e) = o.save_notes() {
            self.toast(&e);
        }
        self.screen = Screen::Note(id);
        self.confirm_delete = false;
        // Directement la saisie du texte.
        self.ask_text(&format!("note-text:{id}"), tr!("Note", "Note"), "", false, true);
    }

    fn note_screen(&mut self, ui: &mut egui::Ui, id: u32) {
        let native = self.platform.native.is_some();
        let wide = egui::vec2(ui.available_width(), 44.0);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Back", "Retour")).clicked() {
                self.screen = Screen::Map;
            }
            ui.heading(tr!("Note", "Note"));
        });
        let Some(o) = self.opened.as_mut() else { return };
        let Some(note) = o.notes.get_mut(id) else {
            self.screen = Screen::Map;
            return;
        };
        if let Some(node) = note.node {
            ui.weak(trf!("On: {}", "Sur : {}", node_name(&o.plan, node)));
        }
        ui.add_space(8.0);

        // Texte.
        let mut changed = false;
        let mut edit = false;
        if native {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if note.text.is_empty() {
                    ui.weak(tr!("No text.", "Pas de texte."));
                } else {
                    ui.label(&note.text);
                }
            });
            edit = ui.add(egui::Button::new(tr!("Edit the text", "Modifier le texte")).min_size(wide)).clicked();
        } else {
            changed |= ui.add(egui::TextEdit::multiline(&mut note.text).desired_width(f32::INFINITY)).changed();
        }

        // Photos : vignettes, trois par ligne.
        ui.add_space(10.0);
        ui.label(egui::RichText::new(trf!("Photos ({})", "Photos ({})", note.photos.len())).strong());
        let side = (ui.available_width() - 16.0) / 3.0;
        let mut open_photo = None;
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            for (i, name) in note.photos.iter().enumerate() {
                let size = egui::vec2(side, side);
                let resp = match self.photos.get(&ctx, name, THUMB_SIDE) {
                    Some(t) => {
                        let tsize = t.size_vec2();
                        let scale = (side / tsize.x).min(side / tsize.y);
                        ui.add(egui::Image::new((t.id(), tsize * scale)).sense(egui::Sense::click()))
                    }
                    None => {
                        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                        ui.painter().rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
                        let msg = if self.photos.is_failed(name, THUMB_SIDE) { "?" } else { "…" };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            msg,
                            egui::FontId::proportional(20.0),
                            ui.visuals().weak_text_color(),
                        );
                        resp
                    }
                };
                if resp.clicked() {
                    open_photo = Some(i);
                }
            }
        });
        let mut camera = None;
        if native {
            ui.horizontal(|ui| {
                let half = egui::vec2((ui.available_width() - 8.0) / 2.0, 44.0);
                if ui.add(egui::Button::new(tr!("Take a photo", "Prendre une photo")).min_size(half)).clicked() {
                    camera = Some(true);
                }
                if ui.add(egui::Button::new(tr!("From the gallery", "Depuis la galerie")).min_size(half)).clicked() {
                    camera = Some(false);
                }
            });
        } else {
            ui.weak(tr!("Photos: on the phone only.", "Photos : sur le téléphone seulement."));
        }

        // Suppression (en deux temps).
        ui.add_space(16.0);
        let label = if self.confirm_delete {
            tr!("Tap again to delete the note", "Touchez encore pour supprimer la note")
        } else {
            tr!("Delete the note", "Supprimer la note")
        };
        let delete = ui
            .add(egui::Button::new(egui::RichText::new(label).color(ui.visuals().error_fg_color)).min_size(wide))
            .clicked();

        let initial = note.text.clone();
        let mut message = None;
        if changed && let Err(e) = o.save_notes() {
            message = Some(e);
        }
        if delete {
            if self.confirm_delete {
                o.notes.remove(id);
                message = Some(match o.save_notes() {
                    Err(e) => e,
                    Ok(()) => tr!("Note deleted", "Note supprimée").to_owned(),
                });
                self.screen = Screen::Map;
                self.selected = None;
                self.confirm_delete = false;
            } else {
                self.confirm_delete = true;
            }
        }
        if let Some(m) = message {
            self.toast(&m);
        }
        if edit {
            self.ask_text(&format!("note-text:{id}"), tr!("Note", "Note"), &initial, false, true);
        }
        if let Some(c) = camera {
            self.ask_photo(id, c);
        }
        if let Some(i) = open_photo {
            self.screen = Screen::Photo(id, i);
        }
    }

    fn photo_screen(&mut self, ui: &mut egui::Ui, id: u32, index: usize) {
        let Some(name) = self.opened.as_ref().and_then(|o| o.notes.get(id)).and_then(|n| n.photos.get(index)).cloned()
        else {
            self.screen = Screen::Note(id);
            return;
        };
        let mut remove = false;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Back", "Retour")).clicked() {
                self.screen = Screen::Note(id);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                remove = ui.button(tr!("Remove the photo", "Retirer la photo")).clicked();
            });
        });
        let ctx = ui.ctx().clone();
        let avail = ui.available_size();
        match self.photos.get(&ctx, &name, FULL_SIDE) {
            Some(t) => {
                let size = t.size_vec2();
                let scale = (avail.x / size.x).min(avail.y / size.y);
                ui.centered_and_justified(|ui| ui.image((t.id(), size * scale)));
            }
            None => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
        }
        if remove && let Some(o) = self.opened.as_mut() {
            if let Some(n) = o.notes.get_mut(id) {
                n.photos.retain(|p| p != &name);
            }
            let _ = fs::remove_file(self.photos.dir().join(&name));
            self.photos.forget(&name);
            if let Err(e) = o.save_notes() {
                self.toast(&e);
            }
            self.screen = Screen::Note(id);
        }
    }

    // --- Carte ---------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let current = self.opened.as_ref().map(|o| o.plan.name.clone());
            let mut choice = None;
            let mut open_map = false;
            egui::ComboBox::from_id_salt("plan")
                .selected_text(current.unwrap_or_else(|| tr!("No plan", "Aucun plan").to_owned()))
                .width(ui.available_width() - 160.0)
                .show_ui(ui, |ui| {
                    for f in &self.files {
                        let is_open = self.opened.as_ref().is_some_and(|o| o.path == f.path);
                        if ui.selectable_label(is_open, display_name(&f.path)).clicked() {
                            choice = Some(f.path.clone());
                        }
                    }
                    if self.files.is_empty() {
                        ui.weak(tr!("No plan received yet.", "Aucun plan reçu pour l'instant."));
                    }
                    if self.platform.native.is_some() && self.import.is_none() {
                        ui.separator();
                        if ui.selectable_label(false, tr!("Open a map image…", "Ouvrir une image de carte…")).clicked()
                        {
                            open_map = true;
                        }
                    }
                });
            if let Some(path) = choice {
                self.open(&path);
            }
            if open_map {
                self.ask_map();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::Gear, false).clicked() {
                    self.screen = Screen::Settings;
                }
                if self.opened.is_some() && icon_button(ui, Icon::Search, self.search.open).clicked() {
                    self.search.open = !self.search.open;
                }
                if icon_button(ui, Icon::Fit, false).clicked() {
                    self.view.needs_fit = true;
                }
            });
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Back", "Retour")).clicked() {
                self.screen = Screen::Map;
            }
            ui.heading(tr!("Settings", "Réglages"));
        });
        ui.add_space(16.0);

        ui.label(egui::RichText::new(tr!("Language", "Langue")).strong());
        let current = i18n::current();
        for lang in i18n::Lang::ALL {
            let button = egui::Button::selectable(lang == current, lang.native_name())
                .min_size(egui::vec2(ui.available_width(), 44.0));
            if ui.add(button).clicked() {
                i18n::choose(lang, self.lang_file.as_deref());
            }
        }
        ui.add_space(16.0);

        ui.label(egui::RichText::new(tr!("Display", "Affichage")).strong());
        let mut changed = false;
        for (value, label) in [
            (
                &mut self.settings.animations,
                tr!("Animations (moves, rotations)", "Animations (déplacements, rotations)"),
            ),
            (
                &mut self.settings.snap_rotation,
                tr!(
                    "Magnetic rotation (snaps every 45° to north)",
                    "Rotation aimantée (crans tous les 45° par rapport au nord)"
                ),
            ),
            (
                &mut self.settings.map_on_open,
                tr!("Show the map when opening a plan", "Afficher la carte à l'ouverture d'un plan"),
            ),
        ] {
            let button = egui::Button::selectable(*value, label).min_size(egui::vec2(ui.available_width(), 44.0));
            if ui.add(button).clicked() {
                *value = !*value;
                changed = true;
            }
        }
        if changed && let Some(f) = &self.settings_file {
            self.settings.save(f);
        }
        ui.add_space(16.0);

        ui.label(egui::RichText::new(tr!("Receiving over Wi-Fi", "Réception par Wi-Fi")).strong());
        let visible = egui::Button::selectable(
            self.settings.visible,
            tr!("Visible on the network (to receive plans)", "Visible sur le réseau (pour recevoir des plans)"),
        )
        .min_size(egui::vec2(ui.available_width(), 44.0));
        if ui.add(visible).clicked() {
            self.settings.visible = !self.settings.visible;
            self.set_visible(self.settings.visible);
            if let Some(f) = &self.settings_file {
                self.settings.save(f);
            }
        }
        let name = self.device_name.lock().unwrap().clone();
        let mut rename = false;
        ui.horizontal(|ui| {
            ui.label(trf!("Name: {name}", "Nom : {name}"));
            if self.platform.native.is_some() {
                rename = ui.button(tr!("Change", "Modifier")).clicked();
            }
        });
        if rename {
            self.ask_text("device-name", tr!("Phone name", "Nom du téléphone"), &name, false, false);
        }
        match (&self.reception, carto_core::transfer::local_ipv4()) {
            (None, _) => {}
            (Some(Reception { error: Some(e), .. }), _) => {
                ui.label(trf!("Unavailable: {e}", "Indisponible : {e}"));
            }
            (Some(_), Some(ip)) => {
                ui.label(trf!("Address: {ip}", "Adresse : {ip}"));
            }
            (Some(_), None) => {
                ui.label(tr!("No network", "Pas de réseau"));
            }
        }
        ui.weak(tr!(
            "When visible, “Send to phone” on the computer lists this phone under this name (same Wi-Fi, app \
             open). Each plan sent must be accepted here.",
            "Visible, ce téléphone apparaît sous ce nom dans « Envoyer au téléphone » sur l'ordinateur (même \
             Wi-Fi, appli ouverte). Chaque plan envoyé doit être accepté ici."
        ));
        ui.add_space(16.0);

        ui.label(egui::RichText::new(tr!("Plans", "Plans")).strong());
        if self.files.is_empty() {
            ui.label(tr!("No plan received", "Aucun plan reçu"));
        }
        let mut remove = None;
        for f in &self.files {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("🗑").min_size(egui::vec2(44.0, 36.0))).clicked() {
                        remove = Some(f.path.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(display_name(&f.path)).truncate());
                    });
                });
            });
        }
        if remove.is_some() {
            self.confirm_remove = remove;
        }
        ui.weak(self.dir.display().to_string());
        ui.add_space(16.0);

        ui.label(egui::RichText::new(tr!("Passages", "Passages")).strong());
        carto_ui::passage::legend(ui);
        ui.add_space(16.0);

        ui.label(egui::RichText::new(tr!("Compass", "Boussole")).strong());
        let compass = self.platform.compass.as_ref();
        match compass.and_then(|c| c.available()) {
            None if compass.is_some() => {
                ui.label(tr!("Starting…", "Démarrage…"));
            }
            Some(true) => match compass.and_then(|c| c.heading()) {
                Some(h) => {
                    ui.label(trf!("Heading: {:.0}°", "Cap : {:.0}°", h.deg));
                    match h.accuracy_deg {
                        Some(a) => ui.label(trf!("Accuracy: ±{:.0}°", "Précision : ±{:.0}°", a)),
                        None => ui.label(tr!("Accuracy unknown", "Précision inconnue")),
                    };
                    ui.ctx().request_repaint_after(COMPASS_FRAME);
                }
                None => {
                    ui.label(tr!("Waiting for the sensor…", "En attente du capteur…"));
                    ui.ctx().request_repaint_after(COMPASS_FRAME);
                }
            },
            _ => {
                ui.label(tr!("No compass on this device.", "Pas de boussole sur cet appareil."));
            }
        }
        ui.weak(tr!(
            "Compass rose on the map: long press to make the map follow the phone's compass, tap to put north \
             back up (or to stop following). If it is imprecise, move the phone in a figure 8. Metal and \
             cables nearby disturb it.",
            "Rose des vents sur la carte : appui long pour que la carte suive la boussole du téléphone, simple \
             appui pour remettre le nord en haut (ou arrêter de suivre). Si elle est imprécise, décrivez un 8 \
             avec le téléphone. Le métal et les câbles proches la perturbent."
        ));
        ui.add_space(16.0);

        ui.weak(concat!("Cartographer ", env!("CARGO_PKG_VERSION")));
    }

    /// Supprime un plan, ses notes de terrain et leurs photos, et sa carte si
    /// aucun autre plan ne s'en sert.
    fn remove_plan(&mut self, path: &Path) {
        let plan = Plan::load(path).ok();
        let notes = notes_path_for(path);
        if let Ok(n) = FieldNotes::load(&notes) {
            for photo in n.notes.iter().flat_map(|n| &n.photos) {
                let _ = fs::remove_file(self.photos.dir().join(photo));
            }
        }
        let _ = fs::remove_file(&notes);
        if let Err(e) = fs::remove_file(path) {
            self.toast(&e.to_string());
            return;
        }
        if let Some(image) = plan.and_then(|p| p.background).map(|bg| bg.file).filter(|f| !f.is_empty()) {
            let used_elsewhere = self
                .files
                .iter()
                .filter(|f| f.path != path)
                .any(|f| Plan::load(&f.path).ok().and_then(|p| p.background).is_some_and(|bg| bg.file == image));
            if !used_elsewhere {
                let image = self.dir.join(&image);
                let _ = fs::remove_file(carto_tiles::tiles_path_for(&image));
                let _ = fs::remove_file(&image);
            }
        }
        if self.opened.as_ref().is_some_and(|o| o.path == path) {
            self.opened = None;
            self.selected = None;
            self.pin = None;
        }
        self.toast(&trf!("Deleted: {}", "Supprimé : {}", display_name(path)));
        self.scan();
    }

    /// Confirmation de la suppression d'un plan.
    fn remove_dialog(&mut self, ctx: &egui::Context) {
        let Some(path) = self.confirm_remove.clone() else { return };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("remove-plan")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).min(420.0));
            ui.heading(trf!("Delete “{}”?", "Supprimer « {} » ?", display_name(&path)));
            ui.add_space(8.0);
            ui.label(tr!(
                "Its field notes and photos are deleted too, and its map if no other plan uses it.",
                "Ses notes de terrain et leurs photos sont supprimées aussi, et sa carte si aucun autre plan ne \
                 s'en sert."
            ));
            ui.add_space(12.0);
            let wide = egui::vec2(ui.available_width(), 44.0);
            if ui.add(egui::Button::new(tr!("Delete", "Supprimer")).min_size(wide)).clicked() {
                answer = Some(true);
            }
            if ui.add(egui::Button::new(tr!("Cancel", "Annuler")).min_size(wide)).clicked() {
                answer = Some(false);
            }
        });
        if let Some(yes) = answer {
            self.confirm_remove = None;
            if yes {
                self.remove_plan(&path);
            }
        }
    }

    /// Événements de la réception Wi-Fi. Un plan arrivé s'ouvre aussitôt
    /// (sa carte, envoyée avant lui, est déjà là).
    fn poll_reception(&mut self) {
        let events = self.reception.as_ref().map(Reception::poll).unwrap_or_default();
        for event in events {
            match event {
                Event::Offer { offer, reply } => {
                    self.offers.push_back(PendingOffer { offer, reply, since: Instant::now() })
                }
                Event::Progress(done, total) => {
                    let name = self.receiving.take().map(|r| r.0).unwrap_or_default();
                    self.receiving = Some((name, done as f32 / total.max(1) as f32));
                }
                Event::Received(file) => {
                    self.receiving = None;
                    // Sa carte a pu remplacer celle affichée (même nom).
                    self.map.reload();
                    self.scan();
                    let path = self.dir.join(&file);
                    if self.opened.as_ref().is_none_or(|o| o.path != path) {
                        self.open(&path);
                    }
                    self.toast(&trf!("Received: {}", "Reçu : {}", display_name(&path)));
                }
                Event::Failed(e) => {
                    self.receiving = None;
                    self.toast(&trf!("Receiving failed: {e}", "Échec de la réception : {e}"));
                }
            }
        }
        // Sans réponse à temps, l'ordinateur a abandonné.
        self.offers.retain(|o| o.since.elapsed() < carto_core::transfer::DECIDE_TIMEOUT);
        if !self.offers.is_empty() {
            self.ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Répond à l'envoi proposé le plus ancien.
    fn answer_offer(&mut self, decision: Decision) {
        let Some(p) = self.offers.pop_front() else { return };
        if decision != Decision::Refuse {
            self.receiving = Some((display_name(Path::new(&p.offer.plan_file)), 0.0));
        }
        let _ = p.reply.send(decision);
    }

    /// Fenêtre de l'envoi proposé (par-dessus tout l'écran).
    fn offer_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = self.offers.front() else { return };
        let o = p.offer.clone();
        let mut decision = None;
        egui::Modal::new(egui::Id::unique("offer")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).min(420.0));
            let plan = display_name(Path::new(&o.plan_file));
            ui.heading(tr!("Plan received", "Plan reçu"));
            ui.add_space(8.0);
            ui.label(trf!(
                "“{}” sends the plan “{plan}” ({}).",
                "« {} » envoie le plan « {plan} » ({}).",
                o.computer,
                size_text(o.bytes)
            ));
            if o.exists {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(trf!(
                        "A plan “{plan}” is already on this phone.",
                        "Un plan « {plan} » est déjà sur ce téléphone."
                    ))
                    .strong(),
                );
            }
            ui.add_space(12.0);
            let wide = egui::vec2(ui.available_width(), 44.0);
            if o.exists {
                if ui
                    .add(egui::Button::new(tr!("Replace it", "Le remplacer")).min_size(wide))
                    .on_hover_text(tr!("Its field notes are kept.", "Ses notes de terrain sont gardées."))
                    .clicked()
                {
                    decision = Some(Decision::Replace);
                }
                if ui.add(egui::Button::new(tr!("Keep both", "Garder les deux")).min_size(wide)).clicked() {
                    decision = Some(Decision::Copy);
                }
            } else if ui.add(egui::Button::new(tr!("Accept", "Accepter")).min_size(wide)).clicked() {
                decision = Some(Decision::Replace);
            }
            if ui.add(egui::Button::new(tr!("Refuse", "Refuser")).min_size(wide)).clicked() {
                decision = Some(Decision::Refuse);
            }
            if self.offers.len() > 1 {
                ui.weak(trf!("{} more waiting", "{} autre(s) en attente", self.offers.len() - 1));
            }
        });
        if let Some(d) = decision {
            self.answer_offer(d);
        }
    }

    /// Bandeau de la réception en cours.
    fn receive_panel(&mut self, ui: &mut egui::Ui) {
        let Some((name, part)) = &self.receiving else { return };
        ui.add_space(4.0);
        ui.label(egui::RichText::new(trf!("Receiving “{name}”", "Réception de « {name} »")).strong());
        ui.add(egui::ProgressBar::new(*part).show_percentage());
    }

    /// Aperçu : ouvre la recherche avec ces angles déjà relevés (un
    /// carrefour par liste, sans le couloir d'arrivée, ajouté tout seul ; on
    /// prend le premier couloir relevé de chaque carrefour).
    #[doc(hidden)]
    pub fn demo_search(&mut self, crossings: &[Vec<f32>]) {
        self.scan();
        for (i, angles) in crossings.iter().enumerate() {
            if i > 0 {
                // On prend le premier couloir du carrefour précédent.
                let first = if i == 1 { 0 } else { 1 };
                self.search.go_along(first);
            }
            for a in angles {
                self.search.add_bearing(*a);
            }
        }
        self.search.open = true;
        self.screen = Screen::Map;
    }

    /// Aperçu : ajoute une note de terrain au centre du plan et l'ouvre
    /// (`open`) ou reste sur la carte.
    #[doc(hidden)]
    pub fn demo_note(&mut self, text: &str, open: bool) {
        self.scan();
        let Some(o) = self.opened.as_mut() else { return };
        let pos = o.plan.bounds().map_or([0.0, 0.0], |(lo, hi)| [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]);
        let id = o.notes.add(pos, None, now_secs());
        if let Some(n) = o.notes.get_mut(id) {
            n.text = text.to_owned();
        }
        let _ = o.save_notes();
        if open {
            self.screen = Screen::Note(id);
        }
    }

    /// Aperçu : visible sur le réseau, sous ce nom.
    #[doc(hidden)]
    pub fn demo_visible(&mut self, name: &str) {
        *self.device_name.lock().unwrap() = name.to_owned();
        self.settings.visible = true;
        self.set_visible(true);
    }

    /// Oriente (ou non) la carte en continu selon la boussole.
    pub fn set_follow_compass(&mut self, on: bool) {
        self.follow_compass = on;
        if !on {
            self.view.rotate_to(0.0);
        }
    }

    fn toast(&mut self, text: &str) {
        self.toast = Some((text.to_owned(), Instant::now()));
    }

    /// Toucher la rose des vents : en mode suivi, le quitter (la carte garde
    /// son orientation) ; sinon, remettre le nord du plan en haut.
    fn compass_clicked(&mut self) {
        if self.follow_compass {
            self.follow_compass = false;
            self.toast(tr!("Compass released", "Boussole lâchée"));
        } else if self.view.is_rotated() {
            self.view.rotate_to(0.0);
            self.toast(tr!("North up", "Nord en haut"));
        } else {
            self.toast(tr!("Long press: follow the compass", "Appui long : suivre la boussole"));
        }
    }

    /// Appui long sur la rose des vents : la carte suit la boussole.
    fn compass_long_pressed(&mut self, heading: Option<Heading>) {
        if heading.is_some() {
            self.follow_compass = true;
            self.toast(tr!("Map follows the compass", "Carte orientée selon la boussole"));
        } else {
            self.toast(tr!("Compass unavailable", "Boussole indisponible"));
        }
    }

    /// Bouton « retour » d'Android : remonte d'un écran, sinon défait la
    /// sélection ou le placement d'une note, sinon quitte l'écran.
    fn back(&mut self, ctx: &egui::Context) {
        match self.screen {
            Screen::Photo(id, _) => self.screen = Screen::Note(id),
            Screen::Note(_) | Screen::Settings => self.screen = Screen::Map,
            Screen::Map if self.pin.is_some() => self.pin = None,
            Screen::Map if self.selected.is_some() => self.selected = None,
            Screen::Map if self.search.open => self.search.open = false,
            Screen::Map => match &self.platform.leave {
                Some(leave) => leave(),
                None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            },
        }
    }

    /// Détails de l'élément sélectionné ; renvoie la note de terrain à ouvrir.
    fn details(&mut self, ui: &mut egui::Ui, o: &Opened) -> Option<u32> {
        let plan = &o.display;
        let mut open_note = None;
        match self.selected {
            Some(Item::Node(id)) => {
                let node = plan.node(id)?;
                ui.heading(node_name(plan, id));
                if node.area.is_some() {
                    ui.weak(tr!("Room", "Salle"));
                }
                if !node.description.is_empty() {
                    ui.label(&node.description);
                }
                let mut exits: Vec<_> =
                    plan.edges.iter().filter_map(|e| Some((e.other(id)?, plan.edge_bearing(e, id)?, e.kind))).collect();
                exits.sort_by(|x, y| x.1.total_cmp(&y.1));
                ui.label(egui::RichText::new(trf!("{} exits", "{} sorties", exits.len())).strong());
                for (other, bearing, kind) in exits {
                    let to = node_name(plan, other);
                    ui.horizontal(|ui| {
                        carto_ui::passage::swatch(ui, kind);
                        ui.label(format!("{bearing:>4.0}°   {to}"));
                    });
                }
                // Notes de terrain rattachées au nœud.
                for note in o.notes.for_node(id) {
                    let first_line = note.text.lines().next().unwrap_or("").to_owned();
                    let label = match (first_line.is_empty(), note.photos.len()) {
                        (true, 0) => tr!("Note", "Note").to_owned(),
                        (true, n) => trf!("Note ({n} photos)", "Note ({n} photos)"),
                        (false, 0) => first_line,
                        (false, n) => format!("{first_line} ({n})"),
                    };
                    if ui.add(egui::Button::new(label).min_size(egui::vec2(ui.available_width(), 36.0))).clicked() {
                        open_note = Some(note.id);
                    }
                }
            }
            Some(Item::Note(id)) => {
                let field = FieldNotes::from_display_id(id);
                if let Some(note) = plan.note(id) {
                    if note.text.is_empty() {
                        ui.weak(tr!("No text.", "Pas de texte."));
                    } else {
                        ui.label(&note.text);
                    }
                    // Vignettes des photos.
                    if !note.photos.is_empty() {
                        let ctx = ui.ctx().clone();
                        ui.horizontal(|ui| {
                            for name in note.photos.iter().take(4) {
                                if let Some(t) = self.photos.get(&ctx, name, THUMB_SIDE) {
                                    let s = t.size_vec2();
                                    ui.image((t.id(), s * (72.0 / s.y)));
                                }
                            }
                        });
                    }
                }
                if let Some(fid) = field
                    && ui
                        .add(
                            egui::Button::new(tr!("Open the note", "Ouvrir la note"))
                                .min_size(egui::vec2(ui.available_width(), 40.0)),
                        )
                        .clicked()
                {
                    open_note = Some(fid);
                }
            }
            Some(Item::Edge(a, b)) => {
                if let Some(e) = plan.edge(a, b) {
                    if !e.name.is_empty() {
                        ui.heading(&e.name);
                    }
                    ui.horizontal(|ui| {
                        carto_ui::passage::swatch(ui, e.kind);
                        ui.label(carto_ui::passage::label(e.kind));
                    });
                }
                if let (Some(ab), Some(ba)) = (plan.bearing(a, b), plan.bearing(b, a)) {
                    ui.label(format!("{} > {} : {ab:.0}°", node_name(plan, a), node_name(plan, b)));
                    ui.label(format!("{} > {} : {ba:.0}°", node_name(plan, b), node_name(plan, a)));
                }
            }
            None => {}
        }
        open_note
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 4.0);
            ui.heading(tr!("No plan yet", "Pas encore de plan"));
            ui.add_space(8.0);
            ui.label(tr!(
                "Prepare a plan in Cartographer on the computer, connect the phone (USB or wireless debugging) and click “Send to phone”.",
                "Préparez un plan dans Cartographer sur l'ordinateur, connectez le téléphone (USB ou débogage sans fil) et cliquez sur « Envoyer au téléphone »."
            ));
            ui.add_space(8.0);
            ui.weak(self.dir.display().to_string());
            ui.add_space(16.0);
            if self.platform.native.is_some() && self.import.is_none() {
                ui.label(tr!(
                    "Or open a map image stored on the phone (PNG, even a huge one): an empty plan is created on it.",
                    "Ou ouvrez une image de carte rangée sur le téléphone (PNG, même immense) : un plan vide est créé dessus."
                ));
                ui.add_space(8.0);
                if ui.button(tr!("Open a map image…", "Ouvrir une image de carte…")).clicked() {
                    self.ask_map();
                }
                ui.add_space(8.0);
            }
            if ui.button(tr!("Show the sample plan", "Voir le plan d'exemple")).clicked() {
                self.opened = Some(Opened::new(PathBuf::new(), SystemTime::UNIX_EPOCH, Plan::sample()));
            }
        });
    }

    fn map_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, heading: Option<Heading>) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            self.import_panel(ui);
            self.receive_panel(ui);
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.add_space(4.0);
        });

        let Some(opened) = self.opened.take() else {
            egui::CentralPanel::default().show(ui, |ui| self.empty_state(ui));
            return;
        };
        let mut open_note = None;
        if self.search.open {
            let native = self.platform.native.is_some();
            let action =
                egui::Panel::bottom("search").show(ui, |ui| self.search.ui(ui, &opened.display, heading, native)).inner;
            self.search_action(action);
        }
        if self.selected.is_some() {
            egui::Panel::bottom("details").show(ui, |ui| {
                ui.add_space(6.0);
                open_note = self.details(ui, &opened);
                ui.add_space(6.0);
            });
        }
        if self.follow_compass {
            match heading {
                // Nord du plan à l'écran (north_deg + rotation) = nord réel (-cap).
                Some(h) => self.view.rotation_deg = carto_core::geom::normalize_deg(-h.deg - opened.plan.north_deg),
                None => self.follow_compass = false,
            }
        }
        // Carte (tuiles ou image) : à côté du plan, si elle a été envoyée avec lui.
        let image_path = opened.plan.background.as_ref().map(|bg| bg.resolve(Some(&opened.path)));
        self.map.sync(ctx, image_path.as_deref());
        let has_map = !matches!(self.map.status(), LayerStatus::Empty | LayerStatus::NeedsTiles);
        let marks = self.search.marks();
        let highlights = self.search.highlights();
        let badges: Vec<NodeId> = opened.notes.notes.iter().filter_map(|n| n.node).collect();
        let mut new_note = None;
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let resp = PlanView::new(&opened.display, &mut self.view)
                .selected(self.selected.as_slice())
                .touch(true)
                .device_heading(heading.map(|h| h.deg))
                .compass_active(self.follow_compass)
                .marks(&marks)
                .highlights(&highlights)
                .badges(&badges)
                .pin(self.pin)
                .graph(self.show_graph)
                .labels(self.show_labels)
                .notes(self.show_notes)
                .map(self.show_background.then_some(&mut self.map))
                .show(ui);
            // Boutons posés sur la carte : ils prennent le toucher avant elle.
            // En haut à gauche : carte (si le plan en a une), graphe, textes,
            // annotations.
            let size = egui::vec2(40.0, 34.0);
            let mut at = resp.rect.min + egui::vec2(10.0, 10.0);
            let mut next = || {
                let r = egui::Rect::from_min_size(at, size);
                at.x += size.x + 6.0;
                r
            };
            if has_map
                && overlay_button(ui, next(), self.show_background, self.map.is_loading(), Overlay::Map).clicked()
            {
                self.show_background = !self.show_background;
                self.toast(if self.show_background {
                    tr!("Map image shown", "Image de la carte affichée")
                } else {
                    tr!("Map image hidden", "Image de la carte masquée")
                });
            }
            if overlay_button(ui, next(), self.show_graph, false, Overlay::Graph).clicked() {
                self.show_graph = !self.show_graph;
                if !self.show_graph && matches!(self.selected, Some(Item::Node(_) | Item::Edge(..))) {
                    self.selected = None;
                }
                self.toast(if self.show_graph {
                    tr!("Graph shown", "Graphe affiché")
                } else {
                    tr!("Graph hidden", "Graphe masqué")
                });
            }
            if overlay_button(ui, next(), self.show_labels, false, Overlay::Text).clicked() {
                self.show_labels = !self.show_labels;
                self.toast(if self.show_labels {
                    tr!("Names shown", "Noms affichés")
                } else {
                    tr!("Names hidden", "Noms masqués")
                });
            }
            if overlay_button(ui, next(), self.show_notes, false, Overlay::Notes).clicked() {
                self.show_notes = !self.show_notes;
                if !self.show_notes && matches!(self.selected, Some(Item::Note(_))) {
                    self.selected = None;
                }
                self.toast(if self.show_notes {
                    tr!("Notes shown", "Annotations affichées")
                } else {
                    tr!("Notes hidden", "Annotations masquées")
                });
            }
            // « + » : seulement quand un endroit (épingle) ou un nœud est choisi.
            let target_node = match self.selected {
                Some(Item::Node(id)) => Some(id),
                _ => None,
            };
            if let Some(pos) = self.pin.or(target_node.and_then(|id| opened.display.node(id)).map(|n| n.pos)) {
                let plus = egui::Rect::from_center_size(
                    resp.rect.right_bottom() - egui::vec2(48.0, 48.0),
                    egui::vec2(60.0, 60.0),
                );
                if round_plus_button(ui, plus, true).clicked() {
                    new_note = Some((pos, if self.pin.is_some() { None } else { target_node }));
                }
            }

            if resp.user_rotated && self.follow_compass {
                self.follow_compass = false;
            }
            if resp.compass_long_pressed {
                self.compass_long_pressed(heading);
            } else if resp.compass_clicked {
                self.compass_clicked();
            } else if resp.response.clicked() && self.search.open {
                // Recherche ouverte : toucher un élément le sélectionne (le
                // retoucher annule) ; toucher le vide défait la sélection,
                // puis referme la recherche. Pas d'épingle.
                match resp.hovered {
                    Some(item) if self.selected == Some(item) => self.selected = None,
                    Some(item) => self.selected = Some(item),
                    None if self.selected.is_some() => self.selected = None,
                    None => self.search.open = false,
                }
            } else if resp.response.clicked() {
                let tap = resp.response.interact_pointer_pos();
                let on_pin =
                    self.pin.zip(tap).is_some_and(|(p, t)| self.view.to_screen(resp.rect, p).distance(t) < 32.0);
                match resp.hovered {
                    // Toucher l'épingle l'annule.
                    _ if on_pin => self.pin = None,
                    // Toucher l'élément déjà choisi annule le choix.
                    Some(item) if self.selected == Some(item) => self.selected = None,
                    Some(item) => {
                        self.selected = Some(item);
                        self.pin = None;
                    }
                    // Dans le vide : défait la sélection s'il y en a une
                    // (sans épingle), sinon l'épingle va là.
                    None if self.selected.is_some() => self.selected = None,
                    None => self.pin = resp.pointer_plan,
                }
            }

            // Message : placement d'une note, message bref, ou conseil de calibration.
            let poor = heading.and_then(|h| h.accuracy_deg).is_some_and(|a| a > POOR_ACCURACY_DEG);
            let text = match &self.toast {
                Some((t, at)) if at.elapsed() < TOAST_FOR => Some(t.clone()),
                _ if poor => Some(
                    tr!(
                        "Imprecise compass: move the phone in a figure 8",
                        "Boussole imprécise : décrivez un 8 avec le téléphone"
                    )
                    .to_owned(),
                ),
                _ => None,
            };
            if let Some(text) = text {
                let rect = resp.rect;
                let painter = ui.painter_at(rect);
                let font = egui::FontId::proportional(15.0);
                let galley = painter.layout(text, font, ui.visuals().strong_text_color(), rect.width() - 140.0);
                let at = egui::pos2(rect.center().x, rect.bottom() - 24.0);
                let bg = egui::Align2::CENTER_BOTTOM.anchor_size(at, galley.size()).expand(10.0);
                painter.rect_filled(bg, 8.0, ui.visuals().window_fill.gamma_multiply(0.95));
                painter.galley(bg.min + egui::vec2(10.0, 10.0), galley, ui.visuals().strong_text_color());
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        });
        // `scan`/`open` ont pu ouvrir un autre plan entre-temps : on ne
        // remet l'ancien que si la place est libre.
        if self.opened.is_none() {
            self.opened = Some(opened);
        }
        if let Some((pos, node)) = new_note {
            self.add_note(pos, node);
        }
        if let Some(id) = open_note {
            self.screen = Screen::Note(id);
            self.confirm_delete = false;
        }
    }

    /// Textes rattachés aux nœuds (notes de terrain), pour la recherche par mot.
    fn node_texts(o: &Opened) -> Vec<(NodeId, String)> {
        o.notes.notes.iter().filter_map(|n| Some((n.node?, n.text.clone()))).collect()
    }

    fn search_action(&mut self, action: SearchAction) {
        match action {
            SearchAction::None => {}
            SearchAction::Close => self.search.open = false,
            SearchAction::AskQuery => {
                self.ask_text("query", tr!("Search", "Chercher"), "", false, false);
            }
            SearchAction::AskAngle => {
                self.ask_text("angle", tr!("Corridor direction (°)", "Direction du couloir (°)"), "", true, false)
            }
            SearchAction::Goto(pos, item) => {
                self.view.fly_to(pos);
                self.selected = item;
                self.pin = None;
            }
        }
    }
}

/// Bouton rond « + » (ajouter une note), accentué quand il est actif.
fn round_plus_button(ui: &mut egui::Ui, rect: egui::Rect, on: bool) -> egui::Response {
    let resp = ui.interact(rect, egui::Id::unique("map_plus_button"), egui::Sense::click());
    let painter = ui.painter_at(rect.expand(4.0));
    let accent = ui.visuals().selection.bg_fill;
    let fill = if on { accent } else { ui.visuals().window_fill };
    painter.circle(
        rect.center(),
        rect.width() / 2.0,
        fill,
        egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
    );
    let c = rect.center();
    let s = rect.width() * 0.22;
    let stroke = egui::Stroke::new(3.0, if on { egui::Color32::WHITE } else { ui.visuals().strong_text_color() });
    painter.line_segment([c - egui::vec2(s, 0.0), c + egui::vec2(s, 0.0)], stroke);
    painter.line_segment([c - egui::vec2(0.0, s), c + egui::vec2(0.0, s)], stroke);
    resp
}

#[derive(Clone, Copy)]
enum Overlay {
    /// Image de la carte : un cadre avec une montagne et un soleil.
    Map,
    /// Graphe : trois nœuds reliés.
    Graph,
    /// Textes : un « T ».
    Text,
    /// Annotations : une bulle de dialogue.
    Notes,
}

/// Petit bouton posé sur la carte, accentué quand ce qu'il montre est
/// affiché (`on`), atténué pendant un chargement.
fn overlay_button(ui: &mut egui::Ui, rect: egui::Rect, on: bool, loading: bool, icon: Overlay) -> egui::Response {
    let resp = ui.put(rect, egui::Button::new("").selected(on));
    let painter = ui.painter_at(rect);
    let color = if on { ui.visuals().selection.stroke.color } else { ui.visuals().text_color() };
    let color = if loading { color.gamma_multiply(0.4) } else { color };
    let stroke = egui::Stroke::new(2.0, color);
    let c = rect.center();
    let h = rect.height();
    match icon {
        Overlay::Map => {
            let frame = egui::Rect::from_center_size(c, egui::vec2(h * 0.75, h * 0.55));
            painter.rect_stroke(frame, 2.0, stroke, egui::StrokeKind::Middle);
            let (l, b, w, fh) = (frame.left(), frame.bottom(), frame.width(), frame.height());
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(l + w * 0.08, b - fh * 0.12),
                    egui::pos2(l + w * 0.38, b - fh * 0.62),
                    egui::pos2(l + w * 0.6, b - fh * 0.3),
                    egui::pos2(l + w * 0.75, b - fh * 0.48),
                    egui::pos2(l + w * 0.92, b - fh * 0.12),
                ],
                stroke,
            ));
            painter.circle_filled(egui::pos2(l + w * 0.75, frame.top() + fh * 0.28), fh * 0.11, color);
        }
        Overlay::Graph => {
            let r = h * 0.09;
            let p = [
                c + egui::vec2(-h * 0.3, h * 0.17),
                c + egui::vec2(-h * 0.02, -h * 0.2),
                c + egui::vec2(h * 0.3, h * 0.12),
            ];
            painter.line_segment([p[0], p[1]], stroke);
            painter.line_segment([p[1], p[2]], stroke);
            for q in p {
                painter.circle_filled(q, r, color);
            }
        }
        Overlay::Text => {
            // Un T dessiné : barre du haut et jambage.
            let (half, top, bottom) = (h * 0.24, c.y - h * 0.26, c.y + h * 0.28);
            let bar = egui::Stroke::new(3.0, color);
            painter.line_segment([egui::pos2(c.x - half, top), egui::pos2(c.x + half, top)], bar);
            painter.line_segment([egui::pos2(c.x, top), egui::pos2(c.x, bottom)], bar);
        }
        Overlay::Notes => {
            // Bulle de dialogue : un rectangle arrondi et sa pointe.
            let bubble = egui::Rect::from_center_size(c - egui::vec2(0.0, h * 0.06), egui::vec2(h * 0.72, h * 0.46));
            painter.rect_stroke(bubble, 5.0, stroke, egui::StrokeKind::Middle);
            let base = bubble.left_bottom() + egui::vec2(bubble.width() * 0.25, 0.0);
            painter.add(egui::Shape::line(
                vec![base, base + egui::vec2(-h * 0.06, h * 0.16), base + egui::vec2(h * 0.14, 0.0)],
                stroke,
            ));
        }
    }
    resp
}

#[derive(Clone, Copy)]
enum Icon {
    Gear,
    Search,
    Fit,
}

/// Bouton à icône dessinée (les polices embarquées d'egui n'ont pas les
/// symboles voulus).
fn icon_button(ui: &mut egui::Ui, icon: Icon, active: bool) -> egui::Response {
    let h = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Button) + 8.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(h * 1.3, h), egui::Sense::click());
    let visuals = ui.style().interact_selectable(&resp, active);
    let painter = ui.painter();
    painter.rect(rect, visuals.corner_radius, visuals.weak_bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
    let c = rect.center();
    let stroke = egui::Stroke::new(h * 0.07, visuals.fg_stroke.color);
    match icon {
        Icon::Gear => {
            let (outer, inner) = (h * 0.32, h * 0.23);
            let teeth = 8;
            let mut points = Vec::with_capacity(teeth * 4);
            for i in 0..teeth {
                let base = i as f32 / teeth as f32 * std::f32::consts::TAU;
                let step = std::f32::consts::TAU / teeth as f32;
                for (frac, r) in [(0.0, inner), (0.18, outer), (0.5, outer), (0.68, inner)] {
                    let a = base + frac * step;
                    points.push(c + egui::vec2(a.cos(), a.sin()) * r);
                }
            }
            painter.add(egui::Shape::closed_line(points, stroke));
            painter.circle_stroke(c, h * 0.1, stroke);
        }
        Icon::Search => {
            // Loupe.
            let lens = c + egui::vec2(-h * 0.06, -h * 0.06);
            painter.circle_stroke(lens, h * 0.2, stroke);
            let d = egui::vec2(1.0, 1.0).normalized();
            painter.line_segment([lens + d * h * 0.2, lens + d * h * 0.38], egui::Stroke::new(h * 0.1, stroke.color));
        }
        Icon::Fit => {
            // Quatre coins de cadre.
            let r = egui::Rect::from_center_size(c, egui::vec2(h * 0.6, h * 0.5));
            let l = h * 0.16;
            for (corner, dx, dy) in [
                (r.left_top(), 1.0, 1.0),
                (r.right_top(), -1.0, 1.0),
                (r.right_bottom(), -1.0, -1.0),
                (r.left_bottom(), 1.0, -1.0),
            ] {
                painter.line_segment([corner, corner + egui::vec2(dx * l, 0.0)], stroke);
                painter.line_segment([corner, corner + egui::vec2(0.0, dy * l)], stroke);
            }
        }
    }
    resp
}

impl eframe::App for PhoneApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.view.animate = self.settings.animations;
        self.view.snap = self.settings.snap_rotation;
        if self.last_scan.is_none_or(|t| t.elapsed() >= SCAN_EVERY) {
            self.scan();
        }
        ctx.request_repaint_after(SCAN_EVERY);
        self.poll_native(&ctx);
        self.poll_import();
        self.poll_reception();

        // L'appli dessine sur toute la fenêtre, barres système comprises :
        // on réserve leur place en haut et en bas.
        let (top, bottom) = self.system_bars(&ctx);
        for (id, size, at_top) in [("status_bar", top, true), ("nav_bar", bottom, false)] {
            if size > 0.0 {
                let panel = if at_top { egui::Panel::top(id) } else { egui::Panel::bottom(id) };
                panel.exact_size(size).frame(egui::Frame::NONE).show_separator_line(false).show(ui, |_| {});
            }
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack)) {
            self.back(&ctx);
        }
        let heading = self.platform.compass.as_ref().and_then(|c| c.heading());
        if self.platform.compass.is_some() && self.screen == Screen::Map {
            ctx.request_repaint_after(COMPASS_FRAME);
        }
        match self.screen {
            Screen::Settings => {
                egui::CentralPanel::default()
                    .show(ui, |ui| egui::ScrollArea::vertical().show(ui, |ui| self.settings(ui)));
            }
            Screen::Note(id) => {
                egui::CentralPanel::default()
                    .show(ui, |ui| egui::ScrollArea::vertical().show(ui, |ui| self.note_screen(ui, id)));
            }
            Screen::Photo(id, i) => {
                egui::CentralPanel::default().show(ui, |ui| self.photo_screen(ui, id, i));
            }
            Screen::Map => self.map_screen(ui, &ctx, heading),
        }
        self.remove_dialog(&ctx);
        self.offer_dialog(&ctx);
    }
}
