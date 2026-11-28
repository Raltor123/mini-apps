//! Tests de bout en bout : on lance le vrai binaire.

use std::path::PathBuf;
use std::process::{Command, Output};

/// Lance grain en anglais, sans tenir compte de la langue choisie dans la fenêtre ni de la locale.
fn grain(args: &[&str]) -> Output {
    grain_in("en", args)
}

fn grain_in(lang: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_grain"))
        .args(args)
        .env("XDG_CONFIG_HOME", dir("config"))
        .env("LANGUAGE", lang)
        .output()
        .expect("lancement de grain")
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("grain-cli-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "échec : {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn new_crop_resize_and_info() {
    let d = dir("basic");
    let a = d.join("a.png");
    let b = d.join("b.png");
    let c = d.join("c.png");
    ok(&grain(&["new", "120", "80", "--bg", "#336699", "-o", a.to_str().unwrap()]));
    let info = ok(&grain(&["info", a.to_str().unwrap()]));
    assert!(info.contains("120 × 80"), "{info}");

    ok(&grain(&["crop", a.to_str().unwrap(), "10", "20", "50", "30", "-o", b.to_str().unwrap()]));
    assert!(ok(&grain(&["info", b.to_str().unwrap()])).contains("50 × 30"));

    ok(&grain(&["resize", b.to_str().unwrap(), "25", "15", "-o", c.to_str().unwrap()]));
    assert!(ok(&grain(&["info", c.to_str().unwrap()])).contains("25 × 15"));
    let img = image::open(&c).unwrap().into_rgba8();
    assert_eq!(img.get_pixel(5, 5).0, [0x33, 0x66, 0x99, 255]);
}

#[test]
fn rotate_and_flip() {
    let d = dir("rotate");
    let a = d.join("a.png");
    let b = d.join("b.png");
    let c = d.join("c.png");
    // 3 × 2 : rouge en haut à gauche, le reste noir.
    let mut img = image::RgbaImage::from_pixel(3, 2, image::Rgba([0, 0, 0, 255]));
    img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    img.save(&a).unwrap();

    ok(&grain(&["rotate", a.to_str().unwrap(), "cw", "-o", b.to_str().unwrap()]));
    let r = image::open(&b).unwrap().into_rgba8();
    assert_eq!(r.dimensions(), (2, 3));
    assert_eq!(r.get_pixel(1, 0).0, [255, 0, 0, 255], "le coin haut-gauche passe en haut à droite");

    ok(&grain(&["flip", b.to_str().unwrap(), "h", "-o", c.to_str().unwrap()]));
    let f = image::open(&c).unwrap().into_rgba8();
    assert_eq!(f.get_pixel(0, 0).0, [255, 0, 0, 255]);

    ok(&grain(&["rotate", c.to_str().unwrap(), "180", "-o", c.to_str().unwrap()]));
    let h = image::open(&c).unwrap().into_rgba8();
    assert_eq!(h.get_pixel(1, 2).0, [255, 0, 0, 255]);
}

#[test]
fn bad_arguments_give_readable_errors() {
    let d = dir("errors");
    let out = d.join("x.png");
    let o = grain(&["new", "10", "10", "--bg", "rouge", "-o", out.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("invalid color"));

    let o = grain(&["info", d.join("absent.png").to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("absent.png"));

    let o = grain(&["new", "0", "10", "-o", out.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(!out.exists());
}

#[test]
fn denoise_uses_the_jpeg_tables_and_lifts() {
    let d = dir("denoise");
    let src = d.join("dark.jpg");
    // Une photo « de nuit » synthétique : dégradé très sombre avec du bruit, encodée à qualité 75.
    let mut img = image::RgbImage::new(160, 128);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let n = ((x * 7919 + y * 104_729) % 5) as u8;
        let base = (4 + x / 20 + y / 40) as u8;
        *p = image::Rgb([base + n, base + (n + 1) % 3, base + n / 2]);
    }
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 75).encode_image(&img).unwrap();
    std::fs::write(&src, bytes).unwrap();

    let info = ok(&grain(&["info", src.to_str().unwrap()]));
    assert!(info.contains("≈ 75") && info.contains("exact IJG table"), "{info}");

    let out = d.join("out.png");
    let o = grain(&["denoise", src.to_str().unwrap(), "--lift", "3", "-o", out.to_str().unwrap()]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("deblocking on"));
    let before = image::open(&src).unwrap().into_rgb8();
    let after = image::open(&out).unwrap().into_rgb8();
    assert_eq!(after.dimensions(), (160, 128));
    let mean =
        |i: &image::RgbImage| i.pixels().map(|p| f64::from(p.0[1])).sum::<f64>() / f64::from(i.width() * i.height());
    assert!(mean(&after) > 2.0 * mean(&before), "{} vs {}", mean(&before), mean(&after));

    let deep = d.join("deep.png");
    ok(&grain(&["denoise", src.to_str().unwrap(), "--sixteen-bit", "-o", deep.to_str().unwrap()]));
    assert_eq!(image::open(&deep).unwrap().color(), image::ColorType::Rgb16);
}

#[test]
fn png_input_says_how_to_enable_deblocking() {
    let d = dir("png");
    let a = d.join("a.png");
    ok(&grain(&["new", "64", "64", "-o", a.to_str().unwrap()]));
    let o = grain(&["denoise", a.to_str().unwrap(), "-o", d.join("o.png").to_str().unwrap()]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("--assume-qf"));
    let o = grain(&["denoise", a.to_str().unwrap(), "--assume-qf", "75", "-o", d.join("o2.png").to_str().unwrap()]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("deblocking on"));
}

#[test]
fn follows_the_system_language() {
    let d = dir("lang");
    let a = d.join("a.png");
    ok(&grain(&["new", "4", "4", "-o", a.to_str().unwrap()]));
    assert!(ok(&grain_in("en", &["info", a.to_str().unwrap()])).contains("size       : 4 × 4"));
    assert!(ok(&grain_in("fr_FR", &["info", a.to_str().unwrap()])).contains("dimensions : 4 × 4"));
    let help = ok(&grain_in("fr", &["--help"]));
    assert!(help.contains("Recadre sur le rectangle"), "{help}");
    let err = grain_in("en", &["info", d.join("absent.png").to_str().unwrap()]);
    assert!(String::from_utf8_lossy(&err.stderr).contains("reading"));
}
