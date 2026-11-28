//! Rectangles, ancres, rotations et symétries.

use crate::tr;

/// Rectangle entier. Les coordonnées sont signées : un calque peut dépasser le canevas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w as i32)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h as i32)
    }

    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// Intersection, ou `None` si les rectangles ne se touchent pas.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        if x1 <= x0 || y1 <= y0 { None } else { Some(Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)) }
    }

    /// Plus petit rectangle contenant les deux.
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = self.right().max(o.right());
        let y1 = self.bottom().max(o.bottom());
        Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
    }

    pub fn translate(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// Neuf positions d'ancrage pour « Redimensionner le canevas ».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// Nouveau rectangle de canevas de taille `new_w × new_h` : le point d'ancrage
    /// de l'ancien rectangle reste à la même place relative.
    pub fn place(self, old: Rect, new_w: u32, new_h: u32) -> Rect {
        let dw = old.w as i64 - new_w as i64;
        let dh = old.h as i64 - new_h as i64;
        let (fx, fy) = match self {
            Anchor::TopLeft => (0, 0),
            Anchor::Top => (1, 0),
            Anchor::TopRight => (2, 0),
            Anchor::Left => (0, 1),
            Anchor::Center => (1, 1),
            Anchor::Right => (2, 1),
            Anchor::BottomLeft => (0, 2),
            Anchor::Bottom => (1, 2),
            Anchor::BottomRight => (2, 2),
        };
        let x = old.x as i64 + dw * fx / 2;
        let y = old.y as i64 + dh * fy / 2;
        Rect::new(x as i32, y as i32, new_w, new_h)
    }
}

/// Rotation par quart de tour ou symétrie de l'image entière.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    /// 90° dans le sens des aiguilles d'une montre.
    RotateCw,
    /// 90° dans le sens inverse des aiguilles d'une montre.
    RotateCcw,
    Rotate180,
    /// Miroir gauche-droite.
    FlipHorizontal,
    /// Miroir haut-bas.
    FlipVertical,
}

impl Transform {
    pub const ALL: [Transform; 5] = [
        Transform::RotateCw,
        Transform::RotateCcw,
        Transform::Rotate180,
        Transform::FlipHorizontal,
        Transform::FlipVertical,
    ];

    /// Nom de l'opération, pour les menus et l'historique.
    pub fn label(self) -> &'static str {
        match self {
            Transform::RotateCw => tr!("Rotate 90° clockwise", "Rotation de 90° horaire"),
            Transform::RotateCcw => tr!("Rotate 90° counter-clockwise", "Rotation de 90° antihoraire"),
            Transform::Rotate180 => tr!("Rotate 180°", "Rotation de 180°"),
            Transform::FlipHorizontal => tr!("Flip horizontally", "Symétrie horizontale"),
            Transform::FlipVertical => tr!("Flip vertically", "Symétrie verticale"),
        }
    }

    /// Vrai si largeur et hauteur s'échangent.
    pub fn swaps_axes(self) -> bool {
        matches!(self, Transform::RotateCw | Transform::RotateCcw)
    }

    /// Taille après transformation d'une image `w × h`.
    pub fn size(self, w: u32, h: u32) -> (u32, u32) {
        if self.swaps_axes() { (h, w) } else { (w, h) }
    }

    /// Transformation qui défait celle-ci.
    pub fn inverse(self) -> Transform {
        match self {
            Transform::RotateCw => Transform::RotateCcw,
            Transform::RotateCcw => Transform::RotateCw,
            t => t,
        }
    }

    /// Où va le pixel `(x, y)` d'une image `w × h`.
    pub fn map_pixel(self, x: u32, y: u32, w: u32, h: u32) -> (u32, u32) {
        match self {
            Transform::RotateCw => (h - 1 - y, x),
            Transform::RotateCcw => (y, w - 1 - x),
            Transform::Rotate180 => (w - 1 - x, h - 1 - y),
            Transform::FlipHorizontal => (w - 1 - x, y),
            Transform::FlipVertical => (x, h - 1 - y),
        }
    }

    /// Place de `r` après transformation du cadre `frame`, dont le coin supérieur gauche
    /// reste fixe. Les deux rectangles sont en coordonnées du monde ; `r` peut déborder du
    /// cadre. Une position hors des `i32` est ramenée à la limite (cas absurde : un calque
    /// à deux milliards de pixels du canevas).
    pub fn map_rect(self, r: Rect, frame: Rect) -> Rect {
        let (fw, fh) = (i64::from(frame.w), i64::from(frame.h));
        // Position de `r` relative au cadre, puis bord opposé.
        let (u0, v0) = (i64::from(r.x) - i64::from(frame.x), i64::from(r.y) - i64::from(frame.y));
        let (u1, v1) = (u0 + i64::from(r.w), v0 + i64::from(r.h));
        let (x, y) = match self {
            Transform::RotateCw => (fh - v1, u0),
            Transform::RotateCcw => (v0, fw - u1),
            Transform::Rotate180 => (fw - u1, fh - v1),
            Transform::FlipHorizontal => (fw - u1, v0),
            Transform::FlipVertical => (u0, fh - v1),
        };
        let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let (w, h) = self.size(r.w, r.h);
        Rect::new(clamp(i64::from(frame.x) + x), clamp(i64::from(frame.y) + y), w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersection_and_union() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersect(&b), Some(Rect::new(5, 5, 5, 5)));
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 15));
        assert_eq!(a.intersect(&Rect::new(10, 0, 3, 3)), None);
    }

    #[test]
    fn anchors_keep_the_relative_point() {
        let old = Rect::new(0, 0, 100, 50);
        assert_eq!(Anchor::TopLeft.place(old, 200, 80), Rect::new(0, 0, 200, 80));
        assert_eq!(Anchor::Center.place(old, 200, 80), Rect::new(-50, -15, 200, 80));
        assert_eq!(Anchor::BottomRight.place(old, 200, 80), Rect::new(-100, -30, 200, 80));
    }

    #[test]
    fn transforms_map_pixels_and_rects_consistently() {
        let frame = Rect::new(10, -5, 7, 4);
        let layer = Rect::new(12, -4, 3, 2);
        for t in Transform::ALL {
            let out = t.map_rect(layer, frame);
            let (fw, fh) = t.size(frame.w, frame.h);
            assert_eq!((out.w, out.h), t.size(layer.w, layer.h), "{t:?}");
            // Chaque pixel du calque, transformé dans le cadre, tombe dans le rectangle transformé.
            for y in 0..layer.h {
                for x in 0..layer.w {
                    let (u, v) = ((layer.x - frame.x) as u32 + x, (layer.y - frame.y) as u32 + y);
                    let (u2, v2) = t.map_pixel(u, v, frame.w, frame.h);
                    assert!(u2 < fw && v2 < fh, "{t:?}");
                    assert!(out.contains(frame.x + u2 as i32, frame.y + v2 as i32), "{t:?}");
                }
            }
            // La transformation inverse, appliquée au cadre transformé, ramène le calque.
            let new_frame = Rect::new(frame.x, frame.y, fw, fh);
            assert_eq!(t.inverse().map_rect(out, new_frame), layer, "{t:?}");
        }
    }

    #[test]
    fn layers_outside_the_frame_follow_the_rotation() {
        let frame = Rect::new(0, 0, 100, 50);
        // Calque qui dépasse à gauche du canevas : après un quart de tour horaire, il dépasse en haut.
        let r = Transform::RotateCw.map_rect(Rect::new(-20, 0, 30, 10), frame);
        assert_eq!(r, Rect::new(40, -20, 10, 30));
    }
}
