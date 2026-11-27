//! Étiquettes ID3 des MP3, et noms des fichiers.

use std::path::{Path, PathBuf};

use id3::frame::{Picture, PictureType};
use id3::{Frame, Tag, TagLike, Version};
use serde::{Deserialize, Serialize};

use crate::deezer::{Track, TrackDetails};
use crate::matching;
use crate::video::{Details, Video};

/// Les métadonnées d'un morceau, telles qu'on les modifie (champ vide :
/// absent).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    /// `AAAA`, ou `AAAA-MM-JJ`.
    pub date: String,
    pub track: String,
    pub track_total: String,
    pub disc: String,
    pub genre: String,
    /// Pochette (téléchargée au moment d'écrire les étiquettes).
    pub cover_url: Option<String>,
    /// Le morceau Deezer d'où viennent ces informations.
    pub deezer_id: Option<u64>,
    /// Page de la vidéo.
    pub source_url: String,
}

impl Tags {
    /// D'après la vidéo seule : artiste et titre devinés, miniature en pochette.
    pub fn from_video(video: &Video, details: Option<&Details>) -> Tags {
        let guess = matching::guess(&video.title, video.channel.as_deref());
        let mut tags = Tags {
            title: guess.title,
            artist: guess.artist.unwrap_or_default(),
            source_url: video.url.clone(),
            cover_url: youtube_cover(video),
            ..Default::default()
        };
        if let Some(d) = details {
            // YouTube Music connaît parfois le morceau exactement.
            if let Some(t) = &d.track {
                tags.title = t.clone();
            }
            if let Some(a) = &d.artist {
                tags.artist = a.clone();
            }
            if let Some(a) = &d.album {
                tags.album = a.clone();
            }
            if let Some(y) = d.release_year {
                tags.date = y.to_string();
            }
        }
        tags
    }

    /// D'après un morceau Deezer (et ses détails, s'ils sont arrivés).
    pub fn from_deezer(track: &Track, details: Option<&TrackDetails>, source_url: &str) -> Tags {
        let mut tags = Tags {
            title: track.title.clone(),
            artist: track.artist.name.clone(),
            album: track.album.title.clone(),
            cover_url: track.album.cover_xl.clone().or_else(|| track.album.cover_medium.clone()),
            deezer_id: Some(track.id),
            source_url: source_url.to_string(),
            ..Default::default()
        };
        if let Some(d) = details {
            tags.add_details(d);
        }
        tags
    }

    /// Ajoute ce que donnent les détails Deezer.
    pub fn add_details(&mut self, d: &TrackDetails) {
        let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        self.track = num(d.track_position);
        self.track_total = num(d.tracks_in_album);
        self.disc = num(d.disk_number);
        self.date = d.release_date.clone().unwrap_or_default();
        self.album_artist = d.album_artist.clone().unwrap_or_default();
        self.genre = d.genre.clone().unwrap_or_default();
    }

    /// `Artiste - Titre`, utilisable comme nom de fichier.
    pub fn file_stem(&self) -> String {
        let name = match (self.artist.trim(), self.title.trim()) {
            ("", t) => t.to_string(),
            (a, t) => format!("{a} - {t}"),
        };
        sanitize_file_name(&name)
    }

    /// Écrit les étiquettes (ID3v2.3, la version que tous les lecteurs
    /// lisent) en remplaçant les anciennes. `cover` : image JPEG ou PNG.
    pub fn write_mp3(&self, path: &Path, cover: Option<&[u8]>) -> Result<(), String> {
        let err = |e: id3::Error| format!("{} : {e}", path.display());
        let mut tag = Tag::new();
        let set = |tag: &mut Tag, id: &str, value: &str| {
            if !value.trim().is_empty() {
                tag.set_text(id, value.trim());
            }
        };
        set(&mut tag, "TIT2", &self.title);
        set(&mut tag, "TPE1", &self.artist);
        set(&mut tag, "TALB", &self.album);
        set(&mut tag, "TPE2", &self.album_artist);
        set(&mut tag, "TCON", &self.genre);
        let date = self.date.trim();
        if let Some(year) = date.get(..4).and_then(|y| y.parse::<i32>().ok()) {
            tag.set_year(year);
            // ID3v2.3 : jour et mois dans TDAT (JJMM).
            if let (Some(m), Some(d)) = (date.get(5..7), date.get(8..10))
                && m.bytes().chain(d.bytes()).all(|b| b.is_ascii_digit())
            {
                tag.set_text("TDAT", format!("{d}{m}"));
            }
        }
        let pair = |n: &str, total: &str| match (n.trim(), total.trim()) {
            ("", _) => None,
            (n, "") => Some(n.to_string()),
            (n, t) => Some(format!("{n}/{t}")),
        };
        if let Some(t) = pair(&self.track, &self.track_total) {
            tag.set_text("TRCK", t);
        }
        if let Some(d) = pair(&self.disc, "") {
            tag.set_text("TPOS", d);
        }
        if !self.source_url.is_empty() {
            tag.add_frame(Frame::link("WOAS", &self.source_url));
        }
        if let Some(data) = cover.filter(|d| !d.is_empty()) {
            let mime = if data.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" };
            tag.add_frame(Picture {
                mime_type: mime.to_string(),
                picture_type: PictureType::CoverFront,
                description: String::new(),
                data: data.to_vec(),
            });
        }
        // Retire l'ancienne étiquette avant d'écrire la nouvelle.
        let _ = Tag::remove_from_path(path);
        tag.write_to_path(path, Version::Id3v23).map_err(err)
    }

    /// Relit les étiquettes d'un MP3 (pour les modifier après coup).
    pub fn read_mp3(path: &Path) -> Option<Tags> {
        let tag = Tag::read_from_path(path).ok()?;
        let text = |id: &str| tag.get(id).and_then(|f| f.content().text()).unwrap_or("").to_string();
        let (track, track_total) = split_pair(&text("TRCK"));
        let mut date = tag.year().map(|y| y.to_string()).unwrap_or_default();
        let tdat = text("TDAT");
        if date.len() == 4 && tdat.len() == 4 {
            date = format!("{date}-{}-{}", &tdat[2..], &tdat[..2]);
        }
        Some(Tags {
            title: text("TIT2"),
            artist: text("TPE1"),
            album: text("TALB"),
            album_artist: text("TPE2"),
            date,
            track,
            track_total,
            disc: split_pair(&text("TPOS")).0,
            genre: text("TCON"),
            cover_url: None,
            deezer_id: None,
            source_url: tag.get("WOAS").and_then(|f| f.content().link()).unwrap_or("").to_string(),
        })
    }
}

fn split_pair(s: &str) -> (String, String) {
    match s.split_once('/') {
        Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
        None => (s.trim().to_string(), String::new()),
    }
}

/// La plus grande miniature YouTube (carrée chez les « Topic », 16/9 sinon).
fn youtube_cover(video: &Video) -> Option<String> {
    crate::input::is_video_id(&video.id)
        .then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video.id))
        .or_else(|| video.thumbnail.clone())
}

/// Un nom de fichier valable partout (Linux, Windows, carte SD d'Android).
pub fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => match c {
                ':' => '-',
                '"' => '\'',
                _ => ' ',
            },
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c == ' ' || c == '-');
    // Les noms trop longs sont refusés (255 octets en général).
    let mut out = String::new();
    for c in trimmed.chars() {
        if out.len() + c.len_utf8() > 180 {
            break;
        }
        out.push(c);
    }
    if out.is_empty() { "glaneur".to_string() } else { out }
}

/// `stem`, ou `stem (2)`, `stem (3)`… pour ne pas écraser un fichier.
pub fn unique_stem(dir: &Path, stem: &str, ext: &str) -> String {
    let taken = |s: &str| dir.join(format!("{s}.{ext}")).exists();
    if !taken(stem) {
        return stem.to_string();
    }
    (2..).map(|i| format!("{stem} ({i})")).find(|s| !taken(s)).unwrap()
}

/// `current` est `wanted`, ou `wanted (2)`, `wanted (3)`… (le nom voulu,
/// rendu unique).
pub fn same_name(current: &str, wanted: &str) -> bool {
    current == wanted
        || current
            .strip_prefix(wanted)
            .and_then(|rest| rest.strip_prefix(" ("))
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Renomme `path` en `stem.ext` dans le même dossier (sans écraser) ; rend
/// le nouveau chemin.
pub fn rename_to(path: &Path, stem: &str) -> Result<PathBuf, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let current = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if same_name(&current, stem) {
        return Ok(path.to_path_buf());
    }
    let stem = unique_stem(dir, stem, &ext);
    let target = dir.join(if ext.is_empty() { stem } else { format!("{stem}.{ext}") });
    std::fs::rename(path, &target).map_err(|e| format!("{} : {e}", path.display()))?;
    Ok(target)
}

/// Déplace `path` dans `dir` (sans écraser) ; rend le nouveau chemin. D'un
/// disque à l'autre, le fichier est copié puis effacé.
pub fn move_to(path: &Path, dir: &Path) -> Result<PathBuf, String> {
    let err = |e: std::io::Error| format!("{} : {e}", path.display());
    std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = unique_stem(dir, &stem, &ext);
    let target = dir.join(if ext.is_empty() { stem } else { format!("{stem}.{ext}") });
    if std::fs::rename(path, &target).is_err() {
        std::fs::copy(path, &target).map_err(err)?;
        std::fs::remove_file(path).map_err(err)?;
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(sanitize_file_name("AC/DC: Back in Black?"), "AC DC- Back in Black");
        assert_eq!(sanitize_file_name("  ..  "), "glaneur");
        assert_eq!(sanitize_file_name(&"é".repeat(200)).len(), 180);
        let tags = Tags { title: "Alors on danse".into(), artist: "Stromae".into(), ..Default::default() };
        assert_eq!(tags.file_stem(), "Stromae - Alors on danse");
    }

    #[test]
    fn write_and_read_back() {
        let dir = std::env::temp_dir().join(format!("glaneur-tags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.mp3");
        // Une trame MPEG vide suffit : l'étiquette est en tête de fichier.
        std::fs::write(&path, [0xFF, 0xFB, 0x90, 0x00].repeat(64)).unwrap();
        let tags = Tags {
            title: "Alors on danse".into(),
            artist: "Stromae".into(),
            album: "Cheese".into(),
            date: "2010-06-14".into(),
            track: "3".into(),
            track_total: "12".into(),
            disc: "1".into(),
            genre: "Pop".into(),
            source_url: "https://youtu.be/VHoT4N43jK8".into(),
            ..Default::default()
        };
        tags.write_mp3(&path, Some(b"\xFF\xD8\xFFjpeg")).unwrap();
        // Réécrire remplace au lieu d'ajouter.
        tags.write_mp3(&path, Some(b"\xFF\xD8\xFFjpeg")).unwrap();
        let back = Tags::read_mp3(&path).unwrap();
        assert_eq!(back, tags);
        let tag = Tag::read_from_path(&path).unwrap();
        assert_eq!(tag.pictures().count(), 1);

        let renamed = rename_to(&path, &tags.file_stem()).unwrap();
        // Déplacé ailleurs, sans écraser ce qui y est.
        let other = dir.join("autre");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("Stromae - Alors on danse.mp3"), b"x").unwrap();
        let copy = dir.join("copie.mp3");
        std::fs::copy(&renamed, &copy).unwrap();
        let moved = move_to(&copy, &other).unwrap();
        assert_eq!(moved, other.join("copie.mp3"));
        assert!(!copy.exists());
        assert_eq!(renamed, dir.join("Stromae - Alors on danse.mp3"));
        assert_eq!(unique_stem(&dir, "Stromae - Alors on danse", "mp3"), "Stromae - Alors on danse (2)");
        assert!(same_name("A (2)", "A") && same_name("A", "A"));
        assert!(!same_name("A (b)", "A") && !same_name("AB", "A"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
