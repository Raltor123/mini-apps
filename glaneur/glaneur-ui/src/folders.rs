//! Dossiers de destination : affichage court, et vérification que l'appli
//! peut y écrire (Android n'accepte le son que dans Music, Download… et la
//! vidéo que dans Movies, Download…).

use std::path::{Path, PathBuf};

/// Chemin court pour l'affichage : relatif à la racine du stockage
/// (« Stockage interne › Music › Glaneur »).
pub fn short(path: &Path, root: Option<&(String, PathBuf)>) -> String {
    let Some((label, root)) = root else { return path.display().to_string() };
    match path.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => label.clone(),
        Ok(rel) => format!("{label} › {}", rel.display().to_string().replace('/', " › ")),
        Err(_) => path.display().to_string(),
    }
}

/// L'appli peut-elle écrire dans `dir` un fichier d'extension `ext` ?
pub fn check_writable(dir: &Path, ext: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let probe = dir.join(format!(".glaneur-test.{ext}"));
    std::fs::write(&probe, b"").map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_paths_and_check() {
        let root = ("Stockage".to_string(), PathBuf::from("/s"));
        assert_eq!(short(Path::new("/s/Music/Glaneur"), Some(&root)), "Stockage › Music › Glaneur");
        assert_eq!(short(Path::new("/s"), Some(&root)), "Stockage");
        assert_eq!(short(Path::new("/x/y"), Some(&root)), "/x/y");
        assert_eq!(short(Path::new("/x/y"), None), "/x/y");
        let dir = std::env::temp_dir().join(format!("glaneur-write-{}", std::process::id()));
        assert!(check_writable(&dir, "mp3").is_ok());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "le fichier d'essai est effacé");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
