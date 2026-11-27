//! Tables de quantification JPEG de référence (annexe K) et leur mise à l'échelle IJG.
//!
//! Partagé par l'analyse de fichiers (`grain-io`) et par le débruiteur, qui peut avoir à
//! supposer une qualité quand l'image n'est plus un JPEG (un PNG tiré d'un JPEG, par exemple).

/// Table de luminance de référence, en ordre naturel (ligne par ligne).
pub const STD_LUMA: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51,
    87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// Table de chrominance de référence, en ordre naturel.
pub const STD_CHROMA: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99,
];

/// Table que libjpeg produit pour le facteur de qualité `quality` (1..=100) à partir de `base`.
pub fn scaled_table(base: &[u16; 64], quality: u32) -> [u16; 64] {
    let q = quality.clamp(1, 100);
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    std::array::from_fn(|i| ((u32::from(base[i]) * scale + 50) / 100).clamp(1, 255) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_50_is_the_reference_table() {
        assert_eq!(scaled_table(&STD_LUMA, 50), STD_LUMA);
    }

    #[test]
    fn quality_75_matches_known_values() {
        let t = scaled_table(&STD_LUMA, 75);
        assert_eq!(&t[..4], &[8, 6, 5, 8]);
        assert!(scaled_table(&STD_LUMA, 100).iter().all(|&v| v == 1));
    }
}
