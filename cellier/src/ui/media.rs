//! Onglet « Images » de la configuration d'un jeu : bannière, jaquette et
//! icône, à choisir sur l'ordinateur, à télécharger depuis une adresse, ou
//! parmi celles d'un jeu trouvé sur lutris.net, Steam ou SteamGridDB.
//! Rien n'est écrit avant « Enregistrer ».

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, CornerRadius, RichText, Ui, vec2};

use super::library::media_uri;
use super::task::Task;
use super::widgets::{self, Pick};
use crate::api;
use crate::artwork::{self, Candidate, Found, Source};
use crate::game::{Game, Media};
use crate::i18n::{tr, trf};
use crate::settings::Settings;

type Search = Result<Vec<Found>, String>;
type Gallery = Result<Vec<Candidate>, String>;
/// Jeu trouvé : (source, identifiant chez elle).
type FoundId = (Source, String);
/// Propositions d'un jeu : en cours de chargement, puis chargées.
type GalleryState = (Option<Task<Gallery>>, Option<Gallery>);
/// Image en téléchargement : (type, adresse, contenu prêt à enregistrer).
type Download = (Media, String, Task<Result<Vec<u8>, String>>);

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
    /// Recherche en cours et derniers résultats, par source.
    searches: HashMap<Source, (Option<Task<Search>>, Search)>,
    /// La recherche du nom du jeu est lancée à la première ouverture de l'onglet.
    searched: bool,
    /// Reprendre aussi le nom du jeu choisi.
    rename: bool,
    /// Résultat dont les images sont montrées : (source, identifiant).
    open: Option<FoundId>,
    /// Images proposées par jeu trouvé : en cours de chargement, puis chargées.
    galleries: HashMap<FoundId, GalleryState>,
    /// « Tout prendre » attend les images de ce jeu.
    take_all: Option<FoundId>,
    /// Téléchargements d'images choisies : (type, adresse, résultat).
    downloads: Vec<Download>,
    /// Adresse de l'image choisie, par type, pour la montrer dans les propositions.
    chosen: [Option<String>; 3],
    /// Adresse en cours de saisie pour un type d'image.
    url_entry: Option<(Media, String)>,
    /// Clé SteamGridDB en cours de saisie (au départ, celle des réglages).
    key_entry: Option<String>,
    /// La clé SteamGridDB a changé : les réglages sont à enregistrer.
    pub settings_changed: bool,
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
            searches: HashMap::new(),
            searched: false,
            rename: false,
            open: None,
            galleries: HashMap::new(),
            take_all: None,
            downloads: Vec::new(),
            chosen: [None, None, None],
            url_entry: None,
            key_entry: None,
            settings_changed: false,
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

    /// Cherche dans toutes les sources (SteamGridDB s'il y a une clé).
    fn search(&mut self, ctx: &egui::Context, key: &str) {
        self.searched = true;
        self.open = None;
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        for source in Source::ALL {
            if source == Source::SteamGridDb && key.trim().is_empty() {
                self.searches.remove(&source);
                continue;
            }
            let (q, key) = (q.clone(), key.to_string());
            let task = Task::spawn(ctx, move || artwork::search(source, &q, &key));
            self.searches.insert(source, (Some(task), Ok(Vec::new())));
        }
    }

    /// Charge les images proposées pour `found`, si ce n'est pas déjà fait.
    fn load_gallery(&mut self, ctx: &egui::Context, found: &Found, key: &str) {
        let id = (found.source, found.id.clone());
        if matches!(self.galleries.get(&id), Some((Some(_), _) | (_, Some(Ok(_))))) {
            return;
        }
        let (f, key) = (found.clone(), key.to_string());
        self.galleries.insert(id, (Some(Task::spawn(ctx, move || artwork::candidates(&f, &key))), None));
    }

    /// Télécharge une image choisie ; elle remplace l'image `kind` une fois arrivée.
    fn download(&mut self, ctx: &egui::Context, kind: Media, url: String) {
        self.downloads.retain(|(k, _, _)| *k != kind);
        let u = url.clone();
        let task = Task::spawn(ctx, move || api::fetch(&u).and_then(crate::picture::prepare));
        self.downloads.push((kind, url, task));
        self.message = None;
    }

    /// Reprend du jeu trouvé son année, son identifiant lutris.net et, si demandé, son nom.
    fn adopt(&self, game: &mut Game, found: &Found) {
        if found.source == Source::Lutris {
            game.slug = found.id.clone();
        }
        if found.year.is_some() {
            game.year = found.year;
        }
        if self.rename && !found.name.is_empty() {
            game.name = found.name.clone();
        }
    }

    fn pick_file(&mut self, ctx: &egui::Context, frame: &eframe::Frame, kind: Media) {
        let start = self.last_dir.clone().unwrap_or_else(crate::paths::home);
        let Some(path) = widgets::pick(frame, Pick::File, &start, &[crate::picture::FILTER]) else { return };
        self.last_dir = path.parent().map(PathBuf::from);
        match std::fs::read(&path).map_err(|e| e.to_string()).and_then(crate::picture::prepare) {
            Ok(bytes) => {
                self.set_bytes(ctx, kind, bytes);
                self.chosen[index(kind)] = None;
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

    /// Résultats arrivés : recherches, propositions, téléchargements.
    fn poll(&mut self, ctx: &egui::Context) {
        for (task, result) in self.searches.values_mut() {
            if let Some(r) = task.as_ref().and_then(Task::poll) {
                *result = r;
                *task = None;
            }
        }
        for (task, result) in self.galleries.values_mut() {
            if let Some(r) = task.as_ref().and_then(Task::poll) {
                *result = Some(r);
                *task = None;
            }
        }
        if let Some(id) = &self.take_all
            && let Some((None, Some(r))) = self.galleries.get(id)
        {
            let firsts: Vec<(Media, String)> = match r {
                Ok(list) => Media::ALL
                    .iter()
                    .filter_map(|&k| list.iter().find(|c| c.kind == k).map(|c| (k, c.url.clone())))
                    .collect(),
                Err(_) => Vec::new(),
            };
            self.take_all = None;
            if firsts.is_empty() && r.is_ok() {
                self.message = Some((tr!("No image for this game.", "Pas d'image pour ce jeu.").into(), true));
            }
            for (kind, url) in firsts {
                self.download(ctx, kind, url);
            }
        }
        let mut done = Vec::new();
        self.downloads.retain(|(kind, url, task)| match task.poll() {
            Some(r) => {
                done.push((*kind, url.clone(), r));
                false
            }
            None => true,
        });
        for (kind, url, r) in done {
            match r {
                Ok(bytes) => {
                    self.set_bytes(ctx, kind, bytes);
                    self.chosen[index(kind)] = Some(url);
                }
                Err(e) => self.message = Some((format!("{}: {url}: {e}", label(kind)), true)),
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, frame: &eframe::Frame, game: &mut Game, settings: &mut Settings) {
        let ctx = ui.ctx().clone();
        if !self.searched {
            self.search(&ctx, &settings.steamgriddb_key);
        }
        self.poll(&ctx);

        self.slots(ui, frame, game);
        self.url_row(ui);
        if let Some((text, error)) = &self.message {
            let color = if *error { widgets::error_color() } else { ui.visuals().text_color() };
            ui.label(RichText::new(text).color(color));
        }
        if self.changes.iter().any(Option::is_some) {
            ui.weak(tr!("Changed images are kept on “Save”.", "Les images changées sont gardées à « Enregistrer »."));
        }
        ui.add_space(10.0);
        ui.separator();
        self.search_ui(ui, game, settings);
    }

    /// Les trois images : aperçu, fichier de l'ordinateur, adresse, retrait.
    fn slots(&mut self, ui: &mut Ui, frame: &eframe::Frame, game: &Game) {
        let mut pick = None;
        let mut remove = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for kind in Media::ALL {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.strong(label(kind));
                        if self.downloads.iter().any(|(k, _, _)| *k == kind) {
                            ui.spinner();
                        }
                    });
                    let size = preview_size(kind);
                    let shown = match &self.changes[index(kind)] {
                        Some(Change::Set { bytes, uri }) => {
                            Some(egui::Image::from_bytes(uri.clone(), egui::load::Bytes::Shared(bytes.clone())))
                        }
                        Some(Change::Remove) => None,
                        None => media_uri(game, kind).map(egui::Image::new),
                    };
                    let box_size = vec2(size.x.max(170.0), size.y);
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
                    if ui.button(tr!("From a web address…", "Depuis une adresse web…")).clicked() {
                        self.url_entry = Some((kind, String::new()));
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
            self.chosen[index(kind)] = None;
        }
    }

    /// Saisie de l'adresse d'une image (site officiel, boutique…).
    fn url_row(&mut self, ui: &mut Ui) {
        let Some((kind, url)) = &mut self.url_entry else { return };
        let kind = *kind;
        let mut go = false;
        let mut cancel = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(trf!("{} address", "Adresse de l'image ({})", label(kind).to_lowercase()));
            let edit = ui.add(egui::TextEdit::singleline(url).desired_width(380.0).hint_text("https://…"));
            if !edit.has_focus() && url.is_empty() {
                edit.request_focus();
            }
            go = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            go |= ui.button(tr!("Download", "Télécharger")).clicked();
            cancel = ui.button(tr!("Cancel", "Annuler")).clicked();
        });
        let url = url.trim().to_string();
        if cancel {
            self.url_entry = None;
        } else if go && (url.starts_with("https://") || url.starts_with("http://")) {
            self.url_entry = None;
            self.download(ui.ctx(), kind, url);
        } else if go {
            self.message = Some((
                tr!("The address must start with https://", "L'adresse doit commencer par https://").into(),
                true,
            ));
        }
    }

    /// Recherche dans toutes les sources et ses résultats.
    fn search_ui(&mut self, ui: &mut Ui, game: &mut Game, settings: &mut Settings) {
        ui.label(RichText::new(tr!("Find the game", "Chercher le jeu")).strong());
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(360.0)
                    .hint_text(tr!("Name of the game", "Nom du jeu")),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(tr!("🔍 Search", "🔍 Chercher")).clicked() || enter {
                self.search(ui.ctx(), &settings.steamgriddb_key);
            }
        });
        ui.checkbox(
            &mut self.rename,
            tr!("Also use the name of the chosen game", "Reprendre aussi le nom du jeu choisi"),
        );
        for source in Source::ALL {
            ui.add_space(8.0);
            self.source_ui(ui, source, game, settings);
        }
    }

    fn source_ui(&mut self, ui: &mut Ui, source: Source, game: &mut Game, settings: &mut Settings) {
        let key = settings.steamgriddb_key.clone();
        let Some((task, result)) = self.searches.get(&source) else {
            ui.horizontal(|ui| {
                ui.strong(source.name());
            });
            if source == Source::SteamGridDb {
                self.key_ui(ui, settings);
            }
            return;
        };
        let searching = task.is_some();
        let count = result.as_ref().map_or(0, Vec::len);
        ui.horizontal(|ui| {
            ui.strong(source.name());
            if searching {
                ui.spinner();
            } else if result.is_ok() {
                ui.weak(trf!("({count} results)", "({count} résultats)"));
            }
        });
        let results = match result {
            Ok(r) => r.clone(),
            Err(e) => {
                let e = if e.contains("401") {
                    tr!("the API key was refused.", "la clé d'API est refusée.").to_string()
                } else {
                    e.clone()
                };
                ui.label(RichText::new(trf!("Error: {e}", "Erreur : {e}")).color(widgets::error_color()));
                if source == Source::SteamGridDb {
                    self.key_ui(ui, settings);
                }
                return;
            }
        };
        if results.is_empty() && !searching {
            ui.weak(tr!("No result.", "Aucun résultat."));
        }
        let ctx = ui.ctx().clone();
        for found in &results {
            let id = (found.source, found.id.clone());
            let is_open = self.open.as_ref() == Some(&id);
            let mut toggle = false;
            let mut take = false;
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let size = vec2(138.0, 52.0);
                    match &found.thumb {
                        Some(url) => {
                            ui.add(egui::Image::new(url).fit_to_exact_size(size));
                        }
                        None => {
                            ui.allocate_exact_size(size, egui::Sense::hover());
                        }
                    }
                    ui.vertical(|ui| {
                        ui.strong(&found.name);
                        let year = found.year.map(|y| format!("{y} · ")).unwrap_or_default();
                        ui.weak(format!("{year}{}", found.detail));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        take = ui
                            .button(tr!("Take all", "Tout prendre"))
                            .on_hover_text(tr!(
                                "The first banner, cover and icon of this game",
                                "La première bannière, jaquette et icône de ce jeu"
                            ))
                            .clicked();
                        let arrow = if is_open { "▴" } else { "▾" };
                        toggle = ui.button(format!("{} {arrow}", tr!("Images", "Images"))).clicked();
                    });
                });
                if is_open {
                    self.gallery_ui(ui, found, game);
                }
            });
            if toggle {
                if is_open {
                    self.open = None;
                } else {
                    self.open = Some(id.clone());
                    self.load_gallery(&ctx, found, &key);
                }
            }
            if take {
                self.adopt(game, found);
                self.load_gallery(&ctx, found, &key);
                self.take_all = Some(id);
            }
        }
        if source == Source::SteamGridDb {
            ui.collapsing(tr!("API key", "Clé d'API"), |ui| self.key_ui(ui, settings));
        }
    }

    /// Images proposées pour un jeu trouvé, par type ; un clic en choisit une.
    fn gallery_ui(&mut self, ui: &mut Ui, found: &Found, game: &mut Game) {
        let id = (found.source, found.id.clone());
        let list = match self.galleries.get(&id) {
            Some((_, Some(Ok(list)))) => list.clone(),
            Some((_, Some(Err(e)))) => {
                ui.label(RichText::new(e).color(widgets::error_color()));
                return;
            }
            _ => {
                ui.spinner();
                return;
            }
        };
        if list.is_empty() {
            ui.weak(tr!("No image for this game.", "Pas d'image pour ce jeu."));
            return;
        }
        let mut chosen = None;
        for kind in Media::ALL {
            let of_kind: Vec<&Candidate> = list.iter().filter(|c| c.kind == kind).collect();
            ui.add_space(4.0);
            ui.label(format!("{} ({})", label(kind), of_kind.len()));
            if of_kind.is_empty() {
                ui.weak(tr!("none", "aucune"));
                continue;
            }
            let size = match kind {
                Media::Banner => vec2(160.0, 60.0),
                Media::Cover => vec2(64.0, 96.0),
                Media::Icon => vec2(48.0, 48.0),
            };
            ui.horizontal_wrapped(|ui| {
                for c in of_kind {
                    let selected = self.chosen[index(kind)].as_deref() == Some(&c.url);
                    let image = egui::Image::new(&c.thumb).fit_to_exact_size(size);
                    let mut button = ui.add(egui::Button::image(image).selected(selected));
                    if let Some((w, h)) = c.size {
                        button = button.on_hover_text(format!("{w} × {h}"));
                    }
                    if button.clicked() {
                        chosen = Some((kind, c.url.clone()));
                    }
                }
            });
        }
        if let Some((kind, url)) = chosen {
            self.adopt(game, found);
            self.download(ui.ctx(), kind, url);
        }
    }

    /// Clé SteamGridDB : où la créer, et le champ pour la donner.
    fn key_ui(&mut self, ui: &mut Ui, settings: &mut Settings) {
        ui.label(tr!(
            "SteamGridDB has images for almost every game, made by its users. It needs a free API key: sign in on the site, then copy the key from its API page.",
            "SteamGridDB a des images pour presque tous les jeux, faites par ses utilisateurs. Il faut une clé d'API gratuite : se connecter sur le site, puis copier la clé de sa page API."
        ));
        ui.hyperlink_to(tr!("Get a SteamGridDB API key", "Obtenir une clé d'API SteamGridDB"), artwork::SGDB_KEY_PAGE);
        ui.horizontal(|ui| {
            let entry = self.key_entry.get_or_insert_with(|| settings.steamgriddb_key.clone());
            ui.add(
                egui::TextEdit::singleline(entry)
                    .desired_width(320.0)
                    .password(true)
                    .hint_text(tr!("API key", "Clé d'API")),
            );
            let key = entry.trim().to_string();
            if ui
                .add_enabled(
                    key != settings.steamgriddb_key,
                    egui::Button::new(tr!("Save the key", "Enregistrer la clé")),
                )
                .clicked()
            {
                settings.steamgriddb_key = key;
                self.settings_changed = true;
                self.search(ui.ctx(), &settings.steamgriddb_key);
            }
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
