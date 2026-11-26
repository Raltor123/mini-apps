//! Dessin des passages selon leur type (galerie, chatière, escalier...), et
//! petits widgets associés (échantillon, choix du type).

use carto_core::EdgeKind;
use egui::{Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, vec2};

use crate::tr;

pub const FLOODED: Color32 = Color32::from_rgb(40, 140, 230);
pub const BLOCKED: Color32 = Color32::from_rgb(215, 45, 45);

pub fn label(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Gallery => tr!("Gallery", "Galerie"),
        EdgeKind::Low => tr!("Low passage", "Passage bas"),
        EdgeKind::Crawl => tr!("Crawlway", "Chatière"),
        EdgeKind::Stairs => tr!("Stairs", "Escalier"),
        EdgeKind::Shaft => tr!("Shaft / ladder", "Puits / échelle"),
        EdgeKind::Flooded => tr!("Flooded", "Inondé"),
        EdgeKind::Blocked => tr!("Blocked", "Muré / condamné"),
    }
}

/// Couleur du passage : celle du type s'il en a une, sinon `base`.
pub fn color(kind: EdgeKind, base: Color32) -> Color32 {
    match kind {
        EdgeKind::Flooded => FLOODED,
        EdgeKind::Blocked => BLOCKED,
        _ => base,
    }
}

/// Dessine le passage `a`–`b` (points d'écran) avec le motif de son type.
/// Les motifs sont ancrés en `a` : ils ne glissent pas quand la vue bouge.
pub fn draw(painter: &Painter, a: Pos2, b: Pos2, kind: EdgeKind, color: Color32, width: f32) {
    let len = a.distance(b);
    if len < 0.5 {
        return;
    }
    let clip = painter.clip_rect().expand(width * 4.0);
    let Some((t0, t1)) = clip_segment(a, b, clip) else { return };
    let dir = (b - a) / len;
    let n = dir.rot90();
    let at = |t: f32| a + dir * (t * len);
    // Abscisses (en points depuis `a`) des motifs répétés tous les `step`.
    let marks = |step: f32| {
        let (from, to) = (t0 * len, t1 * len);
        let first = (from / step).floor() as i64;
        let last = (to / step).ceil() as i64;
        (first..=last).map(move |k| k as f32 * step).filter(move |d| *d >= from && *d <= to)
    };
    let pt = |d: f32| a + dir * d;
    let mut shapes = Vec::new();
    match kind {
        EdgeKind::Gallery => shapes.push(Shape::line_segment([at(t0), at(t1)], Stroke::new(width, color))),
        EdgeKind::Low | EdgeKind::Blocked => {
            let (dash, gap) = (width * 3.0, width * 2.0);
            let stroke = Stroke::new(width, color);
            for d in marks(dash + gap) {
                let end = (d + dash).min(t1 * len);
                if end > d {
                    shapes.push(Shape::line_segment([pt(d), pt(end)], stroke));
                }
            }
            if kind == EdgeKind::Blocked {
                // Croix au milieu.
                let m = a + (b - a) * 0.5;
                let s = width * 2.2;
                let st = Stroke::new(width * 0.9, color);
                shapes.push(Shape::line_segment([m + (dir + n) * s, m - (dir + n) * s], st));
                shapes.push(Shape::line_segment([m + (dir - n) * s, m - (dir - n) * s], st));
            }
        }
        EdgeKind::Crawl => {
            for d in marks((width * 2.4).max(5.0)) {
                shapes.push(Shape::circle_filled(pt(d), width * 0.55, color));
            }
        }
        EdgeKind::Stairs => {
            shapes.push(Shape::line_segment([at(t0), at(t1)], Stroke::new(width * 0.6, color)));
            let half = width * 1.6;
            for d in marks((width * 2.2).max(5.0)) {
                let p = pt(d);
                shapes.push(Shape::line_segment([p + n * half, p - n * half], Stroke::new(width * 0.5, color)));
            }
        }
        EdgeKind::Shaft => {
            let off = n * width * 0.9;
            let rail = Stroke::new(width * 0.45, color);
            shapes.push(Shape::line_segment([at(t0) + off, at(t1) + off], rail));
            shapes.push(Shape::line_segment([at(t0) - off, at(t1) - off], rail));
            for d in marks((width * 2.2).max(5.0)) {
                let p = pt(d);
                shapes.push(Shape::line_segment([p + off, p - off], rail));
            }
        }
        EdgeKind::Flooded => {
            let (amp, period) = (width * 0.7, width * 4.0);
            let points: Vec<Pos2> =
                marks(3.0).map(|d| pt(d) + n * (amp * (d / period * std::f32::consts::TAU).sin())).collect();
            shapes.push(Shape::line(points, Stroke::new(width * 0.75, color)));
        }
    }
    painter.extend(shapes);
}

/// Portion `[t0, t1]` (en fraction de `a`–`b`) du segment visible dans `r`
/// (algorithme de Liang–Barsky).
fn clip_segment(a: Pos2, b: Pos2, r: Rect) -> Option<(f32, f32)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.x, a.x - r.min.x), (d.x, r.max.x - a.x), (-d.y, a.y - r.min.y), (d.y, r.max.y - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

/// Petit échantillon du dessin d'un type de passage.
pub fn swatch(ui: &mut Ui, kind: EdgeKind) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 16.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let base = ui.visuals().strong_text_color();
    let y = rect.center().y;
    draw(&painter, Pos2::new(rect.left() + 4.0, y), Pos2::new(rect.right() - 4.0, y), kind, color(kind, base), 3.0);
    resp
}

/// Liste déroulante du type de passage, avec échantillons. Renvoie vrai si
/// le type a changé.
pub fn picker(ui: &mut Ui, id_salt: &str, kind: &mut EdgeKind) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        swatch(ui, *kind);
        egui::ComboBox::from_id_salt(id_salt).selected_text(label(*kind)).show_ui(ui, |ui| {
            for k in EdgeKind::ALL {
                ui.horizontal(|ui| {
                    swatch(ui, k);
                    if ui.selectable_label(*kind == k, label(k)).clicked() && *kind != k {
                        *kind = k;
                        changed = true;
                    }
                });
            }
        });
    });
    changed
}

/// Légende : un échantillon et le nom de chaque type.
pub fn legend(ui: &mut Ui) {
    egui::Grid::new("passage_legend").num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
        for k in EdgeKind::ALL {
            swatch(ui, k);
            ui.label(label(k));
            ui.end_row();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn clipping() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 10.0));
        assert_eq!(clip_segment(pos2(-10.0, 5.0), pos2(20.0, 5.0), r), Some((1.0 / 3.0, 2.0 / 3.0)));
        assert_eq!(clip_segment(pos2(2.0, 2.0), pos2(8.0, 8.0), r), Some((0.0, 1.0)));
        assert_eq!(clip_segment(pos2(-5.0, -5.0), pos2(-1.0, 20.0), r), None);
    }
}
