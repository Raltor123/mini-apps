//! Instance unique : un seul menu ouvert à la fois.
//!
//! Le verrou est un `flock` sur un fichier de `$XDG_RUNTIME_DIR`, libéré
//! par le noyau dès que le processus se termine (même en cas de plantage),
//! donc jamais « coincé ». Le descripteur est ouvert avec `O_CLOEXEC` (par
//! défaut en Rust) : les applications lancées n'héritent pas du verrou.

use std::env;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::config::NAME;

/// Emplacement du verrou : `$XDG_RUNTIME_DIR/pinmenu.lock`, ou à défaut un
/// fichier propre à l'utilisateur dans le répertoire temporaire.
pub fn lock_path() -> PathBuf {
    match env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(format!("{NAME}.lock")),
        // SAFETY : getuid() ne peut pas échouer.
        None => env::temp_dir().join(format!("{NAME}-{}.lock", unsafe { libc::getuid() })),
    }
}

/// Verrou détenu tant que la valeur existe.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// Prend le verrou. `Ok(None)` si une autre instance le détient déjà.
pub fn try_lock(path: &Path) -> io::Result<Option<InstanceLock>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(InstanceLock { _file: file })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_lock_is_refused_until_first_is_dropped() {
        let path = env::temp_dir().join(format!("{NAME}-test-{}.lock", std::process::id()));
        let first = try_lock(&path).unwrap();
        assert!(first.is_some());
        assert!(try_lock(&path).unwrap().is_none());
        drop(first);
        assert!(try_lock(&path).unwrap().is_some());
        std::fs::remove_file(&path).unwrap();
    }
}
