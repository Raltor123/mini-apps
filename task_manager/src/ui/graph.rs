//! Petits graphiques façon Gestionnaire des tâches de Windows.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2, epaint::Mesh};

use crate::perf::{HISTORY, History};

pub const CPU: Color32 = Color32::from_rgb(17, 125, 187);
pub const MEM: Color32 = Color32::from_rgb(139, 18, 174);
pub const DISK: Color32 = Color32::from_rgb(77, 166, 12);
pub const NET: Color32 = Color32::from_rgb(167, 79, 1);
pub const GPU: Color32 = Color32::from_rgb(196, 50, 50);

pub struct Series<'a> {
    pub data: &'a History,
    pub color: Color32,
    pub fill: bool,
    pub dashed: bool,
}

impl<'a> Series<'a> {
    pub fn filled(data: &'a History, color: Color32) -> Self {
        Series { data, color, fill: true, dashed: false }
    }
    pub fn dashed(data: &'a History, color: Color32) -> Self {
        Series { data, color, fill: false, dashed: true }
    }
}

/// Dessine un graphique ; `max` = valeur correspondant au haut du cadre.
pub fn graph(
    ui: &mut egui::Ui,
    size: Vec2,
    series: &[Series],
    max: f32,
    grid: bool,
    label: Option<&str>,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    paint_graph(ui, rect, series, max, grid, label);
    resp
}

pub fn paint_graph(ui: &egui::Ui, rect: Rect, series: &[Series], max: f32, grid: bool, label: Option<&str>) {
    let painter = ui.painter_at(rect.expand(1.0));
    let base = series.first().map(|s| s.color).unwrap_or(CPU);
    let dark = ui.visuals().dark_mode;
    let bg = if dark { Color32::from_gray(24) } else { Color32::WHITE };
    painter.rect_filled(rect, 0.0, bg);
    if grid {
        let gc = base.gamma_multiply(if dark { 0.25 } else { 0.18 });
        let n = 10;
        for i in 1..n {
            let y = rect.top() + rect.height() * i as f32 / n as f32;
            painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0, gc));
        }
        let cols = 20;
        for i in 1..cols {
            let x = rect.left() + rect.width() * i as f32 / cols as f32;
            painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, gc));
        }
    }
    let max = if max <= 0.0 { 1.0 } else { max };
    let step = rect.width() / (HISTORY - 1) as f32;
    for s in series {
        let n = s.data.0.len();
        if n < 2 {
            continue;
        }
        let pts: Vec<Pos2> = s
            .data
            .0
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = rect.right() - (n - 1 - i) as f32 * step;
                let y = rect.bottom() - (v / max).clamp(0.0, 1.0) * rect.height();
                Pos2::new(x, y)
            })
            .collect();
        if s.fill {
            let fill = s.color.gamma_multiply(if dark { 0.35 } else { 0.2 });
            let mut mesh = Mesh::default();
            for w in pts.windows(2) {
                let i = mesh.vertices.len() as u32;
                mesh.colored_vertex(Pos2::new(w[0].x, rect.bottom()), fill);
                mesh.colored_vertex(w[0], fill);
                mesh.colored_vertex(w[1], fill);
                mesh.colored_vertex(Pos2::new(w[1].x, rect.bottom()), fill);
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i, i + 2, i + 3);
            }
            painter.add(Shape::mesh(mesh));
        }
        if s.dashed {
            painter.extend(Shape::dashed_line(&pts, Stroke::new(1.2, s.color), 4.0, 3.0));
        } else {
            painter.add(Shape::line(pts, Stroke::new(1.4, s.color)));
        }
    }
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, base), StrokeKind::Inside);
    if let Some(l) = label {
        painter.text(
            rect.left_top() + Vec2::new(4.0, 2.0),
            egui::Align2::LEFT_TOP,
            l,
            egui::FontId::proportional(11.0),
            ui.visuals().weak_text_color(),
        );
    }
}

/// Barre horizontale de proportion (ex. utilisation d'une partition).
pub fn bar(ui: &mut egui::Ui, width: f32, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 12.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let mut r = rect;
    r.set_width(rect.width() * frac.clamp(0.0, 1.0));
    p.rect_filled(r, 2.0, color);
    p.rect_stroke(rect, 2.0, Stroke::new(1.0, color.gamma_multiply(0.6)), StrokeKind::Inside);
}

/// Échelle « agréable » pour un débit (en octets/s).
pub fn nice_max(v: f32) -> f32 {
    let mut m = 64.0 * 1024.0;
    while m < v * 1.1 {
        m *= 2.0;
    }
    m
}
