mod graph;
mod perf;
mod tasks;
mod volume;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::audio::Audio;
use crate::collector::Collector;
use crate::i18n::{self, tr, trf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Processes,
    Performance,
    Volume,
    Details,
}

pub struct Status {
    pub text: String,
    pub at: Instant,
    pub error: bool,
    /// PID refusés + signal, pour proposer pkexec.
    pub retry: Option<(Vec<i32>, &'static str)>,
}

pub struct App {
    collector: Collector,
    audio: Audio,
    tab: Tab,
    tasks: tasks::TasksState,
    details: tasks::DetailsState,
    perf: perf::PerfState,
    volume: volume::VolumeState,
    status: Option<Status>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        ctx.options_mut(|o| o.zoom_with_keyboard = true);
        // Texte non sélectionnable : sinon les labels « mangent » les clics des lignes.
        ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);
        // --tab processes|perf|volume|details (noms français acceptés aussi)
        let args: Vec<String> = std::env::args().collect();
        let tab = args
            .iter()
            .position(|a| a == "--tab")
            .and_then(|i| args.get(i + 1))
            .map(|t| match t.to_lowercase().as_str() {
                "perf" | "performance" | "performances" => Tab::Performance,
                "volume" | "son" | "audio" | "pipewire" | "quantum" => Tab::Volume,
                "details" | "détails" => Tab::Details,
                _ => Tab::Processes,
            })
            .unwrap_or(Tab::Processes);
        App {
            collector: Collector::start(ctx.clone()),
            audio: Audio::start(ctx),
            tab,
            tasks: Default::default(),
            details: Default::default(),
            perf: Default::default(),
            volume: if args.iter().any(|a| a == "pipewire" || a == "quantum") {
                volume::VolumeState::pipewire()
            } else {
                Default::default()
            },
            status: None,
        }
    }

    /// Envoie un signal et met à jour la barre d'état.
    pub fn signal(&mut self, pids: &[i32], sig: i32, what: &str) {
        let sig_name: &'static str = match sig {
            libc::SIGTERM => "TERM",
            libc::SIGKILL => "KILL",
            libc::SIGSTOP => "STOP",
            libc::SIGCONT => "CONT",
            _ => "TERM",
        };
        let label = match sig {
            libc::SIGTERM => tr!("Stop signal (SIGTERM) sent to", "Signal d'arrêt (SIGTERM) envoyé à"),
            libc::SIGKILL => tr!("Process killed (SIGKILL):", "Processus tué (SIGKILL) :"),
            libc::SIGSTOP => tr!("Suspended:", "Suspendu :"),
            libc::SIGCONT => tr!("Resumed:", "Repris :"),
            _ => tr!("Signal sent to", "Signal envoyé à"),
        };
        self.status = Some(match crate::procs::send_signal(pids, sig) {
            Ok(()) => Status { text: format!("{label} {what}"), at: Instant::now(), error: false, retry: None },
            Err((denied, err)) => Status {
                text: if denied.is_empty() {
                    trf!("Error: {err}", "Erreur : {err}")
                } else {
                    trf!(
                        "Permission denied for {what} ({} processes)",
                        "Permission refusée pour {what} ({} processus)",
                        denied.len()
                    )
                },
                at: Instant::now(),
                error: true,
                retry: (!denied.is_empty()).then_some((denied, sig_name)),
            },
        });
        self.collector.refresh_now();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (t, label) in [
                    (Tab::Processes, tr!("Processes", "Processus")),
                    (Tab::Performance, tr!("Performance", "Performances")),
                    (Tab::Volume, "Volume"),
                    (Tab::Details, tr!("Details", "Détails")),
                ] {
                    if ui.add(egui::Button::selectable(self.tab == t, egui::RichText::new(label).size(15.0))).clicked()
                    {
                        self.tab = t;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.settings_menu(ui);
                    ui.separator();
                    let mut paused = self.collector.paused.load(Ordering::Relaxed);
                    let label = if paused { tr!("▶ Resume", "▶ Reprendre") } else { "⏸ Pause" };
                    if ui.toggle_value(&mut paused, label).changed() {
                        self.collector.paused.store(paused, Ordering::Relaxed);
                    }
                    let cur = self.collector.interval_ms.load(Ordering::Relaxed);
                    let label = |ms: u64| match ms {
                        500 => tr!("High (0.5 s)", "Élevée (0,5 s)"),
                        1000 => tr!("Normal (1 s)", "Normale (1 s)"),
                        2000 => tr!("Low (2 s)", "Basse (2 s)"),
                        _ => tr!("Very low (4 s)", "Très basse (4 s)"),
                    };
                    egui::ComboBox::from_id_salt("rate").selected_text(label(cur)).show_ui(ui, |ui| {
                        for ms in [500u64, 1000, 2000, 4000] {
                            if ui.selectable_label(cur == ms, label(ms)).clicked() {
                                self.collector.interval_ms.store(ms, Ordering::Relaxed);
                            }
                        }
                    });
                    ui.label(tr!("Update speed:", "Actualisation :"));
                });
            });
            ui.add_space(2.0);
        });

        if let Some(st) = &self.status
            && st.at.elapsed() > Duration::from_secs(8)
            && st.retry.is_none()
        {
            self.status = None;
        }

        // Copie des données pour ne pas bloquer le collecteur pendant le rendu.
        let data = {
            let d = self.collector.data.lock().unwrap();
            (d.procs.clone(), d.perf.clone(), d.boot_time)
        };

        match self.tab {
            Tab::Processes => tasks::processes_tab(self, ui, &data.0, &data.1),
            Tab::Details => tasks::details_tab(self, ui, &data.0, &data.1, data.2),
            Tab::Performance => perf::perf_tab(&mut self.perf, ui, &data.1),
            Tab::Volume => volume::volume_tab(&mut self.volume, &self.audio, ui),
        }
    }
}

impl App {
    /// Bouton ⚙ des réglages et son menu.
    fn settings_menu(&mut self, ui: &mut egui::Ui) {
        settings_button(ui, |ui| {
            if i18n::menu(ui) {
                // Noms des groupes calculés par le collecteur.
                self.collector.refresh_now();
            }
        });
    }
}

/// Bouton ⚙ des réglages, avec son menu. L'engrenage est dessiné : les
/// polices embarquées d'egui n'ont pas ce symbole.
fn settings_button(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(egui::vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, add_contents);
    let color = ui.style().interact(&response).fg_stroke.color;
    paint_gear(ui.painter(), response.rect.center(), h * 0.36, color);
    response.on_hover_text(tr!("Settings", "Réglages"));
}

/// Engrenage à huit dents de rayon `r`.
fn paint_gear(painter: &egui::Painter, center: egui::Pos2, r: f32, color: egui::Color32) {
    const TEETH: usize = 8;
    let step = std::f32::consts::TAU / TEETH as f32;
    let points = (0..TEETH)
        .flat_map(|i| {
            [(0.0, 0.72), (0.18, 1.0), (0.5, 1.0), (0.68, 0.72)].map(|(frac, radius)| {
                let a = (i as f32 + frac) * step;
                center + egui::vec2(a.cos(), a.sin()) * r * radius
            })
        })
        .collect();
    let stroke = egui::Stroke::new(r * 0.2, color);
    painter.add(egui::Shape::closed_line(points, stroke));
    painter.circle_stroke(center, r * 0.3, stroke);
}

/// Barre d'état commune (messages, bouton pkexec).
pub fn status_bar(app: &mut App, ui: &mut egui::Ui) {
    let mut clear = false;
    if let Some(st) = &app.status {
        let color = if st.error { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() };
        ui.colored_label(color, &st.text);
        if let Some((pids, sig)) = &st.retry {
            if ui.button(tr!("🔒 Retry as administrator", "🔒 Réessayer en administrateur")).clicked() {
                crate::procs::send_signal_privileged(pids.clone(), sig);
                clear = true;
            }
            if ui.small_button("✕").clicked() {
                clear = true;
            }
        }
    }
    if clear {
        app.status = None;
        app.collector.refresh_now();
    }
}
