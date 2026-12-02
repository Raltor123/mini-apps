//! Fenêtre de bureau : un client du service (voir [`crate::service`]), qui
//! le lance s'il ne tourne pas. Aperçu de l'image, choix du téléphone,
//! réglages du téléphone (une fois connecté) et de la webcam. La fermer ne
//! coupe pas la webcam.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use lens_core::settings::BITRATES_KBPS;
use lens_core::{CameraInfo, StreamSettings, camera};
use lens_ui::{tr, trf};

use crate::frame::Yuv420;
use crate::ipc;
use crate::service::{Phase, State};

/// Temps laissé au service pour démarrer.
const SERVICE_START: Duration = Duration::from_secs(5);

/// Téléphone trouvé par le service.
struct Found {
    key: String,
    name: String,
    /// L'appli écoute (sinon : par adb, elle sera lancée).
    listening: bool,
}

pub struct App {
    lang_file: Option<PathBuf>,
    /// Connexion au service : pour écrire, et les messages reçus.
    link: Option<(UnixStream, Receiver<ipc::Message>)>,
    /// Service lancé par nous, à cet instant.
    spawned: Option<Instant>,
    link_error: Option<String>,
    state: State,
    phones: Vec<Found>,
    cameras: Vec<CameraInfo>,
    settings: Option<StreamSettings>,
    preview: Option<egui::TextureHandle>,
    /// Dernière image d'aperçu reçue, déjà convertie en RGB par le fil de
    /// lecture (seule la plus récente est gardée).
    incoming_preview: Arc<Mutex<Option<egui::ColorImage>>>,
    /// Dernière image d'aperçu reçue.
    preview_at: Option<Instant>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, lang_file: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::System);
        let mut app = App {
            lang_file,
            link: None,
            spawned: None,
            link_error: None,
            state: State::default(),
            phones: vec![],
            cameras: vec![],
            settings: None,
            preview: None,
            incoming_preview: Arc::default(),
            preview_at: None,
        };
        app.connect(&cc.egui_ctx);
        app
    }

    /// Se connecte au service ; le lance s'il ne répond pas.
    fn connect(&mut self, ctx: &egui::Context) {
        let path = ipc::socket_path();
        match UnixStream::connect(&path) {
            Ok(stream) => {
                let (tx, rx) = channel();
                let Ok(read) = stream.try_clone() else { return };
                let ctx = ctx.clone();
                let slot = self.incoming_preview.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(read);
                    while let Ok(Some(msg)) = ipc::read(&mut reader) {
                        if msg.0 == ipc::PREVIEW {
                            if let Some(image) = preview_image(&msg.1) {
                                *slot.lock().unwrap() = Some(image);
                                ctx.request_repaint();
                            }
                            continue;
                        }
                        if tx.send(msg).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    let _ = tx.send((0, vec![])); // fin : le service s'est arrêté
                    ctx.request_repaint();
                });
                self.link = Some((stream, rx));
                self.link_error = None;
                self.send(ipc::WANT_PREVIEW, b"1");
                if self.state.phase == Phase::Idle {
                    self.send(ipc::DISCOVER, b"");
                }
            }
            Err(_) if self.spawned.is_none() => {
                self.spawned = Some(Instant::now());
                if let Err(e) = spawn_service() {
                    self.link_error = Some(e);
                }
            }
            Err(e) => {
                if self.spawned.is_some_and(|t| t.elapsed() > SERVICE_START) {
                    self.link_error = Some(trf!(
                        "The background service does not start ({e}).",
                        "Le service d'arrière-plan ne démarre pas ({e})."
                    ));
                }
            }
        }
    }

    fn send(&mut self, kind: u8, body: &[u8]) {
        if let Some((stream, _)) = &mut self.link
            && ipc::write(stream, kind, body).is_err()
        {
            self.link = None;
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.link.is_none() {
            self.connect(ctx);
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        }
        let mut lost = false;
        let messages: Vec<ipc::Message> = self.link.as_ref().map(|(_, rx)| rx.try_iter().collect()).unwrap_or_default();
        for (kind, body) in messages {
            let text = || String::from_utf8_lossy(&body).into_owned();
            match kind {
                0 => lost = true,
                ipc::STATE => self.state = State::parse(&text()),
                ipc::PHONES => {
                    self.phones = text()
                        .lines()
                        .filter_map(|l| {
                            let f: Vec<&str> = l.split('\t').collect();
                            (f.len() >= 3).then(|| Found {
                                key: f[0].to_owned(),
                                name: f[1].to_owned(),
                                listening: f[2] == "1",
                            })
                        })
                        .collect();
                }
                ipc::CAMERAS => self.cameras = camera::parse_text(&text()),
                ipc::SETTINGS => {
                    let t = text();
                    self.settings = (!t.trim().is_empty()).then(|| StreamSettings::parse(&t));
                }
                _ => {}
            }
        }
        if let Some(image) = self.incoming_preview.lock().unwrap().take() {
            match &mut self.preview {
                Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                None => self.preview = Some(ctx.load_texture("preview", image, egui::TextureOptions::LINEAR)),
            }
            self.preview_at = Some(Instant::now());
        }
        if lost {
            self.link = None;
            self.spawned = None;
            self.state = State::default();
        }
        // Les mesures (images/s) changent sans cesse : on suit à la seconde.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn status_text(&self) -> String {
        let s = &self.state;
        match s.phase {
            Phase::Idle => tr!("No phone", "Aucun téléphone").to_owned(),
            Phase::Connecting => {
                trf!("Connecting to {}… (accept on the phone)", "Connexion à {}… (acceptez sur le téléphone)", s.phone)
            }
            Phase::Streaming if s.fps > 0.0 && s.dropped > 0 => trf!(
                "{} · {:.0} fps · {} frames skipped: this computer cannot keep up",
                "{} · {:.0} im/s · {} images sautées : l'ordinateur ne suit pas",
                s.phone,
                s.fps,
                s.dropped
            ),
            Phase::Streaming if s.fps > 0.0 => {
                trf!("{} · {:.0} fps · {:.1} Mbit/s", "{} · {:.0} im/s · {:.1} Mbit/s", s.phone, s.fps, s.kbps / 1000.0)
            }
            Phase::Streaming => trf!("Connected to {}", "Connecté à {}", s.phone),
            Phase::Retrying => trf!("Reconnecting to {}…", "Reconnexion à {}…", s.phone),
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Distantlens");
            ui.separator();
            ui.label(self.status_text());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut quit = false;
                lens_ui::settings_button(ui, |ui| {
                    lens_ui::language_choice(ui, self.lang_file.as_deref());
                    ui.separator();
                    ui.label(egui::RichText::new(tr!("Background service", "Service d'arrière-plan")).strong());
                    ui.weak(tr!(
                        "It keeps the webcam running when this window is closed.",
                        "Il garde la webcam quand cette fenêtre est fermée."
                    ));
                    if ui.button(tr!("Stop it (and the webcam)", "L'arrêter (et la webcam)")).clicked() {
                        quit = true;
                    }
                });
                if quit {
                    self.send(ipc::QUIT, b"");
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }

    fn phone_section(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr!("Phone", "Téléphone"));
        let s = self.state.clone();
        if !s.target.is_empty() {
            ui.label(egui::RichText::new(&s.phone).strong());
            ui.weak(&s.via);
            match s.phase {
                Phase::Idle => {
                    if ui.button(tr!("Connect", "Connecter")).clicked() {
                        self.send(ipc::CONNECT, format!("{}\t{}", s.target, s.phone).as_bytes());
                    }
                }
                _ => {
                    if ui.button(tr!("Disconnect", "Déconnecter")).clicked() {
                        self.send(ipc::DISCONNECT, b"");
                    }
                }
            }
        }
        if !s.message.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, &s.message);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(tr!("Phones found", "Téléphones trouvés"));
            if s.searching {
                ui.spinner();
            } else if ui.small_button(tr!("Search", "Chercher")).clicked() {
                self.send(ipc::DISCOVER, b"");
            }
        });
        if self.phones.is_empty() && !s.searching {
            ui.weak(tr!(
                "None: open Distantlens on the phone (“Visible on the network”), or connect it with adb.",
                "Aucun : ouvrez Distantlens sur le téléphone (« Visible sur le réseau »), ou branchez-le avec adb."
            ));
        }
        let mut connect = None;
        for p in &self.phones {
            ui.horizontal(|ui| {
                let current = p.key == s.target && s.phase != Phase::Idle;
                ui.add_enabled_ui(!current, |ui| {
                    if ui.button(tr!("Connect", "Connecter")).clicked() {
                        connect = Some(format!("{}\t{}", p.key, p.name));
                    }
                });
                let via = if p.key.starts_with("adb") { "adb" } else { "Wi-Fi" };
                ui.label(format!("{} ({via})", p.name));
                if !p.listening {
                    ui.weak(tr!("app closed", "appli fermée"));
                }
            });
        }
        if let Some(c) = connect {
            self.send(ipc::CONNECT, c.as_bytes());
        }
    }

    /// Réglages du téléphone, une fois connecté.
    fn phone_settings(&mut self, ui: &mut egui::Ui) {
        let (Some(s), false) = (self.settings.clone(), self.cameras.is_empty()) else { return };
        if self.state.phase != Phase::Streaming {
            return;
        }
        ui.heading(tr!("Phone settings", "Réglages du téléphone"));
        let mut wanted = s.clone();
        let cams = self.cameras.clone();
        let current = camera::pick(&cams, &s.camera);
        let label = |c: &CameraInfo| lens_ui::camera_label(&cams, c);
        egui::ComboBox::from_label(tr!("Camera", "Caméra"))
            .selected_text(current.map(label).unwrap_or_default())
            .show_ui(ui, |ui| {
                for c in &cams {
                    ui.selectable_value(&mut wanted.camera, c.id.clone(), label(c));
                }
            });
        if let Some(cam) = current {
            let size = (s.width, s.height);
            let mut chosen = size;
            egui::ComboBox::from_label(tr!("Resolution", "Définition"))
                .selected_text(format!("{}×{}", size.0, size.1))
                .show_ui(ui, |ui| {
                    for (w, h) in cam.video_sizes() {
                        ui.selectable_value(&mut chosen, (w, h), format!("{w}×{h}"));
                    }
                });
            (wanted.width, wanted.height) = chosen;
            egui::ComboBox::from_label(tr!("Frames per second", "Images par seconde"))
                .selected_text(s.fps.to_string())
                .show_ui(ui, |ui| {
                    for fps in cam.frame_rates() {
                        ui.selectable_value(&mut wanted.fps, fps, fps.to_string());
                    }
                });
        }
        egui::ComboBox::from_label(tr!("Bitrate", "Débit"))
            .selected_text(format!("{} Mbit/s", s.bitrate_kbps / 1000))
            .show_ui(ui, |ui| {
                for &kbps in BITRATES_KBPS {
                    ui.selectable_value(&mut wanted.bitrate_kbps, kbps, format!("{} Mbit/s", kbps / 1000));
                }
            });
        if wanted != s {
            self.send(ipc::SETTINGS, wanted.to_text().as_bytes());
        }
    }

    fn webcam_section(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr!("Webcam", "Webcam"));
        let s = self.state.clone();
        if !s.device.is_empty() {
            ui.label(format!("{} · {}×{}", s.device, s.out_width, s.out_height));
            ui.weak(tr!(
                "Choose “Distantlens” as the camera in OBS, Firefox, Teams…",
                "Choisissez « Distantlens » comme caméra dans OBS, Firefox, Teams…"
            ));
        } else if s.device_error == "busy" {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr!(
                    "The virtual camera is in use by another program.",
                    "La caméra virtuelle est prise par un autre programme."
                ),
            );
        } else {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr!(
                    "No virtual camera: v4l2loopback is not loaded.",
                    "Pas de caméra virtuelle : v4l2loopback n'est pas chargé."
                ),
            );
            ui.weak(tr!(
                "Run once: make -C distantlens v4l2loopback",
                "À faire une fois : make -C distantlens v4l2loopback"
            ));
        }
        let (mut rotation, mut mirror) = (s.rotation, s.mirror);
        ui.horizontal(|ui| {
            ui.label(tr!("Rotation", "Rotation"));
            for (q, label) in [(0, "0°"), (1, "90°"), (2, "180°"), (3, "270°")] {
                ui.selectable_value(&mut rotation, q, label);
            }
        });
        ui.checkbox(&mut mirror, tr!("Mirror", "Miroir"));
        if (rotation, mirror) != (s.rotation, s.mirror) {
            self.send(ipc::OUTPUT, format!("rotation={rotation}\nmirror={}\n", u8::from(mirror)).as_bytes());
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let fresh = self.preview_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        match (&self.preview, fresh) {
            (Some(texture), true) => {
                let size = texture.size_vec2();
                let avail = ui.available_size();
                let scale = (avail.x / size.x).min(avail.y / size.y);
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Image::new((texture.id(), size * scale)));
                });
            }
            _ => {
                ui.centered_and_justified(|ui| {
                    let text = match &self.link_error {
                        Some(e) => e.clone(),
                        None if self.link.is_none() => tr!("Starting the service…", "Démarrage du service…").to_owned(),
                        None => match self.state.phase {
                            Phase::Streaming => tr!("Waiting for the image…", "En attente de l'image…").to_owned(),
                            _ => tr!(
                                "Choose a phone on the right. The webcam shows a waiting image meanwhile.",
                                "Choisissez un téléphone à droite. En attendant, la webcam montre une image d'attente."
                            )
                            .to_owned(),
                        },
                    };
                    ui.label(text);
                });
            }
        }
    }
}

/// Image d'aperçu envoyée par le service (largeur et hauteur en u16, puis
/// l'image I420), convertie pour egui.
fn preview_image(body: &[u8]) -> Option<egui::ColorImage> {
    let (head, data) = body.split_at_checked(4)?;
    let w = u16::from_be_bytes([head[0], head[1]]) as usize;
    let h = u16::from_be_bytes([head[2], head[3]]) as usize;
    if data.len() != Yuv420::len_for(w, h) || w == 0 || h == 0 {
        return None;
    }
    let frame = Yuv420 { width: w, height: h, data: data.to_vec() };
    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &frame.to_rgba()))
}

/// Lance le service, détaché de la fenêtre (son propre groupe de
/// processus : il survit à sa fermeture). Son journal va dans
/// `$XDG_RUNTIME_DIR/distantlens.log`.
fn spawn_service() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let log = ipc::socket_path().with_file_name("distantlens.log");
    let stderr = std::fs::File::create(&log).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    Command::new(exe)
        .arg("--service")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::right("side").resizable(false).exact_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(6.0);
                self.phone_section(ui);
                ui.add_space(6.0);
                ui.separator();
                self.phone_settings(ui);
                ui.add_space(6.0);
                ui.separator();
                self.webcam_section(ui);
                ui.add_space(12.0);
                ui.weak(tr!(
                    "Closing this window keeps the webcam running.",
                    "Fermer cette fenêtre ne coupe pas la webcam."
                ));
            });
        });
        egui::CentralPanel::default().show(ui, |ui| self.preview(ui));
    }
}
