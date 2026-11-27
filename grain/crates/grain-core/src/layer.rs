//! Calques.

use crate::blend::BlendMode;
use crate::geometry::Rect;
use crate::raster::Raster;

pub type LayerId = u64;

/// Propriétés d'un calque, hors pixels : c'est ce que modifient les commandes de réglage.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerProps {
    pub name: String,
    /// Position du coin supérieur gauche, en coordonnées du monde (le canevas y est un rectangle).
    pub offset: (i32, i32),
    pub opacity: f32,
    pub blend: BlendMode,
    pub visible: bool,
    pub locked: bool,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: LayerId,
    pub props: LayerProps,
    pub raster: Raster,
}

impl Layer {
    pub fn new(id: LayerId, name: &str, raster: Raster, offset: (i32, i32)) -> Self {
        Self {
            id,
            props: LayerProps {
                name: name.to_owned(),
                offset,
                opacity: 1.0,
                blend: BlendMode::Normal,
                visible: true,
                locked: false,
            },
            raster,
        }
    }

    /// Rectangle occupé par les pixels, en coordonnées du monde.
    pub fn bounds(&self) -> Rect {
        Rect::new(
            self.props.offset.0,
            self.props.offset.1,
            self.raster.width(),
            self.raster.height(),
        )
    }
}
