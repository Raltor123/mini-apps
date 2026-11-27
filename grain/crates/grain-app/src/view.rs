//! Géométrie de la vue : zoom, déplacement, conversions écran ⇄ image.

use egui::{Pos2, Vec2};
use grain_core::RgbaImage;

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 64.0;
/// Les textures GPU ne dépassent pas ce côté (marge de sécurité sous les 16384 usuels).
pub const MAX_TEXTURE_SIDE: u32 = 8192;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    /// Position de l'origine du monde par rapport au coin supérieur gauche de la zone d'affichage, en pixels écran.
    pub origin: Vec2,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            origin: Vec2::ZERO,
        }
    }
}

impl View {
    pub fn to_screen(self, viewport_min: Pos2, world: Pos2) -> Pos2 {
        viewport_min + self.origin + world.to_vec2() * self.zoom
    }

    pub fn to_world(self, viewport_min: Pos2, screen: Pos2) -> Pos2 {
        ((screen - viewport_min - self.origin) / self.zoom).to_pos2()
    }

    /// Cadre le rectangle monde `(x, y, w, h)` dans la zone, avec une marge, sans agrandir au-delà de 100 %.
    pub fn fit(&mut self, viewport: Vec2, canvas_min: Pos2, canvas: Vec2) {
        if viewport.x < 1.0 || viewport.y < 1.0 || canvas.x < 1.0 || canvas.y < 1.0 {
            return;
        }
        let z = (viewport.x / canvas.x).min(viewport.y / canvas.y) * 0.94;
        self.zoom = z.clamp(MIN_ZOOM, 1.0);
        self.origin = (viewport - canvas * self.zoom) / 2.0 - canvas_min.to_vec2() * self.zoom;
    }

    /// Change le zoom en gardant fixe le point monde sous le curseur.
    pub fn zoom_at(&mut self, viewport_min: Pos2, cursor: Pos2, factor: f32) {
        let before = self.to_world(viewport_min, cursor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_screen(viewport_min, before);
        self.origin += cursor - after;
    }

    /// Fixe le zoom (par exemple 100 %) autour du centre de la zone.
    pub fn set_zoom_centered(&mut self, viewport: Vec2, zoom: f32) {
        let center = Pos2::new(viewport.x / 2.0, viewport.y / 2.0);
        let factor = zoom.clamp(MIN_ZOOM, MAX_ZOOM) / self.zoom;
        self.zoom_at(Pos2::ZERO, center, factor);
    }

    pub fn pan(&mut self, delta: Vec2) {
        self.origin += delta;
    }
}

/// Réduit `img` par décimation moyennée si un côté dépasse `max_side` : rend l'image à
/// afficher et le facteur de réduction (1 si rien n'a changé).
pub fn downscale_for_display(img: &RgbaImage, max_side: u32) -> (RgbaImage, u32) {
    let n = img.width.max(img.height).div_ceil(max_side).max(1);
    if n == 1 {
        return (img.clone(), 1);
    }
    let (w, h) = (img.width.div_ceil(n), img.height.div_ceil(n));
    let mut out = RgbaImage::new(w, h).expect("taille réduite valide");
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 4];
            let mut count = 0;
            for yy in (y * n)..((y + 1) * n).min(img.height) {
                for xx in (x * n)..((x + 1) * n).min(img.width) {
                    let p = img.pixel(xx, yy);
                    for c in 0..4 {
                        acc[c] += u32::from(p[c]);
                    }
                    count += 1;
                }
            }
            out.set_pixel(x, y, [0, 1, 2, 3].map(|c| ((acc[c] + count / 2) / count) as u8));
        }
    }
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn world_and_screen_are_inverse() {
        let v = View {
            zoom: 2.5,
            origin: vec2(30.0, -12.0),
        };
        let vp = pos2(100.0, 50.0);
        let p = pos2(17.0, 99.0);
        let back = v.to_world(vp, v.to_screen(vp, p));
        assert!((back - p).length() < 1e-4);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor_fixed() {
        let mut v = View {
            zoom: 1.0,
            origin: vec2(10.0, 20.0),
        };
        let vp = pos2(5.0, 5.0);
        let cursor = pos2(300.0, 200.0);
        let before = v.to_world(vp, cursor);
        v.zoom_at(vp, cursor, 1.7);
        assert!((v.zoom - 1.7).abs() < 1e-5);
        assert!((v.to_world(vp, cursor) - before).length() < 1e-3);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut v = View::default();
        for _ in 0..50 {
            v.zoom_at(Pos2::ZERO, pos2(10.0, 10.0), 2.0);
        }
        assert_eq!(v.zoom, MAX_ZOOM);
        for _ in 0..100 {
            v.zoom_at(Pos2::ZERO, pos2(10.0, 10.0), 0.5);
        }
        assert_eq!(v.zoom, MIN_ZOOM);
    }

    #[test]
    fn fit_centers_the_canvas_and_never_enlarges_past_100_percent() {
        let mut v = View::default();
        v.fit(vec2(1000.0, 800.0), pos2(0.0, 0.0), vec2(4000.0, 2000.0));
        assert!((v.zoom - 0.235).abs() < 1e-3);
        let top_left = v.to_screen(Pos2::ZERO, pos2(0.0, 0.0));
        let bottom_right = v.to_screen(Pos2::ZERO, pos2(4000.0, 2000.0));
        assert!((top_left.x - (1000.0 - bottom_right.x)).abs() < 1e-2);
        assert!((top_left.y - (800.0 - bottom_right.y)).abs() < 1e-2);
        v.fit(vec2(1000.0, 800.0), pos2(0.0, 0.0), vec2(100.0, 50.0));
        assert_eq!(v.zoom, 1.0);
        // Un canevas dont l'origine n'est pas (0, 0) est centré lui aussi.
        v.fit(vec2(1000.0, 800.0), pos2(-50.0, -20.0), vec2(100.0, 50.0));
        let c = v.to_screen(Pos2::ZERO, pos2(0.0, 5.0));
        assert!((c.x - 500.0).abs() < 1e-2 && (c.y - 400.0).abs() < 1e-2, "{c:?}");
    }

    #[test]
    fn degenerate_inputs_do_not_panic_or_produce_nan() {
        let mut v = View::default();
        v.fit(vec2(0.0, 0.0), Pos2::ZERO, vec2(10.0, 10.0));
        v.fit(vec2(100.0, 100.0), Pos2::ZERO, vec2(0.0, 0.0));
        assert!(v.zoom.is_finite() && v.origin.x.is_finite());
    }

    #[test]
    fn display_downscale_averages_and_reports_the_factor() {
        let small = RgbaImage::filled(10, 10, [1, 2, 3, 255]).unwrap();
        assert_eq!(downscale_for_display(&small, 64).1, 1);
        let mut big = RgbaImage::filled(9, 5, [0, 0, 0, 255]).unwrap();
        big.set_pixel(0, 0, [200, 100, 0, 255]);
        big.set_pixel(1, 1, [200, 100, 0, 255]);
        let (out, n) = downscale_for_display(&big, 4);
        assert_eq!(n, 3);
        assert_eq!((out.width, out.height), (3, 2));
        assert_eq!(out.pixel(0, 0), [44, 22, 0, 255]); // 2 pixels sur 9
        assert_eq!(out.pixel(2, 1), [0, 0, 0, 255]);
    }
}
