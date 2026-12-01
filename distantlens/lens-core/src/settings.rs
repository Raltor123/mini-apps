//! Réglages du flux vidéo : caméra, définition, images par seconde, débit.
//! Le téléphone les applique et les retient ; l'ordinateur les montre et
//! peut les changer une fois connecté. Ils s'écrivent en lignes `clé=valeur`.

use crate::camera::{self, CameraInfo};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamSettings {
    /// Identifiant de la caméra ; vide : la caméra arrière principale.
    pub camera: String,
    /// Définition demandée, en pixels (capteur en paysage).
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Débit visé de la vidéo compressée, en kbit/s.
    pub bitrate_kbps: u32,
}

impl Default for StreamSettings {
    fn default() -> Self {
        StreamSettings { camera: String::new(), width: 1280, height: 720, fps: 30, bitrate_kbps: 6000 }
    }
}

/// Débits proposés, en kbit/s.
pub const BITRATES_KBPS: &[u32] = &[2000, 4000, 6000, 10_000, 16_000, 24_000];

const MIN_SIDE: u32 = 160;
const MAX_SIDE: u32 = 7680;
const MAX_FPS: u32 = 240;
const BITRATE_KBPS: std::ops::RangeInclusive<u32> = 250..=100_000;

impl StreamSettings {
    pub fn to_text(&self) -> String {
        format!(
            "camera={}\nwidth={}\nheight={}\nfps={}\nbitrate_kbps={}\n",
            self.camera, self.width, self.height, self.fps, self.bitrate_kbps
        )
    }

    /// Lit des lignes `clé=valeur` ; ce qui manque ou est invalide garde
    /// sa valeur par défaut, les clés inconnues sont ignorées.
    pub fn parse(text: &str) -> StreamSettings {
        let mut s = StreamSettings::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let number = value.trim().parse::<u32>().ok();
            match (key.trim(), number) {
                ("camera", _) => s.camera = crate::protocol::clean_name(value),
                ("width", Some(v)) if (MIN_SIDE..=MAX_SIDE).contains(&v) => s.width = v,
                ("height", Some(v)) if (MIN_SIDE..=MAX_SIDE).contains(&v) => s.height = v,
                ("fps", Some(v)) if (1..=MAX_FPS).contains(&v) => s.fps = v,
                ("bitrate_kbps", Some(v)) if BITRATE_KBPS.contains(&v) => s.bitrate_kbps = v,
                _ => {}
            }
        }
        s
    }

    /// Réglages réellement possibles avec les caméras `cams` : la caméra
    /// demandée (ou la principale arrière), la définition proposée la plus
    /// proche, la cadence proposée la plus proche. Inchangés sans caméra.
    pub fn fit(&self, cams: &[CameraInfo]) -> StreamSettings {
        let Some(cam) = camera::pick(cams, &self.camera) else { return self.clone() };
        let mut s = self.clone();
        s.camera = cam.id.clone();
        let area = |(w, h): (u32, u32)| (w as i64) * (h as i64);
        let wanted = area((self.width, self.height));
        if let Some(size) = cam.video_sizes().into_iter().min_by_key(|&wh| {
            // Le même format d'image (16:9, 4:3) d'abord, puis la plus proche en surface.
            let same_shape = wh.0 * self.height == wh.1 * self.width;
            (!same_shape, (area(wh) - wanted).abs())
        }) {
            (s.width, s.height) = size;
        }
        if let Some(&fps) = cam.frame_rates().iter().min_by_key(|&&f| (f as i64 - self.fps as i64).abs()) {
            s.fps = fps;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Facing;

    #[test]
    fn text_round_trip() {
        let s = StreamSettings { camera: "2".into(), width: 1920, height: 1080, fps: 60, bitrate_kbps: 8000 };
        assert_eq!(StreamSettings::parse(&s.to_text()), s);
    }

    #[test]
    fn invalid_values_keep_defaults() {
        let s = StreamSettings::parse("camera=\nwidth=0\nfps=abc\nbitrate_kbps=1\nother=3\nheight=1080\n");
        assert_eq!(s, StreamSettings { height: 1080, ..StreamSettings::default() });
    }

    #[test]
    fn fit_to_what_the_camera_can_do() {
        let cams = [CameraInfo {
            id: "0".into(),
            facing: Facing::Back,
            focal_mm: 5.4,
            orientation: 90,
            sizes: vec![(1920, 1080), (1440, 1080), (1280, 720)],
            fps_ranges: vec![(15, 30), (30, 30)],
        }];
        let wanted = StreamSettings { camera: "7".into(), width: 1600, height: 900, fps: 60, ..Default::default() };
        let got = wanted.fit(&cams);
        assert_eq!((got.camera.as_str(), got.width, got.height, got.fps), ("0", 1280, 720, 30));
        assert_eq!(wanted.fit(&[]), wanted);
    }
}
