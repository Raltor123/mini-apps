//! Réception des plans envoyés par l'ordinateur sur le Wi-Fi (voir
//! [`carto_core::transfer`]) : un fil écoute tant que l'appli tourne et
//! dépose les fichiers dans le dossier des plans.

use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use carto_core::transfer;

/// Écoute en cours, ou la raison de son absence.
pub struct Reception {
    rx: Option<Receiver<String>>,
    pub error: Option<String>,
}

impl Reception {
    /// Écoute sur [`transfer::PORT`] et reçoit dans `dir`. `wake` est appelé
    /// depuis le fil de réception à chaque fichier arrivé.
    pub fn start(dir: PathBuf, wake: impl Fn() + Send + Sync + Clone + 'static) -> Reception {
        transfer::remove_leftovers(&dir);
        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, transfer::PORT)) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("réception Wi-Fi, port {} : {e}", transfer::PORT);
                return Reception { rx: None, error: Some(e.to_string()) };
            }
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new().name("receive".into()).spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let (dir, tx, wake) = (dir.clone(), tx.clone(), wake.clone());
                let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
                let _ = std::thread::Builder::new().name("receive-file".into()).spawn(move || {
                    let result = transfer::receive(stream, &dir, &mut |name| {
                        log::info!("reçu de {peer} : {name}");
                        let _ = tx.send(name.to_owned());
                        wake();
                    });
                    if let Err(e) = result {
                        log::warn!("réception depuis {peer} : {e}");
                    }
                });
            }
        });
        match spawned {
            Ok(_) => Reception { rx: Some(rx), error: None },
            Err(e) => Reception { rx: None, error: Some(e.to_string()) },
        }
    }

    /// Noms des fichiers arrivés depuis le dernier appel.
    pub fn poll(&self) -> Vec<String> {
        self.rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default()
    }
}
