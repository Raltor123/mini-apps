//! Vidéos, playlists et détails, lus dans le JSON de yt-dlp.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::input::{is_video_id, video_url};

/// Une vidéo d'une liste (résultat de recherche, élément de playlist).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Video {
    /// Identifiant chez son site (11 caractères pour YouTube).
    pub id: String,
    /// Lien de la page de la vidéo.
    pub url: String,
    pub title: String,
    pub channel: Option<String>,
    /// En secondes ; `None` pour un direct ou si inconnue.
    pub duration: Option<f64>,
    /// Miniature (JPEG de préférence).
    pub thumbnail: Option<String>,
    pub views: Option<u64>,
    pub live: bool,
}

/// Un chapitre de la vidéo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

/// Tout ce que yt-dlp sait d'une vidéo (plus long à obtenir que [`Video`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub video: Video,
    pub chapters: Vec<Chapter>,
    /// « Moments les plus revus » : (début, fin, intensité 0–1).
    pub heatmap: Vec<(f64, f64, f32)>,
    /// Catégories YouTube (`Music`…).
    pub categories: Vec<String>,
    /// Morceau, artiste et album, quand YouTube les connaît (YouTube Music).
    pub track: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub release_year: Option<i32>,
    /// `AAAAMMJJ`.
    pub upload_date: Option<String>,
    /// Flux audio seul, pour écouter un passage avant de couper.
    pub audio_url: Option<String>,
}

impl Details {
    /// YouTube la range dans la musique, ou connaît le morceau.
    pub fn is_music(&self) -> bool {
        self.track.is_some() || self.categories.iter().any(|c| c == "Music")
    }
}

/// Une playlist (ou une chaîne) et ses vidéos.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub url: String,
    pub title: String,
    pub channel: Option<String>,
    pub entries: Vec<Video>,
}

/// Ce qu'un lien désigne.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    Video(Box<Details>),
    Playlist(Playlist),
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn f64_field(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64).filter(|x| x.is_finite() && *x >= 0.0)
}

/// Miniature : pour YouTube, `mqdefault.jpg` (320×180, toujours en JPEG) ;
/// sinon la plus grande annoncée.
fn thumbnail(v: &Value, id: &str, youtube: bool) -> Option<String> {
    if youtube && is_video_id(id) {
        return Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"));
    }
    let listed = v.get("thumbnails").and_then(Value::as_array).and_then(|list| {
        list.iter()
            .filter_map(|t| Some((t.get("width").and_then(Value::as_u64).unwrap_or(0), str_field(t, "url")?)))
            .max_by_key(|(w, _)| *w)
            .map(|(_, url)| url)
    });
    listed.or_else(|| str_field(v, "thumbnail"))
}

fn is_youtube(v: &Value) -> bool {
    let key = str_field(v, "ie_key").or_else(|| str_field(v, "extractor_key")).unwrap_or_default();
    key.starts_with("Youtube")
}

impl Video {
    /// D'une entrée de yt-dlp (`--flat-playlist` ou informations complètes).
    pub fn from_json(v: &Value) -> Option<Video> {
        let id = str_field(v, "id")?;
        let youtube = is_youtube(v) || (is_video_id(&id) && v.get("ie_key").is_none());
        let url = str_field(v, "webpage_url")
            .or_else(|| str_field(v, "url").filter(|u| u.starts_with("http")))
            .unwrap_or_else(|| video_url(&id));
        let live = v.get("is_live").and_then(Value::as_bool).unwrap_or(false)
            || str_field(v, "live_status").is_some_and(|s| s == "is_live" || s == "is_upcoming");
        Some(Video {
            title: str_field(v, "title").unwrap_or_else(|| id.clone()),
            channel: str_field(v, "channel").or_else(|| str_field(v, "uploader")),
            duration: f64_field(v, "duration").filter(|d| *d > 0.0),
            thumbnail: thumbnail(v, &id, youtube),
            views: v.get("view_count").and_then(Value::as_u64),
            live,
            url,
            id,
        })
    }
}

impl Details {
    pub fn from_json(v: &Value) -> Option<Details> {
        let video = Video::from_json(v)?;
        let chapters = v
            .get("chapters")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|c| {
                        Some(Chapter {
                            start: f64_field(c, "start_time")?,
                            end: f64_field(c, "end_time")?,
                            title: str_field(c, "title").unwrap_or_default(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let heatmap = v
            .get("heatmap")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|h| {
                        let value = h.get("value").and_then(Value::as_f64)?;
                        Some((f64_field(h, "start_time")?, f64_field(h, "end_time")?, value.clamp(0.0, 1.0) as f32))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let categories = v
            .get("categories")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let artist = str_field(v, "artist").or_else(|| {
            let artists = v.get("artists").and_then(Value::as_array)?;
            let names: Vec<&str> = artists.iter().filter_map(Value::as_str).collect();
            (!names.is_empty()).then(|| names.join(", "))
        });
        // Seulement si le format choisi est un flux audio seul.
        let audio_only = str_field(v, "vcodec").is_none_or(|c| c == "none");
        let audio_url = str_field(v, "url").filter(|_| audio_only && v.get("acodec").is_some());
        Some(Details {
            video,
            chapters,
            heatmap,
            categories,
            track: str_field(v, "track"),
            artist,
            album: str_field(v, "album"),
            release_year: v.get("release_year").and_then(Value::as_i64).map(|y| y as i32),
            upload_date: str_field(v, "upload_date"),
            audio_url,
        })
    }
}

impl Playlist {
    pub fn from_json(v: &Value) -> Option<Playlist> {
        let entries = v.get("entries")?.as_array()?;
        Some(Playlist {
            id: str_field(v, "id").unwrap_or_default(),
            url: str_field(v, "webpage_url").or_else(|| str_field(v, "original_url")).unwrap_or_default(),
            title: str_field(v, "title").unwrap_or_default(),
            channel: str_field(v, "channel").or_else(|| str_field(v, "uploader")),
            entries: entries.iter().filter_map(Video::from_json).filter(|e| !is_unavailable(e)).collect(),
        })
    }
}

/// Vidéos supprimées ou privées, listées quand même dans les playlists.
fn is_unavailable(v: &Video) -> bool {
    matches!(v.title.as_str(), "[Deleted video]" | "[Private video]") && v.duration.is_none()
}

impl Resolved {
    pub fn from_json(v: &Value) -> Option<Resolved> {
        if v.get("_type").and_then(Value::as_str) == Some("playlist") {
            Playlist::from_json(v).map(Resolved::Playlist)
        } else {
            Details::from_json(v).map(|d| Resolved::Video(Box::new(d)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flat_entry() {
        let v = json!({
            "_type": "url", "ie_key": "Youtube", "id": "VHoT4N43jK8",
            "url": "https://www.youtube.com/watch?v=VHoT4N43jK8",
            "title": "Stromae - Alors on danse (Official Video)", "duration": 235,
            "channel": "Stromae", "view_count": 585618329,
            "thumbnails": [{"url": "https://i.ytimg.com/vi/VHoT4N43jK8/hq720.jpg", "width": 360}]
        });
        let video = Video::from_json(&v).unwrap();
        assert_eq!(video.title, "Stromae - Alors on danse (Official Video)");
        assert_eq!(video.duration, Some(235.0));
        assert_eq!(video.thumbnail.as_deref(), Some("https://i.ytimg.com/vi/VHoT4N43jK8/mqdefault.jpg"));
        assert_eq!(video.url, "https://www.youtube.com/watch?v=VHoT4N43jK8");
        assert!(!video.live);
    }

    #[test]
    fn details_and_playlist() {
        let v = json!({
            "id": "VHoT4N43jK8", "title": "T", "extractor_key": "Youtube", "duration": 235.0,
            "categories": ["Music"], "acodec": "opus", "vcodec": "none", "url": "https://x/audio",
            "chapters": [{"start_time": 0.0, "end_time": 10.0, "title": "Intro"}],
            "heatmap": [{"start_time": 0.0, "end_time": 2.35, "value": 0.8}]
        });
        let Some(Resolved::Video(d)) = Resolved::from_json(&v) else { panic!() };
        assert!(d.is_music());
        assert_eq!(d.chapters.len(), 1);
        assert_eq!(d.heatmap, vec![(0.0, 2.35, 0.8)]);
        assert_eq!(d.audio_url.as_deref(), Some("https://x/audio"));

        let p = json!({"_type": "playlist", "id": "PL", "title": "Mix", "entries": [
            {"id": "VHoT4N43jK8", "title": "A", "duration": 3},
            {"id": "aaaaaaaaaaa", "title": "[Deleted video]"}
        ]});
        let Some(Resolved::Playlist(p)) = Resolved::from_json(&p) else { panic!() };
        assert_eq!(p.title, "Mix");
        assert_eq!(p.entries.len(), 1);
    }
}
