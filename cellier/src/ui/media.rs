//! Fenêtre « Fiche lutris.net » : retrouver le jeu officiel pour sa
//! bannière, sa jaquette, son année et son nom exact.

use eframe::egui::{self, RichText, vec2};

use super::task::Task;
use super::widgets;
use crate::api::{self, ApiGame};
use crate::game::Game;
use crate::i18n::{tr, trf};

type Search = Result<Vec<ApiGame>, String>;

pub struct MediaSearch {
    pub game_id: String,
    query: String,
    searching: Option<Task<Search>>,
    results: Search,
    fetching: Option<(ApiGame, Task<Result<(), String>>)>,
    /// Reprendre aussi le nom officiel.
    rename: bool,
    error: Option<String>,
}

pub enum Outcome {
    Open,
    Close,
    /// Les images sont téléchargées : appliquer la fiche au jeu.
    Chosen(Box<ApiGame>, bool),
}

impl MediaSearch {
    pub fn new(ctx: &egui::Context, game: &Game) -> Self {
        let mut s = MediaSearch {
            game_id: game.id.clone(),
            query: game.name.clone(),
            searching: None,
            results: Ok(Vec::new()),
            fetching: None,
            rename: false,
            error: None,
        };
        s.search(ctx);
        s
    }

    fn search(&mut self, ctx: &egui::Context) {
        let q = self.query.clone();
        if !q.trim().is_empty() {
            self.searching = Some(Task::spawn(ctx, move || api::search(&q)));
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, game: &Game) -> Outcome {
        if let Some(r) = self.searching.as_ref().and_then(Task::poll) {
            self.results = r;
            self.searching = None;
        }
        if let Some((api, task)) = &self.fetching
            && let Some(r) = task.poll()
        {
            let api = api.clone();
            self.fetching = None;
            match r {
                Ok(()) => return Outcome::Chosen(Box::new(api), self.rename),
                Err(e) => self.error = Some(e),
            }
        }
        let mut outcome = Outcome::Open;
        let mut open = true;
        egui::Window::new(trf!("Official game — {}", "Jeu officiel — {}", game.name))
            .id(egui::Id::unique("media_search"))
            .open(&mut open)
            .collapsible(false)
            .default_size([620.0, 480.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let edit = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(360.0));
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button(tr!("🔍 Search lutris.net", "🔍 Chercher sur lutris.net")).clicked() || enter {
                        self.search(ui.ctx());
                    }
                    if self.searching.is_some() || self.fetching.is_some() {
                        ui.spinner();
                    }
                });
                ui.checkbox(&mut self.rename, tr!("Also use the official name", "Reprendre aussi le nom officiel"));
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).color(widgets::error_color()));
                }
                ui.separator();
                let results = match &self.results {
                    Ok(r) => r,
                    Err(e) => {
                        ui.label(
                            RichText::new(trf!("lutris.net: {e}", "lutris.net : {e}")).color(widgets::error_color()),
                        );
                        return;
                    }
                };
                if results.is_empty() && self.searching.is_none() {
                    ui.weak(tr!("No result.", "Aucun résultat."));
                }
                let busy = self.fetching.is_some();
                let mut chosen = None;
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for r in results {
                        ui.horizontal(|ui| {
                            match &r.banner_url {
                                Some(url) => {
                                    ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(138.0, 52.0)));
                                }
                                None => {
                                    ui.allocate_exact_size(vec2(138.0, 52.0), egui::Sense::hover());
                                }
                            }
                            ui.vertical(|ui| {
                                ui.strong(&r.name);
                                let year = r.year.map(|y| format!("{y} · ")).unwrap_or_default();
                                ui.weak(format!("{year}{}", r.platforms()));
                                ui.weak(&r.slug);
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(!busy, egui::Button::new(tr!("Choose", "Choisir"))).clicked() {
                                    chosen = Some(r.clone());
                                }
                            });
                        });
                        ui.separator();
                    }
                });
                if let Some(api) = chosen {
                    let g = game.clone();
                    let a = api.clone();
                    self.error = None;
                    self.fetching = Some((api, Task::spawn(ui.ctx(), move || api::fetch_media(&g, &a))));
                }
                if ui.button(tr!("Close", "Fermer")).clicked() {
                    outcome = Outcome::Close;
                }
            });
        if !open {
            outcome = Outcome::Close;
        }
        outcome
    }
}
