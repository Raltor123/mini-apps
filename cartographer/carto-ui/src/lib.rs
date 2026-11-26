//! Interface commune au bureau et au téléphone : la vue du plan (egui) et la
//! langue de l'interface.

pub mod background;
pub mod i18n;
pub mod passage;
pub mod plan_view;

pub use background::{LayerStatus, MapLayer};
pub use plan_view::{Highlight, Item, PlanView, PlanViewResponse, View};
