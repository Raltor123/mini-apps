//! Interface egui : menus, canevas, panneau des calques, boîtes de dialogue.
//!
//! Tout passe par [`Cmd`] : menus et raccourcis produisent les mêmes commandes, traitées
//! au même endroit. `GrainApp::ui` n'a besoin que d'un `egui::Context`, donc l'interface
//! se fait tourner sans fenêtre dans les tests.

use std::time::Duration;

use egui::{
    Color32, Context, Key, PointerButton, Pos2, Rect as ERect, Sense, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};
use grain_core::{Anchor, BlendMode, Rect, RgbaImage, Transform};
use grain_core::{i18n, tr, trf};
use grain_denoise::Preset;

use crate::dialog::Dialog;
use crate::files;
use crate::state::{AppState, DenoiseOptions, Engine, Tool};
use crate::view::{MAX_TEXTURE_SIDE, View, downscale_for_display};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    NewDialog,
    NewFromClipboard,
    Open,
    Save,
    SaveAs,
    Export,
    Quit,
    Undo,
    Redo,
    Copy,
    Paste,
    ApplyCrop,
    CancelSelection,
    ResizeDialog,
    CanvasDialog,
    Transform(Transform),
    Flatten,
    DenoiseDialog,
    NewLayer,
    Duplicate,
    Delete,
    LayerUp,
    LayerDown,
    Fit,
    Actual,
}

struct NewDlg {
    w: u32,
    h: u32,
    color: Color32,
    transparent: bool,
}

struct ResizeDlg {
    w: u32,
    h: u32,
    ratio: f32,
    keep_ratio: bool,
}

struct CanvasDlg {
    w: u32,
    h: u32,
    anchor: Anchor,
}

#[derive(Clone, Copy, PartialEq)]
enum LiftMode {
    Auto,
    Off,
    Manual,
}

struct DenoiseDlg {
    opts: DenoiseOptions,
    assume_qf: bool,
    qf: u32,
    /// Moteur « réseau de neurones » choisi (sinon classique).
    network: bool,
    net_model: &'static str,
    lift_mode: LiftMode,
    lift_manual: f32,
    /// État d'ONNX Runtime, lu une fois à la première sélection du réseau.
    runtime: Option<Result<String, String>>,
    /// Résultat du test du GPU (fait une fois, à l'ouverture du réseau).
    gpu: Option<Result<(), String>>,
}

#[derive(Default)]
struct Dialogs {
    new: Option<NewDlg>,
    resize: Option<ResizeDlg>,
    canvas: Option<CanvasDlg>,
    denoise: Option<DenoiseDlg>,
    confirm_quit: bool,
}

struct TexCache {
    version: u64,
    canvas: Rect,
    handle: TextureHandle,
}

pub struct GrainApp {
    pub st: AppState,
    view: View,
    generation_seen: u64,
    texture: Option<TexCache>,
    checker: Option<TextureHandle>,
    dlg: Dialogs,
    move_acc: Vec2,
    crop_anchor: Option<Pos2>,
    delete_outside: bool,
    last_title: String,
    quit_confirmed: bool,
    viewport_size: Vec2,
    /// Fenêtre principale, donnée aux dialogues de fichiers pour qu'ils flottent sous Sway.
    parent: Option<files::Parent>,
    viewport_min: Pos2,
}

fn to_color_image(img: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.data)
}

impl GrainApp {
    /// Ouvre `file` au démarrage s'il est fourni (ligne de commande, « Ouvrir avec… »).
    pub fn with_file(file: Option<&std::path::Path>) -> Self {
        let mut app = Self::new();
        if let Some(f) = file {
            app.st.open_path(f);
        }
        app
    }

    pub fn new() -> Self {
        Self {
            st: AppState::new(),
            view: View::default(),
            generation_seen: u64::MAX,
            texture: None,
            checker: None,
            dlg: Dialogs::default(),
            move_acc: Vec2::ZERO,
            crop_anchor: None,
            delete_outside: false,
            last_title: String::new(),
            quit_confirmed: false,
            viewport_size: vec2(800.0, 600.0),
            parent: None,
            viewport_min: Pos2::ZERO,
        }
    }

    // ------------------------------------------------------------ commandes

    pub fn run(&mut self, ctx: &Context, cmd: Cmd) {
        match cmd {
            Cmd::NewDialog => {
                let c = self.st.doc.canvas();
                self.dlg.new = Some(NewDlg { w: c.w, h: c.h, color: Color32::WHITE, transparent: false });
            }
            Cmd::NewFromClipboard => self.st.new_from_clipboard(),
            Cmd::Open => {
                if let Some(p) = files::pick_open(self.parent.as_ref()) {
                    self.st.open_path(&p);
                }
            }
            Cmd::Save => match self.st.save_target().map(std::path::Path::to_path_buf) {
                Some(p) => self.st.save_to(&p),
                None => self.run(ctx, Cmd::SaveAs),
            },
            Cmd::SaveAs => {
                let name = self.title_stem();
                if let Some(p) = files::pick_save_project(self.parent.as_ref(), &name) {
                    self.st.save_to(&p);
                }
            }
            Cmd::Export => {
                let name = self.title_stem();
                if let Some(p) = files::pick_export(self.parent.as_ref(), &name) {
                    self.st.save_to(&p);
                }
            }
            Cmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Undo => self.st.undo(),
            Cmd::Redo => self.st.redo(),
            Cmd::Copy => self.st.copy_to_clipboard(),
            Cmd::Paste => self.st.paste_as_layer(),
            Cmd::ApplyCrop => self.st.apply_crop(self.delete_outside),
            Cmd::CancelSelection => self.st.selection = None,
            Cmd::ResizeDialog => {
                let c = self.st.doc.canvas();
                self.dlg.resize = Some(ResizeDlg { w: c.w, h: c.h, ratio: c.w as f32 / c.h as f32, keep_ratio: true });
            }
            Cmd::CanvasDialog => {
                let c = self.st.doc.canvas();
                self.dlg.canvas = Some(CanvasDlg { w: c.w, h: c.h, anchor: Anchor::Center });
            }
            Cmd::Transform(t) => {
                self.st.transform_image(t);
                if t.swaps_axes() {
                    self.fit();
                }
            }
            Cmd::Flatten => self.st.flatten(),
            Cmd::DenoiseDialog => {
                self.dlg.denoise = Some(DenoiseDlg {
                    opts: DenoiseOptions::default(),
                    assume_qf: false,
                    qf: 75,
                    network: false,
                    net_model: grain_nn::MODELS[0].id,
                    lift_mode: LiftMode::Auto,
                    lift_manual: 3.0,
                    runtime: None,
                    gpu: None,
                });
            }
            Cmd::NewLayer => self.st.new_layer(),
            Cmd::Duplicate => self.st.duplicate_active(),
            Cmd::Delete => self.st.delete_active(),
            Cmd::LayerUp => self.st.move_active(true),
            Cmd::LayerDown => self.st.move_active(false),
            Cmd::Fit => self.fit(),
            Cmd::Actual => self.view.set_zoom_centered(self.viewport_size, 1.0),
        }
    }

    fn title_stem(&self) -> String {
        self.st.title().trim_end_matches(" — Grain").trim_end_matches(" •").to_owned()
    }

    fn fit(&mut self) {
        let c = self.st.doc.canvas();
        self.view.fit(self.viewport_size, pos2(c.x as f32, c.y as f32), vec2(c.w as f32, c.h as f32));
    }

    // ------------------------------------------------------------ une image

    pub fn ui(&mut self, root: &mut egui::Ui) {
        let ctx = &root.ctx().clone();
        if self.st.poll_job() {
            ctx.request_repaint();
        }
        if self.st.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.handle_close_request(ctx);
        self.handle_drops(ctx);
        self.handle_shortcuts(ctx);

        let mut cmds = Vec::new();
        egui::Panel::top("menu").show(root, |ui| {
            egui::MenuBar::new().ui(ui, |ui| self.menus(ui, &mut cmds));
        });
        egui::Panel::top("tools").show(root, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.st.tool, Tool::Move, tr!("Move", "Déplacer"));
                ui.selectable_value(&mut self.st.tool, Tool::Crop, tr!("Crop", "Recadrer"));
                ui.separator();
                if ui.button(tr!("Fit", "Ajuster")).clicked() {
                    cmds.push(Cmd::Fit);
                }
                if ui.button("100 %").clicked() {
                    cmds.push(Cmd::Actual);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), settings_menu);
            });
        });
        egui::Panel::bottom("status").show(root, |ui| self.status_bar(ui));
        egui::Panel::right("layers").default_size(260.0).show(root, |ui| self.side_panel(ui, &mut cmds));
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(root, |ui| self.canvas(ctx, ui, &mut cmds));

        for c in cmds {
            self.run(ctx, c);
        }
        self.dialogs(ctx);

        let title = self.st.title();
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }

    fn handle_close_request(&mut self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.st.is_dirty() && !self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dlg.confirm_quit = true;
        }
    }

    fn handle_drops(&mut self, ctx: &Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped.into_iter().next().map(|f| f.path().to_path_buf()) {
            self.st.open_path(&path);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let cmds: Vec<Cmd> = ctx.input(|i| {
            let (cmd, shift) = (i.modifiers.command, i.modifiers.shift);
            let mut v = Vec::new();
            let mut on = |cond: bool, c: Cmd| {
                if cond {
                    v.push(c);
                }
            };
            on(cmd && !shift && i.key_pressed(Key::Z), Cmd::Undo);
            on((cmd && shift && i.key_pressed(Key::Z)) || (cmd && i.key_pressed(Key::Y)), Cmd::Redo);
            on(cmd && !shift && i.key_pressed(Key::O), Cmd::Open);
            on(cmd && !shift && i.key_pressed(Key::S), Cmd::Save);
            on(cmd && shift && i.key_pressed(Key::S), Cmd::SaveAs);
            on(cmd && !shift && i.key_pressed(Key::N), Cmd::NewDialog);
            // La fenêtre désactive la conversion de Ctrl+C / Ctrl+V par egui (voir main.rs) : ce sont
            // des touches. Les événements Copy / Paste restent acceptés, d'où qu'ils viennent.
            let has = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            let paste = has(|e| matches!(e, egui::Event::Paste(_)))
                || (cmd && i.key_pressed(Key::V))
                || (shift && !cmd && i.key_pressed(Key::Insert));
            let copy = has(|e| matches!(e, egui::Event::Copy))
                || (cmd && i.key_pressed(Key::C))
                || (cmd && i.key_pressed(Key::Insert));
            on(paste, Cmd::Paste);
            on(copy, Cmd::Copy);
            on(!cmd && i.key_pressed(Key::Enter), Cmd::ApplyCrop);
            on(!cmd && i.key_pressed(Key::Escape), Cmd::CancelSelection);
            on(!cmd && i.key_pressed(Key::Num0), Cmd::Fit);
            on(!cmd && i.key_pressed(Key::Num1), Cmd::Actual);
            v
        });
        for c in cmds {
            // Entrée ne sert au recadrage que si une sélection existe.
            if c == Cmd::ApplyCrop && (self.st.selection.is_none() || self.st.tool != Tool::Crop) {
                continue;
            }
            self.run(ctx, c);
        }
    }

    // ------------------------------------------------------------ menus

    fn menus(&mut self, ui: &mut egui::Ui, cmds: &mut Vec<Cmd>) {
        let busy = self.st.busy();
        let mut item = |ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool, cmd: Cmd| {
            let b = egui::Button::new(label).shortcut_text(shortcut);
            if ui.add_enabled(enabled, b).clicked() {
                cmds.push(cmd);
                ui.close();
            }
        };
        ui.menu_button(tr!("File", "Fichier"), |ui| {
            item(ui, tr!("New image…", "Nouvelle image…"), "Ctrl+N", true, Cmd::NewDialog);
            item(ui, tr!("New from clipboard", "Nouvelle depuis le presse-papiers"), "", !busy, Cmd::NewFromClipboard);
            item(ui, tr!("Open…", "Ouvrir…"), "Ctrl+O", true, Cmd::Open);
            ui.separator();
            item(ui, tr!("Save", "Enregistrer"), "Ctrl+S", true, Cmd::Save);
            item(
                ui,
                tr!("Save as… (.ora)", "Enregistrer sous… (.ora)"),
                tr!("Ctrl+Shift+S", "Ctrl+Maj+S"),
                true,
                Cmd::SaveAs,
            );
            item(ui, tr!("Export flattened image…", "Exporter l'image aplatie…"), "", true, Cmd::Export);
            ui.separator();
            item(ui, tr!("Quit", "Quitter"), "", true, Cmd::Quit);
        });
        ui.menu_button(tr!("Edit", "Édition"), |ui| {
            let undo = self
                .st
                .doc
                .undo_name()
                .map_or(tr!("Undo", "Annuler").to_owned(), |n| trf!("Undo: {n}", "Annuler : {n}"));
            let redo = self
                .st
                .doc
                .redo_name()
                .map_or(tr!("Redo", "Rétablir").to_owned(), |n| trf!("Redo: {n}", "Rétablir : {n}"));
            item(ui, &undo, "Ctrl+Z", self.st.doc.can_undo(), Cmd::Undo);
            item(ui, &redo, tr!("Ctrl+Shift+Z", "Ctrl+Maj+Z"), self.st.doc.can_redo(), Cmd::Redo);
            ui.separator();
            item(ui, tr!("Copy image", "Copier l'image"), "Ctrl+C", !busy, Cmd::Copy);
            item(ui, tr!("Paste as layer", "Coller comme calque"), "Ctrl+V", !busy, Cmd::Paste);
        });
        ui.menu_button("Image", |ui| {
            item(
                ui,
                tr!("Crop to selection", "Recadrer sur la sélection"),
                tr!("Enter", "Entrée"),
                self.st.selection.is_some(),
                Cmd::ApplyCrop,
            );
            item(ui, tr!("Resize image…", "Redimensionner l'image…"), "", true, Cmd::ResizeDialog);
            item(ui, tr!("Resize canvas…", "Redimensionner le canevas…"), "", true, Cmd::CanvasDialog);
            item(ui, tr!("Flatten", "Aplatir"), "", true, Cmd::Flatten);
            ui.separator();
            for t in Transform::ALL {
                item(ui, t.label(), "", !busy, Cmd::Transform(t));
            }
            ui.separator();
            item(
                ui,
                tr!("Denoise active layer…", "Débruiter le calque actif…"),
                "",
                !busy && self.st.active.is_some(),
                Cmd::DenoiseDialog,
            );
        });
        ui.menu_button(tr!("Layer", "Calque"), |ui| {
            item(ui, tr!("New layer", "Nouveau calque"), "", true, Cmd::NewLayer);
            item(ui, tr!("Duplicate", "Dupliquer"), "", self.st.active.is_some(), Cmd::Duplicate);
            item(ui, tr!("Delete", "Supprimer"), "", self.st.active.is_some(), Cmd::Delete);
            ui.separator();
            item(ui, tr!("Move up", "Monter"), "", self.st.active.is_some(), Cmd::LayerUp);
            item(ui, tr!("Move down", "Descendre"), "", self.st.active.is_some(), Cmd::LayerDown);
        });
        ui.menu_button(tr!("View", "Affichage"), |ui| {
            item(ui, tr!("Fit to window", "Ajuster à la fenêtre"), "0", true, Cmd::Fit);
            item(ui, tr!("Actual size", "Taille réelle"), "1", true, Cmd::Actual);
        });
    }

    // ------------------------------------------------------------ barre d'état

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(job) = &self.st.job {
                ui.spinner();
                let stage = job.stage();
                ui.label(if stage.is_empty() { job.label.clone() } else { format!("{} — {stage}", job.label) });
                if ui.button(tr!("Cancel", "Annuler")).clicked() {
                    self.st.cancel_job();
                }
            } else if let Some(n) = &self.st.notice {
                let color = if n.error { Color32::from_rgb(230, 90, 90) } else { ui.visuals().text_color() };
                ui.colored_label(color, &n.text);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let c = self.st.doc.canvas();
                let mib = self.st.doc.history_bytes() as f64 / 1_048_576.0;
                ui.label(trf!(
                    "{:.0} % — {} × {} — history {:.0} MiB",
                    "{:.0} % — {} × {} — historique {:.0} Mio",
                    self.view.zoom * 100.0,
                    c.w,
                    c.h,
                    mib
                ));
            });
        });
    }

    // ------------------------------------------------------------ panneau latéral

    fn side_panel(&mut self, ui: &mut egui::Ui, cmds: &mut Vec<Cmd>) {
        if self.st.tool == Tool::Crop {
            ui.heading(tr!("Crop", "Recadrage"));
            match self.st.selection {
                None => {
                    ui.label(tr!("Draw a rectangle on the image.", "Tracez un rectangle sur l'image."));
                }
                Some(mut r) => {
                    let canvas = self.st.doc.canvas();
                    let before = r;
                    egui::Grid::new("crop").show(ui, |ui| {
                        ui.label("X");
                        ui.add(egui::DragValue::new(&mut r.x).range(canvas.x..=canvas.right() - 1));
                        ui.label("Y");
                        ui.add(egui::DragValue::new(&mut r.y).range(canvas.y..=canvas.bottom() - 1));
                        ui.end_row();
                        ui.label(tr!("W", "L"));
                        ui.add(egui::DragValue::new(&mut r.w).range(1..=canvas.w));
                        ui.label("H");
                        ui.add(egui::DragValue::new(&mut r.h).range(1..=canvas.h));
                        ui.end_row();
                    });
                    if r != before
                        && let Some(c) = r.intersect(&canvas)
                    {
                        self.st.selection = Some(c);
                    }
                    ui.checkbox(
                        &mut self.delete_outside,
                        tr!("Delete pixels outside the frame", "Supprimer les pixels hors cadre"),
                    );
                    ui.horizontal(|ui| {
                        if ui.button(tr!("Crop", "Recadrer")).clicked() {
                            cmds.push(Cmd::ApplyCrop);
                        }
                        if ui.button(tr!("Cancel", "Annuler")).clicked() {
                            cmds.push(Cmd::CancelSelection);
                        }
                    });
                }
            }
            ui.separator();
        }

        ui.heading(tr!("Layers", "Calques"));
        let active = self.st.active;
        let mut select = None;
        let mut visibility = None;
        egui::ScrollArea::vertical().max_height(ui.available_height() * 0.5).show(ui, |ui| {
            for layer in self.st.doc.layers().iter().rev() {
                ui.horizontal(|ui| {
                    let mut vis = layer.props.visible;
                    if ui.checkbox(&mut vis, "").on_hover_text(tr!("Visible", "Visible")).changed() {
                        visibility = Some((layer.id, vis));
                    }
                    let label = if layer.props.locked {
                        trf!("{} (locked)", "{} (verrouillé)", layer.props.name)
                    } else {
                        layer.props.name.clone()
                    };
                    if ui.selectable_label(active == Some(layer.id), label).clicked() {
                        select = Some(layer.id);
                    }
                });
            }
        });
        if let Some(id) = select {
            self.st.active = Some(id);
        }
        if let Some((id, vis)) = visibility
            && let Some(l) = self.st.doc.layer(id)
        {
            let mut p = l.props.clone();
            p.visible = vis;
            let _ = self.st.doc.set_layer_props(id, p);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!("New", "Nouveau")).on_hover_text(tr!("New empty layer", "Nouveau calque vide")).clicked() {
                cmds.push(Cmd::NewLayer);
            }
            if ui.button(tr!("Duplicate", "Dupliquer")).clicked() {
                cmds.push(Cmd::Duplicate);
            }
            if ui.button(tr!("Delete", "Supprimer")).clicked() {
                cmds.push(Cmd::Delete);
            }
            if ui.button(tr!("Up", "Monter")).clicked() {
                cmds.push(Cmd::LayerUp);
            }
            if ui.button(tr!("Down", "Descendre")).clicked() {
                cmds.push(Cmd::LayerDown);
            }
        });
        ui.separator();
        self.layer_properties(ui);
    }

    fn layer_properties(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.st.active else { return };
        let Some(layer) = self.st.doc.layer(id) else { return };
        let original = layer.props.clone();
        let mut p = original.clone();
        ui.heading(tr!("Properties", "Propriétés"));
        ui.text_edit_singleline(&mut p.name);
        ui.add(egui::Slider::new(&mut p.opacity, 0.0..=1.0).text(tr!("Opacity", "Opacité")));
        egui::ComboBox::from_label(tr!("Mode", "Mode")).selected_text(p.blend.label()).show_ui(ui, |ui| {
            for m in BlendMode::ALL {
                ui.selectable_value(&mut p.blend, m, m.label());
            }
        });
        ui.horizontal(|ui| {
            ui.label("Position");
            ui.add(egui::DragValue::new(&mut p.offset.0).prefix("x "));
            ui.add(egui::DragValue::new(&mut p.offset.1).prefix("y "));
        });
        ui.checkbox(&mut p.locked, tr!("Locked", "Verrouillé"));
        if p != original {
            let _ = self.st.doc.set_layer_props_live(id, p);
        }
        // Fin d'un glissement : la modification suivante ouvrira une nouvelle entrée d'historique.
        if ui.input(|i| i.pointer.any_released()) {
            self.st.doc.end_live();
        }
    }

    // ------------------------------------------------------------ canevas

    fn refresh_texture(&mut self, ctx: &Context) {
        let version = self.st.doc.version();
        let canvas = self.st.doc.canvas();
        if self.texture.as_ref().is_some_and(|t| t.version == version && t.canvas == canvas) {
            return;
        }
        let Ok(img) = self.st.doc.render() else { return };
        let (img, _scale) = downscale_for_display(&img, MAX_TEXTURE_SIDE);
        let opts = TextureOptions {
            magnification: egui::TextureFilter::Nearest,
            minification: egui::TextureFilter::Linear,
            ..TextureOptions::NEAREST
        };
        let handle = ctx.load_texture("canvas", to_color_image(&img), opts);
        self.texture = Some(TexCache { version, canvas, handle });
    }

    fn checker_texture(&mut self, ctx: &Context) -> egui::TextureId {
        self.checker
            .get_or_insert_with(|| {
                let mut px = Vec::with_capacity(16 * 16);
                for y in 0..16 {
                    for x in 0..16 {
                        px.push(if (x / 8 + y / 8) % 2 == 0 {
                            Color32::from_gray(200)
                        } else {
                            Color32::from_gray(150)
                        });
                    }
                }
                let img = egui::ColorImage { size: [16, 16], source_size: vec2(16.0, 16.0), pixels: px };
                let opts = TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..TextureOptions::NEAREST };
                ctx.load_texture("checker", img, opts)
            })
            .id()
    }

    fn canvas(&mut self, ctx: &Context, ui: &mut egui::Ui, _cmds: &mut Vec<Cmd>) {
        let viewport = ui.available_rect_before_wrap();
        self.viewport_size = viewport.size();
        self.viewport_min = viewport.min;
        if self.generation_seen != self.st.generation {
            self.generation_seen = self.st.generation;
            self.fit();
        }
        self.refresh_texture(ctx);
        let checker = self.checker_texture(ctx);

        let resp = ui.interact(viewport, ui.scope_id().with("canvas"), Sense::click_and_drag());
        self.handle_canvas_input(ctx, &resp, viewport);

        let painter = ui.painter_at(viewport);
        painter.rect_filled(viewport, 0.0, Color32::from_gray(38));
        let c = self.st.doc.canvas();
        let min = self.view.to_screen(viewport.min, pos2(c.x as f32, c.y as f32));
        let size = vec2(c.w as f32, c.h as f32) * self.view.zoom;
        let canvas_rect = ERect::from_min_size(min, size);
        if let Some(visible) = Some(canvas_rect.intersect(viewport)).filter(|r| r.is_positive()) {
            let uv = ERect::from_min_max(
                pos2((visible.min.x - min.x) / 16.0, (visible.min.y - min.y) / 16.0),
                pos2((visible.max.x - min.x) / 16.0, (visible.max.y - min.y) / 16.0),
            );
            painter.image(checker, visible, uv, Color32::WHITE);
        }
        if let Some(t) = &self.texture {
            painter.image(
                t.handle.id(),
                canvas_rect,
                ERect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            canvas_rect,
            0.0,
            egui::Stroke::new(1.0_f32, Color32::from_gray(90)),
            egui::StrokeKind::Outside,
        );

        if let Some(sel) = self.st.selection {
            let r = ERect::from_min_max(
                self.view.to_screen(viewport.min, pos2(sel.x as f32, sel.y as f32)),
                self.view.to_screen(viewport.min, pos2(sel.right() as f32, sel.bottom() as f32)),
            );
            let shade = Color32::from_black_alpha(140);
            // Assombrit tout ce qui est hors de la sélection.
            for part in [
                ERect::from_min_max(canvas_rect.min, pos2(canvas_rect.max.x, r.min.y)),
                ERect::from_min_max(pos2(canvas_rect.min.x, r.max.y), canvas_rect.max),
                ERect::from_min_max(pos2(canvas_rect.min.x, r.min.y), pos2(r.min.x, r.max.y)),
                ERect::from_min_max(pos2(r.max.x, r.min.y), pos2(canvas_rect.max.x, r.max.y)),
            ] {
                if part.is_positive() {
                    painter.rect_filled(part, 0.0, shade);
                }
            }
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.5_f32, Color32::WHITE), egui::StrokeKind::Outside);
        }
    }

    fn handle_canvas_input(&mut self, ctx: &Context, resp: &egui::Response, viewport: ERect) {
        // Zoom et défilement.
        if resp.hovered() {
            let (zoom_delta, scroll, shift) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers.shift));
            let cursor = resp.hover_pos().unwrap_or(viewport.center());
            if (zoom_delta - 1.0).abs() > f32::EPSILON {
                self.view.zoom_at(viewport.min, cursor, zoom_delta);
            } else if scroll != Vec2::ZERO {
                if shift || scroll.x.abs() > scroll.y.abs() {
                    self.view.pan(vec2(scroll.x + scroll.y, 0.0));
                } else {
                    self.view.zoom_at(viewport.min, cursor, (scroll.y * 0.002).exp());
                }
            }
        }
        let panning = resp.dragged_by(PointerButton::Middle)
            || (resp.dragged_by(PointerButton::Primary) && ctx.input(|i| i.key_down(Key::Space)));
        if panning {
            self.view.pan(resp.drag_delta());
            return;
        }
        match self.st.tool {
            Tool::Move => self.drag_layer(resp),
            Tool::Crop => self.drag_selection(ctx, resp, viewport),
        }
    }

    fn drag_layer(&mut self, resp: &egui::Response) {
        if resp.dragged_by(PointerButton::Primary) {
            let Some(id) = self.st.active else { return };
            let Some(layer) = self.st.doc.layer(id) else { return };
            if layer.props.locked {
                return;
            }
            self.move_acc += resp.drag_delta() / self.view.zoom;
            let (dx, dy) = (self.move_acc.x.trunc() as i32, self.move_acc.y.trunc() as i32);
            if dx != 0 || dy != 0 {
                self.move_acc -= vec2(dx as f32, dy as f32);
                let mut p = layer.props.clone();
                p.offset = (p.offset.0.saturating_add(dx), p.offset.1.saturating_add(dy));
                let _ = self.st.doc.set_layer_props_live(id, p);
            }
        }
        if resp.drag_stopped() {
            self.st.doc.end_live();
            self.move_acc = Vec2::ZERO;
        }
    }

    fn drag_selection(&mut self, ctx: &Context, resp: &egui::Response, viewport: ERect) {
        let world = |p: Pos2, v: &View| v.to_world(viewport.min, p);
        if resp.drag_started_by(PointerButton::Primary) {
            // Le glissement ne démarre qu'après quelques pixels de mouvement : l'ancre est
            // l'endroit où le bouton a été enfoncé, pas la position au moment où egui détecte le glissement.
            let origin = ctx.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos());
            self.crop_anchor = origin.map(|p| world(p, &self.view));
        }
        if resp.dragged_by(PointerButton::Primary)
            && let (Some(a), Some(p)) = (self.crop_anchor, resp.interact_pointer_pos())
        {
            let b = world(p, &self.view);
            let c = self.st.doc.canvas();
            let x0 = a.x.min(b.x).floor().clamp(c.x as f32, c.right() as f32) as i32;
            let x1 = a.x.max(b.x).ceil().clamp(c.x as f32, c.right() as f32) as i32;
            let y0 = a.y.min(b.y).floor().clamp(c.y as f32, c.bottom() as f32) as i32;
            let y1 = a.y.max(b.y).ceil().clamp(c.y as f32, c.bottom() as f32) as i32;
            if x1 > x0 && y1 > y0 {
                self.st.selection = Some(Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32));
            }
        }
        if resp.drag_stopped() {
            self.crop_anchor = None;
        }
    }

    // ------------------------------------------------------------ dialogues

    fn dialogs(&mut self, ctx: &Context) {
        self.new_dialog(ctx);
        self.resize_dialog(ctx);
        self.canvas_dialog(ctx);
        self.denoise_dialog(ctx);
        self.quit_dialog(ctx);
    }

    /// Fenêtre de dialogue : une fenêtre à part, ajustée à son contenu.
    fn window<'a>(title: &str, open: &'a mut bool) -> Dialog<'a> {
        Dialog::new(title).open(open).fit().default_size([420.0, 220.0])
    }

    fn new_dialog(&mut self, ctx: &Context) {
        let Some(d) = &mut self.dlg.new else { return };
        let (mut ok, mut cancel) = (false, false);
        let mut open = true;
        Self::window(tr!("New image", "Nouvelle image"), &mut open).show(ctx, |ui| {
            egui::Grid::new("new").show(ui, |ui| {
                ui.label(tr!("Width", "Largeur"));
                ui.add(egui::DragValue::new(&mut d.w).range(1..=grain_core::error::MAX_SIDE).suffix(" px"));
                ui.end_row();
                ui.label(tr!("Height", "Hauteur"));
                ui.add(egui::DragValue::new(&mut d.h).range(1..=grain_core::error::MAX_SIDE).suffix(" px"));
                ui.end_row();
                ui.label(tr!("Background", "Fond"));
                ui.horizontal(|ui| {
                    ui.add_enabled(!d.transparent, |ui: &mut egui::Ui| ui.color_edit_button_srgba(&mut d.color));
                    ui.checkbox(&mut d.transparent, "Transparent");
                });
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ok = ui.button(tr!("Create", "Créer")).clicked();
                cancel = ui.button(tr!("Cancel", "Annuler")).clicked();
            });
        });
        // Fermée par le gestionnaire de fenêtres : comme « cancel ».
        cancel |= !open;
        if ok {
            let bg = if d.transparent { [0, 0, 0, 0] } else { d.color.to_srgba_unmultiplied() };
            let (w, h) = (d.w, d.h);
            self.dlg.new = None;
            self.st.new_document(w, h, bg);
        } else if cancel {
            self.dlg.new = None;
        }
    }

    fn resize_dialog(&mut self, ctx: &Context) {
        let Some(d) = &mut self.dlg.resize else { return };
        let (mut ok, mut cancel) = (false, false);
        let mut open = true;
        Self::window(tr!("Resize image", "Redimensionner l'image"), &mut open).show(ctx, |ui| {
            let (old_w, old_h) = (d.w, d.h);
            egui::Grid::new("resize").show(ui, |ui| {
                ui.label(tr!("Width", "Largeur"));
                ui.add(egui::DragValue::new(&mut d.w).range(1..=grain_core::error::MAX_SIDE).suffix(" px"));
                ui.end_row();
                ui.label(tr!("Height", "Hauteur"));
                ui.add(egui::DragValue::new(&mut d.h).range(1..=grain_core::error::MAX_SIDE).suffix(" px"));
                ui.end_row();
            });
            ui.checkbox(&mut d.keep_ratio, tr!("Keep proportions", "Conserver les proportions"));
            if d.keep_ratio {
                if d.w != old_w {
                    d.h = ((d.w as f32 / d.ratio).round() as u32).max(1);
                } else if d.h != old_h {
                    d.w = ((d.h as f32 * d.ratio).round() as u32).max(1);
                }
            }
            ui.label(tr!("Lanczos3, computed in linear light.", "Lanczos3, calculé en lumière linéaire."));
            ui.horizontal(|ui| {
                ok = ui.button(tr!("Resize", "Redimensionner")).clicked();
                cancel = ui.button(tr!("Cancel", "Annuler")).clicked();
            });
        });
        // Fermée par le gestionnaire de fenêtres : comme « cancel ».
        cancel |= !open;
        if ok {
            let (w, h) = (d.w, d.h);
            self.dlg.resize = None;
            self.st.resize_image(w, h);
        } else if cancel {
            self.dlg.resize = None;
        }
    }

    fn canvas_dialog(&mut self, ctx: &Context) {
        let Some(d) = &mut self.dlg.canvas else { return };
        let (mut ok, mut cancel) = (false, false);
        let mut open = true;
        Self::window(tr!("Resize canvas", "Redimensionner le canevas"), &mut open).show(ctx, |ui| {
            egui::Grid::new("canvas").show(ui, |ui| {
                ui.label(tr!("Width", "Largeur"));
                ui.add(egui::DragValue::new(&mut d.w).range(1..=grain_core::error::MAX_SIDE).suffix(" px"));
                ui.end_row();
                ui.label(tr!("Height", "Hauteur"));
                ui.add(egui::DragValue::new(&mut d.h).range(1..=grain_core::error::MAX_SIDE).suffix(" px"));
                ui.end_row();
            });
            ui.label(tr!("Anchor", "Ancrage"));
            egui::Grid::new("anchor").show(ui, |ui| {
                use Anchor::*;
                for row in [[TopLeft, Top, TopRight], [Left, Center, Right], [BottomLeft, Bottom, BottomRight]] {
                    for a in row {
                        ui.radio_value(&mut d.anchor, a, "");
                    }
                    ui.end_row();
                }
            });
            ui.label(tr!(
                "Pixels are not modified; only the frame changes.",
                "Les pixels ne sont pas modifiés ; le cadre seul change."
            ));
            ui.horizontal(|ui| {
                ok = ui.button(tr!("Apply", "Appliquer")).clicked();
                cancel = ui.button(tr!("Cancel", "Annuler")).clicked();
            });
        });
        // Fermée par le gestionnaire de fenêtres : comme « cancel ».
        cancel |= !open;
        if ok {
            let (w, h, a) = (d.w, d.h, d.anchor);
            self.dlg.canvas = None;
            self.st.resize_canvas(w, h, a);
        } else if cancel {
            self.dlg.canvas = None;
        }
    }

    fn denoise_dialog(&mut self, ctx: &Context) {
        let Some(d) = &mut self.dlg.denoise else { return };
        let known = self.st.known_model().is_some();
        let layer_info = self
            .st
            .active
            .and_then(|id| self.st.doc.layer(id))
            .map(|l| (l.props.name.clone(), l.raster.width(), l.raster.height()));
        if d.network && d.runtime.is_none() {
            d.runtime = Some(
                grain_nn::runtime::init_runtime()
                    .map(|(_, v)| trf!("ONNX Runtime {v} found", "ONNX Runtime {v} détecté"))
                    .map_err(|e| e.to_string()),
            );
        }
        if d.network && d.gpu.is_none() && matches!(d.runtime, Some(Ok(_))) {
            d.gpu = Some(grain_nn::runtime::gpu_check());
        }
        let spec = grain_nn::models::spec(d.net_model);
        // « GPU » exigé mais absent : inutile de lancer, ça échouerait aussitôt.
        let gpu_ok = !(d.opts.net_device == grain_nn::Device::Gpu && matches!(d.gpu, Some(Err(_))));
        let net_ready = spec.is_some_and(|s| grain_nn::models::installed_path(s).is_some())
            && matches!(d.runtime, Some(Ok(_)))
            && gpu_ok;
        let (mut run, mut cancel) = (false, false);
        let mut open = true;
        Self::window(tr!("Denoise", "Débruiter"), &mut open).show(ctx, |ui| {
            match &layer_info {
                Some((name, w, h)) => ui.label(trf!("Layer: {name} ({w} × {h})", "Calque : {name} ({w} × {h})")),
                None => ui.label(tr!("No active layer", "Aucun calque actif")),
            };
            ui.horizontal(|ui| {
                ui.label(tr!("Engine:", "Moteur :"));
                ui.selectable_value(&mut d.network, false, tr!("Classic (fast)", "Classique (rapide)"));
                ui.selectable_value(&mut d.network, true, tr!("Neural network", "Réseau de neurones"));
            });
            ui.separator();
            if d.network {
                Self::network_section(ui, d, spec, net_ready);
                Self::jpeg_source(ui, d, known);
            } else {
                Self::jpeg_source(ui, d, known);
                Self::classic_section(ui, d);
            }
            ui.add(egui::Slider::new(&mut d.opts.lift_ev, 0.0..=8.0).text(tr!("Brighten (EV)", "Éclaircir (EV)")));
            ui.add(egui::Slider::new(&mut d.opts.grain, 0.0..=3.0).text("Grain"));
            ui.label(tr!(
                "The result replaces the layer's pixels; Ctrl+Z undoes it.",
                "Le résultat remplace les pixels du calque ; Ctrl+Z revient en arrière."
            ));
            ui.horizontal(|ui| {
                let can_run = layer_info.is_some() && (!d.network || net_ready);
                run = ui.add_enabled(can_run, egui::Button::new(tr!("Run", "Lancer"))).clicked();
                cancel = ui.button(tr!("Close", "Fermer")).clicked();
            });
        });
        // Fermée par le gestionnaire de fenêtres : comme « cancel ».
        cancel |= !open;
        if run {
            let mut opts = d.opts.clone();
            opts.assume_qf = (!known && d.assume_qf).then_some(d.qf);
            if d.network {
                opts.engine = Engine::Network(grain_nn::ModelRef::Known(d.net_model));
                opts.net_pre_lift = match d.lift_mode {
                    LiftMode::Auto => grain_nn::PreLift::Auto,
                    LiftMode::Off => grain_nn::PreLift::Off,
                    LiftMode::Manual => grain_nn::PreLift::Ev(d.lift_manual),
                };
            }
            self.dlg.denoise = None;
            self.st.start_denoise(&opts);
        } else if cancel {
            self.dlg.denoise = None;
        }
    }

    /// Ce que l'on sait de la compression JPEG, nécessaire au déblocage (classique comme réseau).
    fn jpeg_source(ui: &mut egui::Ui, d: &mut DenoiseDlg, known: bool) {
        if known {
            ui.label(tr!(
                "The file's JPEG quantization tables: known (deblocking on).",
                "Tables de quantification JPEG du fichier : connues (déblocage actif)."
            ));
        } else {
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.assume_qf, tr!("Image from a JPEG, quality", "Image issue d'un JPEG, qualité"));
                ui.add_enabled(d.assume_qf, egui::DragValue::new(&mut d.qf).range(1..=100));
            });
        }
    }

    fn classic_section(ui: &mut egui::Ui, d: &mut DenoiseDlg) {
        ui.horizontal(|ui| {
            for (label, preset) in [
                (tr!("Light", "Léger"), Preset::Light),
                (tr!("Balanced", "Équilibré"), Preset::Balanced),
                (tr!("Strong", "Fort"), Preset::Strong),
            ] {
                if ui.selectable_label(d.opts.preset == preset, label).clicked() && d.opts.preset != preset {
                    let keep = (d.opts.lift_ev, d.opts.grain);
                    d.opts = DenoiseOptions::from_preset(preset);
                    (d.opts.lift_ev, d.opts.grain) = keep;
                }
            }
        });
        ui.add(egui::Slider::new(&mut d.opts.strength, 0.0..=2.5).text("Luminance"));
        ui.add(egui::Slider::new(&mut d.opts.chroma, 0.0..=2.5).text("Chrominance"));
        ui.add(egui::Slider::new(&mut d.opts.detail, 0.0..=0.5).text(tr!("Texture kept", "Texture conservée")));
    }

    fn network_section(ui: &mut egui::Ui, d: &mut DenoiseDlg, spec: Option<&'static grain_nn::ModelSpec>, ready: bool) {
        let selected = spec.map_or("?", |s| s.label());
        egui::ComboBox::from_label(tr!("Model", "Modèle")).selected_text(selected).show_ui(ui, |ui| {
            for m in grain_nn::MODELS {
                ui.selectable_value(&mut d.net_model, m.id, m.label());
            }
        });
        if let Some(s) = spec {
            ui.small(s.notes());
            if grain_nn::models::installed_path(s).is_none() {
                ui.colored_label(
                    Color32::from_rgb(230, 170, 60),
                    trf!(
                        "Model not installed. In a terminal: grain models install {}",
                        "Modèle non installé. Dans un terminal : grain models install {}",
                        s.id
                    ),
                );
            }
        }
        match &d.runtime {
            Some(Err(e)) => {
                ui.colored_label(Color32::from_rgb(230, 110, 90), e);
            }
            Some(Ok(v)) if ready => {
                ui.small(v);
            }
            Some(Ok(v)) => {
                ui.small(v);
            }
            None => {}
        }
        ui.horizontal(|ui| {
            ui.label(tr!("Compute:", "Calcul :"));
            for dev in [grain_nn::Device::Auto, grain_nn::Device::Cpu, grain_nn::Device::Gpu] {
                ui.selectable_value(&mut d.opts.net_device, dev, dev.label());
            }
        });
        match &d.gpu {
            Some(Ok(())) => {
                ui.small(tr!(
                    "GPU found (Vulkan): a few seconds per photo instead of several minutes.",
                    "GPU détecté (Vulkan) : quelques secondes par photo au lieu de plusieurs minutes."
                ));
            }
            Some(Err(e)) if d.opts.net_device != grain_nn::Device::Cpu => {
                let msg = if d.opts.net_device == grain_nn::Device::Gpu {
                    trf!("GPU unavailable: {e}", "GPU indisponible : {e}")
                } else {
                    trf!(
                        "GPU unavailable, the processor will be used: {e}",
                        "GPU indisponible, le processeur sera utilisé : {e}"
                    )
                };
                ui.colored_label(Color32::from_rgb(230, 170, 60), msg);
            }
            _ => {}
        }
        ui.horizontal(|ui| {
            ui.label(tr!("Brighten before the network:", "Relever avant le réseau :"));
            ui.selectable_value(&mut d.lift_mode, LiftMode::Auto, "Auto");
            ui.selectable_value(&mut d.lift_mode, LiftMode::Off, tr!("No", "Non"));
            ui.selectable_value(&mut d.lift_mode, LiftMode::Manual, tr!("Manual", "Manuel"));
        });
        if d.lift_mode == LiftMode::Manual {
            ui.add(egui::Slider::new(&mut d.lift_manual, 0.0..=6.0).text(tr!("EV before network", "EV avant réseau")));
        }
        ui.checkbox(
            &mut d.opts.net_deblock,
            tr!("Remove JPEG blocks first (recommended)", "Retirer d'abord les blocs JPEG (conseillé)"),
        );
        ui.add(egui::Slider::new(&mut d.opts.net_blend, 0.0..=1.0).text(tr!("Strength", "Force")));
        ui.small(
            "Le réseau traite l'image par tuiles de 512 px : moins d'une seconde chacune sur un GPU, \
             plusieurs secondes sur le processeur. L'annulation prend effet entre deux tuiles.",
        );
    }

    fn quit_dialog(&mut self, ctx: &Context) {
        if !self.dlg.confirm_quit {
            return;
        }
        let (mut quit, mut stay) = (false, false);
        let mut open = true;
        Self::window(tr!("Unsaved changes", "Modifications non enregistrées"), &mut open).show(ctx, |ui| {
            ui.label(tr!("Quit without saving?", "Quitter sans enregistrer ?"));
            ui.horizontal(|ui| {
                quit = ui.button(tr!("Quit without saving", "Quitter sans enregistrer")).clicked();
                stay = ui.button(tr!("Go back", "Revenir")).clicked();
            });
        });
        // Fermée par le gestionnaire de fenêtres : comme « stay ».
        stay |= !open;
        if quit {
            self.quit_confirmed = true;
            self.dlg.confirm_quit = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if stay {
            self.dlg.confirm_quit = false;
        }
    }
}

impl Default for GrainApp {
    fn default() -> Self {
        Self::new()
    }
}

/// Bouton ⚙ des réglages et son menu : la langue, retenue pour les prochains lancements, ligne de
/// commande comprise.
fn settings_menu(ui: &mut egui::Ui) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(egui::vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, |ui| {
        ui.label(egui::RichText::new(tr!("Language", "Langue")).strong());
        let current = i18n::current();
        for lang in i18n::Lang::ALL {
            if ui.radio(lang == current, lang.native_name()).clicked() && lang != current {
                i18n::choose(lang);
            }
        }
    });
    // L'engrenage est dessiné : les polices embarquées d'egui n'ont pas ce symbole.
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

impl eframe::App for GrainApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.parent.is_none() {
            self.parent = files::Parent::from_frame(frame);
        }
        GrainApp::ui(self, ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, RawInput};

    struct Harness {
        ctx: Context,
        app: GrainApp,
        t: f64,
    }

    impl Harness {
        fn new() -> Self {
            Self { ctx: Context::default(), app: GrainApp::new(), t: 0.0 }
        }

        fn frame(&mut self, mut events: Vec<Event>, modifiers: Modifiers) -> egui::FullOutput {
            self.t += 0.016;
            // egui 0.37 suit les modificateurs par événement, et non plus par image.
            events.insert(0, Event::ModifiersChanged(modifiers));
            let raw = RawInput {
                screen_rect: Some(ERect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
                time: Some(self.t),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(raw, |ui| app.ui(ui));
            // Pas de moteur de rendu ici : epaint 0.37 refuse (en debug) qu'on jette des textures non appliquées.
            out.textures_delta.clear();
            out
        }

        fn idle(&mut self, n: usize) {
            for _ in 0..n {
                self.frame(vec![], Modifiers::NONE);
            }
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            let ev = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
            self.frame(vec![ev(true)], modifiers);
            self.frame(vec![ev(false)], Modifiers::NONE);
        }

        fn screen_of(&self, world: Pos2) -> Pos2 {
            self.app.view.to_screen(self.app.viewport_min, world)
        }

        fn drag(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
            let m = Modifiers::NONE;
            self.frame(vec![Event::PointerMoved(from)], m);
            self.frame(vec![Event::PointerButton { pos: from, button, pressed: true, modifiers: m }], m);
            let steps = 6;
            for i in 1..=steps {
                let p = from + (to - from) * (i as f32 / steps as f32);
                self.frame(vec![Event::PointerMoved(p)], m);
            }
            self.frame(vec![Event::PointerButton { pos: to, button, pressed: false, modifiers: m }], m);
            self.idle(1);
        }
    }

    fn photo(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                img.set_pixel(x, y, [(x % 256) as u8, (y % 256) as u8, 90, 255]);
            }
        }
        img
    }

    /// egui transforme Ctrl+V et Ctrl+C en événements `Paste` / `Copy` : ce sont eux qui doivent
    /// déclencher le collage et la copie d'une image (régression : les raccourcis ne marchaient pas).
    #[test]
    fn egui_copy_and_paste_events_reach_the_clipboard_commands() {
        let mut h = Harness::new();
        h.app.st.new_document(64, 48, [255, 255, 255, 255]);
        h.idle(2);
        assert!(!h.app.st.busy());
        h.frame(vec![Event::Paste("texte quelconque".into())], Modifiers::COMMAND);
        assert!(h.app.st.busy(), "Ctrl+V doit lancer la lecture du presse-papiers");
        while h.app.st.busy() {
            h.idle(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.frame(vec![Event::Copy], Modifiers::COMMAND);
        assert!(h.app.st.busy(), "Ctrl+C doit lancer la copie de l'image");
    }

    #[test]
    fn first_frames_render_and_upload_the_canvas() {
        let mut h = Harness::new();
        let out = h.frame(vec![], Modifiers::NONE);
        assert!(!out.shapes.is_empty());
        h.idle(2);
        let tex = h.app.texture.as_ref().expect("texture du canevas");
        assert_eq!(tex.version, h.app.st.doc.version());
        assert!(h.app.view.zoom > 0.1 && h.app.view.zoom <= 1.0, "zoom {}", h.app.view.zoom);
        assert!(h.app.viewport_size.x > 500.0);
    }

    #[test]
    fn texture_follows_document_changes() {
        let mut h = Harness::new();
        h.idle(2);
        let v0 = h.app.texture.as_ref().unwrap().version;
        h.app.st.add_layer_from_image(&photo(50, 50), "p");
        h.idle(1);
        assert!(h.app.texture.as_ref().unwrap().version > v0);
    }

    #[test]
    fn ctrl_z_and_ctrl_shift_z_undo_and_redo() {
        let mut h = Harness::new();
        h.idle(2);
        h.app.st.add_layer_from_image(&photo(20, 20), "p");
        assert_eq!(h.app.st.doc.layers().len(), 2);
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.app.st.doc.layers().len(), 1);
        h.key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(h.app.st.doc.layers().len(), 2);
        h.key(Key::Z, Modifiers::COMMAND);
        h.key(Key::Z, Modifiers::COMMAND); // rien à annuler : sans effet ni panique
        assert_eq!(h.app.st.doc.layers().len(), 1);
    }

    #[test]
    fn dragging_with_the_crop_tool_makes_a_selection_in_image_coordinates() {
        let mut h = Harness::new();
        h.app.st.new_document(400, 300, [255, 255, 255, 255]);
        h.idle(3);
        h.app.st.tool = Tool::Crop;
        let (a, b) = (h.screen_of(pos2(100.0, 50.0)), h.screen_of(pos2(300.0, 250.0)));
        h.drag(a, b, PointerButton::Primary);
        let sel = h.app.st.selection.expect("sélection");
        let near = |v: i32, e: i32| (v - e).abs() <= 8;
        assert!(near(sel.x, 100) && near(sel.y, 50) && near(sel.right(), 300) && near(sel.bottom(), 250), "{sel:?}");
        // Entrée applique le recadrage.
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.app.st.doc.canvas(), sel);
        assert!(h.app.st.selection.is_none());
    }

    #[test]
    fn dragging_with_the_move_tool_moves_the_active_layer_in_one_undo_step() {
        let mut h = Harness::new();
        h.app.st.new_document(400, 300, [255, 255, 255, 255]);
        h.app.st.add_layer_from_image(&photo(60, 60), "p");
        h.idle(3);
        let id = h.app.st.active.unwrap();
        let before = h.app.st.doc.layer(id).unwrap().props.offset;
        let z = h.app.view.zoom;
        let start = h.screen_of(pos2(200.0, 150.0));
        h.drag(start, start + vec2(50.0 * z, 20.0 * z), PointerButton::Primary);
        let after = h.app.st.doc.layer(id).unwrap().props.offset;
        assert!((after.0 - before.0 - 50).abs() <= 2 && (after.1 - before.1 - 20).abs() <= 2, "{before:?} → {after:?}");
        let depth_before_undo = h.app.st.doc.layers().len();
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.app.st.doc.layer(id).unwrap().props.offset, before, "tout le glissement en un seul pas");
        assert_eq!(h.app.st.doc.layers().len(), depth_before_undo);
    }

    #[test]
    fn locked_layers_do_not_move() {
        let mut h = Harness::new();
        h.app.st.new_document(400, 300, [255, 255, 255, 255]);
        let id = h.app.st.active.unwrap();
        let mut p = h.app.st.doc.layer(id).unwrap().props.clone();
        p.locked = true;
        h.app.st.doc.set_layer_props(id, p).unwrap();
        h.idle(3);
        let start = h.screen_of(pos2(200.0, 150.0));
        h.drag(start, start + vec2(60.0, 60.0), PointerButton::Primary);
        assert_eq!(h.app.st.doc.layer(id).unwrap().props.offset, (0, 0));
    }

    #[test]
    fn wheel_zoom_keeps_the_point_under_the_cursor() {
        let mut h = Harness::new();
        h.app.st.new_document(400, 300, [255, 255, 255, 255]);
        h.idle(3);
        let cursor = h.screen_of(pos2(150.0, 100.0));
        let world_before = h.app.view.to_world(h.app.viewport_min, cursor);
        h.frame(vec![Event::PointerMoved(cursor)], Modifiers::NONE);
        let z0 = h.app.view.zoom;
        h.frame(
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 120.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
        );
        h.idle(2);
        assert!(h.app.view.zoom > z0, "{} → {}", z0, h.app.view.zoom);
        let world_after = h.app.view.to_world(h.app.viewport_min, cursor);
        assert!((world_after - world_before).length() < 1.0);
    }

    #[test]
    fn every_dialog_renders() {
        let mut h = Harness::new();
        h.idle(2);
        for cmd in [Cmd::NewDialog, Cmd::ResizeDialog, Cmd::CanvasDialog, Cmd::DenoiseDialog] {
            h.app.run(&h.ctx.clone(), cmd);
            let out = h.frame(vec![], Modifiers::NONE);
            assert!(!out.shapes.is_empty(), "{cmd:?}");
            h.idle(1);
        }
        assert!(
            h.app.dlg.new.is_some()
                && h.app.dlg.resize.is_some()
                && h.app.dlg.canvas.is_some()
                && h.app.dlg.denoise.is_some()
        );
    }

    #[test]
    fn menu_commands_that_need_no_dialog_work() {
        let mut h = Harness::new();
        h.idle(2);
        let ctx = h.ctx.clone();
        h.app.run(&ctx, Cmd::NewLayer);
        h.app.run(&ctx, Cmd::Duplicate);
        assert_eq!(h.app.st.doc.layers().len(), 3);
        h.app.run(&ctx, Cmd::LayerDown);
        let c = h.app.st.doc.canvas();
        h.app.run(&ctx, Cmd::Transform(Transform::RotateCw));
        h.app.run(&ctx, Cmd::Transform(Transform::FlipVertical));
        assert_eq!((h.app.st.doc.canvas().w, h.app.st.doc.canvas().h), (c.h, c.w));
        h.app.run(&ctx, Cmd::Flatten);
        assert_eq!(h.app.st.doc.layers().len(), 1);
        h.app.run(&ctx, Cmd::Fit);
        h.app.run(&ctx, Cmd::Actual);
        assert!((h.app.view.zoom - 1.0).abs() < 1e-3);
        h.idle(2);
    }

    #[test]
    fn the_layer_panel_renders_many_layers_and_properties_edits_are_live() {
        let mut h = Harness::new();
        for i in 0..30 {
            h.app.st.add_layer_from_image(&photo(10, 10), &format!("calque {i}"));
        }
        h.idle(3);
        let id = h.app.st.active.unwrap();
        // Un glissement de curseur d'opacité : une seule entrée d'historique.
        for i in 1..=10 {
            let mut p = h.app.st.doc.layer(id).unwrap().props.clone();
            p.opacity = 1.0 - i as f32 * 0.05;
            h.app.st.doc.set_layer_props_live(id, p).unwrap();
            h.idle(1);
        }
        h.app.st.doc.end_live();
        h.app.st.undo();
        assert_eq!(h.app.st.doc.layer(id).unwrap().props.opacity, 1.0);
    }

    #[test]
    fn closing_with_unsaved_changes_asks_first() {
        let mut h = Harness::new();
        h.idle(2);
        h.app.st.add_layer_from_image(&photo(10, 10), "p");
        assert!(h.app.st.is_dirty());
        let mut raw = RawInput {
            screen_rect: Some(ERect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            time: Some(5.0),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        let app = &mut h.app;
        let mut out = h.ctx.run_ui(raw, |ui| app.ui(ui));
        out.textures_delta.clear();
        assert!(h.app.dlg.confirm_quit, "la confirmation doit s'afficher");
        let cancelled = out
            .viewport_output
            .values()
            .any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::CancelClose)));
        assert!(cancelled, "la fermeture est suspendue");
    }
}
