//! Partie Wayland : surface `wlr-layer-shell` au-dessus de tout, clavier
//! exclusif, rendu logiciel dans un tampon partagé (wl_shm).

use std::io::Write;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, QueueHandle,
            globals::registry_queue_init,
            protocol::{wl_keyboard, wl_output, wl_seat, wl_shm, wl_surface},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};

use crate::config::{Config, NAME};
use crate::desktop::{self, Item};
use crate::i18n::{self, tr, trf};
use crate::pins;
use crate::render;
use crate::ui::{Action, KeyInput, Ui};

struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    buffer: Option<Buffer>,
    layer: Option<LayerSurface>,
    loop_handle: LoopHandle<'static, App>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    modifiers: Modifiers,

    cfg: Config,
    items: Vec<Item>,
    ui: Ui,

    /// Taille logique (avant mise à l'échelle HiDPI).
    width: u32,
    height: u32,
    scale: i32,
    configured: bool,
    /// Code de sortie, une fois qu'il faut quitter.
    exit: Option<i32>,
}

/// Affiche le menu et attend un choix. Renvoie le code de sortie : 0 si
/// une entrée a été choisie, 1 si le menu a été annulé.
pub fn run(cfg: Config, items: Vec<Item>) -> Result<i32, String> {
    let conn = Connection::connect_to_env().map_err(|e| {
        trf!(
            "cannot connect to the Wayland server ({e}). {NAME} must be started \
             from a Wayland session (sway or another wlroots compositor).",
            "impossible de se connecter au serveur Wayland ({e}). {NAME} doit être lancé \
             depuis une session Wayland (sway ou autre compositeur wlroots)."
        )
    })?;
    let (globals, mut event_queue) = registry_queue_init(&conn).map_err(|e| e.to_string())?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<'static, App> = EventLoop::try_new().map_err(|e| e.to_string())?;

    let missing = |proto: &str| {
        trf!(
            "the compositor does not provide the {proto} protocol. A wlroots compositor \
             (sway, Hyprland, river...) is required.",
            "le compositeur ne fournit pas le protocole {proto}. Un compositeur wlroots \
             (sway, Hyprland, river...) est nécessaire."
        )
    };
    let compositor = CompositorState::bind(&globals, &qh).map_err(|_| missing("wl_compositor"))?;
    let layer_shell = LayerShell::bind(&globals, &qh).map_err(|_| missing("zwlr_layer_shell_v1"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|_| missing("wl_shm"))?;

    let height = render::window_height(&cfg).map_err(|e| e.to_string())?;
    let pool = SlotPool::new((cfg.width.max(1920) * height * 4) as usize, &shm)
        .map_err(|e| trf!("shared buffer: {e}", "tampon partagé : {e}"))?;

    let ui = Ui::new(&items, &cfg);
    let mut app = App {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        pool,
        buffer: None,
        layer: None,
        loop_handle: event_loop.handle(),
        keyboard: None,
        modifiers: Modifiers::default(),
        width: cfg.width,
        height,
        scale: cfg.scale.map_or(1, |s| s as i32),
        configured: false,
        exit: None,
        cfg,
        items,
        ui,
    };

    // Laisse les sorties annoncer leur nom avant de choisir celle demandée.
    event_queue.roundtrip(&mut app).map_err(|e| e.to_string())?;
    let output = app.find_output();

    let surface = compositor.create_surface(&qh);
    surface.set_buffer_scale(app.scale);
    let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some(NAME), output.as_ref());
    let mut anchor = if app.cfg.bottom { Anchor::BOTTOM } else { Anchor::TOP };
    if app.cfg.width == 0 {
        anchor |= Anchor::LEFT | Anchor::RIGHT;
    }
    let margin = app.cfg.margin as i32;
    layer.set_anchor(anchor);
    layer.set_size(app.cfg.width, height);
    layer.set_margin(margin, margin, margin, margin);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    // Premier commit sans tampon : le compositeur répond par un configure.
    layer.commit();
    app.layer = Some(layer);

    WaylandSource::new(conn, event_queue).insert(event_loop.handle()).map_err(|e| e.to_string())?;

    loop {
        if let Some(code) = app.exit {
            return Ok(code);
        }
        event_loop.dispatch(None, &mut app).map_err(|e| e.to_string())?;
    }
}

impl App {
    fn find_output(&self) -> Option<wl_output::WlOutput> {
        let wanted = self.cfg.output.as_deref()?;
        let found = self
            .output_state
            .outputs()
            .find(|o| self.output_state.info(o).and_then(|i| i.name).is_some_and(|n| n == wanted));
        if found.is_none() {
            eprintln!(
                "{NAME}: {}",
                trf!(
                    "output '{wanted}' not found, the compositor will choose",
                    "sortie « {wanted} » introuvable, le compositeur choisira"
                )
            );
        }
        found
    }

    fn draw(&mut self) {
        if let Err(e) = self.try_draw() {
            eprintln!("{NAME}: {}", trf!("rendering error: {e}", "erreur de rendu : {e}"));
        }
    }

    fn try_draw(&mut self) -> Result<(), String> {
        let Some(layer) = &self.layer else {
            return Ok(());
        };
        if !self.configured {
            return Ok(());
        }
        let scale = self.scale.max(1);
        let w = (self.width as i32 * scale).max(1);
        let h = (self.height as i32 * scale).max(1);

        let mut image = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).map_err(|e| e.to_string())?;
        {
            let cr = cairo::Context::new(&image).map_err(|e| e.to_string())?;
            cr.scale(f64::from(scale), f64::from(scale));
            render::draw(&cr, &self.cfg, &self.items, &self.ui, f64::from(self.width), f64::from(self.height))
                .map_err(|e| e.to_string())?;
        }
        image.flush();
        let stride = image.stride();

        let (buffer, canvas) =
            self.pool.create_buffer(w, h, stride, wl_shm::Format::Argb8888).map_err(|e| e.to_string())?;
        let data = image.data().map_err(|e| e.to_string())?;
        // Le pool arrondit la taille de ses tampons : on ne copie que l'image.
        let n = data.len().min(canvas.len());
        canvas[..n].copy_from_slice(&data[..n]);

        let surface = layer.wl_surface();
        surface.damage_buffer(0, 0, w, h);
        buffer.attach_to(surface).map_err(|e| e.to_string())?;
        layer.commit();
        // L'ancien tampon est libéré dès que le compositeur le rend.
        self.buffer = Some(buffer);
        Ok(())
    }

    fn on_key(&mut self, event: KeyEvent) {
        let key = KeyInput {
            sym: event.keysym,
            text: event.utf8,
            ctrl: self.modifiers.ctrl,
            alt: self.modifiers.alt,
            shift: self.modifiers.shift,
        };
        match self.ui.handle_key(&key, &self.items, &self.cfg) {
            Action::None => {}
            Action::Redraw => self.draw(),
            Action::Cancel => self.exit = Some(1),
            Action::Accept { item, close } => {
                if let Some(i) = item {
                    self.activate(i);
                }
                if close {
                    self.exit = Some(if item.is_some() { 0 } else { 1 });
                } else {
                    self.draw();
                }
            }
            Action::AcceptRaw(command) => {
                if self.cfg.dmenu {
                    print_choice(&command);
                } else {
                    launch(&desktop::shell_argv(&command));
                }
                self.exit = Some(0);
            }
            Action::TogglePin(i) => {
                self.edit_pins(i, |names, items| pins::toggle(names, &items[i], items[i].pinned.is_none()));
                self.draw();
            }
            Action::MovePin { item, up } => {
                self.edit_pins(item, |names, items| {
                    pins::move_pin(names, items, &items[item], up);
                });
                self.draw();
            }
            Action::ToggleLanguage => {
                self.toggle_language();
                self.draw();
            }
        }
    }

    /// Modifie les épingles du fichier de config, puis réordonne les
    /// résultats en gardant l'entrée `index` sélectionnée.
    fn edit_pins(&mut self, index: usize, edit: impl FnOnce(&mut Vec<String>, &[Item])) {
        let Some(path) = self.cfg.config_path.clone() else {
            eprintln!(
                "{NAME}: {}",
                tr!(
                    "no config file (HOME not set), cannot pin",
                    "aucun fichier de config (HOME non défini), épinglage impossible"
                )
            );
            return;
        };
        match pins::edit_in_file(&path, |names| edit(names, &self.items)) {
            Ok(names) => {
                self.cfg.set_file_pins(&names);
                self.cfg.pins.apply(&mut self.items);
                self.ui.refresh(&self.items, &self.cfg, index);
            }
            Err(e) => eprintln!("{NAME}: {} : {e}", path.display()),
        }
    }

    /// Passe à l'autre langue : prompt, noms des applications, et option
    /// `language` du fichier de config pour les prochains lancements.
    fn toggle_language(&mut self) {
        let lang = i18n::current().other();
        i18n::set(lang);
        // Recharge les noms traduits en gardant la même application sélectionnée.
        let keep = self.ui.selected_item().and_then(|i| self.items[i].desktop_id.clone());
        self.items = desktop::load_applications();
        self.cfg.pins.apply(&mut self.items);
        match keep.and_then(|id| self.items.iter().position(|it| it.desktop_id.as_ref() == Some(&id))) {
            Some(i) => self.ui.refresh(&self.items, &self.cfg, i),
            None => self.ui.refilter(&self.items, &self.cfg),
        }
        match &self.cfg.config_path {
            Some(path) => {
                if let Err(e) = pins::set_key_in_file(path, "language", lang.code()) {
                    eprintln!("{NAME}: {} : {e}", path.display());
                }
            }
            None => eprintln!(
                "{NAME}: {}",
                tr!(
                    "no config file (HOME not set), language not saved",
                    "aucun fichier de config (HOME non défini), langue non enregistrée"
                )
            ),
        }
    }

    fn activate(&self, index: usize) {
        let item = &self.items[index];
        if self.cfg.dmenu {
            print_choice(&item.display);
        } else if let Some(argv) = desktop::item_argv(item, &self.cfg.terminal) {
            launch(&argv);
        }
    }
}

fn print_choice(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|_| out.flush());
}

fn launch(argv: &[String]) {
    if let Err(e) = desktop::spawn(argv) {
        eprintln!("{NAME}: {}", trf!("cannot launch '{}': {e}", "impossible de lancer « {} » : {e}", argv.join(" ")));
    }
}

// ---------------------------------------------------------------------------
// Gestionnaires d'événements
// ---------------------------------------------------------------------------

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = Some(1);
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let (w, h) = configure.new_size;
        if w > 0 {
            self.width = w;
        }
        if h > 0 {
            self.height = h;
        }
        self.configured = true;
        self.draw();
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.on_key(event);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.on_key(event);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.loop_handle.clone(),
                Box::new(|app: &mut App, _, event| app.on_key(event)),
            ) {
                Ok(kb) => self.keyboard = Some(kb),
                Err(e) => eprintln!("{NAME}: {}", trf!("keyboard unavailable: {e}", "clavier indisponible : {e}")),
            }
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard
            && let Some(kb) = self.keyboard.take()
        {
            kb.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        // Suit l'échelle de l'écran, sauf si elle est imposée par la config.
        if self.cfg.scale.is_none() && new_factor != self.scale {
            self.scale = new_factor;
            surface.set_buffer_scale(new_factor);
            self.draw();
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
