//! Cœur de Cartographer : le plan d'un lieu (bâtiment, souterrain) sous forme
//! de graphe annoté, indépendant de toute interface.
//!
//! Pas de GPS ni de coordonnées géographiques : les positions sont exprimées
//! en « unités de plan » (typiquement des pixels de l'image de la carte),
//! avec `y` vers le bas comme dans une image.

pub mod field;
pub mod geom;
pub mod plan;
pub mod search;
pub mod text_search;
pub mod transfer;

pub use plan::{Area, Background, Edge, EdgeKind, Node, NodeId, Note, NoteId, Plan};

/// Identifiant de l'application Android.
pub const ANDROID_PACKAGE: &str = "org.miniapps.cartographer";

/// Sous-dossier des fichiers de l'application (côté téléphone) où l'appli
/// cherche les plans. Sur le téléphone, le chemin complet est
/// `/sdcard/Android/data/<ANDROID_PACKAGE>/files/plans`.
pub const PLANS_SUBDIR: &str = "plans";

/// Dossier des plans sur le téléphone, tel que vu par `adb`.
pub fn phone_plans_dir() -> String {
    format!("/sdcard/Android/data/{ANDROID_PACKAGE}/files/{PLANS_SUBDIR}")
}
