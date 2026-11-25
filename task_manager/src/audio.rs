//! Contrôle du son via l'API PulseAudio (fonctionne aussi avec pipewire-pulse).

use crate::i18n::{self, tr, trf};
use eframe::egui;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::subscribe::InterestMaskSet;
use pulse::context::{Context, FlagSet, State};
use pulse::def::PortAvailable;
use pulse::mainloop::threaded::Mainloop;
use pulse::proplist::{Proplist, properties};
pub use pulse::volume::{ChannelVolumes, Volume};

#[derive(Clone, Debug)]
pub struct Port {
    pub name: String,
    pub description: String,
    pub available: bool,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub volume: ChannelVolumes,
    pub mute: bool,
    pub ports: Vec<Port>,
    pub active_port: Option<String>,
    pub monitor_of: Option<u32>,
    pub running: bool,
    pub sample: String,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub index: u32,
    pub app: String,
    pub media: String,
    pub binary: String,
    pub pid: Option<i32>,
    pub device: u32,
    pub volume: ChannelVolumes,
    pub mute: bool,
    pub corked: bool,
    pub has_volume: bool,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub available: bool,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AudioState {
    pub connected: bool,
    pub error: Option<String>,
    pub server: String,
    pub default_sink: String,
    pub default_source: String,
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub sink_inputs: Vec<StreamInfo>,
    pub source_outputs: Vec<StreamInfo>,
    pub cards: Vec<Card>,
}

#[derive(Debug)]
pub enum Cmd {
    SinkVolume(u32, ChannelVolumes),
    SinkMute(u32, bool),
    SinkPort(u32, String),
    DefaultSink(String),
    SourceVolume(u32, ChannelVolumes),
    SourceMute(u32, bool),
    SourcePort(u32, String),
    DefaultSource(String),
    SinkInputVolume(u32, ChannelVolumes),
    SinkInputMute(u32, bool),
    MoveSinkInput(u32, u32),
    SourceOutputVolume(u32, ChannelVolumes),
    SourceOutputMute(u32, bool),
    MoveSourceOutput(u32, u32),
    CardProfile(u32, String),
    // interne
    Refresh,
    Disconnected,
}

#[derive(Clone)]
pub struct Audio {
    pub state: Arc<Mutex<AudioState>>,
    tx: Sender<Cmd>,
}

impl Audio {
    pub fn start(ctx: egui::Context) -> Self {
        let state = Arc::new(Mutex::new(AudioState::default()));
        let (tx, rx) = channel();
        let st = state.clone();
        let tx2 = tx.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || audio_thread(st, tx2, rx, ctx))
            .expect("thread audio");
        Audio { state, tx }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

pub fn percent(v: Volume) -> f32 {
    v.0 as f32 / Volume::NORMAL.0 as f32 * 100.0
}

pub fn from_percent(p: f32) -> Volume {
    Volume((p.max(0.0) / 100.0 * Volume::NORMAL.0 as f32) as u32)
}

/// Applique un nouveau volume max en conservant la balance.
pub fn with_volume(cv: &ChannelVolumes, pct: f32) -> ChannelVolumes {
    let mut v = *cv;
    if v.max().0 == 0 {
        let n = v.len().max(1);
        v.set(n, from_percent(pct));
    } else {
        v.scale(from_percent(pct));
    }
    v
}

fn audio_thread(state: Arc<Mutex<AudioState>>, tx: Sender<Cmd>, rx: Receiver<Cmd>, ui: egui::Context) {
    loop {
        match run_session(&state, &tx, &rx, &ui) {
            Ok(()) => return,
            Err(e) => {
                {
                    let mut s = state.lock().unwrap();
                    *s = AudioState { error: Some(e), ..Default::default() };
                }
                ui.request_repaint();
                std::thread::sleep(Duration::from_secs(2));
                // vider les commandes en attente
                while rx.try_recv().is_ok() {}
            }
        }
    }
}

fn run_session(
    state: &Arc<Mutex<AudioState>>,
    tx: &Sender<Cmd>,
    rx: &Receiver<Cmd>,
    ui: &egui::Context,
) -> Result<(), String> {
    let mut ml = Mainloop::new()
        .ok_or(tr!("cannot create the PulseAudio main loop", "impossible de créer la boucle PulseAudio"))?;
    let mut props = Proplist::new().ok_or("proplist")?;
    let _ = props.set_str(properties::APPLICATION_NAME, i18n::app_name());
    let mut ctx = Context::new_with_proplist(&ml, i18n::app_name(), &props)
        .ok_or(tr!("PulseAudio context", "contexte PulseAudio"))?;
    ctx.connect(None, FlagSet::NOFAIL, None)
        .map_err(|e| trf!("PulseAudio connection: {e}", "connexion PulseAudio : {e}"))?;
    ml.start().map_err(|e| trf!("main loop start: {e}", "démarrage boucle : {e}"))?;

    // Attente de l'état « prêt ».
    let mut tries = 0;
    loop {
        ml.lock();
        let st = ctx.get_state();
        ml.unlock();
        match st {
            State::Ready => break,
            State::Failed | State::Terminated => {
                ml.stop();
                return Err(
                    tr!("PulseAudio/PipeWire server unreachable", "serveur PulseAudio/PipeWire injoignable").into()
                );
            }
            _ => {
                tries += 1;
                if tries > 500 {
                    ml.stop();
                    return Err(tr!("PulseAudio connection timed out", "délai de connexion PulseAudio dépassé").into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    ml.lock();
    {
        let tx_ev = tx.clone();
        ctx.set_subscribe_callback(Some(Box::new(move |_, _, _| {
            let _ = tx_ev.send(Cmd::Refresh);
        })));
        let tx_st = tx.clone();
        // Le callback d'état ne peut pas interroger le contexte ici : on signale
        // simplement et la boucle principale vérifiera.
        ctx.set_state_callback(Some(Box::new(move || {
            let _ = tx_st.send(Cmd::Disconnected);
        })));
        ctx.subscribe(
            InterestMaskSet::SINK
                | InterestMaskSet::SOURCE
                | InterestMaskSet::SINK_INPUT
                | InterestMaskSet::SOURCE_OUTPUT
                | InterestMaskSet::SERVER
                | InterestMaskSet::CARD,
            |_| {},
        );
    }
    ml.unlock();
    {
        let mut s = state.lock().unwrap();
        s.connected = true;
        s.error = None;
    }
    let _ = tx.send(Cmd::Refresh);

    loop {
        let Ok(cmd) = rx.recv() else {
            ml.stop();
            return Ok(());
        };
        let mut refresh = false;
        let mut check_state = false;
        let mut cmds = vec![cmd];
        // Regroupement : on vide la file pour éviter de rafraîchir 50 fois.
        while let Ok(c) = rx.try_recv() {
            cmds.push(c);
        }
        ml.lock();
        {
            let mut intro = ctx.introspect();
            for c in cmds {
                match c {
                    Cmd::Refresh => refresh = true,
                    Cmd::Disconnected => check_state = true,
                    Cmd::SinkVolume(i, v) => {
                        intro.set_sink_volume_by_index(i, &v, None);
                    }
                    Cmd::SinkMute(i, m) => {
                        intro.set_sink_mute_by_index(i, m, None);
                    }
                    Cmd::SinkPort(i, p) => {
                        intro.set_sink_port_by_index(i, &p, None);
                    }
                    Cmd::SourceVolume(i, v) => {
                        intro.set_source_volume_by_index(i, &v, None);
                    }
                    Cmd::SourceMute(i, m) => {
                        intro.set_source_mute_by_index(i, m, None);
                    }
                    Cmd::SourcePort(i, p) => {
                        intro.set_source_port_by_index(i, &p, None);
                    }
                    Cmd::SinkInputVolume(i, v) => {
                        intro.set_sink_input_volume(i, &v, None);
                    }
                    Cmd::SinkInputMute(i, m) => {
                        intro.set_sink_input_mute(i, m, None);
                    }
                    Cmd::MoveSinkInput(i, s) => {
                        intro.move_sink_input_by_index(i, s, None);
                    }
                    Cmd::SourceOutputVolume(i, v) => {
                        intro.set_source_output_volume(i, &v, None);
                    }
                    Cmd::SourceOutputMute(i, m) => {
                        intro.set_source_output_mute(i, m, None);
                    }
                    Cmd::MoveSourceOutput(i, s) => {
                        intro.move_source_output_by_index(i, s, None);
                    }
                    Cmd::CardProfile(i, p) => {
                        intro.set_card_profile_by_index(i, &p, None);
                    }
                    Cmd::DefaultSink(n) => {
                        ctx.set_default_sink(&n, |_| {});
                        refresh = true;
                    }
                    Cmd::DefaultSource(n) => {
                        ctx.set_default_source(&n, |_| {});
                        refresh = true;
                    }
                }
            }
        }
        if check_state && matches!(ctx.get_state(), State::Failed | State::Terminated) {
            ml.unlock();
            ml.stop();
            return Err(tr!("connection to the sound server lost", "connexion au serveur son perdue").into());
        }
        if refresh {
            request_all(&ctx, state, ui);
        }
        ml.unlock();
    }
}

fn s(v: &Option<std::borrow::Cow<'_, str>>) -> String {
    v.as_deref().unwrap_or("").to_owned()
}

fn request_all(ctx: &Context, state: &Arc<Mutex<AudioState>>, ui: &egui::Context) {
    let intro = ctx.introspect();

    let st = state.clone();
    let u = ui.clone();
    intro.get_server_info(move |info| {
        let mut s_ = st.lock().unwrap();
        s_.default_sink = s(&info.default_sink_name);
        s_.default_source = s(&info.default_source_name);
        s_.server = format!("{} {}", s(&info.server_name), s(&info.server_version));
        u.request_repaint();
    });

    let st = state.clone();
    let u = ui.clone();
    let mut acc = Vec::new();
    intro.get_sink_info_list(move |r| match r {
        ListResult::Item(i) => acc.push(Device {
            index: i.index,
            name: s(&i.name),
            description: s(&i.description),
            volume: i.volume,
            mute: i.mute,
            ports: i
                .ports
                .iter()
                .map(|p| Port {
                    name: s(&p.name),
                    description: s(&p.description),
                    available: p.available != PortAvailable::No,
                })
                .collect(),
            active_port: i.active_port.as_ref().map(|p| s(&p.name)),
            monitor_of: None,
            running: i.state == pulse::def::SinkState::Running,
            sample: i.sample_spec.print(),
        }),
        ListResult::End => {
            st.lock().unwrap().sinks = std::mem::take(&mut acc);
            u.request_repaint();
        }
        ListResult::Error => {}
    });

    let st = state.clone();
    let u = ui.clone();
    let mut acc = Vec::new();
    intro.get_source_info_list(move |r| match r {
        ListResult::Item(i) => acc.push(Device {
            index: i.index,
            name: s(&i.name),
            description: s(&i.description),
            volume: i.volume,
            mute: i.mute,
            ports: i
                .ports
                .iter()
                .map(|p| Port {
                    name: s(&p.name),
                    description: s(&p.description),
                    available: p.available != PortAvailable::No,
                })
                .collect(),
            active_port: i.active_port.as_ref().map(|p| s(&p.name)),
            monitor_of: i.monitor_of_sink,
            running: i.state == pulse::def::SourceState::Running,
            sample: i.sample_spec.print(),
        }),
        ListResult::End => {
            st.lock().unwrap().sources = std::mem::take(&mut acc);
            u.request_repaint();
        }
        ListResult::Error => {}
    });

    let st = state.clone();
    let u = ui.clone();
    let mut acc = Vec::new();
    intro.get_sink_input_info_list(move |r| match r {
        ListResult::Item(i) => {
            acc.push(stream_from(i.index, &i.proplist, s(&i.name), i.sink, i.volume, i.mute, i.corked, i.has_volume))
        }
        ListResult::End => {
            st.lock().unwrap().sink_inputs = std::mem::take(&mut acc);
            u.request_repaint();
        }
        ListResult::Error => {}
    });

    let st = state.clone();
    let u = ui.clone();
    let mut acc = Vec::new();
    intro.get_source_output_info_list(move |r| match r {
        ListResult::Item(i) => {
            // On masque les moniteurs de crête (pavucontrol, nous-mêmes…)
            let app = i.proplist.get_str(properties::APPLICATION_NAME).unwrap_or_default();
            // (Le nom dépend de la langue choisie au moment de la connexion.)
            if app == "Task Manager" || app == "Gestionnaire des tâches" {
                return;
            }
            acc.push(stream_from(i.index, &i.proplist, s(&i.name), i.source, i.volume, i.mute, i.corked, i.has_volume))
        }
        ListResult::End => {
            st.lock().unwrap().source_outputs = std::mem::take(&mut acc);
            u.request_repaint();
        }
        ListResult::Error => {}
    });

    let st = state.clone();
    let u = ui.clone();
    let mut acc = Vec::new();
    intro.get_card_info_list(move |r| match r {
        ListResult::Item(i) => {
            let desc = i.proplist.get_str("device.description").unwrap_or_else(|| s(&i.name));
            acc.push(Card {
                index: i.index,
                name: s(&i.name),
                description: desc,
                profiles: i
                    .profiles
                    .iter()
                    .map(|p| Profile { name: s(&p.name), description: s(&p.description), available: p.available })
                    .collect(),
                active_profile: i.active_profile.as_ref().map(|p| s(&p.name)),
            })
        }
        ListResult::End => {
            st.lock().unwrap().cards = std::mem::take(&mut acc);
            u.request_repaint();
        }
        ListResult::Error => {}
    });
}

#[allow(clippy::too_many_arguments)]
fn stream_from(
    index: u32,
    props: &Proplist,
    name: String,
    device: u32,
    volume: ChannelVolumes,
    mute: bool,
    corked: bool,
    has_volume: bool,
) -> StreamInfo {
    let app = props
        .get_str(properties::APPLICATION_NAME)
        .or_else(|| props.get_str(properties::APPLICATION_PROCESS_BINARY))
        .unwrap_or_else(|| name.clone());
    StreamInfo {
        index,
        app,
        media: props.get_str(properties::MEDIA_NAME).unwrap_or(name),
        binary: props.get_str(properties::APPLICATION_PROCESS_BINARY).unwrap_or_default(),
        pid: props.get_str(properties::APPLICATION_PROCESS_ID).and_then(|p| p.parse().ok()),
        device,
        volume,
        mute,
        corked,
        has_volume,
    }
}
