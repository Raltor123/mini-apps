//! Photos des notes : décodées dans un fil à part et gardées en texture,
//! en vignette (petite) ou en grand (vue d'une photo).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

pub const THUMB_SIDE: u32 = 320;
pub const FULL_SIDE: u32 = 2048;

enum State {
    Loading,
    Ready(TextureHandle),
    Failed,
}

pub struct PhotoCache {
    dir: PathBuf,
    entries: HashMap<(String, u32), State>,
    tx: Sender<((String, u32), Option<ColorImage>)>,
    rx: Receiver<((String, u32), Option<ColorImage>)>,
}

impl PhotoCache {
    pub fn new(dir: PathBuf) -> Self {
        let (tx, rx) = channel();
        PhotoCache { dir, entries: HashMap::new(), tx, rx }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Texture de la photo `name` réduite à `side` pixels au plus ; `None`
    /// tant qu'elle se charge (ou si elle est illisible).
    pub fn get(&mut self, ctx: &egui::Context, name: &str, side: u32) -> Option<&TextureHandle> {
        while let Ok((key, image)) = self.rx.try_recv() {
            let state = match image {
                Some(img) => {
                    State::Ready(ctx.load_texture(format!("photo-{}-{}", key.0, key.1), img, TextureOptions::LINEAR))
                }
                None => State::Failed,
            };
            self.entries.insert(key, state);
        }
        let key = (name.to_owned(), side);
        if !self.entries.contains_key(&key) {
            self.entries.insert(key.clone(), State::Loading);
            let (tx, ctx, path) = (self.tx.clone(), ctx.clone(), self.dir.join(name));
            std::thread::spawn(move || {
                let image = decode(&path, side);
                if let Err(e) = &image {
                    log::warn!("{}: {e}", path.display());
                }
                let _ = tx.send((key, image.ok()));
                ctx.request_repaint();
            });
        }
        match self.entries.get(&(name.to_owned(), side)) {
            Some(State::Ready(t)) => Some(t),
            _ => None,
        }
    }

    pub fn is_failed(&self, name: &str, side: u32) -> bool {
        matches!(self.entries.get(&(name.to_owned(), side)), Some(State::Failed))
    }

    /// Oublie les textures d'une photo (supprimée).
    pub fn forget(&mut self, name: &str) {
        self.entries.retain(|(n, _), _| n != name);
    }
}

fn decode(path: &Path, side: u32) -> Result<ColorImage, String> {
    let img = image::open(path).map_err(|e| e.to_string())?;
    let img = if img.width().max(img.height()) > side { img.thumbnail(side, side) } else { img };
    let rgba = img.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}
