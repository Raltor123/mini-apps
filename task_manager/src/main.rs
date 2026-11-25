mod audio;
mod collector;
mod desktop;
mod perf;
mod procs;
mod pwconf;
mod sway;
mod ui;
mod util;

use eframe::egui;

const WIDTH: u32 = 1150;
const HEIGHT: u32 = 780;

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--dump") {
        dump();
        return Ok(());
    }
    // Fenêtre flottante par défaut sous sway.
    sway::make_self_floating(WIDTH, HEIGHT);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Gestionnaire des tâches")
            .with_app_id("task_manager")
            .with_inner_size([WIDTH as f32, HEIGHT as f32])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Gestionnaire des tâches",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)))),
    )
}

/// Affiche le regroupement des processus dans le terminal (débogage).
fn dump() {
    let perf = perf::PerfCollector::new();
    let mut scanner = procs::ProcScanner::new(perf.ncpu());
    let windows = sway::windows();
    scanner.scan(&windows);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let snap = scanner.scan(&windows);
    for cat in [procs::Category::Apps, procs::Category::Background, procs::Category::System] {
        println!("== {}", cat.label());
        for g in snap.groups.iter().filter(|g| g.category == cat) {
            println!(
                "  [{}] {} — {}  ({} proc, cpu {:.1} %, mem {}, gpu {:.0} %)",
                g.key,
                g.name,
                g.subtitle,
                g.pids.len(),
                g.cpu,
                util::fmt_bytes(g.mem as f64),
                g.gpu
            );
            if g.category == procs::Category::Apps {
                for (pid, d) in &g.pids {
                    let p = &snap.procs[pid];
                    println!("      {}{} ({pid})", "  ".repeat(*d), p.name);
                }
            }
        }
    }
}
