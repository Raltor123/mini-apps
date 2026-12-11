//! Travail en arrière-plan (réseau…) dont on attend un résultat.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;

pub struct Task<T> {
    rx: Receiver<T>,
}

impl<T: Send + 'static> Task<T> {
    /// Lance `work` dans un fil ; l'interface est redessinée quand il a fini.
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        Task { rx }
    }

    /// Le résultat s'il est arrivé (une seule fois).
    pub fn poll(&self) -> Option<T> {
        match self.rx.try_recv() {
            Ok(v) => Some(v),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
        }
    }
}
