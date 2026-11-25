//! Onglet « Volume » façon pavucontrol.

use eframe::egui::{self, Align, Color32, Layout, RichText};

use std::sync::{Arc, Mutex};

use crate::audio::{Audio, AudioState, ChannelVolumes, Cmd, Device, StreamInfo, percent, with_volume};
use crate::i18n::{tr, trf};
use crate::pwconf::{self, Clock, QUANTA, RATES};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum VTab {
    #[default]
    Playback,
    Recording,
    Outputs,
    Inputs,
    Config,
    PipeWire,
}

/// Éditeur des paramètres d'horloge PipeWire.
pub struct PwEditor {
    saved: Clock,
    edit: Clock,
    target: std::path::PathBuf,
    runtime: std::collections::HashMap<String, String>,
    /// Résultat du dernier « Appliquer » (None = en cours).
    result: Arc<Mutex<Option<Result<String, String>>>>,
    busy: bool,
}

impl VolumeState {
    pub fn pipewire() -> Self {
        VolumeState { tab: VTab::PipeWire, ..Default::default() }
    }
}

impl PwEditor {
    fn load() -> Self {
        let runtime = pwconf::runtime();
        let (saved, target) = pwconf::load(&runtime);
        PwEditor { edit: saved.clone(), saved, target, runtime, result: Arc::new(Mutex::new(None)), busy: false }
    }
}

#[derive(Default)]
pub struct VolumeState {
    tab: VTab,
    show_monitors: bool,
    pw: Option<PwEditor>,
    /// Groupes de flux dépliés (clé = application + PID).
    expanded: std::collections::HashSet<String>,
}

/// Contrôle de volume : bouton muet + curseur + valeurs. Retourne (nouveau %, nouveau muet).
fn vol_control(
    ui: &mut egui::Ui,
    cv: &ChannelVolumes,
    mute: bool,
    enabled: bool,
    max_pct: f32,
) -> (Option<f32>, Option<bool>) {
    let mut new_vol = None;
    let mut new_mute = None;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(enabled, |ui| {
            let icon = if mute { "🔇" } else { "🔊" };
            let btn = egui::Button::selectable(mute, RichText::new(icon).size(16.0)).min_size(egui::vec2(32.0, 24.0));
            if ui
                .add(btn)
                .on_hover_text(if mute { tr!("Unmute", "Réactiver le son") } else { tr!("Mute", "Couper le son") })
                .clicked()
            {
                new_mute = Some(!mute);
            }
            let mut pct = percent(cv.max());
            let w = (ui.available_width() - 150.0).max(120.0);
            ui.spacing_mut().slider_width = w;
            let resp = ui.add(egui::Slider::new(&mut pct, 0.0..=max_pct).show_value(false).step_by(1.0));
            // repère 100 %
            let r = resp.rect;
            let x = r.left() + r.width() * (100.0 / max_pct);
            ui.painter().line_segment(
                [egui::pos2(x, r.bottom() - 3.0), egui::pos2(x, r.bottom() + 2.0)],
                egui::Stroke::new(1.0, ui.visuals().weak_text_color()),
            );
            if resp.changed() {
                new_vol = Some(pct);
            }
            let txt = format!("{:.0} %", percent(cv.max()));
            let color = if mute { ui.visuals().weak_text_color() } else { ui.visuals().strong_text_color() };
            ui.add_sized([48.0, 20.0], egui::Label::new(RichText::new(txt).color(color).monospace()));
            let db = cv.max().print_db();
            ui.weak(db.trim());
        });
    });
    (new_vol, new_mute)
}

fn apply_local(s: &mut AudioState, c: &Cmd) {
    fn dev(v: &mut [Device], i: u32) -> Option<&mut Device> {
        v.iter_mut().find(|d| d.index == i)
    }
    fn stream(v: &mut [StreamInfo], i: u32) -> Option<&mut StreamInfo> {
        v.iter_mut().find(|d| d.index == i)
    }
    match c {
        Cmd::SinkVolume(i, v) => {
            if let Some(d) = dev(&mut s.sinks, *i) {
                d.volume = *v
            }
        }
        Cmd::SinkMute(i, m) => {
            if let Some(d) = dev(&mut s.sinks, *i) {
                d.mute = *m
            }
        }
        Cmd::SourceVolume(i, v) => {
            if let Some(d) = dev(&mut s.sources, *i) {
                d.volume = *v
            }
        }
        Cmd::SourceMute(i, m) => {
            if let Some(d) = dev(&mut s.sources, *i) {
                d.mute = *m
            }
        }
        Cmd::SinkInputVolume(i, v) => {
            if let Some(d) = stream(&mut s.sink_inputs, *i) {
                d.volume = *v
            }
        }
        Cmd::SinkInputMute(i, m) => {
            if let Some(d) = stream(&mut s.sink_inputs, *i) {
                d.mute = *m
            }
        }
        Cmd::SourceOutputVolume(i, v) => {
            if let Some(d) = stream(&mut s.source_outputs, *i) {
                d.volume = *v
            }
        }
        Cmd::SourceOutputMute(i, m) => {
            if let Some(d) = stream(&mut s.source_outputs, *i) {
                d.mute = *m
            }
        }
        Cmd::DefaultSink(n) => s.default_sink = n.clone(),
        Cmd::DefaultSource(n) => s.default_source = n.clone(),
        _ => {}
    }
}

pub fn volume_tab(st: &mut VolumeState, audio: &Audio, ui: &mut egui::Ui) {
    let s = audio.state.lock().unwrap().clone();
    let mut cmds: Vec<Cmd> = Vec::new();

    egui::CentralPanel::default_margins().show(ui, |ui| {
        // L'onglet PipeWire reste accessible même si le serveur est arrêté.
        if st.tab == VTab::PipeWire && !s.connected {
            if ui.button(tr!("⟵ Back", "⟵ Retour")).clicked() {
                st.tab = VTab::Playback;
            }
            pipewire_tab(ui, st);
            return;
        }
        if !s.connected {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                if let Some(e) = &s.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    ui.weak(tr!("Retrying the connection…", "Nouvelle tentative de connexion…"));
                } else {
                    ui.spinner();
                    ui.label(tr!("Connecting to the sound server…", "Connexion au serveur son…"));
                }
            });
            return;
        }

        // ---- Volume global
        egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Master volume", "Volume général")).size(18.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.weak(&s.server));
            });
            if let Some(d) = s.sinks.iter().find(|d| d.name == s.default_sink) {
                ui.horizontal(|ui| {
                    ui.label(tr!("🔈 Output:", "🔈 Sortie :"));
                    ui.strong(&d.description);
                });
                let (v, m) = vol_control(ui, &d.volume, d.mute, true, 150.0);
                if let Some(v) = v {
                    cmds.push(Cmd::SinkVolume(d.index, with_volume(&d.volume, v)));
                }
                if let Some(m) = m {
                    cmds.push(Cmd::SinkMute(d.index, m));
                }
            }
            if let Some(d) = s.sources.iter().find(|d| d.name == s.default_source) {
                ui.horizontal(|ui| {
                    ui.label(tr!("🎙 Input:", "🎙 Entrée :"));
                    ui.strong(&d.description);
                });
                let (v, m) = vol_control(ui, &d.volume, d.mute, true, 150.0);
                if let Some(v) = v {
                    cmds.push(Cmd::SourceVolume(d.index, with_volume(&d.volume, v)));
                }
                if let Some(m) = m {
                    cmds.push(Cmd::SourceMute(d.index, m));
                }
            }
        });
        ui.add_space(6.0);

        // ---- Sous-onglets
        ui.horizontal(|ui| {
            let n_play = s.sink_inputs.len();
            let n_rec = s.source_outputs.len();
            for (t, label) in [
                (VTab::Playback, trf!("Playback ({n_play})", "Lecture ({n_play})")),
                (VTab::Recording, trf!("Recording ({n_rec})", "Enregistrement ({n_rec})")),
                (VTab::Outputs, tr!("Output devices", "Périphériques de sortie").into()),
                (VTab::Inputs, tr!("Input devices", "Périphériques d'entrée").into()),
                (VTab::Config, "Configuration".into()),
                (VTab::PipeWire, "PipeWire (quantum)".into()),
            ] {
                if ui.add(egui::Button::selectable(st.tab == t, label)).clicked() {
                    st.tab = t;
                }
            }
        });
        ui.separator();

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match st.tab {
            VTab::Playback => {
                if s.sink_inputs.is_empty() {
                    ui.weak(tr!(
                        "No application is playing sound right now.",
                        "Aucune application ne joue de son actuellement."
                    ));
                }
                for g in group_streams(&s.sink_inputs) {
                    group_card(ui, &g, &s.sinks, true, &mut cmds, &mut st.expanded);
                }
            }
            VTab::Recording => {
                if s.source_outputs.is_empty() {
                    ui.weak(tr!(
                        "No application is recording right now.",
                        "Aucune application n'enregistre actuellement."
                    ));
                }
                for g in group_streams(&s.source_outputs) {
                    group_card(ui, &g, &s.sources, false, &mut cmds, &mut st.expanded);
                }
            }
            VTab::Outputs => {
                for d in &s.sinks {
                    device_card(ui, d, d.name == s.default_sink, true, &mut cmds);
                }
            }
            VTab::Inputs => {
                ui.checkbox(
                    &mut st.show_monitors,
                    tr!("Show monitors (output loopback)", "Afficher les moniteurs (retour des sorties)"),
                );
                for d in s.sources.iter().filter(|d| st.show_monitors || d.monitor_of.is_none()) {
                    device_card(ui, d, d.name == s.default_source, false, &mut cmds);
                }
            }
            VTab::PipeWire => pipewire_tab(ui, st),
            VTab::Config => {
                for c in &s.cards {
                    egui::Frame::group(ui.style()).inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.strong(&c.description);
                        ui.weak(&c.name);
                        let active = c.active_profile.clone().unwrap_or_default();
                        let active_desc = c
                            .profiles
                            .iter()
                            .find(|p| p.name == active)
                            .map(|p| p.description.clone())
                            .unwrap_or(active.clone());
                        ui.horizontal(|ui| {
                            ui.label(tr!("Profile:", "Profil :"));
                            egui::ComboBox::from_id_salt(("card", c.index))
                                .selected_text(active_desc)
                                .width((ui.available_width() - 20.0).min(500.0))
                                .show_ui(ui, |ui| {
                                    for p in &c.profiles {
                                        let mut label = p.description.clone();
                                        if !p.available {
                                            label.push_str(tr!(" (unavailable)", " (indisponible)"));
                                        }
                                        if ui.selectable_label(p.name == active, label).clicked() && p.name != active {
                                            cmds.push(Cmd::CardProfile(c.index, p.name.clone()));
                                        }
                                    }
                                });
                        });
                    });
                    ui.add_space(4.0);
                }
            }
        });
    });

    if !cmds.is_empty() {
        let mut state = audio.state.lock().unwrap();
        for c in &cmds {
            apply_local(&mut state, c);
        }
        drop(state);
        for c in cmds {
            audio.send(c);
        }
        ui.ctx().request_repaint();
    }
}

fn stream_card(ui: &mut egui::Ui, si: &StreamInfo, devices: &[Device], playback: bool, cmds: &mut Vec<Cmd>) {
    egui::Frame::group(ui.style()).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(&si.app).strong().size(15.0));
            if si.media != si.app && !si.media.is_empty() {
                ui.add(egui::Label::new(RichText::new(format!("— {}", si.media)).weak()).truncate());
            }
            if si.corked {
                ui.colored_label(Color32::from_rgb(0, 140, 220), tr!("⏸ paused", "⏸ en pause"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let cur = devices.iter().find(|d| d.index == si.device);
                egui::ComboBox::from_id_salt(("dev", playback, si.index))
                    .selected_text(cur.map(|d| d.description.as_str()).unwrap_or("?"))
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for d in devices {
                            if ui.selectable_label(d.index == si.device, &d.description).clicked()
                                && d.index != si.device
                            {
                                cmds.push(if playback {
                                    Cmd::MoveSinkInput(si.index, d.index)
                                } else {
                                    Cmd::MoveSourceOutput(si.index, d.index)
                                });
                            }
                        }
                    });
                ui.weak(if playback { tr!("on", "sur") } else { tr!("from", "depuis") });
            });
        });
        if !si.binary.is_empty() || si.pid.is_some() {
            ui.weak(format!("{}{}", si.binary, si.pid.map(|p| format!(" (PID {p})")).unwrap_or_default()));
        }
        let (v, m) = vol_control(ui, &si.volume, si.mute, si.has_volume, 200.0);
        if let Some(v) = v {
            let nv = with_volume(&si.volume, v);
            cmds.push(if playback {
                Cmd::SinkInputVolume(si.index, nv)
            } else {
                Cmd::SourceOutputVolume(si.index, nv)
            });
        }
        if let Some(m) = m {
            cmds.push(if playback { Cmd::SinkInputMute(si.index, m) } else { Cmd::SourceOutputMute(si.index, m) });
        }
    });
    ui.add_space(4.0);
}

fn device_card(ui: &mut egui::Ui, d: &Device, is_default: bool, sink: bool, cmds: &mut Vec<Cmd>) {
    egui::Frame::group(ui.style()).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(&d.description).strong().size(15.0));
            if d.running {
                ui.colored_label(Color32::from_rgb(60, 170, 60), tr!("● active", "● actif"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (txt, tip) = if is_default {
                    (tr!("★ Default", "★ Préféré"), tr!("Default device", "Périphérique par défaut"))
                } else {
                    (
                        tr!("☆ Set as default", "☆ Définir comme préféré"),
                        tr!("Use this device by default", "Utiliser ce périphérique par défaut"),
                    )
                };
                if ui.add(egui::Button::selectable(is_default, txt)).on_hover_text(tip).clicked() && !is_default {
                    cmds.push(if sink { Cmd::DefaultSink(d.name.clone()) } else { Cmd::DefaultSource(d.name.clone()) });
                }
            });
        });
        if d.ports.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(tr!("Port:", "Port :"));
                let active = d.active_port.clone().unwrap_or_default();
                let desc =
                    d.ports.iter().find(|p| p.name == active).map(|p| p.description.clone()).unwrap_or(active.clone());
                egui::ComboBox::from_id_salt(("port", sink, d.index)).selected_text(desc).width(260.0).show_ui(
                    ui,
                    |ui| {
                        for p in &d.ports {
                            let mut label = p.description.clone();
                            if !p.available {
                                label.push_str(tr!(" (unplugged)", " (débranché)"));
                            }
                            if ui.selectable_label(p.name == active, label).clicked() && p.name != active {
                                cmds.push(if sink {
                                    Cmd::SinkPort(d.index, p.name.clone())
                                } else {
                                    Cmd::SourcePort(d.index, p.name.clone())
                                });
                            }
                        }
                    },
                );
            });
        }
        let (v, m) = vol_control(ui, &d.volume, d.mute, true, 150.0);
        if let Some(v) = v {
            let nv = with_volume(&d.volume, v);
            cmds.push(if sink { Cmd::SinkVolume(d.index, nv) } else { Cmd::SourceVolume(d.index, nv) });
        }
        if let Some(m) = m {
            cmds.push(if sink { Cmd::SinkMute(d.index, m) } else { Cmd::SourceMute(d.index, m) });
        }
        ui.weak(format!("{} · {}", d.name, d.sample));
    });
    ui.add_space(4.0);
}

fn latency_ms(q: u32, rate: u32) -> f64 {
    q as f64 / rate.max(1) as f64 * 1000.0
}

fn quantum_combo(ui: &mut egui::Ui, id: &str, v: &mut u32, rate: u32, extra: &[u32]) {
    let mut opts: Vec<u32> = QUANTA.iter().copied().chain(extra.iter().copied()).collect();
    opts.push(*v);
    opts.sort_unstable();
    opts.dedup();
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{} ({:.1} ms)", v, latency_ms(*v, rate)))
        .width(170.0)
        .show_ui(ui, |ui| {
            for q in opts {
                ui.selectable_value(v, q, format!("{q} ({:.1} ms)", latency_ms(q, rate)));
            }
        });
}

fn pipewire_tab(ui: &mut egui::Ui, st: &mut VolumeState) {
    let pw = st.pw.get_or_insert_with(PwEditor::load);

    // Fin d'un redémarrage en cours ?
    if pw.busy {
        if let Some(res) = pw.result.lock().unwrap().clone() {
            pw.busy = false;
            if res.is_ok() {
                // Recharge les valeurs (le serveur vient de redémarrer).
                std::thread::sleep(std::time::Duration::from_millis(300));
                pw.runtime = pwconf::runtime();
            }
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    ui.add_space(4.0);
    ui.label(
        RichText::new(tr!(
            "PipeWire clock and buffer size (quantum)",
            "Horloge et taille de tampon (quantum) de PipeWire"
        ))
        .strong()
        .size(15.0),
    );
    ui.weak(trf!("File: {}", "Fichier : {}", pw.target.display()));
    ui.add_space(6.0);

    let rt = |k: &str| pw.runtime.get(k).cloned().unwrap_or_else(|| "?".into());
    let rate = pw.edit.rate;
    let mut edit = pw.edit.clone();
    egui::Grid::new("pw_grid").num_columns(3).spacing([18.0, 8.0]).show(ui, |ui| {
        ui.strong(tr!("Setting", "Paramètre"));
        ui.strong(tr!("Value", "Valeur"));
        ui.strong(tr!("Currently active", "Actuellement actif"));
        ui.end_row();

        ui.label(tr!("Default sample rate", "Fréquence par défaut")).on_hover_text("default.clock.rate");
        egui::ComboBox::from_id_salt("pw_rate").selected_text(format!("{} Hz", edit.rate)).width(170.0).show_ui(
            ui,
            |ui| {
                for r in RATES {
                    ui.selectable_value(&mut edit.rate, r, format!("{r} Hz"));
                }
            },
        );
        ui.weak(format!("{} Hz", rt("clock.rate")));
        ui.end_row();

        ui.label(tr!("Allowed sample rates", "Fréquences autorisées")).on_hover_text("default.clock.allowed-rates");
        ui.vertical(|ui| {
            for chunk in RATES.chunks(3) {
                ui.horizontal(|ui| {
                    for &r in chunk {
                        let mut on = edit.allowed.contains(&r);
                        let resp = ui.add_sized([80.0, 18.0], egui::Checkbox::new(&mut on, r.to_string()));
                        if resp.changed() {
                            if on {
                                edit.allowed.push(r);
                                edit.allowed.sort_unstable();
                            } else {
                                edit.allowed.retain(|x| *x != r);
                            }
                        }
                    }
                });
            }
        });
        ui.weak(rt("clock.allowed-rates"));
        ui.end_row();

        ui.label(tr!("Default quantum", "Quantum par défaut")).on_hover_text("default.clock.quantum");
        quantum_combo(ui, "pw_q", &mut edit.quantum, rate, &[]);
        ui.weak(rt("clock.quantum"));
        ui.end_row();

        ui.label(tr!("Minimum quantum", "Quantum minimum")).on_hover_text("default.clock.min-quantum");
        quantum_combo(ui, "pw_min", &mut edit.min, rate, &[]);
        ui.weak(rt("clock.min-quantum"));
        ui.end_row();

        ui.label(tr!("Maximum quantum", "Quantum maximum")).on_hover_text("default.clock.max-quantum");
        quantum_combo(ui, "pw_max", &mut edit.max, rate, &[16384, 32768]);
        ui.weak(rt("clock.max-quantum"));
        ui.end_row();

        ui.label(tr!("Quantum limit", "Limite du quantum")).on_hover_text(tr!(
            "default.clock.quantum-limit: absolute ceiling (8192 by default)",
            "default.clock.quantum-limit : plafond absolu (8192 par défaut)"
        ));
        quantum_combo(ui, "pw_lim", &mut edit.limit, rate, &[16384, 32768, 65536]);
        ui.weak("—");
        ui.end_row();
    });
    pw.edit = edit;

    ui.add_space(6.0);
    ui.weak(trf!(
        "Default latency: {:.1} ms · range {:.1} – {:.1} ms. A small quantum lowers latency but increases CPU usage and the risk of crackles.",
        "Latence par défaut : {:.1} ms · plage {:.1} – {:.1} ms. Un petit quantum réduit la latence mais augmente l'usage CPU et le risque de craquements.",
        latency_ms(pw.edit.quantum, pw.edit.rate),
        latency_ms(pw.edit.min, pw.edit.rate),
        latency_ms(pw.edit.max, pw.edit.rate)
    ));

    let (errors, warnings) = pw.edit.validate();
    for e in &errors {
        ui.colored_label(ui.visuals().error_fg_color, format!("✖ {e}"));
    }
    for w in &warnings {
        ui.horizontal(|ui| {
            ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {w}"));
            if ui.small_button(trf!("Raise the limit to {}", "Monter la limite à {}", pw.edit.max)).clicked() {
                pw.edit.limit = pw.edit.max;
            }
        });
    }

    ui.add_space(8.0);
    let dirty = pw.edit != pw.saved;
    ui.horizontal(|ui| {
        let apply = ui
            .add_enabled(dirty && errors.is_empty() && !pw.busy, egui::Button::new(RichText::new(tr!("✔ Apply", "✔ Appliquer")).strong()))
            .on_hover_text(tr!(
                "Writes the configuration, then restarts pipewire, pipewire-pulse and wireplumber (sound cuts out for a few seconds)",
                "Écrit la configuration puis redémarre pipewire, pipewire-pulse et wireplumber (coupure du son de quelques secondes)"
            ));
        if ui.add_enabled(dirty && !pw.busy, egui::Button::new(tr!("✖ Cancel", "✖ Annuler"))).clicked() {
            pw.edit = pw.saved.clone();
        }
        if ui.add_enabled(!pw.busy, egui::Button::new(tr!("⟳ Reload", "⟳ Recharger"))).clicked() {
            *pw = PwEditor::load();
        }
        if pw.busy {
            ui.spinner();
            ui.label(tr!("Restarting PipeWire…", "Redémarrage de PipeWire…"));
        } else if !dirty {
            ui.weak(tr!("No changes to apply.", "Aucune modification à appliquer."));
        } else if !errors.is_empty() {
            ui.colored_label(
                ui.visuals().error_fg_color,
                tr!("Fix the errors above to apply.", "Corrigez les erreurs ci-dessus pour appliquer."),
            );
        }
        if apply.clicked() {
            match pwconf::save(&pw.target, &pw.edit) {
                Ok(()) => {
                    pw.saved = pw.edit.clone();
                    pw.busy = true;
                    *pw.result.lock().unwrap() = None;
                    let res = pw.result.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let r = pwconf::restart().map(|_| {
                            tr!("Configuration applied, PipeWire restarted.", "Configuration appliquée, PipeWire redémarré.")
                                .to_owned()
                        });
                        *res.lock().unwrap() = Some(r);
                        ctx.request_repaint();
                    });
                }
                Err(e) => {
                    *pw.result.lock().unwrap() = Some(Err(trf!("Cannot write: {e}", "Écriture impossible : {e}")));
                }
            }
        }
    });
    if !pw.busy
        && let Some(res) = pw.result.lock().unwrap().as_ref()
    {
        match res {
            Ok(m) => ui.colored_label(Color32::from_rgb(60, 170, 60), m),
            Err(e) => ui.colored_label(ui.visuals().error_fg_color, e),
        };
    }
}

/// Regroupe les flux d'une même application (même nom + même PID).
fn group_streams(streams: &[StreamInfo]) -> Vec<Vec<&StreamInfo>> {
    let mut groups: Vec<Vec<&StreamInfo>> = Vec::new();
    for s in streams {
        match groups.iter_mut().find(|g| g[0].app == s.app && g[0].pid == s.pid) {
            Some(g) => g.push(s),
            None => groups.push(vec![s]),
        }
    }
    groups
}

/// Carte pour une application : un seul contrôle pour tous ses flux,
/// avec le détail de chaque flux dépliable.
fn group_card(
    ui: &mut egui::Ui,
    group: &[&StreamInfo],
    devices: &[Device],
    playback: bool,
    cmds: &mut Vec<Cmd>,
    expanded: &mut std::collections::HashSet<String>,
) {
    if group.len() == 1 {
        stream_card(ui, group[0], devices, playback, cmds);
        return;
    }
    let first = group[0];
    let key = format!("{playback}:{}:{:?}", first.app, first.pid);
    let open = expanded.contains(&key);
    let active = group.iter().filter(|s| !s.corked).count();
    egui::Frame::group(ui.style()).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let arrow = if open { "⏷" } else { "⏵" };
            if ui
                .add(egui::Button::new(RichText::new(arrow).size(14.0)).frame(false).min_size(egui::vec2(20.0, 20.0)))
                .on_hover_text(tr!("Show each stream separately", "Afficher chaque flux séparément"))
                .clicked()
            {
                if open {
                    expanded.remove(&key);
                } else {
                    expanded.insert(key.clone());
                }
            }
            ui.label(RichText::new(&first.app).strong().size(15.0));
            ui.weak(if crate::i18n::is_fr() {
                format!("{} flux ({} actif{})", group.len(), active, if active > 1 { "s" } else { "" })
            } else {
                format!("{} streams ({} active)", group.len(), active)
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let dev = first.device;
                let same = group.iter().all(|s| s.device == dev);
                let label = if same {
                    devices.iter().find(|d| d.index == dev).map(|d| d.description.clone()).unwrap_or("?".into())
                } else {
                    tr!("Several devices", "Plusieurs périphériques").into()
                };
                egui::ComboBox::from_id_salt(("gdev", playback, &key)).selected_text(label).width(240.0).show_ui(
                    ui,
                    |ui| {
                        for d in devices {
                            if ui.selectable_label(same && d.index == dev, &d.description).clicked() {
                                for s in group {
                                    if s.device != d.index {
                                        cmds.push(if playback {
                                            Cmd::MoveSinkInput(s.index, d.index)
                                        } else {
                                            Cmd::MoveSourceOutput(s.index, d.index)
                                        });
                                    }
                                }
                            }
                        }
                    },
                );
                ui.weak(if playback { tr!("on", "sur") } else { tr!("from", "depuis") });
            });
        });
        if let Some(pid) = first.pid {
            ui.weak(format!("{} (PID {pid})", first.binary));
        }
        // Contrôle global : on part du flux le plus fort.
        let loudest = group.iter().max_by_key(|s| s.volume.max().0).unwrap();
        let all_muted = group.iter().all(|s| s.mute);
        let (v, m) = vol_control(ui, &loudest.volume, all_muted, group.iter().any(|s| s.has_volume), 200.0);
        for s in group {
            if let Some(v) = v {
                // Mise à l'échelle proportionnelle : les écarts entre flux sont conservés.
                let top = percent(loudest.volume.max());
                let target = if top > 0.0 { v * percent(s.volume.max()) / top } else { v };
                let nv = with_volume(&s.volume, target);
                cmds.push(if playback {
                    Cmd::SinkInputVolume(s.index, nv)
                } else {
                    Cmd::SourceOutputVolume(s.index, nv)
                });
            }
            if let Some(m) = m {
                cmds.push(if playback { Cmd::SinkInputMute(s.index, m) } else { Cmd::SourceOutputMute(s.index, m) });
            }
        }
        if open {
            ui.add_space(4.0);
            ui.indent(("streams", &key), |ui| {
                for s in group {
                    stream_card(ui, s, devices, playback, cmds);
                }
            });
        }
    });
    ui.add_space(4.0);
}
