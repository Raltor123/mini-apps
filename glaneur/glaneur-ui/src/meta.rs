//! Choix des métadonnées d'un MP3 : les morceaux Deezer trouvés, du plus
//! probable au moins probable, ou ce que dit la vidéo ; puis les champs,
//! modifiables.

use std::sync::mpsc::{Receiver, channel};

use egui::{Color32, RichText, vec2};
use glaneur_core::deezer::{self, TrackDetails};
use glaneur_core::matching::{self, Candidate, Target};
use glaneur_core::{Details, Tags, Video, time};

use crate::{tr, trf};

/// Note à partir de laquelle le meilleur morceau est choisi d'office dans la
/// fiche (on le voit, on peut en changer).
const SUGGEST: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// D'après le titre de la vidéo.
    Video,
    /// Ce morceau Deezer.
    Track(u64),
}

pub struct MetaEditor {
    video: Video,
    target: Target,
    details: Option<Details>,
    pub candidates: Vec<Candidate>,
    searching: Option<Receiver<Result<Vec<Candidate>, String>>>,
    error: Option<String>,
    pub choice: Choice,
    /// L'utilisateur a choisi lui-même (ne plus choisir à sa place).
    chosen_by_user: bool,
    pub tags: Tags,
    details_rx: Option<Receiver<(u64, Result<TrackDetails, String>)>>,
    /// Recherche Deezer tapée à la main.
    query: String,
    ctx: egui::Context,
}

impl MetaEditor {
    /// Cherche les morceaux, sauf si `candidates` est fourni. `current` : les
    /// étiquettes déjà écrites (modification après coup).
    pub fn new(
        ctx: &egui::Context,
        video: &Video,
        range: Option<(f64, f64)>,
        candidates: Option<Vec<Candidate>>,
        current: Option<Tags>,
    ) -> MetaEditor {
        let target = Target::of(video, range);
        let guess = matching::guess(&video.title, video.channel.as_deref());
        let query = match &guess.artist {
            Some(a) => format!("{a} {}", guess.title),
            None => guess.title.clone(),
        };
        let mut editor = MetaEditor {
            video: video.clone(),
            target,
            details: None,
            candidates: vec![],
            searching: None,
            error: None,
            choice: Choice::Video,
            chosen_by_user: current.is_some(),
            tags: Tags::from_video(video, None),
            details_rx: None,
            query,
            ctx: ctx.clone(),
        };
        if let Some(tags) = current {
            if let Some(id) = tags.deezer_id {
                editor.choice = Choice::Track(id);
            }
            editor.tags = tags;
        }
        match candidates {
            Some(c) => editor.set_candidates(c),
            None => editor.search(None),
        }
        editor
    }

    /// Lance la recherche : automatique (`None`) ou tapée.
    fn search(&mut self, query: Option<String>) {
        let (tx, rx) = channel();
        let target = self.target.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = match query {
                None => matching::find(&target),
                Some(q) => deezer::search(&q, 25).map(|tracks| matching::rank(&target, tracks)),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.searching = Some(rx);
        self.error = None;
    }

    fn set_candidates(&mut self, candidates: Vec<Candidate>) {
        self.candidates = candidates;
        if !self.chosen_by_user
            && let Some(best) = self.candidates.first().filter(|c| c.score >= SUGGEST)
        {
            let id = best.track.id;
            self.select(Choice::Track(id), false);
        }
    }

    /// Ce que le téléchargement a trouvé, tant que l'utilisateur n'a rien
    /// choisi lui-même.
    pub fn adopt(&mut self, tags: &Tags) {
        if self.chosen_by_user {
            return;
        }
        self.details_rx = None;
        self.choice = tags.deezer_id.map_or(Choice::Video, Choice::Track);
        self.tags = tags.clone();
        self.chosen_by_user = true;
    }

    /// Le meilleur morceau, s'il est assez probable pour dire « c'est une
    /// musique ».
    pub fn recognized(&self) -> Option<&Candidate> {
        self.candidates.first().filter(|c| c.score >= matching::CONFIDENT)
    }

    /// Les détails YouTube sont arrivés (YouTube Music connaît parfois le
    /// morceau).
    pub fn set_details(&mut self, details: &Details) {
        self.details = Some(details.clone());
        if self.choice == Choice::Video && !self.chosen_by_user {
            self.tags = Tags::from_video(&self.video, Some(details));
        }
    }

    fn select(&mut self, choice: Choice, by_user: bool) {
        self.choice = choice;
        self.chosen_by_user |= by_user;
        self.details_rx = None;
        match choice {
            Choice::Video => self.tags = Tags::from_video(&self.video, self.details.as_ref()),
            Choice::Track(id) => {
                let Some(c) = self.candidates.iter().find(|c| c.track.id == id) else { return };
                self.tags = Tags::from_deezer(&c.track, None, &self.video.url);
                let (tx, rx) = channel();
                let track = c.track.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send((track.id, deezer::details(&track)));
                    ctx.request_repaint();
                });
                self.details_rx = Some(rx);
            }
        }
    }

    pub fn poll(&mut self) {
        if let Some(rx) = &self.searching
            && let Ok(result) = rx.try_recv()
        {
            self.searching = None;
            match result {
                Ok(c) => self.set_candidates(c),
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(rx) = &self.details_rx
            && let Ok((id, result)) = rx.try_recv()
        {
            self.details_rx = None;
            if self.choice == Choice::Track(id)
                && let Ok(d) = result
            {
                self.tags.add_details(&d);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.poll();
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(tr!("Search Deezer…", "Chercher sur Deezer…"))
                    .desired_width(ui.available_width() - 90.0),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button(tr!("Search", "Chercher")).clicked() || enter) && !self.query.trim().is_empty() {
                self.search(Some(self.query.trim().to_string()));
            }
        });
        if self.searching.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr!("Searching Deezer…", "Recherche sur Deezer…"));
            });
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }

        let mut clicked = None;
        egui::ScrollArea::vertical().id_salt("candidates").max_height(230.0).auto_shrink([false, true]).show(
            ui,
            |ui| {
                for c in &self.candidates {
                    if candidate_row(ui, c, self.choice == Choice::Track(c.track.id)).clicked() {
                        clicked = Some(Choice::Track(c.track.id));
                    }
                }
                if self.searching.is_none() && self.candidates.is_empty() && self.error.is_none() {
                    ui.weak(tr!("Nothing found on Deezer.", "Rien trouvé sur Deezer."));
                }
                let video_label = trf!("From the video: “{}”", "D'après la vidéo : « {} »", self.video.title);
                let selected = self.choice == Choice::Video;
                if ui
                    .add(egui::Button::selectable(selected, video_label).min_size(vec2(ui.available_width(), 28.0)))
                    .clicked()
                {
                    clicked = Some(Choice::Video);
                }
            },
        );
        if let Some(choice) = clicked {
            self.select(choice, true);
        }

        ui.add_space(6.0);
        if self.details_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(tr!("Album details…", "Détails de l'album…"));
            });
        }
        tag_fields(ui, &mut self.tags);
    }
}

fn candidate_row(ui: &mut egui::Ui, c: &Candidate, selected: bool) -> egui::Response {
    let height = 48.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
    let visuals = ui.style().interact_selectable(&resp, selected);
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, visuals.weak_bg_fill);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if let Some(url) = &c.track.album.cover_small {
        child.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(40.0, 40.0)).corner_radius(3.0));
    }
    child.vertical(|ui| {
        ui.add(
            egui::Label::new(RichText::new(format!("{} — {}", c.track.artist.name, c.track.title)).strong()).truncate(),
        );
        let album = if c.track.album.title.is_empty() { String::new() } else { format!("{} · ", c.track.album.title) };
        ui.add(
            egui::Label::new(RichText::new(format!("{album}{}", time::format(c.track.duration as f64))).weak())
                .truncate(),
        );
    });
    // La note, à droite.
    let pct = (c.score * 100.0).round() as u32;
    let color = if c.score >= matching::CONFIDENT {
        Color32::from_rgb(60, 170, 90)
    } else if c.score >= SUGGEST {
        Color32::from_rgb(200, 150, 40)
    } else {
        ui.visuals().weak_text_color()
    };
    let text_pos = rect.right_center() - vec2(8.0, 0.0);
    ui.painter().text(
        text_pos,
        egui::Align2::RIGHT_CENTER,
        format!("{pct} %"),
        egui::FontId::proportional(13.0),
        color,
    );
    resp.on_hover_text(tr!("Likelihood that it is this song", "Probabilité que ce soit ce morceau"))
}

/// Les champs des étiquettes, modifiables.
pub fn tag_fields(ui: &mut egui::Ui, tags: &mut Tags) {
    ui.horizontal_top(|ui| {
        if let Some(url) = &tags.cover_url {
            ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(96.0, 96.0)).corner_radius(4.0));
        }
        // Ce qui reste après la colonne des noms.
        let width = (ui.available_width() - 130.0).clamp(120.0, 320.0);
        egui::Grid::new("tags").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            let field = |ui: &mut egui::Ui, label: &str, value: &mut String| {
                ui.label(label);
                ui.add(egui::TextEdit::singleline(value).desired_width(width));
                ui.end_row();
            };
            field(ui, tr!("Title", "Titre"), &mut tags.title);
            field(ui, tr!("Artist", "Artiste"), &mut tags.artist);
            field(ui, tr!("Album", "Album"), &mut tags.album);
            field(ui, tr!("Album artist", "Artiste de l'album"), &mut tags.album_artist);
            field(ui, tr!("Date", "Date"), &mut tags.date);
            ui.label(tr!("Track", "Piste"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut tags.track).desired_width(32.0));
                ui.label("/");
                ui.add(egui::TextEdit::singleline(&mut tags.track_total).desired_width(32.0));
                ui.label(tr!("Disc", "Disque"));
                ui.add(egui::TextEdit::singleline(&mut tags.disc).desired_width(28.0));
            });
            ui.end_row();
            field(ui, tr!("Genre", "Genre"), &mut tags.genre);
        });
    });
}
