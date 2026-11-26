//! Cap de l'appareil : calcul depuis le capteur « vecteur de rotation »
//! d'Android, lissage, et interface commune aux sources de cap (capteur
//! réel, simulation de l'aperçu).

/// Cap de l'appareil : direction vers laquelle pointe le haut du téléphone
/// (ou l'appareil photo s'il est tenu droit), en degrés depuis le nord
/// magnétique, dans le sens horaire.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heading {
    pub deg: f32,
    /// Précision estimée par Android, en degrés, si elle est connue.
    pub accuracy_deg: Option<f32>,
}

/// Une source de cap. `heading` est appelée à chaque image tant que l'écran
/// est affiché : une source peut s'en servir pour couper le capteur quand
/// plus personne ne la consulte.
pub trait HeadingSource: Send + Sync {
    /// Dernier cap connu ; `None` si le capteur n'a encore rien donné.
    fn heading(&self) -> Option<Heading>;
    /// `Some(false)` si l'appareil n'a pas de capteur utilisable, `None` si
    /// on ne le sait pas encore.
    fn available(&self) -> Option<bool>;
}

/// Cap déduit d'un vecteur de rotation (quaternion `x, y, z` et `w`
/// facultatif, comme les donne Android), ou `None` si l'appareil est dans
/// une position où le cap n'a pas de sens.
///
/// On prend la projection horizontale de la somme de l'axe « haut de
/// l'écran » et de l'axe « dos de l'appareil » : à plat, c'est la direction
/// du haut de l'écran ; tenu droit, celle de l'appareil photo ; entre les
/// deux, une transition continue (là où `getOrientation` d'Android devient
/// instable).
pub fn heading_from_rotation_vector(x: f32, y: f32, z: f32, w: Option<f32>) -> Option<f32> {
    let w = w.unwrap_or_else(|| (1.0 - x * x - y * y - z * z).max(0.0).sqrt());
    // Coefficients de la matrice de rotation (appareil → monde, monde :
    // x = est, y = nord, z = haut), comme `SensorManager.getRotationMatrixFromVector`.
    let r1 = 2.0 * (x * y - z * w);
    let r2 = 2.0 * (x * z + y * w);
    let r4 = 1.0 - 2.0 * (x * x + z * z);
    let r5 = 2.0 * (y * z - x * w);
    // Axe Y de l'appareil (haut de l'écran) = (r1, r4, r7) ;
    // axe -Z (dos de l'appareil)           = (-r2, -r5, -r8).
    let east = r1 - r2;
    let north = r4 - r5;
    if east.hypot(north) < 1e-3 {
        return None;
    }
    Some(carto_core::geom::normalize_deg(east.atan2(north).to_degrees()))
}

/// Lissage exponentiel d'un angle (via son vecteur unitaire, pour ne pas
/// sauter au passage de 359° à 0°).
#[derive(Clone, Debug, Default)]
pub struct AngleFilter {
    state: Option<(f32, f32)>,
}

impl AngleFilter {
    /// `alpha` dans `]0, 1]` : part de la nouvelle mesure.
    pub fn update(&mut self, deg: f32, alpha: f32) -> f32 {
        let (s, c) = deg.to_radians().sin_cos();
        let (ns, nc) = match self.state {
            None => (s, c),
            Some((ps, pc)) => (ps + (s - ps) * alpha, pc + (c - pc) * alpha),
        };
        self.state = Some((ns, nc));
        carto_core::geom::normalize_deg(ns.atan2(nc).to_degrees())
    }

    pub fn reset(&mut self) {
        self.state = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        carto_core::geom::delta_deg(a, b).abs() < 0.01
    }

    /// Quaternion d'une rotation d'angle `deg` autour de l'axe unitaire `axis`.
    fn quat(axis: [f32; 3], deg: f32) -> (f32, f32, f32, f32) {
        let (s, c) = (deg.to_radians() / 2.0).sin_cos();
        (axis[0] * s, axis[1] * s, axis[2] * s, c)
    }

    #[test]
    fn flat_phone_pointing_north() {
        assert!(close(heading_from_rotation_vector(0.0, 0.0, 0.0, Some(1.0)).unwrap(), 0.0));
        // `w` absent : recalculé.
        assert!(close(heading_from_rotation_vector(0.0, 0.0, 0.0, None).unwrap(), 0.0));
    }

    #[test]
    fn flat_phone_turned() {
        // Rotation positive autour de la verticale = sens antihoraire vu de
        // dessus : le haut du téléphone part vers l'ouest.
        for deg in [10.0, 90.0, 135.0, 200.0, 300.0] {
            let (x, y, z, w) = quat([0.0, 0.0, 1.0], deg);
            let h = heading_from_rotation_vector(x, y, z, Some(w)).unwrap();
            assert!(close(h, 360.0 - deg), "{deg} → {h}");
        }
    }

    #[test]
    fn upright_and_tilted_phone_uses_camera_direction() {
        // Redressé de 90° (haut vers le ciel) : le dos regarde le nord.
        let (x, y, z, w) = quat([1.0, 0.0, 0.0], 90.0);
        assert!(close(heading_from_rotation_vector(x, y, z, Some(w)).unwrap(), 0.0));
        // Incliné de 45° : toujours le nord, sans saut.
        let (x, y, z, w) = quat([1.0, 0.0, 0.0], 45.0);
        assert!(close(heading_from_rotation_vector(x, y, z, Some(w)).unwrap(), 0.0));
    }

    #[test]
    fn filter_wraps_around_north() {
        let mut f = AngleFilter::default();
        assert!(close(f.update(350.0, 0.5), 350.0));
        let h = f.update(10.0, 0.5);
        assert!(close(h, 0.0), "{h}");
        f.reset();
        assert!(close(f.update(90.0, 0.1), 90.0));
    }
}
