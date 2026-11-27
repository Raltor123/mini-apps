//! Couper un fichier téléchargé : une barre avec deux poignées (début et
//! fin) et la tête de lecture, les « moments les plus revus » en fond et les
//! chapitres ; un seul bouton lecture / pause.

use egui::{Rect, Sense, Shape, Stroke, pos2, vec2};
use glaneur_core::{Chapter, time};

use crate::tr;

pub struct Crop {
    pub start: f64,
    pub end: f64,
    pub duration: f64,
    start_text: String,
    end_text: String,
    /// Ce que l'on glisse : 0 début, 1 fin, 2 tête de lecture.
    dragging: Option<u8>,
}

/// Ce que l'utilisateur demande au lecteur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropAction {
    TogglePlay,
    /// Placer la tête de lecture (et y reprendre la lecture si elle joue).
    Seek(f64),
}

/// En lâchant la poignée de fin, on écoute ces dernières secondes.
const BEFORE_END: f64 = 4.0;

impl Crop {
    /// `cut` : le passage déjà gardé, s'il y en a un.
    pub fn new(duration: f64, cut: Option<(f64, f64)>) -> Crop {
        let duration = duration.max(0.0);
        let (start, end) = cut.unwrap_or((0.0, duration));
        let mut c = Crop {
            start: 0.0,
            end: duration,
            duration,
            start_text: String::new(),
            end_text: String::new(),
            dragging: None,
        };
        c.set(start, end);
        c
    }

    /// Le passage gardé, s'il n'est pas tout le fichier.
    pub fn range(&self) -> Option<(f64, f64)> {
        let whole = self.start <= 0.05 && self.end >= self.duration - 0.05;
        (!whole && self.end > self.start).then_some((self.start, self.end))
    }

    fn sync_texts(&mut self) {
        self.start_text = time::format(self.start);
        self.end_text = time::format(self.end);
    }

    pub fn set(&mut self, start: f64, end: f64) {
        self.start = start.clamp(0.0, self.duration);
        self.end = end.clamp(self.start, self.duration);
        self.sync_texts();
    }

    /// `playhead` : position de lecture ; `playing` : la lecture est en cours.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        heatmap: &[(f64, f64, f32)],
        chapters: &[Chapter],
        playhead: f64,
        playing: bool,
    ) -> Option<CropAction> {
        let mut action = self.bar(ui, heatmap, chapters, playhead);

        ui.horizontal(|ui| {
            let icon = if playing { "⏸" } else { "▶" };
            let hint = if playing { tr!("Pause", "Pause") } else { tr!("Play", "Lecture") };
            let button = egui::Button::new(egui::RichText::new(icon).size(18.0)).min_size(vec2(40.0, 30.0));
            if ui.add(button).on_hover_text(hint).clicked() {
                action = Some(CropAction::TogglePlay);
            }
            ui.monospace(format!("{} / {}", time::format(playhead), time::format(self.duration)));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Start", "Début"));
            let r = ui.add(egui::TextEdit::singleline(&mut self.start_text).desired_width(64.0));
            if r.lost_focus() {
                match time::parse(&self.start_text) {
                    Some(t) => self.set(t, self.end.max(t)),
                    None => self.sync_texts(),
                }
            }
            if ui
                .small_button("⇤")
                .on_hover_text(tr!("Start here (play head)", "Début ici (tête de lecture)"))
                .clicked()
            {
                self.set(playhead, self.end.max(playhead));
            }
            ui.add_space(10.0);
            ui.label(tr!("End", "Fin"));
            let r = ui.add(egui::TextEdit::singleline(&mut self.end_text).desired_width(64.0));
            if r.lost_focus() {
                match time::parse(&self.end_text) {
                    Some(t) => self.set(self.start.min(t), t),
                    None => self.sync_texts(),
                }
            }
            if ui.small_button("⇥").on_hover_text(tr!("End here (play head)", "Fin ici (tête de lecture)")).clicked()
            {
                self.set(self.start.min(playhead), playhead);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("{} {}", tr!("Kept:", "Gardé :"), time::format(self.end - self.start)));
            if !chapters.is_empty() {
                egui::ComboBox::from_id_salt("chapter").selected_text(tr!("Chapter…", "Chapitre…")).show_ui(ui, |ui| {
                    for c in chapters {
                        let label = format!("{} · {}", time::format(c.start), c.title);
                        if ui.selectable_label(false, label).clicked() {
                            self.set(c.start, c.end);
                            action = Some(CropAction::Seek(c.start));
                        }
                    }
                });
            }
            if self.range().is_some() && ui.small_button(tr!("Keep everything", "Tout garder")).clicked() {
                self.set(0.0, self.duration);
            }
        });
        action
    }

    fn bar(
        &mut self,
        ui: &mut egui::Ui,
        heatmap: &[(f64, f64, f32)],
        chapters: &[Chapter],
        playhead: f64,
    ) -> Option<CropAction> {
        let mut action = None;
        let height = 44.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        if self.duration <= 0.0 {
            return None;
        }
        let inner = rect.shrink2(vec2(8.0, 0.0));
        let duration = self.duration;
        let to_x = |t: f64| inner.left() + (t / duration) as f32 * inner.width();
        let to_t = |x: f32| (((x - inner.left()) / inner.width()) as f64 * duration).clamp(0.0, duration);
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let accent = visuals.selection.bg_fill;

        painter.rect_filled(inner, 4.0, visuals.extreme_bg_color);
        let (x0, x1) = (to_x(self.start), to_x(self.end));
        let kept = Rect::from_min_max(pos2(x0, inner.top()), pos2(x1, inner.bottom()));
        painter.rect_filled(kept, 2.0, accent.gamma_multiply(0.3));
        // Moments les plus revus, par-dessus.
        if !heatmap.is_empty() {
            let mut points = vec![pos2(inner.left(), inner.bottom())];
            for (a, b, v) in heatmap {
                points.push(pos2(to_x((a + b) / 2.0), inner.bottom() - v * (inner.height() - 8.0)));
            }
            points.push(pos2(inner.right(), inner.bottom()));
            let fill = visuals.text_color().gamma_multiply(0.18);
            // Polygone non convexe : en bandes verticales.
            for w in points.windows(2) {
                let quad = vec![w[0], w[1], pos2(w[1].x, inner.bottom()), pos2(w[0].x, inner.bottom())];
                painter.add(Shape::convex_polygon(quad, fill, Stroke::NONE));
            }
        }
        for c in chapters.iter().skip(1) {
            let x = to_x(c.start);
            painter.line_segment(
                [pos2(x, inner.top()), pos2(x, inner.top() + 8.0)],
                Stroke::new(1.5, visuals.text_color()),
            );
        }
        for x in [x0, x1] {
            let handle = Rect::from_center_size(pos2(x, inner.center().y), vec2(7.0, height - 4.0));
            painter.rect_filled(handle, 3.0, accent);
        }
        let xp = to_x(playhead);
        let head = visuals.strong_text_color();
        painter.line_segment([pos2(xp, rect.top()), pos2(xp, rect.bottom())], Stroke::new(2.0, head));
        painter.circle_filled(pos2(xp, rect.top() + 3.0), 4.0, head);

        // Glisser une poignée si l'on part près d'elle, sinon la tête de lecture.
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let (d0, d1) = ((p.x - x0).abs(), (p.x - x1).abs());
            self.dragging = Some(if d0.min(d1) > 10.0 {
                2
            } else if d0 <= d1 {
                0
            } else {
                1
            });
        }
        if let (Some(which), Some(p)) = (self.dragging, resp.interact_pointer_pos()) {
            let t = to_t(p.x);
            match which {
                0 => self.set(t.min(self.end), self.end),
                1 => self.set(self.start, t.max(self.start)),
                _ => {}
            }
        }
        if resp.drag_stopped() {
            // Lâcher une poignée fait écouter la coupe.
            action = match self.dragging.take() {
                Some(0) => Some(CropAction::Seek(self.start)),
                Some(1) => Some(CropAction::Seek((self.end - BEFORE_END).max(self.start))),
                _ => resp.interact_pointer_pos().map(|p| CropAction::Seek(to_t(p.x))),
            };
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            action = Some(CropAction::Seek(to_t(p.x)));
        }
        if let Some(p) = resp.hover_pos() {
            let t = to_t(p.x);
            let chapter = chapters.iter().find(|c| t >= c.start && t < c.end).map(|c| format!(" · {}", c.title));
            resp.on_hover_text_at_pointer(format!("{}{}", time::format(t), chapter.unwrap_or_default()));
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_only_when_cut() {
        let mut c = Crop::new(200.0, None);
        assert_eq!(c.range(), None, "tout le fichier : pas de coupe");
        c.set(10.0, 50.0);
        assert_eq!(c.range(), Some((10.0, 50.0)));
        c.set(80.0, 50.0);
        assert_eq!((c.start, c.end), (80.0, 80.0));
        assert_eq!(c.range(), None);
        assert_eq!(Crop::new(200.0, Some((5.0, 20.0))).range(), Some((5.0, 20.0)));
    }
}
