//! Plans de flottants : la représentation de travail du moteur.

#[derive(Clone, Debug, PartialEq)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

impl Plane {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![0.0; w * h],
        }
    }

    pub fn from_data(w: usize, h: usize, data: Vec<f32>) -> Self {
        assert_eq!(data.len(), w * h);
        Self { w, h, data }
    }

    #[inline]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.w + x]
    }

    /// Lecture avec bords répliqués.
    #[inline]
    pub fn clamped(&self, x: isize, y: isize) -> f32 {
        let xc = x.clamp(0, self.w as isize - 1) as usize;
        let yc = y.clamp(0, self.h as isize - 1) as usize;
        self.data[yc * self.w + xc]
    }

    pub fn row(&self, y: usize) -> &[f32] {
        &self.data[y * self.w..(y + 1) * self.w]
    }

    /// Copie agrandie de `m` pixels de chaque côté, bords répliqués.
    pub fn padded(&self, m: usize) -> Plane {
        let (pw, ph) = (self.w + 2 * m, self.h + 2 * m);
        let mut out = Plane::new(pw, ph);
        for y in 0..ph {
            let sy = (y as isize - m as isize).clamp(0, self.h as isize - 1) as usize;
            let src = self.row(sy);
            let dst = &mut out.data[y * pw..(y + 1) * pw];
            dst[..m].fill(src[0]);
            dst[m..m + self.w].copy_from_slice(src);
            dst[m + self.w..].fill(src[self.w - 1]);
        }
        out
    }

    /// Réduit de moitié par moyenne 2×2 (bords répliqués si la taille est impaire).
    /// C'est la grille native de la chrominance d'un JPEG 4:2:0.
    pub fn downsample2(&self) -> Plane {
        let (w2, h2) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut out = Plane::new(w2, h2);
        for y in 0..h2 {
            let (y0, y1) = (2 * y, (2 * y + 1).min(self.h - 1));
            for x in 0..w2 {
                let (x0, x1) = (2 * x, (2 * x + 1).min(self.w - 1));
                out.data[y * w2 + x] = 0.25 * (self.at(x0, y0) + self.at(x1, y0) + self.at(x0, y1) + self.at(x1, y1));
            }
        }
        out
    }

    /// Agrandit à `w × h` par interpolation bilinéaire centrée : c'est le « fancy
    /// upsampling » de libjpeg (0,75 / 0,25), donc l'inverse approché de `downsample2`.
    pub fn upsample2(&self, w: usize, h: usize) -> Plane {
        let mut out = Plane::new(w, h);
        for y in 0..h {
            let fy = (y as f32 + 0.5) / 2.0 - 0.5;
            let y0 = fy.floor();
            let ty = fy - y0;
            let (ya, yb) = (y0 as isize, y0 as isize + 1);
            for x in 0..w {
                let fx = (x as f32 + 0.5) / 2.0 - 0.5;
                let x0 = fx.floor();
                let tx = fx - x0;
                let (xa, xb) = (x0 as isize, x0 as isize + 1);
                let top = self.clamped(xa, ya) * (1.0 - tx) + self.clamped(xb, ya) * tx;
                let bot = self.clamped(xa, yb) * (1.0 - tx) + self.clamped(xb, yb) * tx;
                out.data[y * w + x] = top * (1.0 - ty) + bot * ty;
            }
        }
        out
    }

    pub fn mean(&self) -> f32 {
        (self.data.iter().map(|&v| f64::from(v)).sum::<f64>() / self.data.len() as f64) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_replicates_edges() {
        let p = Plane::from_data(2, 2, vec![1.0, 2.0, 3.0, 4.0]).padded(2);
        assert_eq!((p.w, p.h), (6, 6));
        assert_eq!(p.at(0, 0), 1.0);
        assert_eq!(p.at(5, 0), 2.0);
        assert_eq!(p.at(0, 5), 3.0);
        assert_eq!(p.at(5, 5), 4.0);
        assert_eq!(p.at(2, 2), 1.0);
    }

    #[test]
    fn resampling_keeps_constants_and_odd_sizes() {
        let p = Plane::from_data(5, 3, vec![7.0; 15]);
        let d = p.downsample2();
        assert_eq!((d.w, d.h), (3, 2));
        assert!(d.data.iter().all(|&v| v == 7.0));
        let u = d.upsample2(5, 3);
        assert!(u.data.iter().all(|&v| (v - 7.0).abs() < 1e-5));
    }

    #[test]
    fn upsample_is_smooth_and_downsample_averages() {
        let p = Plane::from_data(2, 1, vec![0.0, 4.0]);
        let u = p.upsample2(4, 2);
        // 0, 1, 3, 4 : poids 0,75 / 0,25 de libjpeg.
        let row: Vec<f32> = (0..4).map(|x| u.at(x, 0)).collect();
        assert_eq!(row, vec![0.0, 1.0, 3.0, 4.0]);
        let d = Plane::from_data(2, 2, vec![1.0, 3.0, 5.0, 7.0]).downsample2();
        assert_eq!(d.data, vec![4.0]);
    }
}
