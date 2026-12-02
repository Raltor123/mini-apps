//! Caméras d'un téléphone, telles qu'il les annonce à l'ordinateur : de quel
//! côté, quelle focale, quelles définitions et cadences.

/// Côté vers lequel regarde la caméra.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Facing {
    #[default]
    Back,
    Front,
    External,
}

impl Facing {
    pub fn code(self) -> &'static str {
        match self {
            Facing::Back => "back",
            Facing::Front => "front",
            Facing::External => "external",
        }
    }

    pub fn parse(s: &str) -> Option<Facing> {
        match s.trim() {
            "back" => Some(Facing::Back),
            "front" => Some(Facing::Front),
            "external" => Some(Facing::External),
            _ => None,
        }
    }
}

/// Objectif, d'après sa focale comparée à la caméra principale du même côté.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lens {
    Main,
    UltraWide,
    Tele,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CameraInfo {
    /// Identifiant Android de la caméra (« 0 », « 2 »…).
    pub id: String,
    pub facing: Facing,
    /// Focale en millimètres (0 si inconnue).
    pub focal_mm: f32,
    /// Rotation du capteur par rapport à l'appareil tenu droit (0, 90, 180, 270).
    pub orientation: u32,
    /// Définitions que la caméra peut fournir à l'encodeur vidéo, de la plus
    /// grande à la plus petite.
    pub sizes: Vec<(u32, u32)>,
    /// Plages d'images par seconde (min, max) acceptées.
    pub fps_ranges: Vec<(u32, u32)>,
}

impl CameraInfo {
    /// Cadences proposées : les maximums des plages, sans doublon, croissants.
    pub fn frame_rates(&self) -> Vec<u32> {
        let mut rates: Vec<u32> = self.fps_ranges.iter().map(|&(_, max)| max).filter(|&m| m > 0).collect();
        rates.sort_unstable();
        rates.dedup();
        rates
    }

    /// Plage à demander pour `fps` images par seconde : fixe si possible,
    /// sinon la plus étroite qui monte jusqu'à `fps`.
    pub fn fps_range_for(&self, fps: u32) -> Option<(u32, u32)> {
        self.fps_ranges.iter().copied().filter(|&(_, max)| max == fps).max_by_key(|&(min, _)| min)
    }

    /// Définitions proposées dans les réglages : au format 16:9 ou 4:3, de
    /// 320 à 3840 pixels de large.
    pub fn video_sizes(&self) -> Vec<(u32, u32)> {
        let mut sizes: Vec<(u32, u32)> = self
            .sizes
            .iter()
            .copied()
            .filter(|&(w, h)| (320..=3840).contains(&w) && (w * 9 == h * 16 || w * 3 == h * 4))
            .collect();
        sizes.sort_unstable_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)).then(b.0.cmp(&a.0)));
        sizes.dedup();
        sizes
    }
}

/// Quarts de tour (sens horaire) à appliquer aux images de `cam` pour
/// qu'elles soient droites quand le téléphone est tourné de `device_deg`
/// degrés dans le sens horaire (0 : tenu droit, 90 : bord gauche en haut,
/// comme l'indique `OrientationEventListener`). La caméra avant tourne
/// dans l'autre sens : elle regarde vers soi.
pub fn upright_quarters(cam: &CameraInfo, device_deg: u32) -> u8 {
    let device = (device_deg + 45) / 90 * 90 % 360;
    let device = if cam.facing == Facing::Front { 360 - device } else { device };
    ((cam.orientation + device) % 360 / 90) as u8
}

/// Objectif de `cam`, parmi les caméras `all` : la première caméra annoncée
/// de chaque côté est la principale ; les autres se comparent à sa focale.
pub fn lens(all: &[CameraInfo], cam: &CameraInfo) -> Lens {
    let Some(main) = all.iter().find(|c| c.facing == cam.facing) else { return Lens::Main };
    if main.id == cam.id || main.focal_mm <= 0.0 || cam.focal_mm <= 0.0 {
        return Lens::Main;
    }
    let ratio = cam.focal_mm / main.focal_mm;
    if ratio < 0.75 {
        Lens::UltraWide
    } else if ratio > 1.4 {
        Lens::Tele
    } else {
        Lens::Main
    }
}

/// Sans les doublons : certains téléphones montrent le même capteur deux
/// fois (le Galaxy S21 a une deuxième caméra avant, le même capteur
/// recadré). Même côté et même focale : même caméra, on garde la première.
pub fn distinct(cams: Vec<CameraInfo>) -> Vec<CameraInfo> {
    let mut kept: Vec<CameraInfo> = Vec::with_capacity(cams.len());
    for cam in cams {
        let duplicate =
            kept.iter().any(|k| k.facing == cam.facing && (k.focal_mm - cam.focal_mm).abs() < 0.05 && k.focal_mm > 0.0);
        if !duplicate {
            kept.push(cam);
        }
    }
    kept
}

/// Caméra à utiliser pour l'identifiant `id` : celle-là si elle existe,
/// sinon la première caméra arrière, sinon la première tout court.
pub fn pick<'a>(all: &'a [CameraInfo], id: &str) -> Option<&'a CameraInfo> {
    all.iter().find(|c| c.id == id).or_else(|| all.iter().find(|c| c.facing == Facing::Back)).or(all.first())
}

/// Une ligne par caméra : `id \t côté \t focale \t orientation \t LxH,LxH… \t min-max,min-max…`.
pub fn to_text(cams: &[CameraInfo]) -> String {
    cams.iter()
        .map(|c| {
            let sizes: Vec<String> = c.sizes.iter().map(|(w, h)| format!("{w}x{h}")).collect();
            let fps: Vec<String> = c.fps_ranges.iter().map(|(a, b)| format!("{a}-{b}")).collect();
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                c.id,
                c.facing.code(),
                c.focal_mm,
                c.orientation,
                sizes.join(","),
                fps.join(",")
            )
        })
        .collect()
}

/// Inverse de [`to_text`] ; les lignes illisibles sont ignorées.
pub fn parse_text(text: &str) -> Vec<CameraInfo> {
    fn pairs(s: &str, sep: char) -> Vec<(u32, u32)> {
        s.split(',')
            .filter_map(|p| {
                let (a, b) = p.split_once(sep)?;
                Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
            })
            .collect()
    }
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 6 || f[0].is_empty() {
                return None;
            }
            Some(CameraInfo {
                id: f[0].to_owned(),
                facing: Facing::parse(f[1]).unwrap_or(Facing::External),
                focal_mm: f[2].parse().unwrap_or(0.0),
                orientation: f[3].parse().unwrap_or(0),
                sizes: pairs(f[4], 'x'),
                fps_ranges: pairs(f[5], '-'),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(id: &str, facing: Facing, focal_mm: f32) -> CameraInfo {
        CameraInfo {
            id: id.into(),
            facing,
            focal_mm,
            orientation: 90,
            sizes: vec![(4000, 3000), (3840, 2160), (1920, 1080), (1440, 1080), (1280, 720), (640, 480), (176, 144)],
            fps_ranges: vec![(15, 15), (15, 30), (30, 30), (24, 24), (60, 60)],
        }
    }

    #[test]
    fn lenses_from_focal_lengths() {
        let all = [
            cam("0", Facing::Back, 5.4),
            cam("1", Facing::Front, 2.2),
            cam("2", Facing::Back, 2.2),
            cam("3", Facing::Back, 7.0),
        ];
        assert_eq!(lens(&all, &all[0]), Lens::Main);
        assert_eq!(lens(&all, &all[1]), Lens::Main);
        assert_eq!(lens(&all, &all[2]), Lens::UltraWide);
        assert_eq!(lens(&all, &all[3]), Lens::Main);
        let tele = cam("4", Facing::Back, 16.0);
        assert_eq!(lens(&all, &tele), Lens::Tele);
    }

    #[test]
    fn offered_sizes_and_rates() {
        let c = cam("0", Facing::Back, 5.4);
        assert_eq!(c.video_sizes(), vec![(3840, 2160), (1920, 1080), (1440, 1080), (1280, 720), (640, 480)]);
        assert_eq!(c.frame_rates(), vec![15, 24, 30, 60]);
        assert_eq!(c.fps_range_for(30), Some((30, 30)));
        assert_eq!(c.fps_range_for(25), None);
    }

    #[test]
    fn pick_falls_back_to_back_camera() {
        let all = [cam("1", Facing::Front, 2.2), cam("0", Facing::Back, 5.4)];
        assert_eq!(pick(&all, "1").unwrap().id, "1");
        assert_eq!(pick(&all, "").unwrap().id, "0");
        assert_eq!(pick(&all, "9").unwrap().id, "0");
        assert!(pick(&[], "0").is_none());
    }

    #[test]
    fn text_round_trip() {
        let all = vec![cam("0", Facing::Back, 5.4), cam("1", Facing::Front, 2.2)];
        assert_eq!(parse_text(&to_text(&all)), all);
        assert!(parse_text("garbage\n\tback\n").is_empty());
    }

    #[test]
    fn upright_rotation() {
        let back = CameraInfo { orientation: 90, ..cam("0", Facing::Back, 5.4) };
        let front = CameraInfo { facing: Facing::Front, orientation: 270, ..back.clone() };
        assert_eq!(upright_quarters(&back, 0), 1); // tenu droit : quart de tour
        assert_eq!(upright_quarters(&back, 270), 0); // paysage, bord droit en haut
        assert_eq!(upright_quarters(&back, 88), 2);
        assert_eq!(upright_quarters(&back, 359), 1);
        assert_eq!(upright_quarters(&front, 0), 3);
        assert_eq!(upright_quarters(&front, 90), 2);
        assert_eq!(upright_quarters(&front, 270), 0);
    }

    #[test]
    fn duplicates_are_hidden() {
        let all = vec![
            cam("0", Facing::Back, 5.4),
            cam("1", Facing::Front, 3.3),
            cam("2", Facing::Back, 2.2),
            cam("3", Facing::Front, 3.3),
        ];
        let ids: Vec<String> = distinct(all).into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["0", "1", "2"]);
    }
}
