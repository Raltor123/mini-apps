//! Le téléphone attend l'ordinateur : tant qu'il est « visible sur le
//! réseau », un fil écoute sur [`lens_core::PORT`]. Chaque connexion doit être
//! acceptée par la personne (sauf ordinateur toujours accepté) ; ensuite la
//! session envoie les caméras, les réglages et la vidéo, et applique les
//! réglages demandés par l'ordinateur.

use std::io::{self, BufReader};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lens_core::net;
use lens_core::protocol::{Connect, DECIDE_TIMEOUT};
use lens_core::{CameraInfo, Frame, PORT, Packet, StreamSettings, camera};

use crate::source::{Running, VideoSource};

/// Réponse de la personne à une demande de connexion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Refuse,
    Accept,
    /// Accepter, et accepter cet ordinateur sans demander à l'avenir
    /// (l'interface l'ajoute à [`Shared::trusted`]).
    Always,
}

/// Ce qui arrive du serveur, pour l'interface.
pub enum Event {
    /// Un ordinateur demande à se connecter : répondre sur `reply`.
    Ask { computer: Connect, reply: SyncSender<Decision> },
    /// Connexion acceptée.
    Connected(String),
    /// Réglages appliqués (changés depuis l'ordinateur, ou ajustés à la caméra).
    Settings(StreamSettings),
    /// Fin de la connexion, avec la raison s'il y en a une.
    Ended(Option<String>),
    /// L'écoute a échoué (port pris…).
    Failed(String),
}

/// Commandes pour la session en cours.
enum Msg {
    Packet(Packet),
    CaptureError(String),
    Apply(StreamSettings),
    KeyFrame,
    /// L'ordinateur a raccroché.
    Closed,
    Stop,
}

/// Ce que partagent l'interface et le serveur.
pub struct Shared {
    /// Nom sous lequel le téléphone s'annonce.
    pub name: Mutex<String>,
    /// Réglages voulus (retenus sur le téléphone).
    pub settings: Mutex<StreamSettings>,
    /// Ordinateurs toujours acceptés : identifiant, nom.
    pub trusted: Mutex<Vec<(String, String)>>,
    /// Caméra autorisée par la personne.
    pub camera_allowed: AtomicBool,
    /// Rotation du téléphone en degrés, sens horaire (0 : tenu droit).
    pub orientation: AtomicU32,
}

/// Écoute en cours ; elle s'arrête (et coupe la session) quand on la lâche.
pub struct Server {
    rx: Receiver<Event>,
    stop: Arc<AtomicBool>,
    /// Session en cours : pour lui passer des commandes.
    session: Arc<Mutex<Option<SyncSender<Msg>>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(tx) = self.session.lock().unwrap().take() {
            let _ = tx.try_send(Msg::Stop);
        }
    }
}

/// Paquets vidéo en attente d'envoi au-delà desquels on saute des images
/// (réseau trop lent) jusqu'à la prochaine image clé.
const QUEUE: usize = 10;

impl Server {
    pub fn start(
        shared: Arc<Shared>,
        source: Option<Arc<dyn VideoSource>>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Server {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let session = Arc::new(Mutex::new(None));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let ctx = Context { tx, wake, shared, source, stop: stop.clone(), session: session.clone() };
        std::thread::spawn(move || {
            if let Err(e) = listen(&ctx) {
                log::error!("écoute : {e}");
                ctx.send(Event::Failed(e.to_string()));
            }
        });
        Server { rx, stop, session }
    }

    pub fn poll(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    /// Applique de nouveaux réglages à la session en cours, s'il y en a une.
    pub fn apply(&self, settings: StreamSettings) {
        if let Some(tx) = &*self.session.lock().unwrap() {
            let _ = tx.try_send(Msg::Apply(settings));
        }
    }

    /// Coupe la session en cours (l'écoute continue).
    pub fn disconnect(&self) {
        if let Some(tx) = self.session.lock().unwrap().take() {
            let _ = tx.try_send(Msg::Stop);
        }
    }
}

#[derive(Clone)]
struct Context {
    tx: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    shared: Arc<Shared>,
    source: Option<Arc<dyn VideoSource>>,
    stop: Arc<AtomicBool>,
    session: Arc<Mutex<Option<SyncSender<Msg>>>>,
}

impl Context {
    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        (self.wake)();
    }
}

fn listen(ctx: &Context) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    listener.set_nonblocking(true)?;
    log::info!("à l'écoute sur le port {PORT}");
    while !ctx.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                stream.set_nonblocking(false)?;
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    if let Err(e) = incoming(&ctx, stream) {
                        log::warn!("{peer} : {e}");
                    }
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Une connexion entrante : annonce, demande d'accord, puis session.
fn incoming(ctx: &Context, stream: TcpStream) -> io::Result<()> {
    let name = ctx.shared.name.lock().unwrap().clone();
    let busy = ctx.session.lock().unwrap().is_some();
    let answer = net::answer(&stream, &name, |computer| {
        if busy {
            return false; // un seul ordinateur à la fois
        }
        if ctx.shared.trusted.lock().unwrap().iter().any(|(id, _)| *id == computer.id) {
            return true;
        }
        let (reply, decision) = sync_channel(1);
        ctx.send(Event::Ask { computer: computer.clone(), reply });
        decision.recv_timeout(DECIDE_TIMEOUT).unwrap_or(Decision::Refuse) != Decision::Refuse
    })?;
    let Some((computer, reader)) = answer else { return Ok(()) };
    let (tx, rx) = sync_channel(QUEUE);
    {
        let mut slot = ctx.session.lock().unwrap();
        if slot.is_some() {
            return Ok(()); // un autre ordinateur est passé entre-temps
        }
        *slot = Some(tx.clone());
    }
    log::info!("connecté à {}", computer.name);
    ctx.send(Event::Connected(computer.name.clone()));
    let result = session(ctx, &stream, reader, tx, rx);
    *ctx.session.lock().unwrap() = None;
    let _ = stream.shutdown(std::net::Shutdown::Both);
    ctx.send(Event::Ended(result.err().map(|e| e.to_string())));
    Ok(())
}

/// Lit les trames de l'ordinateur et les passe à la session.
fn read_computer(mut reader: BufReader<TcpStream>, tx: SyncSender<Msg>) {
    // Pas de délai de lecture : l'ordinateur n'envoie rien tant que rien ne change.
    let _ = reader.get_ref().set_read_timeout(None);
    loop {
        match Frame::read(&mut reader) {
            Ok(Some(Frame::Settings(s))) => {
                let _ = tx.send(Msg::Apply(s));
            }
            Ok(Some(Frame::KeyFrame)) => {
                let _ = tx.send(Msg::KeyFrame);
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => {
                let _ = tx.send(Msg::Closed);
                return;
            }
        }
    }
}

/// Démarre la capture : ses paquets arrivent dans la session par `tx`.
/// Quand la file déborde, les images sont sautées jusqu'à la prochaine
/// image clé (demandée aussitôt).
fn start_capture(
    source: &dyn VideoSource,
    cam: &CameraInfo,
    settings: &StreamSettings,
    tx: &SyncSender<Msg>,
) -> Result<Box<dyn Running>, String> {
    let tx = tx.clone();
    let mut skipping = false;
    let running = source.start(
        cam,
        settings,
        Box::new(move |packet| match packet {
            Ok(p) => {
                if skipping && !p.key && !p.config {
                    return;
                }
                skipping = false;
                match tx.try_send(Msg::Packet(p)) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        skipping = true;
                        let _ = tx.try_send(Msg::KeyFrame);
                    }
                    Err(TrySendError::Disconnected(_)) => {}
                }
            }
            Err(e) => {
                let _ = tx.try_send(Msg::CaptureError(e));
            }
        }),
    )?;
    Ok(running)
}

fn session(
    ctx: &Context,
    stream: &TcpStream,
    reader: BufReader<TcpStream>,
    tx: SyncSender<Msg>,
    rx: Receiver<Msg>,
) -> io::Result<()> {
    let mut w = stream;
    std::thread::spawn({
        let tx = tx.clone();
        move || read_computer(reader, tx)
    });
    let mut allowed = ctx.shared.camera_allowed.load(Ordering::Relaxed);
    let list = |allowed: bool| match (&ctx.source, allowed) {
        (Some(source), true) => source.cameras(),
        _ => vec![],
    };
    let mut cams = list(allowed);
    Frame::Cameras(cams.clone()).write(&mut w)?;
    let mut settings = ctx.shared.settings.lock().unwrap().fit(&cams);
    publish_settings(ctx, &settings);
    Frame::Settings(settings.clone()).write(&mut w)?;
    let start = |cams: &[CameraInfo],
                 allowed: bool,
                 settings: &StreamSettings,
                 w: &mut &TcpStream|
     -> io::Result<Option<Box<dyn Running>>> {
        let problem = match (&ctx.source, camera::pick(cams, &settings.camera)) {
            (None, _) => "Pas de caméra dans l'aperçu".to_owned(),
            (Some(_), None) if !allowed => "Caméra non autorisée sur le téléphone".to_owned(),
            (Some(_), None) => "Aucune caméra utilisable".to_owned(),
            (Some(source), Some(cam)) => match start_capture(source.as_ref(), cam, settings, &tx) {
                Ok(running) => return Ok(Some(running)),
                Err(e) => e,
            },
        };
        log::warn!("{problem}");
        Frame::Message(problem).write(w)?;
        Ok(None)
    };
    let mut capture = start(&cams, allowed, &settings, &mut w)?;
    // Rotation des images annoncée à l'ordinateur (selon la façon dont le
    // téléphone est tenu et la caméra choisie).
    let mut sent_rotation = None;
    loop {
        if ctx.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Some(cam) = camera::pick(&cams, &settings.camera) {
            let q = camera::upright_quarters(cam, ctx.shared.orientation.load(Ordering::Relaxed));
            if sent_rotation != Some(q) {
                sent_rotation = Some(q);
                Frame::Rotation(q).write(&mut w)?;
            }
        }
        // Connexion arrivée avant l'autorisation de la caméra (l'ordinateur
        // se reconnecte dès l'ouverture de l'appli) : on démarre dès qu'elle
        // est donnée.
        if !allowed && ctx.shared.camera_allowed.load(Ordering::Relaxed) {
            allowed = true;
            cams = list(allowed);
            Frame::Cameras(cams.clone()).write(&mut w)?;
            settings = ctx.shared.settings.lock().unwrap().fit(&cams);
            publish_settings(ctx, &settings);
            Frame::Settings(settings.clone()).write(&mut w)?;
            capture = start(&cams, allowed, &settings, &mut w)?;
        }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Msg::Packet(p)) => Frame::Video(p).write(&mut w)?,
            Ok(Msg::KeyFrame) => {
                if let Some(c) = &capture {
                    c.request_key_frame();
                }
            }
            Ok(Msg::Apply(wanted)) => {
                let fitted = wanted.fit(&cams);
                if fitted != settings || capture.is_none() {
                    drop(capture.take()); // arrête l'ancienne capture avant d'ouvrir la caméra
                    settings = fitted;
                    publish_settings(ctx, &settings);
                    Frame::Settings(settings.clone()).write(&mut w)?;
                    capture = start(&cams, allowed, &settings, &mut w)?;
                }
            }
            Ok(Msg::CaptureError(e)) => {
                Frame::Message(e.clone()).write(&mut w)?;
                return Err(io::Error::other(e));
            }
            Ok(Msg::Closed) => return Ok(()),
            Ok(Msg::Stop) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Retient les réglages appliqués et prévient l'interface.
fn publish_settings(ctx: &Context, settings: &StreamSettings) {
    let mut current = ctx.shared.settings.lock().unwrap();
    if *current != *settings {
        *current = settings.clone();
        drop(current);
        ctx.send(Event::Settings(settings.clone()));
    }
}
