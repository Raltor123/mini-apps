//! Le service, qui tourne en arrière-plan (`distantlens --service`) : il
//! garde la connexion au téléphone choisi (et s'y reconnecte), décode la
//! vidéo et l'écrit dans la caméra virtuelle. Sans téléphone, la caméra
//! virtuelle montre une image d'attente : elle reste visible des applis.
//!
//! La fenêtre n'en est qu'un client (voir [`crate::ipc`]) : la fermer ne
//! coupe pas la webcam.

use std::collections::VecDeque;
use std::fs;
use std::io::{self, BufReader};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lens_core::net::Session;
use lens_core::{CameraInfo, Frame, Packet, StreamSettings};
use lens_ui::{tr, trf};

use crate::decode::Decoder;
use crate::frame::Yuv420;
use crate::ipc;
use crate::phone::{self, Target};
use crate::tray::{Action, Tray};
use crate::v4l2::{self, Output};
use ksni::blocking::TrayMethods;

/// Où en est la connexion au téléphone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Aucun téléphone choisi.
    #[default]
    Idle,
    /// Connexion en cours (le téléphone demande peut-être l'accord).
    Connecting,
    Streaming,
    /// Connexion perdue : nouvel essai bientôt.
    Retrying,
}

impl Phase {
    fn code(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Connecting => "connecting",
            Phase::Streaming => "streaming",
            Phase::Retrying => "retrying",
        }
    }

    fn parse(s: &str) -> Phase {
        match s {
            "connecting" => Phase::Connecting,
            "streaming" => Phase::Streaming,
            "retrying" => Phase::Retrying,
            _ => Phase::Idle,
        }
    }
}

/// État du service, tel que la fenêtre le montre.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub phase: Phase,
    /// Téléphone choisi : clé ([`Target::key`]), nom, par où.
    pub target: String,
    pub phone: String,
    pub via: String,
    /// Dernier message (erreur, ou message du téléphone).
    pub message: String,
    /// Caméra virtuelle (`/dev/video10`), ou pourquoi il n'y en a pas.
    pub device: String,
    pub device_error: String,
    pub out_width: usize,
    pub out_height: usize,
    /// Images par seconde et débit mesurés.
    pub fps: f32,
    pub kbps: f32,
    /// Redresser l'image selon la façon dont le téléphone est tenu.
    pub auto_rotate: bool,
    /// Quarts de tour indiqués par le téléphone pour redresser l'image.
    pub phone_rotation: u32,
    /// Quarts de tour ajoutés à la main, miroir.
    pub rotation: u32,
    pub mirror: bool,
    /// Webcam en portrait plutôt qu'en paysage, quelle que soit la façon
    /// dont le téléphone est tenu.
    pub portrait: bool,
    /// Remplir le cadre de la webcam (en coupant ce qui dépasse) plutôt
    /// que montrer toute l'image avec des bandes noires.
    pub fill: bool,
    /// Recherche des téléphones en cours.
    pub searching: bool,
    /// Images sautées la dernière seconde (décodage en retard).
    pub dropped: u32,
}

/// Une ligne `clé=valeur` sans retour à la ligne dans la valeur.
fn line(key: &str, value: impl std::fmt::Display) -> String {
    format!("{key}={}\n", value.to_string().replace('\n', " "))
}

impl State {
    /// Quarts de tour appliqués à l'image : ceux du téléphone (s'ils sont
    /// suivis) plus ceux choisis à la main.
    pub fn total_rotation(&self) -> u32 {
        (if self.auto_rotate { self.phone_rotation } else { 0 } + self.rotation) % 4
    }

    /// État en une ligne (barre du haut, icône).
    pub fn status_text(&self) -> String {
        let s = self;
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

    pub fn to_text(&self) -> String {
        [
            line("phase", self.phase.code()),
            line("target", &self.target),
            line("phone", &self.phone),
            line("via", &self.via),
            line("message", &self.message),
            line("device", &self.device),
            line("device_error", &self.device_error),
            line("out", format!("{}x{}", self.out_width, self.out_height)),
            line("fps", format!("{:.1}", self.fps)),
            line("kbps", format!("{:.0}", self.kbps)),
            line("auto_rotate", u8::from(self.auto_rotate)),
            line("phone_rotation", self.phone_rotation),
            line("rotation", self.rotation),
            line("mirror", u8::from(self.mirror)),
            line("portrait", u8::from(self.portrait)),
            line("fill", u8::from(self.fill)),
            line("searching", u8::from(self.searching)),
            line("dropped", self.dropped),
        ]
        .concat()
    }

    pub fn parse(text: &str) -> State {
        let mut s = State::default();
        for (k, v) in ipc::key_values(text) {
            match k {
                "phase" => s.phase = Phase::parse(v),
                "target" => s.target = v.to_owned(),
                "phone" => s.phone = v.to_owned(),
                "via" => s.via = v.to_owned(),
                "message" => s.message = v.to_owned(),
                "device" => s.device = v.to_owned(),
                "device_error" => s.device_error = v.to_owned(),
                "out" => {
                    if let Some((w, h)) = v.split_once('x') {
                        s.out_width = w.parse().unwrap_or(0);
                        s.out_height = h.parse().unwrap_or(0);
                    }
                }
                "fps" => s.fps = v.parse().unwrap_or(0.0),
                "kbps" => s.kbps = v.parse().unwrap_or(0.0),
                "auto_rotate" => s.auto_rotate = v == "1",
                "phone_rotation" => s.phone_rotation = v.parse::<u32>().unwrap_or(0) % 4,
                "rotation" => s.rotation = v.parse::<u32>().unwrap_or(0) % 4,
                "mirror" => s.mirror = v == "1",
                "portrait" => s.portrait = v == "1",
                "fill" => s.fill = v == "1",
                "searching" => s.searching = v == "1",
                "dropped" => s.dropped = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        s
    }
}

/// Définition de la caméra virtuelle tant qu'aucun téléphone n'en a donné.
const DEFAULT_SIZE: (usize, usize) = (1280, 720);
/// Après cette durée sans image du téléphone, l'image d'attente reprend.
const STALE: Duration = Duration::from_secs(1);
/// Cadence de l'image d'attente.
const PLACEHOLDER_EVERY: Duration = Duration::from_millis(250);
/// Sans aucune donnée du téléphone pendant ce temps (alors qu'il envoyait
/// de la vidéo), la connexion est tenue pour perdue.
const SILENCE: Duration = Duration::from_secs(5);
/// Délai avant de réessayer de se connecter.
const RETRY_AFTER: Duration = Duration::from_secs(3);
/// Cadence maximale de l'aperçu, et sa largeur.
const PREVIEW_EVERY: Duration = Duration::from_millis(33);
const PREVIEW_WIDTH: usize = 640;
/// Retard toléré au décodage (temps d'attente du plus ancien paquet reçu)
/// avant de sauter à l'image clé suivante. Le Wi-Fi livre souvent
/// plusieurs images d'un coup : c'est l'attente qui compte, pas leur nombre.
const MAX_DELAY: Duration = Duration::from_millis(250);

struct Client {
    tx: SyncSender<(u8, Vec<u8>)>,
    preview: Arc<AtomicBool>,
}

/// La caméra virtuelle et ce qu'on y a écrit.
#[derive(Default)]
struct Out {
    output: Option<Output>,
    /// Dernière image du téléphone écrite.
    last_frame: Option<Instant>,
    /// Dernier essai d'ouverture (on ne réessaie pas à chaque image).
    last_try: Option<Instant>,
    /// Définition refusée par le périphérique (une appli le lit à une
    /// autre) : on ne la redemande pas tant que la définition voulue ne
    /// change pas.
    refused: Option<(usize, usize)>,
    placeholder: Option<Yuv420>,
}

struct Service {
    state: Mutex<State>,
    cameras: Mutex<Vec<CameraInfo>>,
    settings: Mutex<Option<StreamSettings>>,
    phones: Mutex<Vec<Target>>,
    clients: Mutex<Vec<Client>>,
    /// Pour écrire au téléphone (réglages, image clé) et couper la connexion.
    phone_stream: Mutex<Option<TcpStream>>,
    /// Téléphone auquel rester connecté.
    wanted: Mutex<Option<Target>>,
    wake: Condvar,
    out: Mutex<Out>,
    config_file: Option<PathBuf>,
    /// Icône dans la zone de notification, s'il y en a une.
    tray: Mutex<Option<ksni::blocking::Handle<Tray>>>,
}

impl Service {
    fn broadcast(&self, kind: u8, body: Vec<u8>) {
        self.clients.lock().unwrap().retain(|c| match c.tx.try_send((kind, body.clone())) {
            Ok(()) | Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        let state = {
            let mut s = self.state.lock().unwrap();
            let before = s.clone();
            f(&mut s);
            if *s == before {
                return;
            }
            s.clone()
        };
        self.broadcast(ipc::STATE, state.to_text().into_bytes());
        // L'icône ne suit pas les mesures (images/s…), qui changent sans
        // cesse : seulement l'état de la connexion.
        let calm = State { fps: 0.0, kbps: 0.0, dropped: 0, ..state };
        if let Some(tray) = &*self.tray.lock().unwrap() {
            tray.update(|t| {
                if t.state != calm {
                    t.state = calm;
                }
            });
        }
    }

    /// Arrête tout : les fenêtres ouvertes se ferment, la webcam s'éteint.
    fn quit(&self) -> ! {
        self.broadcast(ipc::QUIT, vec![]);
        std::thread::sleep(Duration::from_millis(300)); // le temps de l'envoyer
        let _ = fs::remove_file(ipc::socket_path());
        std::process::exit(0);
    }

    /// Ce que demande l'icône.
    fn tray_action(self: &Arc<Self>, action: Action) {
        match action {
            Action::Open => {
                // Une fenêtre déjà ouverte se montre ; sinon on en ouvre une.
                let open = self.clients.lock().unwrap().iter().any(|c| c.preview.load(Ordering::Relaxed));
                if open {
                    self.broadcast(ipc::RAISE, vec![]);
                } else if let Err(e) = open_window() {
                    eprintln!("distantlens: fenêtre : {e}");
                }
            }
            Action::Connect => {
                let s = self.state.lock().unwrap().clone();
                if let Some(t) = Target::from_key(&s.target, &s.phone) {
                    self.want(Some(t));
                }
            }
            Action::Disconnect => self.want(None),
            Action::Quit => self.quit(),
        }
    }

    fn save_config(&self) {
        let Some(file) = &self.config_file else { return };
        let s = self.state.lock().unwrap().clone();
        let auto = self.wanted.lock().unwrap().is_some();
        let text = [
            line("target", &s.target),
            line("phone", &s.phone),
            line("auto", u8::from(auto)),
            line("auto_rotate", u8::from(s.auto_rotate)),
            line("rotation", s.rotation),
            line("mirror", u8::from(s.mirror)),
            line("portrait", u8::from(s.portrait)),
            line("fill", u8::from(s.fill)),
        ]
        .concat();
        let _ = fs::create_dir_all(file.parent().unwrap());
        let _ = fs::write(file, text);
    }

    /// Définition de la caméra virtuelle : celle demandée au téléphone, en
    /// paysage (comme une webcam) ou en portrait si on l'a choisi. Elle ne
    /// change pas quand on tourne le téléphone (l'image y est mise à
    /// l'échelle) : les applis qui lisent la webcam supportent mal qu'elle
    /// change de définition.
    fn output_size(&self) -> (usize, usize) {
        let (w, h) =
            self.settings.lock().unwrap().as_ref().map_or(DEFAULT_SIZE, |s| (s.width as usize, s.height as usize));
        let (long, short) = (w.max(h) & !1, w.min(h) & !1);
        if self.state.lock().unwrap().portrait { (short, long) } else { (long, short) }
    }

    /// Écrit une image dans la caméra virtuelle (mise à l'échelle si elle
    /// n'a pas sa définition), en l'ouvrant ou en changeant sa définition
    /// si besoin.
    fn write_frame(&self, out: &mut Out, frame: &Yuv420) {
        let size = self.output_size();
        let current = out.output.as_ref().map(|o| (o.width, o.height));
        let retry = out.last_try.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        if current != Some(size) && retry {
            out.last_try = Some(Instant::now());
            self.open_output(out, size);
        }
        if let Some(o) = &mut out.output
            && let Err(e) = o.write(frame)
        {
            eprintln!("distantlens: {}: {e}", o.path.display());
            out.output = None;
            self.update(|s| {
                s.device.clear();
                s.device_error = e.to_string();
            });
        }
    }

    fn open_output(&self, out: &mut Out, (w, h): (usize, usize)) {
        // v4l2loopback fige la définition dès la première image écrite : pour
        // en changer, on referme et on rouvre. Jamais pendant qu'une appli
        // lit : elle resterait bloquée sur l'ancienne définition. On garde
        // alors celle en place (les images y sont mises à l'échelle) et on
        // ne redemande celle-ci que quand plus personne ne lit.
        if let Some(o) = &out.output
            && v4l2::used_by_others(&o.path)
        {
            if out.refused != Some((w, h)) {
                eprintln!("distantlens: {} est lue : définition {}×{} gardée", o.path.display(), o.width, o.height);
            }
            out.refused = Some((w, h));
            return;
        }
        let path = match out.output.take() {
            Some(o) => o.path,
            None => match v4l2::find_device() {
                Some(path) => path,
                None => {
                    self.update(|s| {
                        s.device.clear();
                        s.device_error = "v4l2loopback".into();
                    });
                    return;
                }
            },
        };
        match Output::open(&path, w, h) {
            Ok(o) => {
                if (o.width, o.height) != (w, h) {
                    eprintln!("distantlens: {} lue en {}×{} : définition gardée", path.display(), o.width, o.height);
                    out.refused = Some((w, h));
                }
                out.output = Some(o);
            }
            Err(e) => {
                eprintln!("distantlens: {}: {e}", path.display());
                let busy = e.raw_os_error() == Some(libc::EBUSY);
                self.update(|s| {
                    s.device.clear();
                    s.device_error = if busy { "busy".into() } else { e.to_string() };
                });
                return;
            }
        }
        if let Some(o) = &out.output {
            let (device, dw, dh) = (o.path.display().to_string(), o.width, o.height);
            self.update(|s| {
                s.device = device;
                s.device_error.clear();
                (s.out_width, s.out_height) = (dw, dh);
            });
        }
    }

    /// Image d'attente quand le téléphone n'envoie rien.
    fn placeholder_loop(self: Arc<Self>) {
        loop {
            std::thread::sleep(PLACEHOLDER_EVERY);
            let size = self.output_size();
            let mut out = self.out.lock().unwrap();
            if out.last_frame.is_some_and(|t| t.elapsed() < STALE) {
                continue;
            }
            let frame = match out.placeholder.take() {
                Some(p) if (p.width, p.height) == size => p,
                _ => Yuv420::placeholder(size.0, size.1),
            };
            self.write_frame(&mut out, &frame);
            out.placeholder = Some(frame);
        }
    }

    /// Reste connecté au téléphone voulu : connexion, session, nouvel essai.
    fn manager_loop(self: Arc<Self>) {
        let mut failures = 0u32;
        loop {
            let target = {
                let mut wanted = self.wanted.lock().unwrap();
                while wanted.is_none() {
                    wanted = self.wake.wait(wanted).unwrap();
                }
                wanted.clone().unwrap()
            };
            // Après deux échecs par le Wi-Fi, le téléphone a peut-être changé
            // d'adresse : on le cherche par son nom.
            let target = if failures >= 2 && matches!(target, Target::Wifi { .. }) {
                self.update(|s| s.searching = true);
                let found = phone::find_phones().into_iter().find(|p| p.name() == target.name());
                self.update(|s| s.searching = false);
                found.unwrap_or(target)
            } else {
                target
            };
            self.update(|s| {
                s.phase = Phase::Connecting;
                s.target = target.key();
                s.phone = target.name().to_owned();
                s.via = target.via();
                s.message.clear();
            });
            let result = phone::connect(&target, &phone::me());
            if self.wanted.lock().unwrap().as_ref().map(Target::key) != Some(target.key()) {
                continue; // changement d'avis pendant la connexion
            }
            match result {
                Ok(session) => {
                    failures = 0;
                    let name = session.phone_name.clone();
                    self.update(|s| {
                        s.phase = Phase::Streaming;
                        if !name.is_empty() {
                            s.phone = name;
                        }
                    });
                    self.save_config();
                    let end = self.session(session);
                    // Déconnecté à la demande : rien à réessayer.
                    let still_wanted = self.wanted.lock().unwrap().is_some();
                    self.update(|s| {
                        s.phase = if still_wanted { Phase::Retrying } else { Phase::Idle };
                        s.fps = 0.0;
                        s.dropped = 0;
                        s.kbps = 0.0;
                        s.message = if still_wanted { end.err().unwrap_or_default() } else { String::new() };
                    });
                }
                Err(phone::ConnectFailure::Refused(msg)) => {
                    *self.wanted.lock().unwrap() = None;
                    self.update(|s| {
                        s.phase = Phase::Idle;
                        s.message = msg;
                    });
                    self.save_config();
                    continue;
                }
                Err(phone::ConnectFailure::Other(msg)) => {
                    failures += 1;
                    self.update(|s| {
                        s.phase = Phase::Retrying;
                        s.message = msg;
                    });
                }
            }
            *self.phone_stream.lock().unwrap() = None;
            // Pause avant le prochain essai, écourtée si le choix change.
            let wanted = self.wanted.lock().unwrap();
            let _ = self.wake.wait_timeout(wanted, RETRY_AFTER).unwrap();
        }
    }

    /// Reçoit la vidéo du téléphone jusqu'à la fin de la connexion.
    ///
    /// Un fil lit le réseau sans arrêt, celui-ci décode. Si le décodage
    /// prend du retard, on saute à l'image clé suivante plutôt que de
    /// laisser le retard s'accumuler : la webcam reste en direct.
    fn session(&self, session: Session) -> Result<(), String> {
        let Session { stream, reader, .. } = session;
        *self.phone_stream.lock().unwrap() = stream.try_clone().ok();
        let (tx, rx) = channel::<Result<(Frame, Instant), String>>();
        std::thread::spawn(move || read_frames(reader, tx));
        let result = self.decode_loop(&rx);
        let _ = stream.shutdown(Shutdown::Both); // arrête le fil de lecture
        result
    }

    fn decode_loop(&self, rx: &Receiver<Result<(Frame, Instant), String>>) -> Result<(), String> {
        let mut decoder = Decoder::new()?;
        let mut last_data = Instant::now();
        let mut got_video = false;
        let mut last_key_request: Option<Instant> = None;
        let mut last_preview: Option<Instant> = None;
        // Paquets reçus pas encore décodés.
        let mut pending: VecDeque<(Packet, Instant)> = VecDeque::new();
        // En retard sans image clé en vue : on jette tout jusqu'à la prochaine.
        let mut skipping = false;
        let (mut frames, mut bytes, mut dropped, mut since) = (0u32, 0u64, 0u32, Instant::now());
        // Mesures détaillées (DISTANTLENS_DEBUG=1) : images produites par la
        // caméra (d'après leurs horodatages), reçues, et plus grands écarts.
        let debug = std::env::var_os("DISTANTLENS_DEBUG").is_some();
        let mut probe = Probe::default();
        let request_key = |last: &mut Option<Instant>| {
            if last.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                *last = Some(Instant::now());
                if let Some(s) = &*self.phone_stream.lock().unwrap() {
                    let _ = Frame::KeyFrame.write(&mut &*s);
                }
            }
        };
        loop {
            // Tout ce qui est arrivé ; on n'attend que si rien n'est en cours.
            let mut incoming = vec![];
            if pending.is_empty() {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(m) => incoming.push(m),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(tr!("Disconnected by the phone.", "Déconnecté par le téléphone.").into());
                    }
                }
            }
            incoming.extend(rx.try_iter());
            if self.wanted.lock().unwrap().is_none() {
                return Ok(());
            }
            if incoming.is_empty() && pending.is_empty() && got_video && last_data.elapsed() > SILENCE {
                return Err(tr!("The phone stopped sending.", "Le téléphone n'envoie plus rien.").into());
            }
            for m in incoming {
                let (frame, at) = m?;
                last_data = at;
                match frame {
                    Frame::Cameras(cams) => {
                        self.broadcast(ipc::CAMERAS, lens_core::camera::to_text(&cams).into_bytes());
                        *self.cameras.lock().unwrap() = cams;
                    }
                    Frame::Settings(s) => {
                        self.broadcast(ipc::SETTINGS, s.to_text().into_bytes());
                        *self.settings.lock().unwrap() = Some(s);
                    }
                    Frame::Message(m) => self.update(|s| s.message = m),
                    Frame::Rotation(q) => self.update(|s| s.phone_rotation = u32::from(q)),
                    Frame::Video(p) => {
                        got_video = true;
                        bytes += p.data.len() as u64;
                        if debug {
                            probe.packet(&p, at);
                        }
                        pending.push_back((p, at));
                    }
                    Frame::KeyFrame => {}
                }
            }
            // Trop de retard : on repart de la dernière image clé reçue, ou
            // on attend la prochaine.
            let late = pending.front().is_some_and(|(_, at)| at.elapsed() > MAX_DELAY);
            if late {
                let before = pending.len();
                match pending.iter().rposition(|(p, _)| p.key || p.config) {
                    Some(i) => drop(pending.drain(..i)),
                    None => {
                        pending.clear();
                        skipping = true;
                        request_key(&mut last_key_request);
                    }
                }
                dropped += (before - pending.len()) as u32;
            }
            if skipping {
                let before = pending.len();
                while pending.front().is_some_and(|(p, _)| !p.key && !p.config) {
                    pending.pop_front();
                }
                dropped += (before - pending.len()) as u32;
                skipping = pending.is_empty();
            }
            if let Some((p, _)) = pending.pop_front() {
                match decoder.decode(&p.data) {
                    Ok(Some(img)) => {
                        frames += 1;
                        let (rotation, mirror, fill) = {
                            let s = self.state.lock().unwrap();
                            (s.total_rotation(), s.mirror, s.fill)
                        };
                        // Image telle que la webcam la montre (l'aperçu aussi).
                        let (w, h) = self.output_size();
                        let img = img.transformed(rotation, mirror).scaled(w, h, fill);
                        {
                            let mut out = self.out.lock().unwrap();
                            self.write_frame(&mut out, &img);
                            out.last_frame = Some(Instant::now());
                        }
                        if last_preview.is_none_or(|t| t.elapsed() >= PREVIEW_EVERY) {
                            last_preview = Some(Instant::now());
                            self.send_preview(&img);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        // Flux pris en route ou paquet perdu : image clé.
                        if last_key_request.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                            eprintln!("distantlens: décodage : {e}");
                        }
                        request_key(&mut last_key_request);
                    }
                }
            }
            let elapsed = since.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let secs = elapsed.as_secs_f32();
                let (fps, kbps) = (frames as f32 / secs, bytes as f32 * 8.0 / 1000.0 / secs);
                if debug {
                    eprintln!("distantlens: {} · décodées {frames}", probe.report());
                    probe = Probe::default();
                }
                if dropped > 0 {
                    eprintln!("distantlens: en retard, {dropped} images sautées");
                }
                self.update(|s| {
                    s.fps = fps;
                    s.kbps = kbps;
                    s.dropped = dropped;
                    if fps > 0.0 {
                        s.message.clear(); // la vidéo passe : le dernier souci est réglé
                    }
                });
                (frames, bytes, dropped, since) = (0, 0, 0, Instant::now());
            }
        }
    }

    fn send_preview(&self, img: &Yuv420) {
        let wanted = self.clients.lock().unwrap().iter().any(|c| c.preview.load(Ordering::Relaxed));
        if !wanted {
            return;
        }
        let small = img.shrunk(PREVIEW_WIDTH);
        let mut body = Vec::with_capacity(4 + small.data.len());
        body.extend_from_slice(&(small.width as u16).to_be_bytes());
        body.extend_from_slice(&(small.height as u16).to_be_bytes());
        body.extend_from_slice(&small.data);
        for c in self.clients.lock().unwrap().iter().filter(|c| c.preview.load(Ordering::Relaxed)) {
            let _ = c.tx.try_send((ipc::PREVIEW, body.clone()));
        }
    }

    /// Change de téléphone voulu (ou plus aucun) et coupe la connexion en cours.
    fn want(&self, target: Option<Target>) {
        *self.wanted.lock().unwrap() = target.clone();
        if let Some(s) = self.phone_stream.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        self.wake.notify_all();
        if target.is_none() {
            self.update(|s| {
                s.phase = Phase::Idle;
                s.fps = 0.0;
                s.dropped = 0;
                s.kbps = 0.0;
                s.message.clear();
            });
            *self.cameras.lock().unwrap() = vec![];
            self.broadcast(ipc::CAMERAS, vec![]);
        }
        self.save_config();
    }

    fn handle(self: &Arc<Self>, kind: u8, body: &[u8], preview: &AtomicBool) {
        let text = String::from_utf8_lossy(body);
        match kind {
            ipc::DISCOVER => {
                let me = self.clone();
                std::thread::spawn(move || {
                    me.update(|s| s.searching = true);
                    let phones = phone::find_phones();
                    let text: String = phones
                        .iter()
                        .map(|p| {
                            let listening = !matches!(p, Target::Adb { listening: false, .. });
                            format!("{}\t{}\t{}\n", p.key(), p.name(), u8::from(listening))
                        })
                        .collect();
                    *me.phones.lock().unwrap() = phones;
                    me.broadcast(ipc::PHONES, text.into_bytes());
                    me.update(|s| s.searching = false);
                });
            }
            ipc::CONNECT => {
                let (key, name) = text.split_once('\t').unwrap_or((&text, ""));
                if let Some(t) = Target::from_key(key, name) {
                    self.want(Some(t));
                }
            }
            ipc::DISCONNECT => self.want(None),
            ipc::SETTINGS => {
                let s = StreamSettings::parse(&text);
                if let Some(stream) = &*self.phone_stream.lock().unwrap() {
                    let _ = Frame::Settings(s).write(&mut &*stream);
                }
            }
            ipc::OUTPUT => {
                self.update(|s| {
                    for (k, v) in ipc::key_values(&text) {
                        match k {
                            "auto_rotate" => s.auto_rotate = v == "1",
                            "rotation" => s.rotation = v.parse::<u32>().unwrap_or(0) % 4,
                            "mirror" => s.mirror = v == "1",
                            "portrait" => s.portrait = v == "1",
                            "fill" => s.fill = v == "1",
                            _ => {}
                        }
                    }
                });
                self.save_config();
            }
            ipc::WANT_PREVIEW => preview.store(body == b"1", Ordering::Relaxed),
            ipc::QUIT => self.quit(),
            _ => {}
        }
    }

    /// Une fenêtre connectée : on lui envoie l'état, puis on suit ses commandes.
    fn client(self: Arc<Self>, stream: UnixStream) {
        let (tx, rx) = sync_channel::<(u8, Vec<u8>)>(16);
        let preview = Arc::new(AtomicBool::new(false));
        let Ok(mut writer) = stream.try_clone() else { return };
        std::thread::spawn(move || {
            while let Ok((kind, body)) = rx.recv() {
                if ipc::write(&mut writer, kind, &body).is_err() {
                    return;
                }
            }
        });
        let phones: String =
            self.phones.lock().unwrap().iter().map(|p| format!("{}\t{}\t1\n", p.key(), p.name())).collect();
        let initial = [
            (ipc::STATE, self.state.lock().unwrap().to_text().into_bytes()),
            (ipc::PHONES, phones.into_bytes()),
            (ipc::CAMERAS, lens_core::camera::to_text(&self.cameras.lock().unwrap()).into_bytes()),
            (
                ipc::SETTINGS,
                self.settings.lock().unwrap().as_ref().map(|s| s.to_text()).unwrap_or_default().into_bytes(),
            ),
        ];
        for m in initial {
            let _ = tx.try_send(m);
        }
        self.clients.lock().unwrap().push(Client { tx, preview: preview.clone() });
        let mut reader = BufReader::new(stream);
        while let Ok(Some((kind, body))) = ipc::read(&mut reader) {
            self.handle(kind, &body, &preview);
        }
    }
}

/// Mesures sur les paquets vidéo reçus pendant une seconde.
#[derive(Default)]
struct Probe {
    count: u32,
    first_pts: Option<u64>,
    last_pts: Option<u64>,
    last_at: Option<Instant>,
    max_pts_gap_us: u64,
    max_arrival_gap: Duration,
}

impl Probe {
    fn packet(&mut self, p: &Packet, at: Instant) {
        if p.config && p.data.len() < 100 {
            return; // SPS/PPS seuls : pas une image
        }
        self.count += 1;
        if let Some(last) = self.last_pts {
            self.max_pts_gap_us = self.max_pts_gap_us.max(p.pts_us.saturating_sub(last));
        }
        if let Some(last) = self.last_at {
            self.max_arrival_gap = self.max_arrival_gap.max(at - last);
        }
        self.first_pts.get_or_insert(p.pts_us);
        (self.last_pts, self.last_at) = (Some(p.pts_us), Some(at));
    }

    fn report(&self) -> String {
        let span = self.last_pts.zip(self.first_pts).map_or(0, |(l, f)| l.saturating_sub(f));
        let camera_fps = if span > 0 { (self.count - 1) as f64 * 1e6 / span as f64 } else { 0.0 };
        format!(
            "reçues {} · caméra {camera_fps:.1} im/s (écart max {} ms) · arrivée écart max {} ms",
            self.count,
            self.max_pts_gap_us / 1000,
            self.max_arrival_gap.as_millis()
        )
    }
}

/// Lit les trames du téléphone et les passe au décodage, avec leur heure
/// d'arrivée, jusqu'à la fin de la connexion.
fn read_frames(mut reader: BufReader<TcpStream>, tx: Sender<Result<(Frame, Instant), String>>) {
    loop {
        let frame = match wait_for_data(&mut reader) {
            Ok(false) => continue,
            Ok(true) => match Frame::read(&mut reader) {
                Ok(Some(f)) => Ok((f, Instant::now())),
                Ok(None) => Err(tr!("Disconnected by the phone.", "Déconnecté par le téléphone.").into()),
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e),
        };
        let end = frame.is_err();
        if tx.send(frame).is_err() || end {
            return;
        }
    }
}

/// Attend que le téléphone envoie quelque chose (au plus une seconde) ;
/// `false` s'il n'a rien envoyé. Ne lit rien : les trames se lisent
/// ensuite d'un bloc, sans délai qui les couperait en deux.
fn wait_for_data(reader: &mut BufReader<TcpStream>) -> Result<bool, String> {
    if !reader.buffer().is_empty() {
        return Ok(true);
    }
    let stream = reader.get_ref();
    stream.set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
    let peeked = stream.peek(&mut [0u8; 1]);
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    match peeked {
        Ok(0) => Err(tr!("Disconnected by the phone.", "Déconnecté par le téléphone.").into()),
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// Ouvre la fenêtre (le même programme, sans argument), détachée du service.
fn open_window() -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    Command::new(std::env::current_exe()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

/// `distantlens --service`.
pub fn run() -> i32 {
    let path = ipc::socket_path();
    if UnixStream::connect(&path).is_ok() {
        eprintln!("distantlens: le service tourne déjà ({})", path.display());
        return 0;
    }
    let _ = fs::remove_file(&path);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("distantlens: {}: {e}", path.display());
            return 1;
        }
    };
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));

    let config_file = phone::config_dir().map(|d| d.join("service"));
    let config = config_file.as_deref().and_then(|f| fs::read_to_string(f).ok()).unwrap_or_default();
    let mut state = State::default();
    let (mut target, mut auto) = (None, false);
    let mut auto_rotate = None;
    let mut phone_name = String::new();
    for (k, v) in ipc::key_values(&config) {
        match k {
            "target" => target = Some(v.to_owned()),
            "phone" => phone_name = v.to_owned(),
            "auto" => auto = v == "1",
            "auto_rotate" => auto_rotate = Some(v == "1"),
            "rotation" => state.rotation = v.parse::<u32>().unwrap_or(0) % 4,
            "mirror" => state.mirror = v == "1",
            "portrait" => state.portrait = v == "1",
            "fill" => state.fill = v == "1",
            _ => {}
        }
    }
    // Par défaut l'image suit le téléphone. Une rotation choisie avant que
    // ce soit possible servait à compenser : elle n'a plus lieu d'être.
    state.auto_rotate = auto_rotate.unwrap_or(true);
    if auto_rotate.is_none() {
        state.rotation = 0;
    }
    let wanted = target.as_deref().and_then(|k| Target::from_key(k, &phone_name));
    if let Some(t) = &wanted {
        state.target = t.key();
        state.phone = t.name().to_owned();
        state.via = t.via();
    }
    let service = Arc::new(Service {
        state: Mutex::new(state),
        cameras: Mutex::new(vec![]),
        settings: Mutex::new(None),
        phones: Mutex::new(vec![]),
        clients: Mutex::new(vec![]),
        phone_stream: Mutex::new(None),
        wanted: Mutex::new(wanted.filter(|_| auto)),
        wake: Condvar::new(),
        out: Mutex::new(Out::default()),
        config_file,
        tray: Mutex::new(None),
    });
    let tray = Tray {
        state: service.state.lock().unwrap().clone(),
        lang_file: phone::config_dir().map(|d| d.join("language")),
        act: Arc::new({
            let s = service.clone();
            move |action| s.tray_action(action)
        }),
    };
    match tray.spawn() {
        Ok(handle) => *service.tray.lock().unwrap() = Some(handle),
        Err(e) => eprintln!("distantlens: pas d'icône dans la zone de notification ({e})"),
    }
    eprintln!("distantlens: service prêt ({})", path.display());
    std::thread::spawn({
        let s = service.clone();
        move || s.manager_loop()
    });
    std::thread::spawn({
        let s = service.clone();
        move || s.placeholder_loop()
    });
    for stream in listener.incoming().flatten() {
        let s = service.clone();
        std::thread::spawn(move || s.client(stream));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trip() {
        let s = State {
            phase: Phase::Streaming,
            target: "wifi 192.168.0.20:38742".into(),
            phone: "Galaxy S21".into(),
            via: "Wi-Fi 192.168.0.20".into(),
            message: "une\nligne".into(),
            device: "/dev/video10".into(),
            device_error: String::new(),
            out_width: 1280,
            out_height: 720,
            fps: 29.5,
            kbps: 5000.0,
            auto_rotate: true,
            phone_rotation: 3,
            rotation: 1,
            mirror: true,
            portrait: true,
            fill: true,
            searching: false,
            dropped: 3,
        };
        let back = State::parse(&s.to_text());
        assert_eq!(back, State { message: "une ligne".into(), ..s });
    }
}
