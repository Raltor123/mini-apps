//! Thread de collecte périodique (processus + performances).

use eframe::egui;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::perf::{PerfCollector, PerfSnapshot};
use crate::procs::{ProcScanner, ProcSnapshot};
use crate::sway;

#[derive(Default)]
pub struct Data {
    pub procs: ProcSnapshot,
    pub perf: PerfSnapshot,
    pub boot_time: f64,
    pub ticks: u64,
}

pub struct Collector {
    pub data: Arc<Mutex<Data>>,
    pub interval_ms: Arc<AtomicU64>,
    pub paused: Arc<AtomicBool>,
    pub wake: Arc<AtomicBool>,
}

impl Collector {
    pub fn start(ctx: egui::Context) -> Self {
        let data = Arc::new(Mutex::new(Data::default()));
        let interval_ms = Arc::new(AtomicU64::new(1000));
        let paused = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(AtomicBool::new(false));
        let (d, i, p, w) = (data.clone(), interval_ms.clone(), paused.clone(), wake.clone());
        std::thread::Builder::new()
            .name("collector".into())
            .spawn(move || {
                let mut perf = PerfCollector::new();
                let mut scanner = ProcScanner::new(perf.ncpu());
                d.lock().unwrap().boot_time = scanner.boot_time();
                let mut first = true;
                loop {
                    let start = Instant::now();
                    let woke = w.swap(false, Ordering::Relaxed);
                    if !p.load(Ordering::Relaxed) || woke {
                        let windows = if sway::available() { sway::windows() } else { Vec::new() };
                        let snap = scanner.scan(&windows);
                        perf.update(snap.procs.len(), snap.total_threads, &snap.gpu_engines);
                        {
                            let mut g = d.lock().unwrap();
                            g.procs = snap;
                            g.perf = perf.snap.clone();
                            g.ticks += 1;
                        }
                        ctx.request_repaint();
                    }
                    // Premier échantillon rapide pour avoir des pourcentages tout de suite.
                    let wait = if first { 250 } else { i.load(Ordering::Relaxed) };
                    first = false;
                    let deadline = start + Duration::from_millis(wait);
                    while Instant::now() < deadline {
                        if w.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            })
            .expect("thread collector");
        Collector { data, interval_ms, paused, wake }
    }

    /// Force un rafraîchissement immédiat (après un kill par exemple).
    pub fn refresh_now(&self) {
        self.wake.store(true, Ordering::Relaxed);
    }
}
