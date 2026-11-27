//! Boîtes de dialogue de fichiers du système, par le portail xdg (fonctionne sous Sway).
//! Ces appels bloquent le temps du choix ; ils ne sont pas testés ici (pas de portail en test).
//!
//! La fenêtre de Grain est passée comme *parente* : le portail ouvre alors le sélecteur comme
//! dialogue rattaché à la fenêtre, et Sway le fait flotter au lieu de le placer en mosaïque.

use std::path::PathBuf;

use grain_core::tr;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle, WindowHandle,
};

const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp", "tif", "tiff", "ora"];

/// Identifiant de la fenêtre principale, gardé d'une image à l'autre.
#[derive(Clone, Copy)]
pub struct Parent {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

impl Parent {
    pub fn from_frame(frame: &eframe::Frame) -> Option<Self> {
        Some(Self { window: frame.window_handle().ok()?.as_raw(), display: frame.display_handle().ok()?.as_raw() })
    }
}

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY : la fenêtre vit autant que l'application ; le dialogue est bloquant et se
        // ferme avant que `update` ne rende la main.
        Ok(unsafe { WindowHandle::borrow_raw(self.window) })
    }
}

impl HasDisplayHandle for Parent {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(unsafe { DisplayHandle::borrow_raw(self.display) })
    }
}

fn dialog(parent: Option<&Parent>, title: &str) -> rfd::FileDialog {
    let d = rfd::FileDialog::new().set_title(title);
    match parent {
        Some(p) => d.set_parent(p),
        None => d,
    }
}

pub fn pick_open(parent: Option<&Parent>) -> Option<PathBuf> {
    dialog(parent, tr!("Open an image", "Ouvrir une image"))
        .add_filter(tr!("Images and Grain projects", "Images et projets Grain"), IMAGES)
        .pick_file()
}

pub fn pick_save_project(parent: Option<&Parent>, name: &str) -> Option<PathBuf> {
    dialog(parent, tr!("Save the project", "Enregistrer le projet"))
        .set_file_name(format!("{name}.ora"))
        .add_filter(tr!("OpenRaster (layers)", "OpenRaster (calques)"), &["ora"])
        .save_file()
}

pub fn pick_export(parent: Option<&Parent>, name: &str) -> Option<PathBuf> {
    dialog(parent, tr!("Export the flattened image", "Exporter l'image aplatie"))
        .set_file_name(format!("{name}.png"))
        .add_filter("PNG", &["png"])
        .add_filter("JPEG", &["jpg", "jpeg"])
        .add_filter(tr!("WebP (lossless)", "WebP (sans perte)"), &["webp"])
        .add_filter("TIFF", &["tif", "tiff"])
        .save_file()
}
