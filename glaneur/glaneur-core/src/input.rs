//! Ce que l'on tape dans la barre : une recherche, ou un lien.

/// Ce que l'utilisateur a tapé.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Des mots à chercher sur YouTube.
    Search(String),
    /// Une vidéo YouTube ; `playlist` si le lien la montre dans une playlist.
    Video { id: String, playlist: Option<String> },
    /// Une playlist YouTube.
    Playlist(String),
    /// Un autre lien (chaîne, autre site…) : yt-dlp dira ce que c'est.
    Url(String),
}

impl Input {
    pub fn parse(text: &str) -> Option<Input> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let lower = text.to_ascii_lowercase();
        let looks_like_url = lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
            || lower.starts_with("youtu.be/")
            || lower.starts_with("youtube.com/")
            || lower.starts_with("m.youtube.com/")
            || lower.starts_with("music.youtube.com/");
        if !looks_like_url || text.contains(char::is_whitespace) {
            return Some(Input::Search(text.to_string()));
        }
        let rest = text.split_once("://").map_or(text, |(_, r)| r);
        let (host, path_query) = rest.split_once('/').unwrap_or((rest, ""));
        let host = host.to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
        let query = query.split('#').next().unwrap_or("");
        let param = |name: &str| {
            query
                .split('&')
                .filter_map(|kv| kv.split_once('='))
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
                .filter(|v| !v.is_empty())
        };
        let path = path.trim_end_matches('/');
        let segments: Vec<&str> = path.split('/').collect();
        let video_id = match host {
            "youtu.be" => segments.first().map(|s| s.to_string()).filter(|s| !s.is_empty()),
            "youtube.com" | "m.youtube.com" | "music.youtube.com" => match segments.as_slice() {
                ["watch"] => param("v"),
                ["shorts" | "live" | "embed" | "v", id, ..] => Some(id.to_string()),
                ["playlist"] => {
                    return Some(param("list").map_or_else(|| Input::Url(text.to_string()), Input::Playlist));
                }
                _ => None,
            },
            _ => None,
        };
        Some(match video_id.filter(|id| is_video_id(id)) {
            Some(id) => Input::Video { id, playlist: param("list") },
            None => Input::Url(full_url(text)),
        })
    }
}

/// Lien complet (avec `https://`).
fn full_url(text: &str) -> String {
    if text.contains("://") { text.to_string() } else { format!("https://{text}") }
}

/// 11 caractères parmi `A-Z a-z 0-9 - _`.
pub fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn video_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

pub fn playlist_url(id: &str) -> String {
    format!("https://www.youtube.com/playlist?list={id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str, playlist: Option<&str>) -> Option<Input> {
        Some(Input::Video { id: id.into(), playlist: playlist.map(Into::into) })
    }

    #[test]
    fn search() {
        assert_eq!(Input::parse("  stromae alors on danse "), Some(Input::Search("stromae alors on danse".into())));
        assert_eq!(Input::parse("   "), None);
    }

    #[test]
    fn videos() {
        assert_eq!(Input::parse("https://www.youtube.com/watch?v=VHoT4N43jK8"), video("VHoT4N43jK8", None));
        assert_eq!(Input::parse("https://youtu.be/VHoT4N43jK8?si=abc"), video("VHoT4N43jK8", None));
        assert_eq!(Input::parse("youtube.com/shorts/VHoT4N43jK8"), video("VHoT4N43jK8", None));
        assert_eq!(
            Input::parse("https://music.youtube.com/watch?v=VHoT4N43jK8&feature=share"),
            video("VHoT4N43jK8", None)
        );
        assert_eq!(
            Input::parse("https://www.youtube.com/watch?v=VHoT4N43jK8&list=PLabc&index=3"),
            video("VHoT4N43jK8", Some("PLabc"))
        );
    }

    #[test]
    fn playlists_and_others() {
        assert_eq!(Input::parse("https://www.youtube.com/playlist?list=PLabc"), Some(Input::Playlist("PLabc".into())));
        assert_eq!(
            Input::parse("https://www.youtube.com/@Stromae/videos"),
            Some(Input::Url("https://www.youtube.com/@Stromae/videos".into()))
        );
        assert_eq!(Input::parse("www.example.com/x"), Some(Input::Url("https://www.example.com/x".into())));
    }
}
