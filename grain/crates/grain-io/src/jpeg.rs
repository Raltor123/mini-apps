//! Analyse minimale d'un flux JPEG : dimensions, sous-échantillonnage, tables de
//! quantification et estimation du facteur de qualité.
//!
//! Pourquoi : une photo reçue par une messagerie a été recompressée, parfois deux fois.
//! Les tables de quantification disent exactement quelle précision a été jetée dans
//! chaque coefficient DCT, et donc l'amplitude maximale des artefacts de blocs. Le
//! débruiteur s'en sert pour dimensionner son filtre, au lieu de deviner.
//!
//! Le parseur ne décode pas les pixels. Il parcourt les segments, saute les données
//! entropiques, et reste utilisable sur un fichier tronqué tant que l'en-tête est là.

use grain_core::quant::{STD_CHROMA, STD_LUMA, scaled_table};

use crate::error::{Error, Result};

/// Ordre zigzag : `ZIGZAG[i]` est la position, en ordre naturel (ligne par ligne), du
/// i-ème coefficient d'une table de quantification.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

/// Facteur de qualité estimé à partir d'une table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QualityEstimate {
    /// Facteur de qualité IJG le plus proche (1..=100).
    pub quality: u8,
    /// Vrai si la table est *exactement* celle que produirait libjpeg à ce facteur.
    pub exact: bool,
    /// Écart moyen absolu, par coefficient, avec la table de ce facteur.
    pub mean_abs_error: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    pub id: u8,
    /// Facteurs d'échantillonnage horizontal et vertical.
    pub h: u8,
    pub v: u8,
    /// Numéro de la table de quantification utilisée.
    pub table: u8,
}

#[derive(Clone, Debug)]
pub struct JpegInfo {
    pub width: u32,
    pub height: u32,
    pub progressive: bool,
    pub components: Vec<Component>,
    /// Tables de quantification par numéro (0..4), en ordre naturel.
    pub tables: [Option<[u16; 64]>; 4],
}

impl JpegInfo {
    /// Table de luminance (celle du premier composant), en ordre naturel.
    pub fn luma_table(&self) -> Option<&[u16; 64]> {
        let c = self.components.first()?;
        self.tables.get(usize::from(c.table))?.as_ref()
    }

    /// Table de chrominance (celle du deuxième composant), en ordre naturel.
    pub fn chroma_table(&self) -> Option<&[u16; 64]> {
        let c = self.components.get(1)?;
        self.tables.get(usize::from(c.table))?.as_ref()
    }

    /// « 4:2:0 », « 4:4:4 », « gris »… ou « autre ».
    pub fn subsampling(&self) -> &'static str {
        match self.components.as_slice() {
            [_] => "gris",
            [y, a, b] if a.h == 1 && a.v == 1 && b.h == 1 && b.v == 1 => match (y.h, y.v) {
                (1, 1) => "4:4:4",
                (2, 1) => "4:2:2",
                (1, 2) => "4:4:0",
                (2, 2) => "4:2:0",
                (4, 1) => "4:1:1",
                _ => "autre",
            },
            _ => "autre",
        }
    }

    pub fn luma_quality(&self) -> Option<QualityEstimate> {
        self.luma_table().map(|t| estimate_quality(t, &STD_LUMA))
    }

    pub fn chroma_quality(&self) -> Option<QualityEstimate> {
        self.chroma_table().map(|t| estimate_quality(t, &STD_CHROMA))
    }
}

/// Cherche le facteur de qualité IJG dont la table ressemble le plus à `table`.
pub fn estimate_quality(table: &[u16; 64], base: &[u16; 64]) -> QualityEstimate {
    let mut best = (u32::MAX, 1u32);
    for q in 1..=100u32 {
        let t = scaled_table(base, q);
        let err: u32 = t.iter().zip(table).map(|(&a, &b)| u32::from(a.abs_diff(b))).sum();
        if err < best.0 {
            best = (err, q);
        }
    }
    QualityEstimate {
        quality: best.1 as u8,
        exact: best.0 == 0,
        mean_abs_error: best.0 as f32 / 64.0,
    }
}

fn be16(b: &[u8], i: usize) -> Option<usize> {
    Some(usize::from(*b.get(i)?) << 8 | usize::from(*b.get(i + 1)?))
}

/// Analyse l'en-tête d'un JPEG. Échoue si ce n'en est pas un ou s'il n'a pas de SOF.
pub fn parse(data: &[u8]) -> Result<JpegInfo> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(Error::Jpeg("signature SOI absente".into()));
    }
    let mut info = JpegInfo {
        width: 0,
        height: 0,
        progressive: false,
        components: Vec::new(),
        tables: [None; 4],
    };
    let mut have_sof = false;
    let mut i = 2;
    while i + 1 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        match marker {
            0xFF => {
                i += 1; // octets de bourrage
                continue;
            }
            0x00 | 0x01 | 0xD0..=0xD7 | 0xD8 => {
                i += 2;
                continue;
            }
            0xD9 => break,
            _ => {}
        }
        let Some(len) = be16(data, i + 2) else { break };
        if len < 2 || i + 2 + len > data.len() {
            if have_sof {
                break; // fichier tronqué mais en-tête exploitable
            }
            return Err(Error::Jpeg("segment tronqué".into()));
        }
        let seg = &data[i + 4..i + 2 + len];
        match marker {
            0xDB => parse_dqt(seg, &mut info)?,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                if seg.len() < 6 {
                    return Err(Error::Jpeg("SOF trop court".into()));
                }
                info.progressive = matches!(marker, 0xC2 | 0xC6 | 0xCA | 0xCE);
                info.height = be16(seg, 1).unwrap_or(0) as u32;
                info.width = be16(seg, 3).unwrap_or(0) as u32;
                let n = usize::from(seg[5]);
                if seg.len() < 6 + 3 * n || n == 0 || n > 4 {
                    return Err(Error::Jpeg("composants invalides".into()));
                }
                info.components = (0..n)
                    .map(|k| {
                        let c = &seg[6 + 3 * k..9 + 3 * k];
                        Component {
                            id: c[0],
                            h: c[1] >> 4,
                            v: c[1] & 15,
                            table: c[2] & 3,
                        }
                    })
                    .collect();
                have_sof = true;
            }
            _ => {}
        }
        i += 2 + len;
        if marker == 0xDA {
            // Données entropiques : jusqu'au prochain marqueur qui n'est ni 00 ni RSTn.
            while i + 1 < data.len()
                && !(data[i] == 0xFF && data[i + 1] != 0x00 && !(0xD0..=0xD7).contains(&data[i + 1]))
            {
                i += 1;
            }
        }
    }
    if !have_sof {
        return Err(Error::Jpeg("aucun segment SOF".into()));
    }
    Ok(info)
}

fn parse_dqt(mut seg: &[u8], info: &mut JpegInfo) -> Result<()> {
    while !seg.is_empty() {
        let (precision, id) = (seg[0] >> 4, usize::from(seg[0] & 15));
        let size = if precision == 0 { 64 } else { 128 };
        if seg.len() < 1 + size || id > 3 || precision > 1 {
            return Err(Error::Jpeg("table de quantification invalide".into()));
        }
        let mut table = [0u16; 64];
        for k in 0..64 {
            let v = if precision == 0 {
                u16::from(seg[1 + k])
            } else {
                (u16::from(seg[1 + 2 * k]) << 8) | u16::from(seg[2 + 2 * k])
            };
            table[ZIGZAG[k]] = v;
        }
        info.tables[id] = Some(table);
        seg = &seg[1 + size..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    fn encode(quality: u8, w: u32, h: u32) -> Vec<u8> {
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgb.extend_from_slice(&[(x * 3) as u8, (y * 5) as u8, (x + y) as u8]);
            }
        }
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    #[test]
    fn zigzag_is_a_permutation() {
        let mut seen = [false; 64];
        for &z in &ZIGZAG {
            assert!(!seen[z]);
            seen[z] = true;
        }
    }

    #[test]
    fn reads_dimensions_and_components() {
        let info = parse(&encode(75, 40, 24)).unwrap();
        assert_eq!((info.width, info.height), (40, 24));
        assert_eq!(info.components.len(), 3);
        assert!(!info.progressive);
    }

    #[test]
    fn recovers_the_ijg_quality_factor() {
        for q in [10u8, 30, 50, 75, 90, 95] {
            let info = parse(&encode(q, 32, 32)).unwrap();
            let est = info.luma_quality().unwrap();
            assert_eq!(est.quality, q, "luma, facteur demandé {q} → {est:?}");
            assert!(est.exact, "facteur {q} : la table devrait être exacte ({est:?})");
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"not a jpeg").is_err());
        assert!(parse(&[0xFF, 0xD8, 0xFF, 0xD9]).is_err());
    }

    #[test]
    fn tolerates_truncation_after_the_header() {
        let data = encode(75, 64, 64);
        let cut = &data[..data.len() / 2];
        let info = parse(cut).unwrap();
        assert_eq!(info.width, 64);
    }

    #[test]
    fn non_ijg_tables_are_flagged_inexact() {
        let mut t = scaled_table(&STD_LUMA, 75);
        t[5] += 3;
        t[17] += 1;
        let est = estimate_quality(&t, &STD_LUMA);
        assert_eq!(est.quality, 75);
        assert!(!est.exact);
        assert!(est.mean_abs_error > 0.0);
    }

    #[test]
    fn subsampling_labels() {
        let comp = |h, v| Component { id: 1, h, v, table: 0 };
        let mut info = JpegInfo {
            width: 8,
            height: 8,
            progressive: false,
            components: vec![],
            tables: [None; 4],
        };
        info.components = vec![comp(2, 2), comp(1, 1), comp(1, 1)];
        assert_eq!(info.subsampling(), "4:2:0");
        info.components = vec![comp(1, 1), comp(1, 1), comp(1, 1)];
        assert_eq!(info.subsampling(), "4:4:4");
        info.components = vec![comp(1, 1)];
        assert_eq!(info.subsampling(), "gris");
    }
}
