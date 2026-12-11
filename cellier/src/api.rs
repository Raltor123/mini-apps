//! Site lutris.net : recherche de jeux, fiches (nom officiel, année,
//! bannière, jaquette) et scripts d'installation. Aucun compte n'est utilisé.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::game::{Game, Media};

const SITE: &str = "https://lutris.net";

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(concat!("cellier/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build()
        .into()
}

/// Encode une valeur pour une adresse (`?search=…`).
pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, String> {
    let mut resp = agent().get(url).call().map_err(|e| e.to_string())?;
    resp.body_mut().with_config().limit(32 << 20).read_json().map_err(|e| e.to_string())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ApiGame {
    pub name: String,
    pub slug: String,
    pub year: Option<u32>,
    pub banner_url: Option<String>,
    pub coverart: Option<String>,
    pub platforms: Vec<Named>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Named {
    pub name: String,
}

impl ApiGame {
    pub fn platforms(&self) -> String {
        self.platforms.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    }
}

#[derive(Deserialize)]
struct Page<T> {
    results: Vec<T>,
}

/// Jeux dont le nom contient la recherche.
pub fn search(query: &str) -> Result<Vec<ApiGame>, String> {
    let url = format!("{SITE}/api/games?search={}&with-installers=True", url_encode(query.trim()));
    get_json::<Page<ApiGame>>(&url).map(|p| p.results)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Installer {
    pub name: String,
    pub game_slug: String,
    pub slug: String,
    pub version: String,
    pub runner: String,
    pub year: Option<u32>,
    pub description: String,
    pub notes: String,
    pub script: Value,
    pub gogid: Option<i64>,
    pub steamid: Option<i64>,
}

/// Scripts d'installation d'un jeu.
pub fn installers(game_slug: &str) -> Result<Vec<Installer>, String> {
    get_json::<Page<Installer>>(&format!("{SITE}/api/installers/{}", url_encode(game_slug))).map(|p| p.results)
}

/// Télécharge un petit fichier en mémoire.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent().get(url).call().map_err(|e| e.to_string())?;
    resp.body_mut().with_config().limit(64 << 20).read_to_vec().map_err(|e| e.to_string())
}

/// Télécharge vers `dest` (via `dest.part`), en annonçant l'avancement
/// (octets reçus, taille totale si connue). `stop` interrompt le transfert.
pub fn download(url: &str, dest: &Path, progress: &dyn Fn(u64, Option<u64>), stop: &AtomicBool) -> Result<(), String> {
    let resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let total = resp.body().content_length();
    let mut reader = resp.into_body().into_reader();
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&part);
            return Err("stopped".into());
        }
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        progress(done, total);
    }
    file.flush().map_err(|e| e.to_string())?;
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// Télécharge la bannière et la jaquette du jeu `api` pour `game`.
pub fn fetch_media(game: &Game, api: &ApiGame) -> Result<(), String> {
    let mut errors = Vec::new();
    for (kind, url) in [(Media::Banner, &api.banner_url), (Media::Cover, &api.coverart)] {
        let Some(url) = url.as_deref().filter(|u| !u.is_empty()) else { continue };
        match fetch(url) {
            Ok(bytes) => {
                if let Err(e) = crate::paths::write_atomic(&game.media_path(kind), &bytes) {
                    errors.push(e.to_string());
                }
            }
            Err(e) => errors.push(format!("{url}: {e}")),
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

/// Retrouve le jeu officiel (par son identifiant lutris.net, sinon son
/// nom exact) et télécharge ses images. `None` : pas trouvé sans doute possible.
pub fn find_official(game: &Game) -> Result<Option<ApiGame>, String> {
    let query = if game.slug.is_empty() { game.name.clone() } else { game.slug.replace('-', " ") };
    let results = search(&query)?;
    let wanted_slug = if game.slug.is_empty() { crate::paths::slugify(&game.name) } else { game.slug.clone() };
    let found = results
        .iter()
        .find(|r| r.slug == wanted_slug)
        .or_else(|| results.iter().find(|r| r.name.eq_ignore_ascii_case(game.name.trim())))
        .cloned();
    if let Some(api) = &found {
        fetch_media(game, api)?;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode() {
        assert_eq!(url_encode("baldur's gate"), "baldur%27s+gate");
        assert_eq!(url_encode("é"), "%C3%A9");
    }

    #[test]
    fn parse_installer() {
        let json = r#"{"count":1,"results":[{"slug":"x-gog","version":"GOG","runner":"wine","gogid":12,
            "script":{"files":[{"setup":"N/A: select"}],"installer":[{"task":{"name":"create_prefix"}}]},"steamid":null}]}"#;
        let p: Page<Installer> = serde_json::from_str(json).unwrap();
        assert_eq!(p.results[0].runner, "wine");
        assert_eq!(p.results[0].script["installer"][0]["task"]["name"], "create_prefix");
    }
}
