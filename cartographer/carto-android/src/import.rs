//! Ouvrir une carte directement sur le téléphone, sans l'ordinateur : l'image
//! choisie (PNG, même de plusieurs gigaoctets) est découpée en tuiles dans le
//! dossier des plans, en tâche de fond, puis un plan vide est créé avec
//! cette carte en fond.
//!
//! Le découpage lit l'image en flux et borne sa mémoire selon celle du
//! téléphone (voir [`memory_budget`]) : il tient sur un appareil modeste.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use carto_core::{Background, Plan};
use carto_tiles::tiles_path_for;
use carto_tiles::writer::{self, Options};

/// Extension des fichiers de tuiles en cours d'écriture.
const PART_SUFFIX: &str = ".cartotiles.part";

/// Découpage en cours.
pub struct Import {
    /// Nom de l'image choisie.
    pub name: String,
    /// Taille du fichier image, en octets (0 si inconnue).
    pub bytes: u64,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<PathBuf, String>>,
    started: Instant,
}

impl Import {
    /// Lance le découpage de `file` (l'image `name`) dans `dir`. `done` est
    /// appelé depuis le fil de travail à la fin (pour réveiller l'interface).
    pub fn start(file: File, name: &str, bytes: u64, dir: &Path, done: impl Fn() + Send + 'static) -> Import {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let failed = tx.clone();
        let (p, c, dir, image) = (progress.clone(), cancel.clone(), dir.to_owned(), name.to_owned());
        let spawned = std::thread::Builder::new().name("import".into()).spawn(move || {
            let result = run(file, &image, &dir, &|f| p.store(f.to_bits(), Ordering::Relaxed), &c);
            let _ = tx.send(result);
            done();
        });
        if let Err(e) = spawned {
            let _ = failed.send(Err(e.to_string()));
        }
        Import { name: name.to_owned(), bytes, progress, cancel, rx, started: Instant::now() }
    }

    /// Part faite, de 0 à 1.
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }

    /// Temps restant estimé, une fois assez avancé pour le dire.
    pub fn remaining(&self) -> Option<Duration> {
        let p = self.progress();
        let elapsed = self.started.elapsed();
        (p >= 0.02 && elapsed >= Duration::from_secs(3)).then(|| elapsed.mul_f32((1.0 - p) / p))
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Résultat, une fois fini : le plan créé.
    pub fn poll(&self) -> Option<Result<PathBuf, String>> {
        self.rx.try_recv().ok()
    }
}

fn run(file: File, image: &str, dir: &Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (stem, image_file) = free_names(dir, image);
    let tiles = tiles_path_for(&dir.join(&image_file));
    let memory = memory_budget();
    let options = Options {
        memory: Some(memory),
        // JPEG... : décodés en entier (environ 3 octets par pixel).
        max_decoded_pixels: Some(memory as u64 / 3),
        // Un cœur reste libre pour l'interface.
        threads: Some(std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(1).clamp(1, 6)),
        ..Options::default()
    };
    let t0 = Instant::now();
    let summary = writer::build_from_file(file, image, &tiles, &options, progress, cancel).map_err(friendly)?;
    log::info!(
        "{image}: {}×{} px, tuiles de {} px, {} Mo, {:.1} s",
        summary.width,
        summary.height,
        summary.tile_size,
        summary.bytes >> 20,
        t0.elapsed().as_secs_f32()
    );

    let mut plan = Plan::new(stem.clone());
    plan.background =
        Some(Background { file: image_file, size: [summary.width, summary.height], offset: [0.0, 0.0], scale: 1.0 });
    let path = dir.join(format!("{stem}.{}", carto_core::plan::EXTENSION));
    if let Err(e) = plan.save(&path) {
        let _ = fs::remove_file(&tiles);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(path)
}

/// Message d'erreur plus parlant pour les cas courants.
fn friendly(e: String) -> String {
    if e.contains("os error 28") {
        "Plus assez de place sur le téléphone / not enough storage left".into()
    } else {
        e
    }
}

/// Noms libres dans `dir` pour une image : (nom du plan, nom de l'image).
/// `Carte.png` donne `Carte` et `Carte.png`, puis `Carte 2` et `Carte 2.png`...
pub fn free_names(dir: &Path, image: &str) -> (String, String) {
    // Pas de séparateur de dossier ni de caractère gênant dans un nom de fichier.
    let clean: String =
        image.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.');
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() && e.len() <= 5 => (s.to_owned(), format!(".{e}")),
        _ if clean.is_empty() => ("Carte".to_owned(), String::new()),
        _ => (clean.to_owned(), String::new()),
    };
    for i in 1.. {
        let s = if i == 1 { stem.clone() } else { format!("{stem} {i}") };
        let image_file = format!("{s}{ext}");
        let taken = dir.join(format!("{s}.{}", carto_core::plan::EXTENSION)).exists()
            || tiles_path_for(&dir.join(&image_file)).exists()
            || dir.join(format!("{image_file}{PART_SUFFIX}")).exists();
        if !taken {
            return (s, image_file);
        }
    }
    unreachable!()
}

/// Mémoire accordée au découpage : 1/32 de celle du téléphone, entre 48 et
/// 192 Mo (64 Mo sur un téléphone de 2 Go).
pub fn memory_budget() -> usize {
    let total = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with("MemTotal:"))?;
            line.split_whitespace().nth(1)?.parse::<usize>().ok()
        })
        .map_or(2 << 30, |kb| kb * 1024);
    (total / 32).clamp(48 << 20, 192 << 20)
}

/// Supprime les tuiles entamées par un découpage interrompu (appli fermée).
pub fn remove_leftovers(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        if path.to_str().is_some_and(|p| p.ends_with(PART_SUFFIX)) {
            log::info!("suppression de {}", path.display());
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_free_and_clean() {
        let dir = std::env::temp_dir().join(format!("carto-import-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_names(&dir, "Carte géante.png"), ("Carte géante".into(), "Carte géante.png".into()));
        fs::write(dir.join("Carte géante.cartograph"), "").unwrap();
        assert_eq!(free_names(&dir, "Carte géante.png"), ("Carte géante 2".into(), "Carte géante 2.png".into()));
        fs::write(dir.join("Carte géante 2.png.cartotiles.part"), "").unwrap();
        assert_eq!(free_names(&dir, "Carte géante.png").0, "Carte géante 3");
        assert_eq!(free_names(&dir, "a/b:c.PNG"), ("a_b_c".into(), "a_b_c.PNG".into()));
        assert_eq!(free_names(&dir, ".png"), ("png".into(), "png".into()));
        assert_eq!(free_names(&dir, ""), ("Carte".into(), "Carte".into()));
        remove_leftovers(&dir);
        assert!(!dir.join("Carte géante 2.png.cartotiles.part").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn imports_a_png_into_a_new_plan() {
        let dir = std::env::temp_dir().join(format!("carto-import-run-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.png");
        image::save_buffer(&src, &vec![128u8; 900 * 700 * 3], 900, 700, image::ColorType::Rgb8).unwrap();
        let path = run(File::open(&src).unwrap(), "Plan du bas.png", &dir, &|_| {}, &AtomicBool::new(false)).unwrap();
        assert_eq!(path, dir.join("Plan du bas.cartograph"));
        let plan = Plan::load(&path).unwrap();
        let bg = plan.background.unwrap();
        assert_eq!((bg.file.as_str(), bg.size), ("Plan du bas.png", [900, 700]));
        // La carte se retrouve comme pour un plan envoyé par l'ordinateur.
        assert!(tiles_path_for(&bg.resolve(Some(&path))).is_file());
        fs::remove_dir_all(&dir).unwrap();
    }
}
