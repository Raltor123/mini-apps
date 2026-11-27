//! Tâches longues exécutées hors du fil de l'interface (débruitage, presse-papiers).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Ce que la tâche voit d'elle-même : un drapeau d'annulation et un libellé d'étape.
#[derive(Clone)]
pub struct JobCtl {
    cancel: Arc<AtomicBool>,
    stage: Arc<Mutex<String>>,
}

impl JobCtl {
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    pub fn set_stage(&self, s: &str) {
        if let Ok(mut g) = self.stage.lock() {
            *g = s.to_owned();
        }
    }
}

pub struct Job<T> {
    pub label: String,
    rx: Receiver<Result<T, String>>,
    ctl: JobCtl,
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(label: &str, f: impl FnOnce(&JobCtl) -> Result<T, String> + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let ctl = JobCtl {
            cancel: Arc::new(AtomicBool::new(false)),
            stage: Arc::new(Mutex::new(String::new())),
        };
        let worker = ctl.clone();
        std::thread::spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&worker)))
                .unwrap_or_else(|_| Err("la tâche s'est arrêtée de façon inattendue".into()));
            let _ = tx.send(res);
        });
        Self {
            label: label.to_owned(),
            rx,
            ctl,
        }
    }

    /// `Some` une seule fois, quand la tâche est terminée.
    pub fn poll(&self) -> Option<Result<T, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("la tâche a disparu".into())),
        }
    }

    pub fn cancel(&self) {
        self.ctl.cancel.store(true, Ordering::Relaxed);
    }

    pub fn stage(&self) -> String {
        self.ctl.stage.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait<T: Send + 'static>(job: &Job<T>) -> Result<T, String> {
        let t = Instant::now();
        loop {
            if let Some(r) = job.poll() {
                return r;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "tâche trop longue");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn returns_the_result_once() {
        let job = Job::spawn("t", |_| Ok(42));
        assert_eq!(wait(&job), Ok(42));
        assert!(
            matches!(job.poll(), Some(Err(_))),
            "le canal est vide et fermé après le résultat"
        );
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let job: Job<()> = Job::spawn("t", |_| panic!("boum"));
        assert!(wait(&job).unwrap_err().contains("inattendue"));
    }

    #[test]
    fn cancellation_and_stages_are_visible_to_the_task() {
        let job = Job::spawn("t", |c| {
            c.set_stage("étape 1");
            while !c.cancel_flag().load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err("annulé".into())
        });
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(job.stage(), "étape 1");
        job.cancel();
        assert_eq!(wait(&job), Err::<(), _>("annulé".into()));
    }
}
