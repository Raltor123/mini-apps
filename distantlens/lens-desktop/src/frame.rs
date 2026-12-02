//! Images YUV 4:2:0 « I420 » (plan Y, puis U, puis V, sans marge) : ce que
//! sort le décodeur et ce qu'attend la caméra virtuelle. Rotation, miroir,
//! mise à l'échelle, image d'attente, conversion en RGBA pour l'aperçu.

/// Valeurs « vidéo » (plage limitée) du noir et du neutre des couleurs.
const BLACK_Y: u8 = 16;
const NEUTRAL_UV: u8 = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Yuv420 {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Yuv420 {
    /// Taille en octets d'une image `w`×`h` (dimensions paires).
    pub fn len_for(w: usize, h: usize) -> usize {
        w * h + 2 * (w / 2) * (h / 2)
    }

    /// Image unie.
    #[cfg(test)]
    pub fn filled(width: usize, height: usize, y: u8, u: u8, v: u8) -> Yuv420 {
        let (cw, ch) = (width / 2, height / 2);
        let mut data = vec![y; width * height];
        data.extend(std::iter::repeat_n(u, cw * ch));
        data.extend(std::iter::repeat_n(v, cw * ch));
        Yuv420 { width, height, data }
    }

    #[cfg(test)]
    pub fn black(width: usize, height: usize) -> Yuv420 {
        Yuv420::filled(width, height, BLACK_Y, NEUTRAL_UV, NEUTRAL_UV)
    }

    /// Copie des plans fournis avec leurs pas (dimensions ramenées au pair).
    pub fn from_planes(width: usize, height: usize, planes: [(&[u8], usize); 3]) -> Yuv420 {
        let (width, height) = (width & !1, height & !1);
        let mut data = Vec::with_capacity(Yuv420::len_for(width, height));
        for (i, (plane, stride)) in planes.into_iter().enumerate() {
            let (w, h) = if i == 0 { (width, height) } else { (width / 2, height / 2) };
            for row in 0..h {
                data.extend_from_slice(&plane[row * stride..row * stride + w]);
            }
        }
        Yuv420 { width, height, data }
    }

    /// Plans Y, U, V et leurs dimensions.
    fn planes(&self) -> [(&[u8], usize, usize); 3] {
        let (w, h) = (self.width, self.height);
        let (cw, ch) = (w / 2, h / 2);
        let (y, rest) = self.data.split_at(w * h);
        let (u, v) = rest.split_at(cw * ch);
        [(y, w, h), (u, cw, ch), (v, cw, ch)]
    }

    /// Construit une image plan par plan : `f(plan, x, y)` donne la valeur
    /// d'un point du plan (0 : Y, 1 : U, 2 : V).
    fn map(width: usize, height: usize, f: impl Fn(usize, usize, usize) -> u8) -> Yuv420 {
        let mut data = Vec::with_capacity(Yuv420::len_for(width, height));
        for p in 0..3 {
            let (w, h) = if p == 0 { (width, height) } else { (width / 2, height / 2) };
            for y in 0..h {
                for x in 0..w {
                    data.push(f(p, x, y));
                }
            }
        }
        Yuv420 { width, height, data }
    }

    /// Tournée de `quarter` quarts de tour dans le sens des aiguilles d'une
    /// montre, retournée horizontalement si `mirror`.
    pub fn transformed(&self, quarter: u32, mirror: bool) -> Yuv420 {
        let quarter = quarter % 4;
        if quarter == 0 && !mirror {
            return self.clone();
        }
        let (w, h) = if quarter % 2 == 1 { (self.height, self.width) } else { (self.width, self.height) };
        let mut data = Vec::with_capacity(Yuv420::len_for(w, h));
        for (src, sw, sh) in self.planes() {
            let (dw, dh) = if quarter % 2 == 1 { (sh, sw) } else { (sw, sh) };
            let (sw_, sh_) = (sw as isize, sh as isize);
            // Point de la source qui arrive en (x, y) : base + x·ax + y·ay.
            let (mut base, mut ax, ay) = match quarter {
                0 => (0, 1, sw_),
                1 => ((sh_ - 1) * sw_, -sw_, 1),
                2 => ((sh_ - 1) * sw_ + sw_ - 1, -1, -sw_),
                _ => (sw_ - 1, sw_, -1),
            };
            if mirror {
                base += (dw as isize - 1) * ax;
                ax = -ax;
            }
            for y in 0..dh as isize {
                let row = base + y * ay;
                data.extend((0..dw as isize).map(|x| src[(row + x * ax) as usize]));
            }
        }
        Yuv420 { width: w, height: h, data }
    }

    /// Mise à l'échelle dans `width`×`height` en gardant les proportions
    /// (bandes noires au besoin), au plus proche voisin.
    pub fn fitted(&self, width: usize, height: usize) -> Yuv420 {
        self.scaled(width, height, false)
    }

    /// Mise à l'échelle dans `width`×`height` en gardant les proportions,
    /// au plus proche voisin : toute l'image avec des bandes noires, ou, si
    /// `cover`, tout le cadre rempli en coupant ce qui dépasse.
    pub fn scaled(&self, width: usize, height: usize, cover: bool) -> Yuv420 {
        if (self.width, self.height) == (width, height) {
            return self.clone();
        }
        let (sx, sy) = (width as f64 / self.width as f64, height as f64 / self.height as f64);
        let scale = if cover { sx.max(sy) } else { sx.min(sy) };
        let (iw, ih) = (((self.width as f64 * scale) as isize) & !1, ((self.height as f64 * scale) as isize) & !1);
        let (ox, oy) = (((width as isize - iw) / 2) & !1, ((height as isize - ih) / 2) & !1);
        let mut data = Vec::with_capacity(Yuv420::len_for(width, height));
        for (p, (src, sw, sh)) in self.planes().into_iter().enumerate() {
            let div: isize = if p == 0 { 1 } else { 2 };
            let (dw, dh) = (width / div as usize, height / div as usize);
            let (x0, y0, w, h) = (ox / div, oy / div, iw / div, ih / div);
            let blank = if p == 0 { BLACK_Y } else { NEUTRAL_UV };
            // Colonne et ligne de la source pour chaque point (None : bande).
            let pick = |i: usize, start: isize, len: isize, src_len: usize| {
                let rel = i as isize - start;
                (len > 0 && rel >= 0 && rel < len).then(|| (rel as usize * src_len / len as usize).min(src_len - 1))
            };
            let xs: Vec<Option<usize>> = (0..dw).map(|x| pick(x, x0, w, sw)).collect();
            for y in 0..dh {
                match pick(y, y0, h, sh) {
                    None => data.extend(std::iter::repeat_n(blank, dw)),
                    Some(sy) => {
                        let row = &src[sy * sw..(sy + 1) * sw];
                        data.extend(xs.iter().map(|sx| sx.map_or(blank, |sx| row[sx])));
                    }
                }
            }
        }
        Yuv420 { width, height, data }
    }

    /// Image d'attente : fond sombre et un téléphone stylisé au centre.
    pub fn placeholder(width: usize, height: usize) -> Yuv420 {
        let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
        let unit = height.min(width) as f32 / 10.0;
        let (half_w, half_h, lens) = (unit * 1.1, unit * 2.0, unit * 0.55);
        let lens_y = cy - unit * 0.9;
        let line = (unit * 0.12).max(1.0);
        Yuv420::map(width, height, |p, x, y| {
            let div = if p == 0 { 1.0 } else { 2.0 };
            let (fx, fy) = ((x as f32 + 0.5) * div, (y as f32 + 0.5) * div);
            let (dx, dy) = ((fx - cx).abs(), (fy - cy).abs());
            let in_body = dx <= half_w && dy <= half_h;
            let in_inside = dx <= half_w - line && dy <= half_h - line;
            let d_lens = ((fx - cx).powi(2) + (fy - lens_y).powi(2)).sqrt();
            let outline = in_body && !in_inside;
            let ring = (d_lens - lens).abs() <= line;
            let pupil = d_lens <= lens * 0.45;
            match p {
                0 if outline || ring => 170,
                0 if pupil => 120,
                0 => 40,
                // Pupille bleutée.
                1 if pupil => 160,
                2 if pupil => 100,
                _ => NEUTRAL_UV,
            }
        })
    }

    /// Réduite pour l'aperçu : au plus `max_w` pixels de large (par sauts
    /// de pixels entiers, dimensions paires).
    pub fn shrunk(&self, max_w: usize) -> Yuv420 {
        let step = self.width.div_ceil(max_w.max(2)).max(1);
        if step == 1 {
            return self.clone();
        }
        let (w, h) = ((self.width / step) & !1, (self.height / step) & !1);
        let planes = self.planes();
        Yuv420::map(w, h, |p, x, y| {
            let (src, sw, sh) = planes[p];
            src[(y * step).min(sh - 1) * sw + (x * step).min(sw - 1)]
        })
    }

    /// Pixels RGBA (BT.601, plage limitée).
    pub fn to_rgba(&self) -> Vec<u8> {
        let [(y, w, h), (u, cw, _), (v, _, _)] = self.planes();
        let mut out = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            for col in 0..w {
                let c = (row / 2) * cw + col / 2;
                let yy = (y[row * w + col] as f32 - 16.0) * 1.164;
                let (uu, vv) = (u[c] as f32 - 128.0, v[c] as f32 - 128.0);
                let r = yy + 1.596 * vv;
                let g = yy - 0.392 * uu - 0.813 * vv;
                let b = yy + 2.017 * uu;
                out.extend([r, g, b].map(|c| c.clamp(0.0, 255.0) as u8));
                out.push(255);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Image 4×2 dont chaque point Y vaut son numéro.
    fn numbered() -> Yuv420 {
        Yuv420::map(4, 2, |p, x, y| if p == 0 { (y * 4 + x) as u8 } else { (10 * p + x) as u8 })
    }

    fn luma(f: &Yuv420) -> Vec<Vec<u8>> {
        f.data[..f.width * f.height].chunks(f.width).map(<[u8]>::to_vec).collect()
    }

    #[test]
    fn planes_with_strides() {
        let y = [1, 2, 0, 3, 4, 0];
        let (u, v) = ([5, 0], [6, 0]);
        let f = Yuv420::from_planes(2, 2, [(&y, 3), (&u, 2), (&v, 2)]);
        assert_eq!(f.data, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn rotations_and_mirror() {
        let f = numbered();
        assert_eq!(luma(&f.transformed(1, false)), vec![vec![4, 0], vec![5, 1], vec![6, 2], vec![7, 3]]);
        assert_eq!(luma(&f.transformed(2, false)), vec![vec![7, 6, 5, 4], vec![3, 2, 1, 0]]);
        assert_eq!(luma(&f.transformed(3, false)), vec![vec![3, 7], vec![2, 6], vec![1, 5], vec![0, 4]]);
        assert_eq!(luma(&f.transformed(0, true)), vec![vec![3, 2, 1, 0], vec![7, 6, 5, 4]]);
        assert_eq!(f.transformed(4, false), f);
        for q in 0..4 {
            let t = f.transformed(q, q % 2 == 0);
            assert_eq!(t.data.len(), Yuv420::len_for(t.width, t.height));
        }
    }

    #[test]
    fn fit_keeps_proportions_with_black_bars() {
        let wide = Yuv420::filled(16, 8, 200, 100, 150);
        let f = wide.fitted(16, 16);
        assert_eq!((f.width, f.height), (16, 16));
        let rows = luma(&f);
        assert!(rows[0].iter().all(|&v| v == BLACK_Y));
        assert!(rows[8].iter().all(|&v| v == 200));
        assert_eq!(f.data.len(), Yuv420::len_for(16, 16));
    }

    #[test]
    fn rgba_of_video_white_and_black() {
        let white = Yuv420::filled(2, 2, 235, 128, 128).to_rgba();
        assert!(white.chunks(4).all(|p| p[0] >= 254 && p[1] >= 254 && p[2] >= 254 && p[3] == 255));
        let black = Yuv420::black(2, 2).to_rgba();
        assert!(black.chunks(4).all(|p| p[..3] == [0, 0, 0]));
    }

    #[test]
    fn placeholder_and_shrink_sizes() {
        let p = Yuv420::placeholder(1280, 720);
        assert_eq!(p.data.len(), Yuv420::len_for(1280, 720));
        let s = p.shrunk(640);
        assert_eq!((s.width, s.height), (640, 360));
        assert_eq!(s.data.len(), Yuv420::len_for(640, 360));
    }

    #[test]
    fn cover_fills_the_frame() {
        // Image en portrait (8×16) dans un cadre paysage (16×8) : remplie,
        // sans bande noire, en gardant le milieu.
        let tall = Yuv420::map(8, 16, |p, _, y| if p == 0 { if (4..12).contains(&y) { 200 } else { 50 } } else { 128 });
        let f = tall.scaled(16, 8, true);
        assert_eq!((f.width, f.height), (16, 8));
        assert!(luma(&f).iter().flatten().all(|&v| v == 200));
        let fit = tall.scaled(16, 8, false);
        assert_eq!(luma(&fit)[4][0], BLACK_Y); // bandes sur les côtés
    }
}
