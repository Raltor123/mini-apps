//! Où chercher les images d'un jeu : lutris.net, la boutique Steam (sans
//! compte) et SteamGridDB (avec une clé d'API gratuite). Une recherche
//! donne des jeux ; un jeu donne les images proposées pour chaque type.

use serde::Deserialize;
use serde_json::Value;

use crate::api::{self, ApiGame};
use crate::game::Media;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Lutris,
    Steam,
    SteamGridDb,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Lutris, Source::Steam, Source::SteamGridDb];

    pub fn name(self) -> &'static str {
        match self {
            Source::Lutris => "lutris.net",
            Source::Steam => "Steam",
            Source::SteamGridDb => "SteamGridDB",
        }
    }
}

/// Un jeu trouvé.
#[derive(Clone, Debug)]
pub struct Found {
    pub source: Source,
    /// Identifiant chez la source : nom lutris.net, numéro Steam ou SteamGridDB.
    pub id: String,
    pub name: String,
    pub year: Option<u32>,
    /// Petite image pour la liste des résultats.
    pub thumb: Option<String>,
    /// Plateformes, « vérifié »…
    pub detail: String,
    /// La fiche lutris.net, d'où viennent aussi les images.
    pub lutris: Option<ApiGame>,
}

/// Une image proposée.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub kind: Media,
    pub url: String,
    /// Aperçu plus léger, sinon `url`.
    pub thumb: String,
    pub size: Option<(u32, u32)>,
}

impl Candidate {
    fn new(kind: Media, url: String) -> Self {
        Candidate { kind, thumb: url.clone(), url, size: None }
    }
}

fn year(secs: Option<i64>) -> Option<u32> {
    secs.filter(|&s| s > 0).and_then(|s| u32::try_from(crate::util::year_of(s)).ok())
}

/// Jeux dont le nom ressemble à `query`. `key` : clé SteamGridDB.
pub fn search(source: Source, query: &str, key: &str) -> Result<Vec<Found>, String> {
    match source {
        Source::Lutris => Ok(api::search(query, false)?
            .into_iter()
            .map(|g| Found {
                source,
                id: g.slug.clone(),
                name: g.name.clone(),
                year: g.year,
                thumb: g.banner_url.clone().or_else(|| g.icon_url.clone()).or_else(|| g.coverart.clone()),
                detail: g.platforms(),
                lutris: Some(g),
            })
            .collect()),
        Source::Steam => steam_search(query),
        Source::SteamGridDb => sgdb_search(query, key),
    }
}

/// Images proposées pour le jeu `found`, dans l'ordre des préférences de la source.
pub fn candidates(found: &Found, key: &str) -> Result<Vec<Candidate>, String> {
    match found.source {
        Source::Lutris => {
            let g = found.lutris.as_ref().ok_or("lutris.net")?;
            Ok(Media::ALL.iter().filter_map(|&k| g.media_url(k).map(|u| Candidate::new(k, u.to_string()))).collect())
        }
        Source::Steam => steam_candidates(&found.id),
        Source::SteamGridDb => sgdb_candidates(&found.id, key),
    }
}

// --- Steam : la recherche de la boutique et la liste des images d'un jeu, sans compte.

#[derive(Deserialize)]
struct SteamSearch {
    #[serde(default)]
    items: Vec<SteamItem>,
}

#[derive(Deserialize)]
struct SteamItem {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    name: String,
    id: u64,
    tiny_image: Option<String>,
}

fn steam_search(query: &str) -> Result<Vec<Found>, String> {
    let url = format!(
        "https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US",
        api::url_encode(query.trim())
    );
    let page: SteamSearch = api::get_json_auth(&url, None)?;
    Ok(page
        .items
        .into_iter()
        .filter(|i| i.r#type.is_empty() || i.r#type == "app")
        .map(|i| Found {
            source: Source::Steam,
            id: i.id.to_string(),
            name: i.name,
            year: None,
            thumb: i.tiny_image,
            detail: format!("Steam {}", i.id),
            lutris: None,
        })
        .collect())
}

const STEAM_ASSETS: &str = "https://shared.akamai.steamstatic.com/store_item_assets/";

/// Images d'un jeu Steam. Les adresses ont une empreinte qui change avec
/// l'image : on les demande à la boutique plutôt que de les deviner.
fn steam_candidates(appid: &str) -> Result<Vec<Candidate>, String> {
    let request = serde_json::json!({
        "ids": [{"appid": appid.parse::<u64>().map_err(|e| e.to_string())?}],
        "context": {"language": "english", "country_code": "US"},
        "data_request": {"include_assets": true},
    });
    let url = format!(
        "https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json={}",
        api::url_encode(&request.to_string())
    );
    let v: Value = api::get_json_auth(&url, None)?;
    Ok(steam_assets(appid, &v["response"]["store_items"][0]["assets"]))
}

fn steam_assets(appid: &str, assets: &Value) -> Vec<Candidate> {
    let format = assets["asset_url_format"].as_str().unwrap_or_default();
    let file = |name: &str| {
        let f = assets[name].as_str().filter(|f| !f.is_empty())?;
        Some(format!("{STEAM_ASSETS}{}", format.replace("${FILENAME}", f)))
    };
    let mut list = Vec::new();
    // La petite vignette a les proportions des bannières de lutris.net (≈ 2,66).
    for (kind, names) in [
        (Media::Banner, ["small_capsule_2x", "header_2x", "header"].as_slice()),
        (Media::Cover, ["library_capsule_2x", "library_capsule"].as_slice()),
    ] {
        let mut seen = Vec::new();
        for name in names {
            if let Some(url) = file(name).filter(|u| !seen.contains(u)) {
                seen.push(url.clone());
                let mut c = Candidate::new(kind, url);
                if let Some(thumb) = file(name.trim_end_matches("_2x")) {
                    c.thumb = thumb;
                }
                list.push(c);
            }
        }
    }
    if let Some(hash) = assets["community_icon"].as_str().filter(|h| !h.is_empty()) {
        let url = format!("https://cdn.fastly.steamstatic.com/steamcommunity/public/images/apps/{appid}/{hash}.jpg");
        list.push(Candidate { size: Some((32, 32)), ..Candidate::new(Media::Icon, url) });
    }
    list
}

// --- SteamGridDB : images faites par ses utilisateurs, pour presque tous les jeux.

const SGDB: &str = "https://www.steamgriddb.com/api/v2";

/// Adresse où créer sa clé d'API SteamGridDB.
pub const SGDB_KEY_PAGE: &str = "https://www.steamgriddb.com/profile/preferences/api";

#[derive(Deserialize)]
struct SgdbReply<T> {
    #[serde(default)]
    success: bool,
    data: Option<T>,
    #[serde(default)]
    errors: Vec<String>,
}

fn sgdb<T: serde::de::DeserializeOwned>(path: &str, key: &str) -> Result<T, String> {
    if key.trim().is_empty() {
        return Err("no API key".into());
    }
    let reply: SgdbReply<T> = api::get_json_auth(&format!("{SGDB}{path}"), Some(key.trim()))?;
    match reply.data {
        Some(data) if reply.success => Ok(data),
        _ => Err(if reply.errors.is_empty() { "SteamGridDB".into() } else { reply.errors.join(", ") }),
    }
}

#[derive(Deserialize)]
struct SgdbGame {
    id: u64,
    #[serde(default)]
    name: String,
    release_date: Option<i64>,
    #[serde(default)]
    verified: bool,
}

fn sgdb_search(query: &str, key: &str) -> Result<Vec<Found>, String> {
    let path = format!("/search/autocomplete/{}", api::url_encode(query.trim()).replace('+', "%20"));
    let games: Vec<SgdbGame> = sgdb(&path, key)?;
    Ok(games
        .into_iter()
        .map(|g| Found {
            source: Source::SteamGridDb,
            id: g.id.to_string(),
            name: g.name,
            year: year(g.release_date),
            thumb: None,
            detail: if g.verified { "SteamGridDB ✔".into() } else { "SteamGridDB".into() },
            lutris: None,
        })
        .collect())
}

#[derive(Deserialize)]
struct SgdbImage {
    url: String,
    thumb: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
}

/// Au plus autant d'images de chaque type.
const SGDB_PER_KIND: usize = 24;

fn sgdb_candidates(id: &str, key: &str) -> Result<Vec<Candidate>, String> {
    let filters = "nsfw=false&humor=false";
    let mut list = Vec::new();
    for (kind, path) in [
        (Media::Banner, format!("/grids/game/{id}?dimensions=460x215,920x430&{filters}")),
        (Media::Cover, format!("/grids/game/{id}?dimensions=600x900,342x482,660x930&{filters}")),
        (Media::Icon, format!("/icons/game/{id}?{filters}")),
    ] {
        let images: Vec<SgdbImage> = sgdb(&path, key)?;
        list.extend(images.into_iter().take(SGDB_PER_KIND).map(|i| Candidate {
            kind,
            thumb: i.thumb.unwrap_or_else(|| i.url.clone()),
            url: i.url,
            size: i.width.zip(i.height),
        }));
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_asset_urls() {
        let assets = serde_json::json!({
            "asset_url_format": "steam/apps/367520/${FILENAME}?t=1",
            "small_capsule": "a/capsule_231x87.jpg",
            "small_capsule_2x": "a/capsule_231x87_2x.jpg",
            "header": "b/header.jpg",
            "library_capsule": "c/library_capsule.jpg",
            "community_icon": "f6ab",
        });
        let list = steam_assets("367520", &assets);
        let banner = &list[0];
        assert_eq!(banner.url, format!("{STEAM_ASSETS}steam/apps/367520/a/capsule_231x87_2x.jpg?t=1"));
        assert_eq!(banner.thumb, format!("{STEAM_ASSETS}steam/apps/367520/a/capsule_231x87.jpg?t=1"));
        let kinds: Vec<Media> = list.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [Media::Banner, Media::Banner, Media::Cover, Media::Icon]);
        assert!(list[3].url.ends_with("/apps/367520/f6ab.jpg"));
    }

    /// Recherche et images sur Steam : `cargo test -- --ignored online`.
    #[test]
    #[ignore]
    fn online_steam() {
        let found = search(Source::Steam, "hollow knight", "").unwrap();
        let hk = found.iter().find(|f| f.id == "367520").expect("Hollow Knight");
        let list = candidates(hk, "").unwrap();
        for kind in Media::ALL {
            let c = list.iter().find(|c| c.kind == kind).unwrap_or_else(|| panic!("{kind:?}"));
            crate::picture::check(&api::fetch(&c.url).unwrap()).unwrap();
        }
    }

    /// Avec une clé : `CELLIER_SGDB_KEY=… cargo test -- --ignored online`.
    #[test]
    #[ignore]
    fn online_steamgriddb() {
        let Ok(key) = std::env::var("CELLIER_SGDB_KEY") else { return };
        let found = search(Source::SteamGridDb, "silver palace", &key).unwrap();
        let list = candidates(&found[0], &key).unwrap();
        assert!(!list.is_empty());
    }
}
