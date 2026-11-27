//! Réception des plans envoyés par l'ordinateur sur le Wi-Fi (voir
//! [`carto_core::transfer`]) : tant que le téléphone est « visible sur le
//! réseau », un fil écoute et transmet à l'interface les envois proposés,
//! que la personne accepte ou refuse.

use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use carto_core::transfer::{self, DECIDE_TIMEOUT, Decision, Handler, Offer};

/// Ce qui arrive du fil de réception.
pub enum Event {
    /// Envoi proposé : répondre sur `reply` (au plus [`DECIDE_TIMEOUT`]).
    Offer { offer: Offer, reply: SyncSender<Decision> },
    /// Réception en cours (octets reçus, total).
    Progress(u64, u64),
    /// Plan arrivé, sous ce nom de fichier.
    Received(String),
    /// Réception interrompue.
    Failed(String),
}

/// Écoute en cours ; elle s'arrête quand on la lâche.
pub struct Reception {
    rx: Receiver<Event>,
    stop: Arc<AtomicBool>,
    pub error: Option<String>,
}

impl Drop for Reception {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Relais entre [`transfer::receive`] et l'interface.
struct Relay {
    tx: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Dernier pour mille signalé (pour ne pas réveiller l'écran à chaque morceau).
    last: u64,
    accepted: bool,
}

impl Relay {
    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        (self.wake)();
    }
}

impl Handler for Relay {
    fn decide(&mut self, offer: &Offer) -> Decision {
        let (reply, answer) = sync_channel(1);
        self.send(Event::Offer { offer: offer.clone(), reply });
        let decision = answer.recv_timeout(DECIDE_TIMEOUT).unwrap_or(Decision::Refuse);
        self.accepted = decision != Decision::Refuse;
        decision
    }

    fn progress(&mut self, done: u64, total: u64) {
        let permille = done * 1000 / total.max(1);
        if permille != self.last {
            self.last = permille;
            self.send(Event::Progress(done, total));
        }
    }

    fn received(&mut self, plan_file: &str) {
        self.send(Event::Received(plan_file.to_owned()));
    }
}

impl Reception {
    /// Écoute sur [`transfer::PORT`] et reçoit dans `dir`, en se présentant
    /// sous le nom `name`. `wake` est appelé depuis le fil de réception à
    /// chaque événement.
    pub fn start(dir: PathBuf, name: Arc<Mutex<String>>, wake: impl Fn() + Send + Sync + 'static) -> Reception {
        transfer::remove_leftovers(&dir);
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, transfer::PORT)).and_then(|l| {
            l.set_nonblocking(true)?;
            Ok(l)
        });
        let listener = match listener {
            Ok(l) => l,
            Err(e) => {
                log::warn!("réception Wi-Fi, port {} : {e}", transfer::PORT);
                return Reception { rx, stop, error: Some(e.to_string()) };
            }
        };
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let stopped = stop.clone();
        let spawned = std::thread::Builder::new().name("receive".into()).spawn(move || {
            // Attente sans blocage, pour s'arrêter dès que l'appli n'est plus visible.
            while !stopped.load(Ordering::Relaxed) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    Err(e) => {
                        log::warn!("réception : {e}");
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                };
                let _ = stream.set_nonblocking(false);
                let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
                let me = name.lock().map(|n| n.clone()).unwrap_or_default();
                let mut relay = Relay { tx: tx.clone(), wake: wake.clone(), last: u64::MAX, accepted: false };
                let dir = dir.clone();
                let _ = std::thread::Builder::new().name("receive-plan".into()).spawn(move || {
                    if let Err(e) = transfer::receive(stream, &dir, &me, &mut relay) {
                        log::warn!("réception depuis {peer} : {e}");
                        if relay.accepted {
                            relay.send(Event::Failed(e.to_string()));
                        }
                    }
                });
            }
        });
        let error = spawned.err().map(|e| e.to_string());
        Reception { rx, stop, error }
    }

    /// Événements arrivés depuis le dernier appel.
    pub fn poll(&self) -> Vec<Event> {
        self.rx.try_iter().collect()
    }
}
