//! Site lutris.net : recherche de jeux, fiches (nom officiel, année,
//! bannière, jaquette, icône) et scripts d'installation. Aucun compte n'est utilisé.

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
    get_json_auth(url, None)
}

/// Lit une réponse JSON, avec une clé d'API (`Authorization: Bearer …`) si besoin.
pub fn get_json_auth<T: serde::de::DeserializeOwned>(url: &str, bearer: Option<&str>) -> Result<T, String> {
    let mut req = agent().get(url);
    if let Some(key) = bearer {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let mut resp = req.call().map_err(|e| e.to_string())?;
    resp.body_mut().with_config().limit(32 << 20).read_json().map_err(|e| e.to_string())
}

/// Texte tolérant : le site renvoie parfois `null` (ou un nombre) là où
/// on attend du texte, par exemple la description d'un script.
fn text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

/// Liste tolérante : `null` donne une liste vide.
fn list<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// Adresse facultative : `null` ou `""` donnent `None`.
fn opt_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Some(text(d)?).filter(|s| !s.is_empty()))
}

/// Nombre tolérant : `null`, `""`, `"1234"` ou `1234`.
fn number<'de, D: serde::Deserializer<'de>, N: std::str::FromStr + TryFrom<i64>>(d: D) -> Result<Option<N>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_i64().and_then(|n| N::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ApiGame {
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "text")]
    pub slug: String,
    #[serde(deserialize_with = "number")]
    pub year: Option<u32>,
    #[serde(deserialize_with = "opt_text")]
    pub banner_url: Option<String>,
    #[serde(deserialize_with = "opt_text")]
    pub coverart: Option<String>,
    #[serde(deserialize_with = "opt_text")]
    pub icon_url: Option<String>,
    #[serde(deserialize_with = "list")]
    pub platforms: Vec<Named>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Named {
    #[serde(deserialize_with = "text")]
    pub name: String,
}

impl ApiGame {
    pub fn platforms(&self) -> String {
        self.platforms.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// Adresse de l'image `kind` sur lutris.net, s'il y en a une.
    pub fn media_url(&self, kind: Media) -> Option<&str> {
        match kind {
            Media::Banner => self.banner_url.as_deref(),
            Media::Cover => self.coverart.as_deref(),
            Media::Icon => self.icon_url.as_deref(),
        }
    }
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    results: Vec<T>,
}

/// Jeux dont le nom contient la recherche ; `with_installers` : seulement
/// ceux qui ont un script d'installation.
pub fn search(query: &str, with_installers: bool) -> Result<Vec<ApiGame>, String> {
    let mut url = format!("{SITE}/api/games?search={}", url_encode(query.trim()));
    if with_installers {
        url.push_str("&with-installers=True");
    }
    get_json::<Page<ApiGame>>(&url).map(|p| p.results)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Installer {
    #[serde(deserialize_with = "text")]
    pub name: String,
    #[serde(deserialize_with = "text")]
    pub game_slug: String,
    #[serde(deserialize_with = "text")]
    pub slug: String,
    #[serde(deserialize_with = "text")]
    pub version: String,
    #[serde(deserialize_with = "text")]
    pub runner: String,
    #[serde(deserialize_with = "number")]
    pub year: Option<u32>,
    #[serde(deserialize_with = "text")]
    pub description: String,
    #[serde(deserialize_with = "text")]
    pub notes: String,
    pub script: Value,
    #[serde(deserialize_with = "number")]
    pub gogid: Option<i64>,
    #[serde(deserialize_with = "number")]
    pub steamid: Option<i64>,
    /// Scripts dont celui-ci dépend (`requires`), chargés avec lui : une
    /// liste par dépendance, une entrée par variante (`a | b`).
    #[serde(skip)]
    pub dependencies: Vec<Vec<Installer>>,
}

/// Dépendances d'un script : `"requires": "a | b, c"` donne `[[a, b], [c]]`
/// (de même pour `extends`, un script qui complète un jeu installé).
pub fn requirements(script: &Value) -> Vec<Vec<String>> {
    ["requires", "extends"]
        .iter()
        .filter_map(|k| script[k].as_str())
        .flat_map(|r| r.split(','))
        .map(|group| group.split('|').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
        .filter(|g| !g.is_empty())
        .collect()
}

/// Un script par son nom (`battlenet-standard`), ou à défaut le premier
/// script du jeu de ce nom.
fn installer(slug: &str) -> Option<Installer> {
    let list = installers(slug).ok()?;
    let i = list.iter().position(|i| i.slug == slug).unwrap_or(0);
    list.into_iter().nth(i)
}

/// Scripts d'un jeu, avec ceux dont ils dépendent.
pub fn installers_with_dependencies(game_slug: &str) -> Result<Vec<Installer>, String> {
    let mut list = installers(game_slug)?;
    for i in &mut list {
        i.dependencies = requirements(&i.script)
            .iter()
            .map(|group| {
                group.iter().filter_map(|s| installer(s)).filter(|d| requirements(&d.script).is_empty()).collect()
            })
            .collect();
    }
    Ok(list)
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

/// Images du jeu `api` téléchargées en mémoire (bannière, jaquette,
/// icône : celles que lutris.net a), et les erreurs.
pub fn fetch_images(api: &ApiGame) -> (Vec<(Media, Vec<u8>)>, Vec<String>) {
    let mut images = Vec::new();
    let mut errors = Vec::new();
    for kind in Media::ALL {
        let Some(url) = api.media_url(kind) else { continue };
        match fetch(url).and_then(|b| crate::picture::check(&b).map(|()| b)) {
            Ok(bytes) => images.push((kind, bytes)),
            Err(e) => errors.push(format!("{url}: {e}")),
        }
    }
    (images, errors)
}

/// Télécharge les images du jeu `api` pour `game`.
pub fn fetch_media(game: &Game, api: &ApiGame) -> Result<(), String> {
    let (images, mut errors) = fetch_images(api);
    for (kind, bytes) in images {
        if let Err(e) = crate::paths::write_atomic(&game.media_path(kind), &bytes) {
            errors.push(e.to_string());
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

/// Retrouve le jeu officiel (par son identifiant lutris.net, sinon son
/// nom exact) et télécharge ses images. `None` : pas trouvé sans doute possible.
pub fn find_official(game: &Game) -> Result<Option<ApiGame>, String> {
    let query = if game.slug.is_empty() { game.name.clone() } else { game.slug.replace('-', " ") };
    let results = search(&query, false)?;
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
    fn requirement_groups() {
        let s = serde_json::json!({"requires": "a | b, c"});
        assert_eq!(requirements(&s), vec![vec!["a".to_string(), "b".into()], vec!["c".to_string()]]);
        assert!(requirements(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn tolerates_nulls() {
        // Extrait réel (divinity-original-sin-2) : description à null.
        let json = r#"{"results": [{"name": "Divinity", "slug": "x-gog", "version": "GOG", "runner": "wine",
            "year": null, "description": null, "notes": null, "gogid": "1584823040", "steamid": null,
            "script": {"game": {"exe": "a.exe"}}, "is_playable": null}]}"#;
        let p: Page<Installer> = serde_json::from_str(json).unwrap();
        let i = &p.results[0];
        assert_eq!((i.description.as_str(), i.gogid, i.steamid), ("", Some(1584823040), None));
        let g: Page<ApiGame> = serde_json::from_str(
            r#"{"results": [{"name": "A", "slug": "a", "coverart": null, "banner_url": "", "platforms": null}]}"#,
        )
        .unwrap();
        assert!(g.results[0].banner_url.is_none() && g.results[0].platforms.is_empty());
    }

    /// Lit les scripts de jeux connus sur lutris.net : `cargo test -- --ignored online`.
    #[test]
    #[ignore]
    fn online_installers() {
        for slug in [
            "divinity-original-sin-2",
            "baldurs-gate-3",
            "hollow-knight",
            "the-witcher-3-wild-hunt",
            "cyberpunk-2077",
            "mini-metro",
            "battlenet",
            "starcraft-ii",
        ] {
            let list = installers_with_dependencies(slug).unwrap_or_else(|e| panic!("{slug}: {e}"));
            assert!(!list.is_empty(), "{slug}");
            let settings = crate::settings::Settings::default();
            for i in &list {
                match crate::installer::Install::from_installer(i, &settings, &[]) {
                    Ok(inst) => {
                        let files: Vec<String> = inst.files.iter().map(|f| f.prompt()).collect();
                        eprintln!(
                            "{slug} / {} ({}) : {} étapes, fichiers {files:?}",
                            i.version,
                            i.runner,
                            inst.steps.len()
                        );
                    }
                    Err(e) => eprintln!("{slug} / {} ({}) : {e}", i.version, i.runner),
                }
            }
        }
        assert!(!search("divinity", true).unwrap().is_empty());
        let sc2 = installers_with_dependencies("starcraft-ii").unwrap();
        assert_eq!(sc2[0].dependencies[0][0].slug, "battlenet-standard");
    }

    /// Bannière, jaquette et icône d'un jeu connu : `cargo test -- --ignored online`.
    #[test]
    #[ignore]
    fn online_images() {
        let found = search("hollow knight", false).unwrap();
        let hk = found.iter().find(|g| g.slug == "hollow-knight").expect("hollow-knight");
        let (images, errors) = fetch_images(hk);
        assert!(errors.is_empty(), "{errors:?}");
        let kinds: Vec<Media> = images.iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds, Media::ALL);
    }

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
