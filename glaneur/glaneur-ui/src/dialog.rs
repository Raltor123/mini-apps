//! Fenêtres annexes : chacune est une vraie fenêtre du système, à côté de
//! la fenêtre principale, et non un cadre dessiné dedans.
//!
//! Sous sway, une fenêtre est flottante d'office quand sa taille minimale
//! égale sa taille maximale (ou quand elle a une fenêtre parente, ce que
//! winit ne transmet pas sous Wayland). Une fenêtre redimensionnable s'ouvre
//! donc à taille fixe, puis devient redimensionnable une fois affichée :
//! sway la laisse flottante. Une fenêtre ajustée à son contenu (`fit`) garde
//! une taille fixe. Sous X11, elle est marquée « dialogue » (flottante
//! sous i3). Sans fenêtres multiples (`embed_viewports` : le téléphone), c'est un
//! cadre egui dans la fenêtre principale.

use egui::{self, Id, Ui, Vec2, ViewportBuilder, ViewportId, X11WindowType};

/// Identifiant d'application des fenêtres annexes, comme la fenêtre principale.
const APP_ID: &str = "glaneur";

/// Passes pendant lesquelles une fenêtre qui vient de s'ouvrir garde une
/// taille fixe : sway a décidé de la faire flotter quand elle devient
/// redimensionnable.
const FIXED_PASSES: u64 = 5;

/// Bornes d'une fenêtre redimensionnable. winit garde la taille fixe comme
/// minimum et maximum quand la fenêtre redevient redimensionnable : on les
/// redonne.
const MIN_SIZE: Vec2 = Vec2::new(320.0, 200.0);
const MAX_SIZE: Vec2 = Vec2::new(16384.0, 16384.0);

/// Réglage du cadre egui (place, largeur…), quand il n'y a qu'une fenêtre.
type Embedded<'a> = Box<dyn for<'w> FnOnce(egui::Window<'w>) -> egui::Window<'w> + 'a>;

pub struct Dialog<'a> {
    title: String,
    id: Id,
    open: Option<&'a mut bool>,
    size: Vec2,
    fit: bool,
    /// Réglages du cadre egui quand il n'y a qu'une fenêtre (place, largeur…).
    embedded: Option<Embedded<'a>>,
}

impl<'a> Dialog<'a> {
    pub fn new(title: impl Into<String>) -> Self {
        let title = title.into();
        Dialog { id: Id::unique(&title), title, open: None, size: Vec2::new(640.0, 480.0), fit: false, embedded: None }
    }

    /// Identifiant stable, si le titre change (langue, nom…).
    pub fn id(mut self, id: Id) -> Self {
        self.id = id;
        self
    }

    /// Passe à `false` quand la fenêtre est fermée (bouton ou raccourci du
    /// gestionnaire de fenêtres).
    pub fn open(mut self, open: &'a mut bool) -> Self {
        self.open = Some(open);
        self
    }

    /// Taille à l'ouverture (la première fois, pour une fenêtre ajustée).
    pub fn default_size(mut self, size: impl Into<Vec2>) -> Self {
        self.size = size.into();
        self
    }

    /// Réglages du cadre egui, quand il n'y a qu'une fenêtre (téléphone).
    pub fn embedded(mut self, f: impl for<'w> FnOnce(egui::Window<'w>) -> egui::Window<'w> + 'a) -> Self {
        self.embedded = Some(Box::new(f));
        self
    }

    /// `add_contents` peut être appelé plus d'une fois par image (egui refait
    /// une passe quand la mise en page a changé).
    pub fn show(self, ctx: &egui::Context, mut add_contents: impl FnMut(&mut Ui)) {
        let Dialog { title, id, open, size, fit, embedded } = self;
        let mut closed = false;
        if ctx.embed_viewports() {
            let mut still_open = true;
            let window = egui::Window::new(title)
                .id(id)
                .open(&mut still_open)
                .collapsible(false)
                .resizable(!fit)
                .default_size(size);
            let window = match embedded {
                Some(f) => f(window),
                None => window,
            };
            window.show(ctx, add_contents);
            closed = !still_open;
        } else {
            // Passes depuis l'ouverture : on recompte si elle n'était pas là à la passe précédente.
            let pass = ctx.cumulative_pass_nr();
            let opened_key = id.with("dialog_opened_at");
            let opened_at = ctx.data_mut(|d| {
                let (opened, last) = d.get_temp::<(u64, u64)>(opened_key).unwrap_or((pass, pass));
                let opened = if last + 1 >= pass { opened } else { pass };
                d.insert_temp(opened_key, (opened, pass));
                opened
            });
            let fixed = fit || pass - opened_at < FIXED_PASSES;
            if pass - opened_at < FIXED_PASSES {
                ctx.request_repaint();
            }
            // Taille du contenu mesurée à la passe précédente.
            let fit_key = id.with("dialog_fit");
            let size = if fit { ctx.data(|d| d.get_temp::<Vec2>(fit_key)).unwrap_or(size) } else { size };
            let mut builder = ViewportBuilder::default()
                .with_title(title)
                .with_app_id(APP_ID)
                .with_inner_size(size)
                .with_window_type(X11WindowType::Dialog)
                .with_resizable(!fixed);
            if fit {
                builder = builder.with_min_inner_size(size).with_max_inner_size(size);
            } else if !fixed {
                builder = builder.with_min_inner_size(MIN_SIZE).with_max_inner_size(MAX_SIZE);
            }
            ctx.show_viewport_immediate(ViewportId(id), builder, |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    closed = true;
                }
                let shown = egui::CentralPanel::default().show(ui, |ui| {
                    // Dans un cadre à lui : sa taille est celle du contenu, pas celle du panneau.
                    ui.scope(|ui| add_contents(ui)).response.rect
                });
                if fit && !ui.ctx().will_discard() {
                    // Contenu et marges du panneau, des deux côtés.
                    let panel = shown.response.rect;
                    let content = shown.inner;
                    let needed = (content.size() + (content.min - panel.min) * 2.0).ceil();
                    if (needed - size).abs().max_elem() >= 1.0 {
                        ui.ctx().data_mut(|d| d.insert_temp(fit_key, needed));
                        ui.ctx().request_repaint();
                    }
                }
            });
        }
        if closed && let Some(open) = open {
            *open = false;
        }
    }
}
