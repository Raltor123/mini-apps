//! Réglages du flux vidéo : caméra, définition, images par seconde, débit.
//! Ils se règlent sur le téléphone (et plus tard depuis l'ordinateur) et
//! s'enregistrent en lignes `clé=valeur`.

/// Caméra utilisée.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Facing {
    #[default]
    Back,
    Front,
}

impl Facing {
    pub fn code(self) -> &'static str {
        match self {
            Facing::Back => "back",
            Facing::Front => "front",
        }
    }

    pub fn parse(s: &str) -> Option<Facing> {
        match s.trim() {
            "back" => Some(Facing::Back),
            "front" => Some(Facing::Front),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamSettings {
    pub facing: Facing,
    /// Définition demandée, en pixels (paysage) ; la caméra prend la plus
    /// proche qu'elle sait faire.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Débit visé de la vidéo compressée, en kbit/s.
    pub bitrate_kbps: u32,
}

impl Default for StreamSettings {
    fn default() -> Self {
        StreamSettings { facing: Facing::Back, width: 1280, height: 720, fps: 30, bitrate_kbps: 4000 }
    }
}

/// Définitions proposées : (largeur, hauteur, nom).
pub const RESOLUTIONS: &[(u32, u32, &str)] =
    &[(640, 480, "480p"), (1280, 720, "720p"), (1920, 1080, "1080p"), (3840, 2160, "2160p (4K)")];

/// Images par seconde proposées.
pub const FRAME_RATES: &[u32] = &[15, 24, 30, 60];

const MIN_SIDE: u32 = 160;
const MAX_SIDE: u32 = 7680;
const MAX_FPS: u32 = 240;
const BITRATE_KBPS: std::ops::RangeInclusive<u32> = 250..=100_000;

impl StreamSettings {
    pub fn to_text(&self) -> String {
        format!(
            "facing={}\nwidth={}\nheight={}\nfps={}\nbitrate_kbps={}\n",
            self.facing.code(),
            self.width,
            self.height,
            self.fps,
            self.bitrate_kbps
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
                ("facing", _) => s.facing = Facing::parse(value).unwrap_or(s.facing),
                ("width", Some(v)) if (MIN_SIDE..=MAX_SIDE).contains(&v) => s.width = v,
                ("height", Some(v)) if (MIN_SIDE..=MAX_SIDE).contains(&v) => s.height = v,
                ("fps", Some(v)) if (1..=MAX_FPS).contains(&v) => s.fps = v,
                ("bitrate_kbps", Some(v)) if BITRATE_KBPS.contains(&v) => s.bitrate_kbps = v,
                _ => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let s = StreamSettings { facing: Facing::Front, width: 1920, height: 1080, fps: 60, bitrate_kbps: 8000 };
        assert_eq!(StreamSettings::parse(&s.to_text()), s);
    }

    #[test]
    fn invalid_values_keep_defaults() {
        let s = StreamSettings::parse("facing=side\nwidth=0\nfps=abc\nbitrate_kbps=1\nother=3\nheight=1080\n");
        assert_eq!(s, StreamSettings { height: 1080, ..StreamSettings::default() });
    }
}
