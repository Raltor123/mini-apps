//! Modes de fusion. Les formules sont celles de la spécification W3C « Compositing and
//! Blending », appliquées sur des valeurs sRGB (comportement habituel des éditeurs).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
}

impl BlendMode {
    pub const ALL: [BlendMode; 10] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
    ];

    /// Mélange d'un canal : `cb` est le dessous, `cs` le dessus, tous deux dans [0, 1].
    pub fn channel(self, cb: f32, cs: f32) -> f32 {
        match self {
            BlendMode::Normal => cs,
            BlendMode::Multiply => cb * cs,
            BlendMode::Screen => cb + cs - cb * cs,
            BlendMode::Overlay => BlendMode::HardLight.channel(cs, cb),
            BlendMode::Darken => cb.min(cs),
            BlendMode::Lighten => cb.max(cs),
            BlendMode::HardLight => {
                if cs <= 0.5 {
                    cb * 2.0 * cs
                } else {
                    let s = 2.0 * cs - 1.0;
                    cb + s - cb * s
                }
            }
            BlendMode::SoftLight => {
                if cs <= 0.5 {
                    cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
                } else {
                    let d = if cb <= 0.25 { ((16.0 * cb - 12.0) * cb + 4.0) * cb } else { cb.sqrt() };
                    cb + (2.0 * cs - 1.0) * (d - cb)
                }
            }
            BlendMode::Difference => (cb - cs).abs(),
            BlendMode::Exclusion => cb + cs - 2.0 * cb * cs,
        }
    }

    /// Libellé affiché dans l'interface.
    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => crate::tr!("Multiply", "Produit"),
            BlendMode::Screen => crate::tr!("Screen", "Écran"),
            BlendMode::Overlay => crate::tr!("Overlay", "Incrustation"),
            BlendMode::Darken => crate::tr!("Darken", "Obscurcir"),
            BlendMode::Lighten => crate::tr!("Lighten", "Éclaircir"),
            BlendMode::HardLight => crate::tr!("Hard light", "Lumière crue"),
            BlendMode::SoftLight => crate::tr!("Soft light", "Lumière douce"),
            BlendMode::Difference => crate::tr!("Difference", "Différence"),
            BlendMode::Exclusion => "Exclusion",
        }
    }

    /// Nom utilisé par OpenRaster (`composite-op`).
    pub fn ora_name(self) -> &'static str {
        match self {
            BlendMode::Normal => "svg:src-over",
            BlendMode::Multiply => "svg:multiply",
            BlendMode::Screen => "svg:screen",
            BlendMode::Overlay => "svg:overlay",
            BlendMode::Darken => "svg:darken",
            BlendMode::Lighten => "svg:lighten",
            BlendMode::HardLight => "svg:hard-light",
            BlendMode::SoftLight => "svg:soft-light",
            BlendMode::Difference => "svg:difference",
            BlendMode::Exclusion => "svg:exclusion",
        }
    }

    pub fn from_ora(name: &str) -> Option<BlendMode> {
        BlendMode::ALL.into_iter().find(|m| m.ora_name() == name)
    }
}

/// Composite `src` sur `dst`, tous deux en RGBA flottant avec alpha non prémultiplié.
#[inline]
pub fn composite_over(dst: &mut [f32; 4], src: [f32; 4], mode: BlendMode) {
    let (ab, a_s) = (dst[3], src[3]);
    if a_s >= 1.0 && mode == BlendMode::Normal {
        *dst = src;
        return;
    }
    let ar = a_s + ab * (1.0 - a_s);
    if ar <= 0.0 {
        *dst = [0.0; 4];
        return;
    }
    for c in 0..3 {
        let cb = dst[c];
        let cs = src[c];
        let mixed = (1.0 - ab) * cs + ab * mode.channel(cb, cs);
        dst[c] = ((1.0 - a_s) * ab * cb + a_s * mixed) / ar;
    }
    dst[3] = ar;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiply_by_white_and_screen_by_black_are_identity() {
        for v in [0.0, 0.2, 0.5, 0.9, 1.0] {
            assert!((BlendMode::Multiply.channel(v, 1.0) - v).abs() < 1e-6);
            assert!((BlendMode::Screen.channel(v, 0.0) - v).abs() < 1e-6);
            assert!((BlendMode::Overlay.channel(v, 0.5) - v).abs() < 1e-6);
        }
    }

    #[test]
    fn ora_names_round_trip() {
        for m in BlendMode::ALL {
            assert_eq!(BlendMode::from_ora(m.ora_name()), Some(m));
        }
        assert_eq!(BlendMode::from_ora("svg:inconnu"), None);
    }

    #[test]
    fn normal_over_transparent_backdrop_keeps_the_source() {
        let mut dst = [0.0; 4];
        composite_over(&mut dst, [0.2, 0.4, 0.6, 0.5], BlendMode::Multiply);
        assert!((dst[0] - 0.2).abs() < 1e-6 && (dst[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn half_alpha_normal_mixes_colors() {
        let mut dst = [1.0, 1.0, 1.0, 1.0];
        composite_over(&mut dst, [0.0, 0.0, 0.0, 0.5], BlendMode::Normal);
        assert!((dst[0] - 0.5).abs() < 1e-6 && (dst[3] - 1.0).abs() < 1e-6);
    }
}
