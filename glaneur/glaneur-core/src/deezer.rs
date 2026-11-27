//! L'API publique de Deezer (sans compte ni clé) : recherche de morceaux et
//! détails (album, année, numéro de piste, genre, pochette).

use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const API: &str = "https://api.deezer.com";

/// Client HTTP partagé (connexions réutilisées).
pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(concat!("glaneur/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

/// Télécharge un petit fichier (pochette…).
pub fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut().with_config().limit(20 << 20).read_to_vec().map_err(|e| format!("{url}: {e}"))
}

/// Encode une valeur de requête, les espaces en `%20` : Deezer comprend
/// mal les `+` (la recherche `artist:"…" track:"…"` ne rend alors rien).
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn get_json(url: &str, query: &[(&str, &str)]) -> Result<Value, String> {
    let mut url = url.to_string();
    for (i, (k, v)) in query.iter().enumerate() {
        url.push(if i == 0 { '?' } else { '&' });
        url.push_str(&format!("{}={}", encode(k), encode(v)));
    }
    let mut resp = agent().get(&url).call().map_err(|e| format!("Deezer : {e}"))?;
    let text = resp.body_mut().read_to_string().map_err(|e| format!("Deezer : {e}"))?;
    let json: Value = serde_json::from_str(&text).map_err(|e| format!("Deezer : {e}"))?;
    if let Some(err) = json.get("error") {
        let msg = err.get("message").and_then(Value::as_str).unwrap_or("erreur");
        return Err(format!("Deezer : {msg}"));
    }
    Ok(json)
}

/// Un morceau trouvé par la recherche.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub title_short: String,
    /// En secondes.
    #[serde(default)]
    pub duration: u32,
    /// Popularité.
    #[serde(default)]
    pub rank: u64,
    pub artist: Artist,
    pub album: Album,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    #[serde(default)]
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Album {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub title: String,
    /// 56 × 56.
    #[serde(default)]
    pub cover_small: Option<String>,
    /// 250 × 250.
    #[serde(default)]
    pub cover_medium: Option<String>,
    /// 1000 × 1000.
    #[serde(default)]
    pub cover_xl: Option<String>,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<Track>,
}

/// Recherche de morceaux (`q` : texte libre, ou `artist:"…" track:"…"`).
pub fn search(q: &str, limit: usize) -> Result<Vec<Track>, String> {
    let json = get_json(&format!("{API}/search"), &[("q", q), ("limit", &limit.to_string())])?;
    serde_json::from_value::<SearchResponse>(json).map(|r| r.data).map_err(|e| format!("Deezer : {e}"))
}

/// Ce que la recherche ne donne pas : position dans l'album, date, genre…
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackDetails {
    pub track_position: Option<u32>,
    pub disk_number: Option<u32>,
    /// `AAAA-MM-JJ`.
    pub release_date: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub tracks_in_album: Option<u32>,
}

/// Détails d'un morceau et de son album.
pub fn details(track: &Track) -> Result<TrackDetails, String> {
    let t = get_json(&format!("{API}/track/{}", track.id), &[])?;
    let u32_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).filter(|n| *n > 0).map(|n| n as u32);
    let str_of = |v: &Value, k: &str| {
        v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty() && *s != "0000-00-00").map(String::from)
    };
    let mut d = TrackDetails {
        track_position: u32_of(&t, "track_position"),
        disk_number: u32_of(&t, "disk_number"),
        release_date: str_of(&t, "release_date"),
        ..Default::default()
    };
    // L'album : genre, artiste de l'album, date de sortie de l'album.
    if track.album.id != 0
        && let Ok(a) = get_json(&format!("{API}/album/{}", track.album.id), &[])
    {
        d.genre = a.pointer("/genres/data/0/name").and_then(Value::as_str).map(String::from);
        d.album_artist = a.pointer("/artist/name").and_then(Value::as_str).map(String::from);
        d.tracks_in_album = u32_of(&a, "nb_tracks");
        if let Some(date) = str_of(&a, "release_date") {
            d.release_date = Some(date);
        }
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_queries() {
        assert_eq!(encode(r#"artist:"Né" a+b"#), "artist%3A%22N%C3%A9%22%20a%2Bb");
    }

    #[test]
    fn parses_search() {
        let json = r#"{"data":[{"id":6297555,"readable":true,"title":"Alors on danse (Radio Edit)",
            "title_short":"Alors on danse","duration":208,"rank":952441,
            "artist":{"id":310260,"name":"Stromae"},
            "album":{"id":576738,"title":"Cheese","cover_small":"s","cover_xl":"xl"},"type":"track"}],"total":1}"#;
        let r: SearchResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.data[0].artist.name, "Stromae");
        assert_eq!(r.data[0].album.cover_xl.as_deref(), Some("xl"));
        assert_eq!(r.data[0].album.cover_medium, None);
    }
}
