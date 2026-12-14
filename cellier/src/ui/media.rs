//! Onglet « Images » de la configuration d'un jeu : bannière, jaquette et
//! icône, à choisir sur l'ordinateur ou à reprendre d'un jeu de lutris.net
//! trouvé par une recherche. Rien n'est écrit avant « Enregistrer ».

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, CornerRadius, RichText, Ui, vec2};

use super::library::media_uri;
use super::task::Task;
use super::widgets::{self, Pick};
use crate::api::{self, ApiGame};
use crate::game::{Game, Media};
use crate::i18n::{tr, trf};

type Search = Result<Vec<ApiGame>, String>;
type Fetched = (Vec<(Media, Vec<u8>)>, Vec<String>);

/// Image changée dans la fenêtre, pas encore enregistrée.
#[derive(Clone)]
pub enum Change {
    /// Nouvelle image (JPEG ou PNG) ; `uri` l'affiche en attendant.
    Set {
        bytes: Arc<[u8]>,
        uri: String,
    },
    Remove,
}

/// Changements à appliquer au jeu enregistré.
pub type Changes = Vec<(Media, Change)>;

pub struct Images {
    query: String,
    searching: Option<Task<Search>>,
    results: Search,
    /// La recherche du nom du jeu est lancée à la première ouverture de l'onglet.
    searched: bool,
    fetching: Option<(ApiGame, Task<Fetched>)>,
    /// Reprendre aussi le nom officiel.
    rename: bool,
    changes: [Option<Change>; 3],
    /// Pour des adresses d'aperçu toujours nouvelles.
    counter: u32,
    last_dir: Option<PathBuf>,
    message: Option<(String, bool)>,
}

fn index(kind: Media) -> usize {
    Media::ALL.iter().position(|&k| k == kind).unwrap_or(0)
}

fn label(kind: Media) -> &'static str {
    match kind {
        Media::Banner => tr!("Banner", "Bannière"),
        Media::Cover => tr!("Cover", "Jaquette"),
        Media::Icon => tr!("Icon", "Icône"),
    }
}

/// Taille d'affichage de l'aperçu.
fn preview_size(kind: Media) -> egui::Vec2 {
    match kind {
        Media::Banner => vec2(230.0, 86.0),
        Media::Cover => vec2(96.0, 128.0),
        Media::Icon => vec2(64.0, 64.0),
    }
}

impl Images {
    pub fn new(game: &Game) -> Self {
        Images {
            query: game.name.clone(),
            searching: None,
            results: Ok(Vec::new()),
            searched: false,
            fetching: None,
            rename: false,
            changes: [None, None, None],
            counter: 0,
            last_dir: None,
            message: None,
        }
    }

    /// Changements à enregistrer avec le jeu.
    pub fn changes(&self) -> Changes {
        Media::ALL.iter().filter_map(|&k| self.changes[index(k)].clone().map(|c| (k, c))).collect()
    }

    /// Libère les aperçus gardés en mémoire.
    pub fn release(&self, ctx: &egui::Context) {
        for c in self.changes.iter().flatten() {
            if let Change::Set { uri, .. } = c {
                ctx.forget_image(uri);
            }
        }
    }

    fn set(&mut self, ctx: &egui::Context, kind: Media, change: Change) {
        if let Some(Change::Set { uri, .. }) = &self.changes[index(kind)] {
            ctx.forget_image(uri);
        }
        self.changes[index(kind)] = Some(change);
    }

    fn set_bytes(&mut self, ctx: &egui::Context, kind: Media, bytes: Vec<u8>) {
        self.counter += 1;
        let uri = format!("bytes://cellier/{}/{:?}", self.counter, kind);
        self.set(ctx, kind, Change::Set { bytes: bytes.into(), uri });
    }

    fn search(&mut self, ctx: &egui::Context) {
        let q = self.query.clone();
        self.searched = true;
        if !q.trim().is_empty() {
            self.searching = Some(Task::spawn(ctx, move || api::search(&q, false)));
        }
    }

    fn pick_file(&mut self, ctx: &egui::Context, frame: &eframe::Frame, kind: Media) {
        let start = self.last_dir.clone().unwrap_or_else(crate::paths::home);
        let Some(path) = widgets::pick(frame, Pick::File, &start, &[crate::picture::FILTER]) else { return };
        self.last_dir = path.parent().map(PathBuf::from);
        match std::fs::read(&path).map_err(|e| e.to_string()).and_then(crate::picture::prepare) {
            Ok(bytes) => {
                self.set_bytes(ctx, kind, bytes);
                self.message = None;
            }
            Err(e) => {
                let name = crate::paths::display(&path);
                self.message = Some((
                    trf!("{name} is not a readable image: {e}", "{name} n'est pas une image lisible : {e}"),
                    true,
                ));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, frame: &eframe::Frame, game: &mut Game) {
        let ctx = ui.ctx().clone();
        if !self.searched {
            self.search(&ctx);
        }
        if let Some(r) = self.searching.as_ref().and_then(Task::poll) {
            self.results = r;
            self.searching = None;
        }
        if let Some((api, task)) = &self.fetching
            && let Some((images, errors)) = task.poll()
        {
            let api = api.clone();
            self.fetching = None;
            self.apply_official(&ctx, game, &api, images, errors);
        }

        self.slots(ui, frame, game);
        if let Some((text, error)) = &self.message {
            let color = if *error { widgets::error_color() } else { ui.visuals().text_color() };
            ui.label(RichText::new(text).color(color));
        }
        ui.add_space(10.0);
        ui.separator();
        self.search_ui(ui);
    }

    /// Les trois images : aperçu, fichier de l'ordinateur, retrait.
    fn slots(&mut self, ui: &mut Ui, frame: &eframe::Frame, game: &Game) {
        let mut pick = None;
        let mut remove = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for kind in Media::ALL {
                ui.vertical(|ui| {
                    ui.strong(label(kind));
                    let size = preview_size(kind);
                    let shown = match &self.changes[index(kind)] {
                        Some(Change::Set { bytes, uri }) => {
                            Some(egui::Image::from_bytes(uri.clone(), egui::load::Bytes::Shared(bytes.clone())))
                        }
                        Some(Change::Remove) => None,
                        None => media_uri(game, kind).map(egui::Image::new),
                    };
                    let box_size = vec2(size.x.max(140.0), size.y);
                    match shown {
                        Some(img) => {
                            ui.allocate_ui(box_size, |ui| {
                                ui.add(img.fit_to_exact_size(size).corner_radius(CornerRadius::same(4)));
                            });
                        }
                        None => {
                            let (rect, _) = ui.allocate_exact_size(box_size, egui::Sense::hover());
                            let rect = egui::Rect::from_min_size(rect.min, size);
                            ui.painter().rect_stroke(
                                rect,
                                4.0,
                                ui.visuals().widgets.noninteractive.bg_stroke,
                                egui::StrokeKind::Inside,
                            );
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                tr!("none", "aucune"),
                                egui::TextStyle::Small.resolve(ui.style()),
                                ui.visuals().weak_text_color(),
                            );
                        }
                    }
                    if self.changes[index(kind)].is_some() {
                        ui.label(RichText::new(tr!("changed", "modifiée")).small().color(widgets::warn_color()));
                    }
                    if ui.button(tr!("From a file…", "Depuis un fichier…")).clicked() {
                        pick = Some(kind);
                    }
                    let has = match &self.changes[index(kind)] {
                        Some(Change::Set { .. }) => true,
                        Some(Change::Remove) => false,
                        None => game.has_media(kind),
                    };
                    if ui.add_enabled(has, egui::Button::new(tr!("Remove", "Retirer"))).clicked() {
                        remove = Some(kind);
                    }
                });
            }
        });
        if let Some(kind) = pick {
            self.pick_file(ui.ctx(), frame, kind);
        }
        if let Some(kind) = remove {
            // Une image pas encore enregistrée disparaît ; une image enregistrée sera supprimée.
            self.set(ui.ctx(), kind, Change::Remove);
            if !game.has_media(kind) {
                self.changes[index(kind)] = None;
            }
        }
    }

    /// Recherche sur lutris.net et ses résultats.
    fn search_ui(&mut self, ui: &mut Ui) {
        ui.label(RichText::new(tr!("Find the game on lutris.net", "Chercher le jeu sur lutris.net")).strong());
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(360.0)
                    .hint_text(tr!("Name of the game", "Nom du jeu")),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(tr!("🔍 Search", "🔍 Chercher")).clicked() || enter {
                self.search(ui.ctx());
            }
            if self.searching.is_some() || self.fetching.is_some() {
                ui.spinner();
            }
        });
        ui.checkbox(&mut self.rename, tr!("Also use the official name", "Reprendre aussi le nom officiel"));
        ui.add_space(4.0);
        let results = match &self.results {
            Ok(r) => r,
            Err(e) => {
                ui.label(RichText::new(trf!("lutris.net: {e}", "lutris.net : {e}")).color(widgets::error_color()));
                return;
            }
        };
        if results.is_empty() && self.searching.is_none() {
            ui.weak(tr!("No result.", "Aucun résultat."));
        }
        let busy = self.fetching.is_some();
        let mut chosen = None;
        for r in results {
            ui.horizontal(|ui| {
                for (kind, size) in [(Media::Banner, vec2(138.0, 52.0)), (Media::Icon, vec2(52.0, 52.0))] {
                    match r.media_url(kind) {
                        Some(url) => {
                            ui.add(egui::Image::new(url).fit_to_exact_size(size));
                        }
                        None => {
                            ui.allocate_exact_size(size, egui::Sense::hover());
                        }
                    }
                }
                ui.vertical(|ui| {
                    ui.strong(&r.name);
                    let year = r.year.map(|y| format!("{y} · ")).unwrap_or_default();
                    ui.weak(format!("{year}{}", r.platforms()));
                    let has: Vec<&str> =
                        Media::ALL.iter().filter(|&&k| r.media_url(k).is_some()).map(|&k| label(k)).collect();
                    ui.weak(if has.is_empty() { tr!("no image", "pas d'image").to_string() } else { has.join(", ") });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(tr!("Choose", "Choisir"))).clicked() {
                        chosen = Some(r.clone());
                    }
                });
            });
            ui.separator();
        }
        if let Some(api) = chosen {
            let a = api.clone();
            self.message = None;
            self.fetching = Some((api, Task::spawn(ui.ctx(), move || api::fetch_images(&a))));
        }
    }

    /// Le jeu de lutris.net choisi : ses images remplacent celles du jeu,
    /// son identifiant, son année et peut-être son nom sont repris.
    fn apply_official(
        &mut self,
        ctx: &egui::Context,
        game: &mut Game,
        api: &ApiGame,
        images: Vec<(Media, Vec<u8>)>,
        errors: Vec<String>,
    ) {
        let names: Vec<&str> = images.iter().map(|(k, _)| label(*k)).collect();
        let names = names.join(", ");
        for (kind, bytes) in images {
            self.set_bytes(ctx, kind, bytes);
        }
        game.slug = api.slug.clone();
        if api.year.is_some() {
            game.year = api.year;
        }
        if self.rename && !api.name.is_empty() {
            game.name = api.name.clone();
        }
        self.message = Some(if !errors.is_empty() {
            (errors.join("; "), true)
        } else if names.is_empty() {
            (trf!("{} has no image on lutris.net.", "{} n'a pas d'image sur lutris.net.", api.name), true)
        } else {
            (trf!("{}: {names}. Save to keep them.", "{} : {names}. Enregistrer pour les garder.", api.name), false)
        });
    }
}

/// Enregistre les images changées d'un jeu. Rend les erreurs.
pub fn save(ctx: &egui::Context, game: &Game, changes: &Changes) -> Vec<String> {
    let mut errors = Vec::new();
    for (kind, change) in changes {
        let path = game.media_path(*kind);
        let result = match change {
            Change::Set { bytes, uri } => {
                ctx.forget_image(uri);
                crate::paths::write_atomic(&path, bytes)
            }
            Change::Remove => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        if let Err(e) = result {
            errors.push(format!("{}: {e}", crate::paths::display(&path)));
        }
        ctx.forget_image(&format!("file://{}", path.display()));
    }
    errors
}
