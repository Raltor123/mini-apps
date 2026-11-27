//! Composition CPU d'une région du document.
//!
//! La région est découpée en bandes de 128 lignes, composées en parallèle. Chaque bande
//! lit uniquement les tuiles qu'elle touche. Les modes de fusion travaillent sur des
//! valeurs sRGB, comme la plupart des éditeurs ; seule la mise à l'échelle passe par la
//! lumière linéaire (voir `resample`).

use rayon::prelude::*;

use crate::blend::composite_over;
use crate::error::{Result, check_size};
use crate::geometry::Rect;
use crate::image::RgbaImage;
use crate::layer::Layer;

const BAND: usize = 128;

/// Compose `layers` (du bas vers le haut) sur le rectangle `rect` (coordonnées du monde).
/// Le fond est transparent ; le damier d'affichage est dessiné par l'interface.
pub fn composite(layers: &[Layer], rect: Rect) -> Result<RgbaImage> {
    check_size(rect.w, rect.h)?;
    let w = rect.w as usize;
    let mut data = vec![0u8; w * rect.h as usize * 4];
    data.par_chunks_mut(w * 4 * BAND).enumerate().for_each(|(bi, chunk)| {
        let rows = chunk.len() / (w * 4);
        let band = Rect::new(rect.x, rect.y + (bi * BAND) as i32, rect.w, rows as u32);
        let mut acc = vec![[0.0f32; 4]; w * rows];
        for layer in layers {
            let opacity = layer.props.opacity.clamp(0.0, 1.0);
            if !layer.props.visible || opacity <= 0.0 {
                continue;
            }
            let Some(inter) = layer.bounds().intersect(&band) else {
                continue;
            };
            let local = inter.translate(-layer.props.offset.0, -layer.props.offset.1);
            let px = layer.raster.read_rect(local);
            let mode = layer.props.blend;
            for row in 0..inter.h as usize {
                let dst_row = (inter.y - band.y) as usize + row;
                for col in 0..inter.w as usize {
                    let s = (row * inter.w as usize + col) * 4;
                    let a = px[s + 3];
                    if a == 0 {
                        continue;
                    }
                    let src = [
                        f32::from(px[s]) / 255.0,
                        f32::from(px[s + 1]) / 255.0,
                        f32::from(px[s + 2]) / 255.0,
                        f32::from(a) / 255.0 * opacity,
                    ];
                    let di = dst_row * w + (inter.x - band.x) as usize + col;
                    composite_over(&mut acc[di], src, mode);
                }
            }
        }
        for (a, d) in acc.iter().zip(chunk.chunks_exact_mut(4)) {
            if a[3] <= 0.0 {
                continue;
            }
            d[0] = (a[0] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            d[1] = (a[1] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            d[2] = (a[2] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            d[3] = (a[3] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    });
    RgbaImage::from_raw(rect.w, rect.h, data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::BlendMode;
    use crate::raster::Raster;

    fn solid(id: u64, w: u32, h: u32, px: [u8; 4], offset: (i32, i32)) -> Layer {
        let img = RgbaImage::filled(w, h, px).unwrap();
        Layer::new(id, "t", Raster::from_image(&img), offset)
    }

    #[test]
    fn empty_stack_is_transparent() {
        let out = composite(&[], Rect::new(0, 0, 4, 4)).unwrap();
        assert!(out.data.iter().all(|&b| b == 0));
    }

    #[test]
    fn upper_layer_covers_lower_one_where_they_overlap() {
        let layers = [
            solid(1, 10, 10, [255, 0, 0, 255], (0, 0)),
            solid(2, 4, 4, [0, 0, 255, 255], (3, 3)),
        ];
        let out = composite(&layers, Rect::new(0, 0, 10, 10)).unwrap();
        assert_eq!(out.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(out.pixel(3, 3), [0, 0, 255, 255]);
        assert_eq!(out.pixel(6, 6), [0, 0, 255, 255]);
        assert_eq!(out.pixel(7, 7), [255, 0, 0, 255]);
    }

    #[test]
    fn region_can_be_offset_and_larger_than_the_layers() {
        let layers = [solid(1, 4, 4, [10, 20, 30, 255], (2, 2))];
        let out = composite(&layers, Rect::new(-1, -1, 8, 8)).unwrap();
        assert_eq!(out.pixel(0, 0), [0, 0, 0, 0]);
        assert_eq!(out.pixel(3, 3), [10, 20, 30, 255]);
        assert_eq!(out.pixel(6, 6), [10, 20, 30, 255]);
        assert_eq!(out.pixel(7, 7), [0, 0, 0, 0]);
    }

    #[test]
    fn hidden_and_transparent_layers_are_skipped() {
        let mut hidden = solid(2, 4, 4, [0, 255, 0, 255], (0, 0));
        hidden.props.visible = false;
        let mut faded = solid(3, 4, 4, [0, 0, 255, 255], (0, 0));
        faded.props.opacity = 0.0;
        let layers = [solid(1, 4, 4, [9, 9, 9, 255], (0, 0)), hidden, faded];
        let out = composite(&layers, Rect::new(0, 0, 4, 4)).unwrap();
        assert_eq!(out.pixel(1, 1), [9, 9, 9, 255]);
    }

    #[test]
    fn opacity_and_multiply_are_applied() {
        let mut top = solid(2, 2, 2, [0, 0, 0, 255], (0, 0));
        top.props.opacity = 0.5;
        let layers = [solid(1, 2, 2, [200, 200, 200, 255], (0, 0)), top];
        let out = composite(&layers, Rect::new(0, 0, 2, 2)).unwrap();
        assert_eq!(out.pixel(0, 0), [100, 100, 100, 255]);

        let mut mul = solid(2, 2, 2, [128, 128, 128, 255], (0, 0));
        mul.props.blend = BlendMode::Multiply;
        let layers = [solid(1, 2, 2, [200, 100, 50, 255], (0, 0)), mul];
        let out = composite(&layers, Rect::new(0, 0, 2, 2)).unwrap();
        let p = out.pixel(0, 0);
        assert!(
            (i32::from(p[0]) - 100).abs() <= 1 && (i32::from(p[2]) - 25).abs() <= 1,
            "{p:?}"
        );
    }

    #[test]
    fn bands_join_seamlessly() {
        // Plus de 128 lignes : vérifie les jonctions de bandes.
        let mut img = RgbaImage::new(5, 300).unwrap();
        for y in 0..300 {
            for x in 0..5 {
                img.set_pixel(x, y, [(y % 256) as u8, x as u8, 7, 255]);
            }
        }
        let layers = [Layer::new(1, "t", Raster::from_image(&img), (0, 0))];
        let out = composite(&layers, Rect::new(0, 0, 5, 300)).unwrap();
        assert_eq!(out, img);
    }
}
