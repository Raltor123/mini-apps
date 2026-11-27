//! Couper un fichier téléchargé : une barre avec deux poignées (début et
//! fin) et la tête de lecture, les « moments les plus revus » en fond et les
//! chapitres ; un seul bouton lecture / pause.

use egui::{Rect, Sense, Shape, Stroke, pos2, vec2};
use glaneur_core::{Chapter, time};

use crate::tr;

pub struct Crop {
    pub start: f64,
    pub end: f64,
    /// Fondus d'entrée et de sortie, en secondes (0 : aucun).
    pub fade_in: f64,
    pub fade_out: f64,
    pub duration: f64,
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

impl Crop {
    /// `cut` : le passage déjà gardé, s'il y en a un.
    pub fn new(duration: f64, cut: Option<(f64, f64)>, fades: (f64, f64)) -> Crop {
        let duration = duration.max(0.0);
        let (start, end) = cut.unwrap_or((0.0, duration));
        let (fade_in, fade_out) = fades;
        let mut c = Crop { start: 0.0, end: duration, fade_in, fade_out, duration, dragging: None };
        c.set(start, end);
        c
    }

    /// Le passage gardé, s'il n'est pas tout le fichier.
    pub fn range(&self) -> Option<(f64, f64)> {
        let whole = self.start <= 0.05 && self.end >= self.duration - 0.05;
        (!whole && self.end > self.start).then_some((self.start, self.end))
    }

    /// Volume à l'instant `t` avec les fondus (linéaires, comme `afade`) ;
    /// 1 hors du passage gardé.
    pub fn gain(&self, t: f64) -> f32 {
        let mut g: f64 = 1.0;
        if t >= self.start && t <= self.end {
            if self.fade_in >= 0.05 {
                g = g.min((t - self.start) / self.fade_in);
            }
            if self.fade_out >= 0.05 {
                g = g.min((self.end - t) / self.fade_out);
            }
        }
        g.clamp(0.0, 1.0) as f32
    }

    /// Ce dont dépend ce que l'on entend des fondus.
    pub fn fade_signature(&self) -> [f64; 4] {
        let start = if self.fade_in >= 0.05 { self.start } else { 0.0 };
        let end = if self.fade_out >= 0.05 { self.end } else { 0.0 };
        [self.fade_in, self.fade_out, start, end]
    }

    pub fn fades(&self) -> (f64, f64) {
        (self.fade_in, self.fade_out)
    }

    pub fn set(&mut self, start: f64, end: f64) {
        self.start = start.clamp(0.0, self.duration);
        self.end = end.clamp(self.start, self.duration);
        let max = (self.end - self.start) / 2.0;
        self.fade_in = self.fade_in.min(max);
        self.fade_out = self.fade_out.min(max);
    }

    /// `playhead` : position de lecture ; `playing` : la lecture est en cours.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        waveform: &[f32],
        heatmap: &[(f64, f64, f32)],
        chapters: &[Chapter],
        playhead: f64,
        playing: bool,
    ) -> Option<CropAction> {
        let mut action = self.bar(ui, waveform, heatmap, chapters, playhead);

        ui.horizontal(|ui| {
            // Au début : du passage gardé (du fichier s'il n'est pas coupé).
            let hint = tr!("Back to the start (Home)", "Revenir au début (Origine)");
            if icon_button(ui, Icon::Rewind).on_hover_text(hint).clicked() {
                action = Some(CropAction::Seek(self.start));
            }
            let icon = if playing { Icon::Pause } else { Icon::Play };
            let hint = if playing { tr!("Pause", "Pause") } else { tr!("Play", "Lecture") };
            if icon_button(ui, icon).on_hover_text(hint).clicked() {
                action = Some(CropAction::TogglePlay);
            }
            ui.monospace(format!("{} / {}", time::format(playhead), time::format(self.duration)));
            // Bascule son / moments les plus revus, si YouTube les donne.
            if !heatmap.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let heat = heat_first(ui.ctx());
                    let label = tr!("Most replayed", "Plus revus");
                    let hint = tr!(
                        "Show YouTube's most replayed moments in front (the sound stays behind)",
                        "Montrer devant les moments les plus revus sur YouTube (le son reste en fond)"
                    );
                    if ui.add(egui::Button::new(label).small().selected(heat)).on_hover_text(hint).clicked() {
                        ui.ctx().data_mut(|d| d.insert_temp(heat_id(), !heat));
                    }
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Start", "Début"));
            let (mut start, max) = (self.start, self.end);
            if time_drag(ui, &mut start, 0.0..=max, self.duration).changed() {
                self.set(start, self.end);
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
            let (mut end, min) = (self.end, self.start);
            if time_drag(ui, &mut end, min..=self.duration, self.duration).changed() {
                self.set(self.start, end);
            }
            if ui.small_button("⇥").on_hover_text(tr!("End here (play head)", "Fin ici (tête de lecture)")).clicked()
            {
                self.set(self.start.min(playhead), playhead);
            }
        });
        ui.horizontal_wrapped(|ui| {
            // Fondus : au plus la moitié du passage chacun.
            let max = ((self.end - self.start) / 2.0).clamp(0.0, 30.0);
            let fade = |ui: &mut egui::Ui, value: &mut f64| {
                ui.add(egui::DragValue::new(value).range(0.0..=max).speed(0.05).fixed_decimals(1).suffix(" s"))
                    .on_hover_text(tr!(
                        "Drag left / right, or click to type (0: none)",
                        "Glisser à gauche / droite, ou cliquer pour taper (0 : aucun)"
                    ))
            };
            ui.label(tr!("Fade in", "Fondu d'entrée"));
            fade(ui, &mut self.fade_in);
            ui.add_space(10.0);
            ui.label(tr!("Fade out", "Fondu de sortie"));
            fade(ui, &mut self.fade_out);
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
        waveform: &[f32],
        heatmap: &[(f64, f64, f32)],
        chapters: &[Chapter],
        playhead: f64,
    ) -> Option<CropAction> {
        let height = 56.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        if self.duration <= 0.0 {
            return None;
        }
        // Marges : les poignées restent saisissables aux deux bouts.
        let inner = rect.shrink2(vec2(10.0, 0.0));
        let duration = self.duration;
        let to_x = |t: f64| inner.left() + (t / duration) as f32 * inner.width();
        let to_t = |x: f32| (((x - inner.left()) / inner.width()) as f64 * duration).clamp(0.0, duration);
        let pointer_t = resp.interact_pointer_pos().or(resp.hover_pos()).map(|p| to_t(p.x));

        // Glisser une poignée ne fait que la déplacer ; ailleurs, on glisse la
        // tête de lecture. Un clic place la tête de lecture.
        let mut action = None;
        // Là où le doigt (ou la souris) s'est posé, pas là où le glissé est
        // reconnu, quelques points plus loin.
        if resp.drag_started()
            && let Some(p) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
        {
            let grab = if ui.input(|i| i.has_touch_screen()) { 24.0 } else { 10.0 };
            let (d0, d1) = ((p.x - to_x(self.start)).abs(), (p.x - to_x(self.end)).abs());
            self.dragging = Some(if d0.min(d1) > grab {
                2
            } else if d0 <= d1 {
                0
            } else {
                1
            });
        }
        if let (Some(which), Some(t)) = (self.dragging, pointer_t) {
            match which {
                0 => self.set(t.min(self.end), self.end),
                1 => self.set(self.start, t.max(self.start)),
                _ => {}
            }
        }
        let head = match (self.dragging, pointer_t) {
            (Some(2), Some(t)) => t,
            _ => playhead,
        };
        if resp.drag_stopped() && self.dragging.take() == Some(2) {
            action = pointer_t.map(CropAction::Seek);
        }
        if resp.clicked() {
            action = pointer_t.map(CropAction::Seek);
        }

        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let accent = visuals.selection.bg_fill;
        painter.rect_filled(inner, 4.0, visuals.extreme_bg_color);
        let (x0, x1) = (to_x(self.start), to_x(self.end));
        let kept = Rect::from_min_max(pos2(x0, inner.top()), pos2(x1, inner.bottom()));
        painter.rect_filled(kept, 2.0, accent.gamma_multiply(0.3));
        // Devant : le son, ou les moments les plus revus ; l'autre en fond.
        let heat = !heatmap.is_empty() && heat_first(ui.ctx());
        let (front_kept, front_cut, back) = (0.75, 0.25, 0.12);
        if !heatmap.is_empty() {
            let mut points = vec![pos2(inner.left(), inner.bottom())];
            for (a, b, v) in heatmap {
                points.push(pos2(to_x((a + b) / 2.0), inner.bottom() - v * (inner.height() - 8.0)));
            }
            points.push(pos2(inner.right(), inner.bottom()));
            // Polygone non convexe : en bandes verticales.
            for w in points.windows(2) {
                let inside = (w[0].x + w[1].x) / 2.0 >= x0 && (w[0].x + w[1].x) / 2.0 <= x1;
                let alpha = match (heat, inside) {
                    (false, _) => back * 0.7,
                    (true, true) => front_kept * 0.6,
                    (true, false) => front_cut * 0.6,
                };
                let quad = vec![w[0], w[1], pos2(w[1].x, inner.bottom()), pos2(w[0].x, inner.bottom())];
                painter.add(Shape::convex_polygon(quad, visuals.text_color().gamma_multiply(alpha), Stroke::NONE));
            }
        }
        // Forme d'onde, plus marquée dans le passage gardé.
        if !waveform.is_empty() {
            let (mid, half) = (inner.center().y, inner.height() / 2.0 - 3.0);
            let (kept, cut) = if heat { (back, back) } else { (front_kept, front_cut) };
            let (kept_color, cut_color) =
                (visuals.text_color().gamma_multiply(kept), visuals.text_color().gamma_multiply(cut));
            let columns = inner.width().max(1.0) as usize;
            for col in 0..columns {
                // La plus forte crête des points couverts par cette colonne.
                let a = col * waveform.len() / columns;
                let b = ((col + 1) * waveform.len() / columns).max(a + 1).min(waveform.len());
                let v = waveform[a.min(waveform.len() - 1)..b].iter().copied().fold(0.0f32, f32::max);
                let x = inner.left() + col as f32 + 0.5;
                let color = if x >= x0 && x <= x1 { kept_color } else { cut_color };
                // Le fondu s'y voit : l'onde suit le volume.
                let h = (v * half * self.gain(to_t(x))).max(0.5);
                painter.line_segment([pos2(x, mid - h), pos2(x, mid + h)], Stroke::new(1.0, color));
            }
        }
        // Fondus : une rampe au début et à la fin du passage gardé.
        let ramp = Stroke::new(2.0, accent);
        if self.fade_in >= 0.05 {
            let xf = to_x((self.start + self.fade_in).min(self.end));
            painter.line_segment([pos2(x0, inner.bottom() - 2.0), pos2(xf, inner.top() + 2.0)], ramp);
        }
        if self.fade_out >= 0.05 {
            let xf = to_x((self.end - self.fade_out).max(self.start));
            painter.line_segment([pos2(xf, inner.top() + 2.0), pos2(x1, inner.bottom() - 2.0)], ramp);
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
        let xp = to_x(head);
        let color = visuals.strong_text_color();
        painter.line_segment([pos2(xp, rect.top()), pos2(xp, rect.bottom())], Stroke::new(2.0, color));
        painter.circle_filled(pos2(xp, rect.top() + 3.0), 4.0, color);

        if let Some(t) = resp.hover_pos().map(|p| to_t(p.x)) {
            let chapter = chapters.iter().find(|c| t >= c.start && t < c.end).map(|c| format!(" · {}", c.title));
            resp.on_hover_text_at_pointer(format!("{}{}", time::format(t), chapter.unwrap_or_default()));
        }
        action
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Rewind,
    Play,
    Pause,
}

/// Bouton du lecteur, icône dessinée (toutes les polices n'ont pas ⏮ ⏸).
fn icon_button(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let resp = ui.add(egui::Button::new("").min_size(vec2(40.0, 30.0)));
    let c = resp.rect.center();
    let color = ui.style().interact(&resp).fg_stroke.color;
    let painter = ui.painter();
    let triangle = |points: Vec<egui::Pos2>| Shape::convex_polygon(points, color, Stroke::NONE);
    match icon {
        Icon::Play => {
            painter.add(triangle(vec![c + vec2(-5.0, -7.0), c + vec2(8.0, 0.0), c + vec2(-5.0, 7.0)]));
        }
        Icon::Pause => {
            for x in [-5.0, 2.0] {
                painter.rect_filled(Rect::from_min_size(c + vec2(x, -7.0), vec2(4.0, 14.0)), 1.0, color);
            }
        }
        Icon::Rewind => {
            painter.rect_filled(Rect::from_min_size(c + vec2(-8.0, -7.0), vec2(3.0, 14.0)), 0.5, color);
            painter.add(triangle(vec![c + vec2(-4.0, 0.0), c + vec2(7.0, -7.0), c + vec2(7.0, 7.0)]));
        }
    }
    resp
}

/// Mémoire (de la session) du choix « plus revus » devant.
fn heat_id() -> egui::Id {
    egui::Id::unique("glaneur-heatmap-first")
}

fn heat_first(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(heat_id())).unwrap_or(false)
}

/// Un temps que l'on règle en glissant à gauche ou à droite (Maj : plus
/// finement), ou que l'on tape après un clic (`1:23`, `83`, `1:02:03.5`).
fn time_drag(
    ui: &mut egui::Ui,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    duration: f64,
) -> egui::Response {
    // Environ toute la durée sur 1500 points d'écran.
    let speed = (duration / 1500.0).clamp(0.02, 1.0);
    ui.add(
        egui::DragValue::new(value)
            .range(range)
            .speed(speed)
            .custom_formatter(|v, _| time::format(v))
            .custom_parser(time::parse)
            .min_decimals(1),
    )
    .on_hover_text(tr!(
        "Drag left / right to change (Shift: finer), or click to type",
        "Glisser à gauche / droite pour changer (Maj : plus fin), ou cliquer pour taper"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_only_when_cut() {
        let mut c = Crop::new(200.0, None, (0.0, 0.0));
        assert_eq!(c.range(), None, "tout le fichier : pas de coupe");
        c.set(10.0, 50.0);
        assert_eq!(c.range(), Some((10.0, 50.0)));
        c.set(80.0, 50.0);
        assert_eq!((c.start, c.end), (80.0, 80.0));
        assert_eq!(c.range(), None);
        assert_eq!(Crop::new(200.0, Some((5.0, 20.0)), (1.0, 0.0)).range(), Some((5.0, 20.0)));

        let c = Crop::new(100.0, Some((10.0, 50.0)), (4.0, 10.0));
        assert_eq!([c.gain(5.0), c.gain(10.0), c.gain(12.0), c.gain(30.0)], [1.0, 0.0, 0.5, 1.0]);
        assert_eq!([c.gain(45.0), c.gain(50.0), c.gain(70.0)], [0.5, 0.0, 1.0]);
    }
}
