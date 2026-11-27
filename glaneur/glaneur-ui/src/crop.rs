//! Garder un passage de la vidéo : une barre avec deux poignées (début et
//! fin), les « moments les plus revus » en fond et les chapitres, plus les
//! champs de temps.

use egui::{Rect, Sense, Shape, Stroke, pos2, vec2};
use glaneur_core::{Chapter, time};

use crate::tr;

pub struct Crop {
    pub enabled: bool,
    pub start: f64,
    pub end: f64,
    duration: f64,
    start_text: String,
    end_text: String,
    /// Poignée tenue : 0 début, 1 fin, 2 tout le passage (écart au début).
    dragging: Option<(u8, f64)>,
}

/// Ce que l'utilisateur demande à écouter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Listen {
    /// À partir de cet instant.
    From(f64),
    Stop,
}

/// Durée des écoutes autour des coupes.
pub const LISTEN_SECS: f64 = 6.0;

impl Crop {
    pub fn new(duration: f64) -> Crop {
        let duration = duration.max(0.0);
        Crop {
            enabled: false,
            start: 0.0,
            end: duration,
            duration,
            start_text: time::format(0.0),
            end_text: time::format(duration),
            dragging: None,
        }
    }

    /// Le passage gardé, s'il y en a un (et qu'il n'est pas toute la vidéo).
    pub fn range(&self) -> Option<(f64, f64)> {
        let whole = self.start <= 0.05 && self.end >= self.duration - 0.05;
        (self.enabled && !whole && self.end > self.start).then_some((self.start, self.end))
    }

    pub fn set_duration(&mut self, duration: f64) {
        if (duration - self.duration).abs() > 0.5 && !self.enabled {
            *self = Crop::new(duration);
        }
    }

    fn sync_texts(&mut self) {
        self.start_text = time::format(self.start);
        self.end_text = time::format(self.end);
    }

    fn set(&mut self, start: f64, end: f64) {
        self.start = start.clamp(0.0, self.duration);
        self.end = end.clamp(self.start, self.duration);
        self.sync_texts();
    }

    /// `can_listen` : la plateforme sait jouer le son et on a son flux ;
    /// `playing` : une écoute est en cours.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        heatmap: &[(f64, f64, f32)],
        chapters: &[Chapter],
        can_listen: bool,
        playing: bool,
    ) -> Option<Listen> {
        let mut listen = None;
        ui.checkbox(&mut self.enabled, tr!("Keep only a part", "Ne garder qu'un passage"));
        if !self.enabled || self.duration <= 0.0 {
            return None;
        }
        self.bar(ui, heatmap, chapters);

        ui.horizontal(|ui| {
            ui.label(tr!("Start", "Début"));
            let r = ui.add(egui::TextEdit::singleline(&mut self.start_text).desired_width(64.0));
            if r.lost_focus() {
                match time::parse(&self.start_text) {
                    Some(t) => self.set(t, self.end.max(t)),
                    None => self.sync_texts(),
                }
            }
            if can_listen
                && ui
                    .small_button("▶")
                    .on_hover_text(tr!("Listen from the start", "Écouter à partir du début"))
                    .clicked()
            {
                listen = Some(Listen::From(self.start));
            }
            ui.add_space(12.0);
            ui.label(tr!("End", "Fin"));
            let r = ui.add(egui::TextEdit::singleline(&mut self.end_text).desired_width(64.0));
            if r.lost_focus() {
                match time::parse(&self.end_text) {
                    Some(t) => self.set(self.start.min(t), t),
                    None => self.sync_texts(),
                }
            }
            if can_listen && ui.small_button("▶").on_hover_text(tr!("Listen to the end", "Écouter la fin")).clicked()
            {
                listen = Some(Listen::From((self.end - LISTEN_SECS).max(self.start)));
            }
            if playing && ui.small_button("■").on_hover_text(tr!("Stop", "Arrêter")).clicked() {
                listen = Some(Listen::Stop);
            }
        });
        ui.horizontal(|ui| {
            ui.weak(format!("{} {}", tr!("Kept:", "Gardé :"), time::format(self.end - self.start)));
            if !chapters.is_empty() {
                egui::ComboBox::from_id_salt("chapter").selected_text(tr!("Chapter…", "Chapitre…")).show_ui(ui, |ui| {
                    for c in chapters {
                        let label = format!("{} · {}", time::format(c.start), c.title);
                        if ui.selectable_label(false, label).clicked() {
                            self.set(c.start, c.end);
                        }
                    }
                });
            }
            if ui.small_button(tr!("Whole video", "Toute la vidéo")).clicked() {
                self.set(0.0, self.duration);
            }
        });
        listen
    }

    fn bar(&mut self, ui: &mut egui::Ui, heatmap: &[(f64, f64, f32)], chapters: &[Chapter]) {
        let height = 40.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        let inner = rect.shrink2(vec2(8.0, 0.0));
        let duration = self.duration;
        let to_x = |t: f64| inner.left() + (t / duration) as f32 * inner.width();
        let to_t = |x: f32| (((x - inner.left()) / inner.width()) as f64 * duration).clamp(0.0, duration);
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let accent = visuals.selection.bg_fill;

        painter.rect_filled(inner, 4.0, visuals.extreme_bg_color);
        // Moments les plus revus.
        if !heatmap.is_empty() {
            let mut points = vec![pos2(inner.left(), inner.bottom())];
            for (a, b, v) in heatmap {
                let y = inner.bottom() - v * (inner.height() - 6.0);
                points.push(pos2(to_x((a + b) / 2.0), y));
            }
            points.push(pos2(inner.right(), inner.bottom()));
            let fill = visuals.weak_text_color().gamma_multiply(0.35);
            // Polygone non convexe : en bandes verticales.
            for w in points.windows(2) {
                let quad = vec![w[0], w[1], pos2(w[1].x, inner.bottom()), pos2(w[0].x, inner.bottom())];
                painter.add(Shape::convex_polygon(quad, fill, Stroke::NONE));
            }
        }
        // Le passage gardé.
        let (x0, x1) = (to_x(self.start), to_x(self.end));
        let kept = Rect::from_min_max(pos2(x0, inner.top()), pos2(x1, inner.bottom()));
        painter.rect_filled(kept, 2.0, accent.gamma_multiply(0.35));
        // Chapitres.
        for c in chapters.iter().skip(1) {
            let x = to_x(c.start);
            painter.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.top() + 8.0)],
                Stroke::new(1.5, visuals.text_color()),
            );
        }
        // Poignées.
        for x in [x0, x1] {
            let handle = Rect::from_center_size(pos2(x, inner.center().y), vec2(6.0, height - 4.0));
            painter.rect_filled(handle, 3.0, accent);
        }

        // Glisser : la poignée la plus proche, ou tout le passage si l'on
        // saisit le milieu.
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (d0, d1) = ((p.x - x0).abs(), (p.x - x1).abs());
            self.dragging = Some(if d0.min(d1) > 10.0 && p.x > x0 && p.x < x1 {
                (2, to_t(p.x) - self.start)
            } else if d0 <= d1 {
                (0, 0.0)
            } else {
                (1, 0.0)
            });
        }
        if let (Some((which, offset)), Some(p)) = (self.dragging, resp.interact_pointer_pos()) {
            let t = to_t(p.x);
            match which {
                0 => self.set(t.min(self.end), self.end),
                1 => self.set(self.start, t.max(self.start)),
                _ => {
                    let len = self.end - self.start;
                    let start = (t - offset).clamp(0.0, self.duration - len);
                    self.set(start, start + len);
                }
            }
        }
        if resp.drag_stopped() {
            self.dragging = None;
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let t = to_t(p.x);
            if (p.x - x0).abs() <= (p.x - x1).abs() {
                self.set(t, self.end.max(t))
            } else {
                self.set(self.start.min(t), t)
            }
        }
        if let Some(p) = resp.hover_pos() {
            let t = to_t(p.x);
            let chapter = chapters.iter().find(|c| t >= c.start && t < c.end).map(|c| format!(" · {}", c.title));
            resp.on_hover_text_at_pointer(format!("{}{}", time::format(t), chapter.unwrap_or_default()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_only_when_cut() {
        let mut c = Crop::new(200.0);
        assert_eq!(c.range(), None);
        c.enabled = true;
        assert_eq!(c.range(), None, "toute la vidéo : pas de coupe");
        c.set(10.0, 50.0);
        assert_eq!(c.range(), Some((10.0, 50.0)));
        c.set(80.0, 50.0);
        assert_eq!((c.start, c.end), (80.0, 80.0));
        assert_eq!(c.range(), None);
    }
}
