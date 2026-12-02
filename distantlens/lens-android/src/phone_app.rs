//! Interface du téléphone : visibilité sur le réseau, accord pour chaque
//! ordinateur, état de l'envoi, et réglages (langue, caméra, définition,
//! images par seconde, débit, ordinateurs toujours acceptés).
//!
//! Indépendante d'Android : elle tourne aussi sur ordinateur (aperçu, sans
//! caméra).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use lens_core::protocol::Connect;
use lens_core::settings::BITRATES_KBPS;
use lens_core::{CameraInfo, StreamSettings, camera};
use lens_ui::i18n::{self, Lang};
use lens_ui::{tr, trf};

use crate::server::{Decision, Event, Server, Shared};
use crate::source::VideoSource;

/// Hauteur des boutons, assez grande pour le doigt.
const TOUCH: f32 = 44.0;
/// Fréquence à laquelle on relève les nouvelles du serveur.
const POLL_EVERY: Duration = Duration::from_millis(250);

/// Ce que demande l'interface à Android en Java (absent dans l'aperçu).
pub trait Native: Send + Sync {
    /// La personne a autorisé l'appli à utiliser la caméra.
    fn camera_allowed(&self) -> bool;
    /// Demande l'autorisation d'utiliser la caméra.
    fn ask_camera(&self);
    /// Garde l'écran allumé (envoi en cours) ou non.
    fn keep_screen_on(&self, on: bool);
    /// Rotation du téléphone en degrés, sens horaire (0 : tenu droit) ;
    /// `None` tant qu'elle est inconnue.
    fn device_orientation(&self) -> Option<u32>;
}

/// Ce que la plateforme fournit à l'interface (rien dans l'aperçu).
#[derive(Default)]
pub struct Platform {
    /// Zone de la fenêtre hors barres système, en pixels : gauche, haut,
    /// droite, bas.
    pub content_rect: Option<Box<dyn Fn() -> [i32; 4]>>,
    /// Met l'appli en arrière-plan (bouton retour sur l'écran principal).
    pub leave: Option<Box<dyn Fn()>>,
    /// Nom de l'appareil, tel que choisi dans les paramètres d'Android.
    pub device_name: Option<String>,
    pub native: Option<Arc<dyn Native>>,
    /// Caméras et encodeur.
    pub source: Option<Arc<dyn VideoSource>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Settings,
}

/// Demande de connexion en attente de réponse.
struct Pending {
    computer: Connect,
    reply: SyncSender<Decision>,
}

pub struct PhoneApp {
    screen: Screen,
    platform: Platform,
    lang_file: Option<PathBuf>,
    /// Dossier des réglages (à côté du fichier de la langue).
    dir: Option<PathBuf>,
    shared: Arc<Shared>,
    /// Visible sur le réseau : on écoute.
    visible: bool,
    server: Option<Server>,
    listen_error: Option<String>,
    /// Ordinateur connecté.
    connected: Option<String>,
    /// Pourquoi la dernière connexion s'est terminée.
    ended: Option<String>,
    asks: Vec<Pending>,
    cameras: Vec<CameraInfo>,
    /// Autorisation de la caméra déjà demandée au lancement.
    asked_camera: bool,
}

/// Fichiers de réglages, dans le dossier de l'appli.
const STREAM_FILE: &str = "stream";
const TRUSTED_FILE: &str = "trusted";
const OPTIONS_FILE: &str = "options";

impl PhoneApp {
    pub fn new(cc: &eframe::CreationContext<'_>, lang_file: Option<PathBuf>, platform: Platform) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let dir = lang_file.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let read = |name: &str| dir.as_ref().and_then(|d| fs::read_to_string(d.join(name)).ok());
        let settings = read(STREAM_FILE).map(|t| StreamSettings::parse(&t)).unwrap_or_default();
        // Une ligne par ordinateur : « identifiant \t nom ».
        let trusted = read(TRUSTED_FILE)
            .map(|t| {
                t.lines()
                    .filter_map(|l| {
                        let (id, name) = l.split_once('\t').unwrap_or((l, ""));
                        (!id.trim().is_empty()).then(|| (id.trim().to_owned(), name.trim().to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let visible = read(OPTIONS_FILE).is_none_or(|t| !t.lines().any(|l| l.trim() == "visible=0"));
        let name = platform.device_name.clone().unwrap_or_else(|| "Distantlens".to_owned());
        let allowed = platform.native.as_ref().is_none_or(|n| n.camera_allowed());
        let shared = Arc::new(Shared {
            name: Mutex::new(name),
            settings: Mutex::new(settings),
            trusted: Mutex::new(trusted),
            camera_allowed: allowed.into(),
            orientation: AtomicU32::new(0),
        });
        // Façon dont le téléphone est tenu, relue souvent : l'ordinateur
        // redresse l'image en conséquence.
        if let Some(native) = platform.native.clone() {
            let shared = shared.clone();
            std::thread::spawn(move || {
                loop {
                    if let Some(deg) = native.device_orientation() {
                        shared.orientation.store(deg, Ordering::Relaxed);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            });
        }
        let mut app = PhoneApp {
            screen: Screen::Home,
            platform,
            lang_file,
            dir,
            shared,
            visible,
            server: None,
            listen_error: None,
            connected: None,
            ended: None,
            asks: vec![],
            cameras: vec![],
            asked_camera: false,
        };
        app.refresh_cameras();
        app.set_visible(visible, &cc.egui_ctx);
        app
    }

    /// Ouvre les réglages (aperçu).
    pub fn show_settings(&mut self) {
        self.screen = Screen::Settings;
    }

    fn write(&self, name: &str, text: String) {
        if let Some(dir) = &self.dir {
            let _ = fs::create_dir_all(dir);
            if let Err(e) = fs::write(dir.join(name), text) {
                log::warn!("{name}: {e}");
            }
        }
    }

    fn save_settings(&self) {
        let text = self.shared.settings.lock().unwrap().to_text();
        self.write(STREAM_FILE, text);
    }

    fn save_trusted(&self) {
        let text: String =
            self.shared.trusted.lock().unwrap().iter().map(|(id, name)| format!("{id}\t{name}\n")).collect();
        self.write(TRUSTED_FILE, text);
    }

    fn set_visible(&mut self, on: bool, ctx: &egui::Context) {
        self.visible = on;
        self.write(OPTIONS_FILE, format!("visible={}\n", u8::from(on)));
        if !on {
            self.server = None;
            self.connected = None;
            self.listen_error = None;
            return;
        }
        if self.server.is_none() {
            let ctx = ctx.clone();
            let source = self.platform.source.clone();
            self.server = Some(Server::start(self.shared.clone(), source, move || ctx.request_repaint()));
        }
    }

    fn refresh_cameras(&mut self) {
        if self.shared.camera_allowed.load(Ordering::Relaxed)
            && let Some(source) = &self.platform.source
        {
            self.cameras = source.cameras();
        }
    }

    /// Change les réglages depuis le téléphone : retenus, et appliqués à
    /// l'envoi en cours.
    fn change_settings(&mut self, s: StreamSettings) {
        let s = s.fit(&self.cameras);
        *self.shared.settings.lock().unwrap() = s.clone();
        self.save_settings();
        if let Some(server) = &self.server {
            server.apply(s);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        // Autorisation de la caméra : demandée une fois au lancement, puis
        // surveillée (la personne répond dans une boîte d'Android).
        if let Some(native) = self.platform.native.clone() {
            let allowed = native.camera_allowed();
            if allowed && !self.shared.camera_allowed.swap(true, Ordering::Relaxed) {
                self.refresh_cameras();
            }
            if !allowed && !self.asked_camera {
                self.asked_camera = true;
                native.ask_camera();
            }
        }
        let mut events = vec![];
        if let Some(server) = &self.server {
            while let Some(e) = server.poll() {
                events.push(e);
            }
        }
        for event in events {
            match event {
                Event::Ask { computer, reply } => self.asks.push(Pending { computer, reply }),
                Event::Connected(name) => {
                    self.connected = Some(name);
                    self.ended = None;
                }
                Event::Settings(_) => self.save_settings(),
                Event::Ended(reason) => {
                    self.connected = None;
                    self.ended = reason;
                }
                Event::Failed(e) => self.listen_error = Some(e),
            }
        }
        if let Some(native) = &self.platform.native {
            native.keep_screen_on(self.connected.is_some());
        }
        ctx.request_repaint_after(POLL_EVERY);
    }

    /// Hauteur des barres système en haut et en bas, en points : l'appli
    /// dessine sur toute la fenêtre, on leur réserve leur place.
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

    fn back(&mut self, ctx: &egui::Context) {
        match self.screen {
            Screen::Settings => self.screen = Screen::Home,
            Screen::Home => match &self.platform.leave {
                Some(leave) => leave(),
                None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            },
        }
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        let row = egui::vec2(ui.available_width(), TOUCH);
        ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.heading("Distantlens");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if gear_button(ui).on_hover_text(tr!("Settings", "Réglages")).clicked() {
                    self.refresh_cameras();
                    self.screen = Screen::Settings;
                }
            });
        });
        ui.separator();
        ui.add_space(12.0);

        if !self.shared.camera_allowed.load(Ordering::Relaxed) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr!("Distantlens is not allowed to use the camera.", "Distantlens n'a pas accès à la caméra."),
            );
            if let Some(native) = &self.platform.native
                && action(ui, tr!("Allow the camera", "Autoriser la caméra"))
            {
                native.ask_camera();
            }
            ui.add_space(12.0);
        }

        let name = self.shared.name.lock().unwrap().clone();
        ui.label(trf!("This phone: {}", "Ce téléphone : {}", name));
        ui.add_space(8.0);
        if choice(ui, self.visible, tr!("Visible on the network", "Visible sur le réseau")) {
            let on = !self.visible;
            let ctx = ui.ctx().clone();
            self.set_visible(on, &ctx);
        }
        if self.visible {
            match (&self.listen_error, lens_core::net::local_ipv4()) {
                (Some(e), _) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        trf!("Cannot listen: {e}", "Écoute impossible : {e}"),
                    );
                }
                (None, Some(ip)) => {
                    ui.weak(trf!("Address: {ip}, port {}", "Adresse : {ip}, port {}", lens_core::PORT));
                }
                (None, None) => {
                    ui.weak(tr!(
                        "No Wi-Fi network (adb still works).",
                        "Pas de réseau Wi-Fi (adb fonctionne quand même)."
                    ));
                }
            }
        } else {
            ui.weak(tr!(
                "The computer cannot connect while the phone is not visible.",
                "L'ordinateur ne peut pas se connecter tant que le téléphone n'est pas visible."
            ));
        }
        ui.add_space(20.0);

        let settings = self.shared.settings.lock().unwrap().clone();
        let cam_label = camera::pick(&self.cameras, &settings.camera)
            .map(|c| lens_ui::camera_label(&self.cameras, c))
            .unwrap_or_else(|| tr!("Camera", "Caméra").to_owned());
        match &self.connected {
            Some(computer) => {
                ui.label(egui::RichText::new(trf!("Connected to {computer}", "Connecté à {computer}")).strong());
                ui.label(format!("{cam_label} · {}", lens_ui::stream_summary(&settings)));
                ui.weak(tr!(
                    "Keep Distantlens open while sending: the screen stays on.",
                    "Gardez Distantlens ouverte pendant l'envoi : l'écran reste allumé."
                ));
                ui.add_space(8.0);
                if action(ui, tr!("Disconnect", "Déconnecter"))
                    && let Some(server) = &self.server
                {
                    server.disconnect();
                }
            }
            None => {
                if self.visible {
                    ui.label(tr!("Waiting for the computer…", "En attente de l'ordinateur…"));
                }
                ui.weak(format!("{cam_label} · {}", lens_ui::stream_summary(&settings)));
                if let Some(reason) = &self.ended {
                    ui.add_space(8.0);
                    ui.colored_label(ui.visuals().warn_fg_color, reason);
                }
            }
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Back", "Retour")).clicked() {
                self.screen = Screen::Home;
            }
            ui.heading(tr!("Settings", "Réglages"));
        });
        ui.add_space(8.0);

        section(ui, tr!("Language", "Langue"));
        let current = i18n::current();
        for lang in Lang::ALL {
            if choice(ui, lang == current, lang.native_name()) {
                i18n::choose(lang, self.lang_file.as_deref());
            }
        }

        let s = self.shared.settings.lock().unwrap().clone();
        let mut wanted = s.clone();
        section(ui, tr!("Camera", "Caméra"));
        if self.cameras.is_empty() {
            ui.weak(tr!("No camera available.", "Aucune caméra disponible."));
        }
        let selected = camera::pick(&self.cameras, &s.camera).map(|c| c.id.clone());
        for cam in &self.cameras {
            if choice(ui, selected.as_deref() == Some(cam.id.as_str()), &lens_ui::camera_label(&self.cameras, cam)) {
                wanted.camera = cam.id.clone();
            }
        }

        if let Some(cam) = camera::pick(&self.cameras, &s.camera) {
            section(ui, tr!("Resolution", "Définition"));
            for (w, h) in cam.video_sizes() {
                if choice(ui, (s.width, s.height) == (w, h), &format!("{w}×{h}")) {
                    (wanted.width, wanted.height) = (w, h);
                }
            }
            section(ui, tr!("Frames per second", "Images par seconde"));
            ui.horizontal_wrapped(|ui| {
                for fps in cam.frame_rates() {
                    if small_choice(ui, s.fps == fps, &fps.to_string()) {
                        wanted.fps = fps;
                    }
                }
            });
        }

        section(ui, tr!("Bitrate (quality)", "Débit (qualité)"));
        ui.horizontal_wrapped(|ui| {
            for &kbps in BITRATES_KBPS {
                if small_choice(ui, s.bitrate_kbps == kbps, &format!("{} Mbit/s", kbps / 1000)) {
                    wanted.bitrate_kbps = kbps;
                }
            }
        });
        ui.weak(tr!(
            "Higher is sharper, but needs a good Wi-Fi.",
            "Plus élevé : image plus nette, mais il faut un bon Wi-Fi."
        ));
        if wanted != s {
            self.change_settings(wanted);
        }

        section(ui, tr!("Computers always accepted", "Ordinateurs toujours acceptés"));
        let trusted = self.shared.trusted.lock().unwrap().clone();
        if trusted.is_empty() {
            ui.weak(tr!("None: each connection is asked.", "Aucun : chaque connexion est demandée."));
        }
        let mut forget = None;
        for (id, name) in &trusted {
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(tr!("Forget", "Oublier")).min_size(egui::vec2(0.0, TOUCH))).clicked() {
                    forget = Some(id.clone());
                }
                ui.label(if name.is_empty() { id } else { name });
            });
        }
        if let Some(id) = forget {
            self.shared.trusted.lock().unwrap().retain(|(t, _)| *t != id);
            self.save_trusted();
        }
    }

    /// Boîte de demande de connexion.
    fn ask_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.asks.first() else { return };
        let mut decision = None;
        egui::Modal::new(egui::Id::unique("ask")).show(ctx, |ui| {
            ui.set_width(ui.available_width().min(360.0));
            ui.heading(tr!("Connection request", "Demande de connexion"));
            ui.add_space(8.0);
            ui.label(trf!(
                "“{}” wants to use this phone's camera.",
                "« {} » veut utiliser la caméra de ce téléphone.",
                pending.computer.name
            ));
            ui.add_space(12.0);
            if action(ui, tr!("Accept", "Accepter")) {
                decision = Some(Decision::Accept);
            }
            ui.add_space(4.0);
            if action(ui, tr!("Always accept this computer", "Toujours accepter cet ordinateur")) {
                decision = Some(Decision::Always);
            }
            ui.add_space(4.0);
            if action(ui, tr!("Refuse", "Refuser")) {
                decision = Some(Decision::Refuse);
            }
        });
        if let Some(d) = decision {
            let pending = self.asks.remove(0);
            if d == Decision::Always {
                let c = &pending.computer;
                let mut trusted = self.shared.trusted.lock().unwrap();
                trusted.retain(|(id, _)| *id != c.id);
                trusted.push((c.id.clone(), c.name.clone()));
                drop(trusted);
                self.save_trusted();
            }
            let accept = if d == Decision::Refuse { Decision::Refuse } else { Decision::Accept };
            let _ = pending.reply.try_send(accept);
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(16.0);
    ui.label(egui::RichText::new(title).strong());
}

/// Choix sur toute la largeur ; `true` si on vient de le toucher.
fn choice(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let button = egui::Button::selectable(selected, label).min_size(egui::vec2(ui.available_width(), TOUCH));
    ui.add(button).clicked()
}

/// Bouton d'action sur toute la largeur ; `true` si on vient de le toucher.
fn action(ui: &mut egui::Ui, label: &str) -> bool {
    let button = egui::Button::new(label).min_size(egui::vec2(ui.available_width(), TOUCH));
    ui.add(button).clicked()
}

/// Petit choix, plusieurs par ligne.
fn small_choice(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    ui.add(egui::Button::selectable(selected, label).min_size(egui::vec2(TOUCH * 1.6, TOUCH))).clicked()
}

/// Bouton engrenage, à la taille du doigt.
fn gear_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(TOUCH, TOUCH), egui::Sense::click());
    let visuals = ui.style().interact(&resp);
    ui.painter().rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
    lens_ui::paint_gear(ui.painter(), rect.center(), TOUCH * 0.3, visuals.fg_stroke.color);
    resp
}

impl eframe::App for PhoneApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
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
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.screen {
                Screen::Home => self.home(ui),
                Screen::Settings => self.settings(ui),
            })
        });
        self.ask_dialog(&ctx);
    }
}
