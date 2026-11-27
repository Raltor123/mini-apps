//! Le moteur embarqué : Python, yt-dlp, ffmpeg et QuickJS, repris de
//! youtubedl-android (l'appli Seal).
//!
//! Les programmes (`libpython.so`, `libffmpeg.so`, `libffprobe.so`,
//! `libqjs.so`) sont lancés depuis le dossier des bibliothèques de l'appli,
//! le seul d'où Android permet d'exécuter. Leurs bibliothèques et la
//! bibliothèque standard de Python sont dans des archives
//! (`libpython.zip.so`, `libffmpeg.zip.so`), décompressées au premier
//! lancement (et après une mise à jour de l'appli) ; yt-dlp
//! (`libytdlp.zip.so`) est copié là où il peut se mettre à jour.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use glaneur_core::ytdlp::Engine;

/// Les dossiers de l'appli.
#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    /// Bibliothèques natives (programmes embarqués).
    pub native: PathBuf,
    /// Fichiers privés.
    pub files: PathBuf,
    pub cache: PathBuf,
    /// Dossiers publics Musique et Films.
    pub music: PathBuf,
    pub movies: PathBuf,
}

impl Paths {
    /// « bibliothèques \t fichiers \t cache \t Musique \t Films »
    /// (`MainActivity.paths()`).
    pub fn parse(s: &str) -> Option<Paths> {
        let mut parts = s.split('\t').map(PathBuf::from);
        Some(Paths {
            native: parts.next()?,
            files: parts.next()?,
            cache: parts.next()?,
            music: parts.next()?,
            movies: parts.next()?,
        })
    }
}

/// Signature d'un fichier embarqué : sa taille et sa date. Elle change avec
/// chaque version installée de l'appli.
fn signature(path: &Path) -> io::Result<String> {
    let meta = fs::metadata(path)?;
    let modified = meta.modified()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    Ok(format!("{} {modified}", meta.len()))
}

const MARK: &str = ".glaneur-source";

/// Décompresse `archive` dans `dest`, sauf si c'est déjà fait pour cette
/// version de l'archive. Les liens symboliques et les droits d'exécution
/// sont recréés.
pub fn unpack(archive: &Path, dest: &Path) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("{} : {e}", archive.display());
    let sig = signature(archive).map_err(|e| err(&e))?;
    if fs::read_to_string(dest.join(MARK)).is_ok_and(|s| s == sig) {
        return Ok(());
    }
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|e| err(&e))?;
    }
    fs::create_dir_all(dest).map_err(|e| err(&e))?;
    let file = fs::File::open(archive).map_err(|e| err(&e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| err(&e))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| err(&e))?;
        let Some(name) = entry.enclosed_name() else { continue };
        let path = dest.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&path).map_err(|e| err(&e))?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| err(&e))?;
        }
        let mode = entry.unix_mode().unwrap_or(0o644);
        if mode & 0o170000 == 0o120000 {
            // Lien symbolique : son contenu est la cible.
            let mut target = String::new();
            io::Read::read_to_string(&mut entry, &mut target).map_err(|e| err(&e))?;
            let _ = fs::remove_file(&path);
            #[cfg(unix)]
            std::os::unix::fs::symlink(target.trim(), &path).map_err(|e| err(&e))?;
            continue;
        }
        let mut out = fs::File::create(&path).map_err(|e| err(&e))?;
        io::copy(&mut entry, &mut out).map_err(|e| err(&e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o777 | 0o600));
        }
    }
    fs::write(dest.join(MARK), sig).map_err(|e| err(&e))
}

/// Copie `source` en `dest` si `source` a changé depuis la dernière copie.
fn copy_if_new(source: &Path, dest: &Path) -> Result<(), String> {
    let err = |e: io::Error| format!("{} : {e}", source.display());
    let sig = signature(source).map_err(err)?;
    let mark = dest.with_extension("source");
    if dest.exists() && fs::read_to_string(&mark).is_ok_and(|s| s == sig) {
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(err)?;
    }
    fs::copy(source, dest).map_err(err)?;
    fs::write(mark, sig).map_err(err)
}

/// (Re)crée le lien `link` vers `target`.
fn link(target: &Path, link: &Path) -> Result<(), String> {
    let _ = fs::remove_file(link);
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).map_err(|e| format!("{} : {e}", link.display()))?;
    Ok(())
}

/// Prépare le moteur (décompression au premier lancement : quelques
/// secondes) et dit comment lancer yt-dlp.
pub fn prepare(paths: &Paths) -> Result<Engine, String> {
    let runtime = paths.files.join("runtime");
    let python = runtime.join("python");
    let ffmpeg = runtime.join("ffmpeg");
    let bin = runtime.join("bin");
    let ytdlp = runtime.join("yt-dlp").join("yt-dlp");
    let home = runtime.join("home");
    let temp = paths.cache.join("yt-dlp");
    for dir in [&bin, &home, &temp] {
        fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    }
    unpack(&paths.native.join("libpython.zip.so"), &python)?;
    unpack(&paths.native.join("libffmpeg.zip.so"), &ffmpeg)?;
    // yt-dlp se met à jour lui-même : on ne remet celui de l'appli que s'il
    // n'y en a pas.
    if !ytdlp.exists() {
        copy_if_new(&paths.native.join("libytdlp.zip.so"), &ytdlp)?;
    }
    // ffmpeg et ffprobe sous leur nom, pour yt-dlp comme pour nous. Le
    // dossier des bibliothèques change à chaque mise à jour de l'appli.
    link(&paths.native.join("libffmpeg.so"), &bin.join("ffmpeg"))?;
    link(&paths.native.join("libffprobe.so"), &bin.join("ffprobe"))?;

    let path_of = |p: &Path| p.as_os_str().to_owned();
    let mut libs = path_of(&python.join("usr/lib"));
    libs.push(":");
    libs.push(ffmpeg.join("usr/lib"));
    let env: Vec<(OsString, OsString)> = vec![
        ("LD_LIBRARY_PATH".into(), libs),
        ("SSL_CERT_FILE".into(), path_of(&python.join("usr/etc/tls/cert.pem"))),
        ("PYTHONHOME".into(), path_of(&python.join("usr"))),
        ("HOME".into(), path_of(&home)),
        ("TMPDIR".into(), path_of(&paths.cache)),
    ];
    Ok(Engine {
        program: paths.native.join("libpython.so"),
        prefix: vec![ytdlp.into_os_string()],
        env,
        ffmpeg: Some(bin),
        js_runtimes: vec![format!("quickjs:{}", paths.native.join("libqjs.so").display())],
        remote_components: false,
        temp_dir: Some(temp),
        updatable: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_paths() {
        let p = Paths::parse("/n\t/f\t/c\t/m\t/v").unwrap();
        assert_eq!((p.native, p.movies), (PathBuf::from("/n"), PathBuf::from("/v")));
        assert_eq!(Paths::parse("/n\t/f"), None);
    }

    #[test]
    fn unpacks_files_links_and_modes_once() {
        let dir = std::env::temp_dir().join(format!("glaneur-unpack-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("libx.zip.so");
        {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zip.add_directory("usr/lib/", opts).unwrap();
            zip.start_file("usr/lib/libz.so.1", opts.unix_permissions(0o644)).unwrap();
            zip.write_all(b"lib").unwrap();
            zip.start_file("usr/bin/tool", opts.unix_permissions(0o755)).unwrap();
            zip.write_all(b"#!").unwrap();
            zip.add_symlink("usr/lib/libz.so", "libz.so.1", opts).unwrap();
            zip.finish().unwrap();
        }
        let dest = dir.join("out");
        unpack(&archive, &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("usr/lib/libz.so")).unwrap(), "lib", "lien suivi");
        assert!(fs::symlink_metadata(dest.join("usr/lib/libz.so")).unwrap().file_type().is_symlink());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dest.join("usr/bin/tool")).unwrap().permissions().mode() & 0o111, 0o111);
        }
        // Déjà fait : rien n'est refait (un fichier ajouté reste).
        fs::write(dest.join("trace"), "x").unwrap();
        unpack(&archive, &dest).unwrap();
        assert!(dest.join("trace").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
