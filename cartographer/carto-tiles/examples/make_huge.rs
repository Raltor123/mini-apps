//! Fabrique une image de test géante en agrandissant une image (bilinéaire),
//! écrite en flux : seule une ligne de sortie est en mémoire.
//!
//!     cargo run --release -p carto-tiles --features writer --example make_huge -- \
//!         carte.jpg carte-geante.png 16

use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, factor] = args.as_slice() else {
        eprintln!("usage: make_huge <entrée> <sortie.png> <facteur>");
        std::process::exit(2);
    };
    let factor: f32 = factor.parse()?;
    let src = image::open(input)?.into_rgb8();
    let (sw, sh) = (src.width(), src.height());
    let (w, h) = ((sw as f32 * factor) as u32, (sh as f32 * factor) as u32);
    eprintln!("{sw}×{sh} → {w}×{h} ({:.0} Mpx)", w as f64 * h as f64 / 1e6);

    let mut enc = png::Encoder::new(BufWriter::with_capacity(1 << 22, File::create(output)?), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header()?;
    let mut stream = writer.stream_writer_with_size(1 << 22)?;

    // Abscisses source précalculées (identiques pour toutes les lignes).
    let xs: Vec<(u32, u32, f32)> = (0..w)
        .map(|x| {
            let fx = ((x as f32 + 0.5) / factor - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as u32;
            (x0, (x0 + 1).min(sw - 1), fx - x0 as f32)
        })
        .collect();
    let src = src.as_raw();
    let px = |x: u32, y: u32, k: usize| src[((y * sw + x) * 3) as usize + k] as f32;
    let mut row = vec![0u8; (w * 3) as usize];
    let start = Instant::now();
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / factor - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as u32;
        let (y1, ty) = ((y0 + 1).min(sh - 1), fy - y0 as f32);
        for (x, &(x0, x1, tx)) in xs.iter().enumerate() {
            for k in 0..3 {
                let top = px(x0, y0, k) * (1.0 - tx) + px(x1, y0, k) * tx;
                let bottom = px(x0, y1, k) * (1.0 - tx) + px(x1, y1, k) * tx;
                row[x * 3 + k] = (top * (1.0 - ty) + bottom * ty + 0.5) as u8;
            }
        }
        stream.write_all(&row)?;
        if y % 2000 == 0 {
            eprintln!("  {:>3.0} %", y as f32 / h as f32 * 100.0);
        }
    }
    stream.finish()?;
    eprintln!("écrit en {:.1} s", start.elapsed().as_secs_f32());
    Ok(())
}
