//! Envoi d'un plan au téléphone choisi : par le Wi-Fi à un téléphone
//! « visible sur le réseau » ([`carto_core::transfer`] ; il doit accepter
//! l'envoi), ou par `adb` à un téléphone connecté (USB ou débogage sans fil).
//!
//! Le plan arrive dans le dossier des plans de l'appli
//! ([`carto_core::phone_plans_dir`]), qui l'ouvre aussitôt.

use std::env;
use std::fs::{self, File};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use carto_core::Plan;
use carto_core::transfer::{self, Found, Phone};
use carto_ui::{tr, trf};

/// Délai de réponse du téléphone (Wi-Fi en veille compris).
const WIFI_TIMEOUT: Duration = Duration::from_millis(1500);

/// `adb` du SDK Android s'il est installé, sinon celui du `PATH`.
fn adb() -> PathBuf {
    let sdk_dirs = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .filter_map(|k| env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from))
        .chain(env::var_os("HOME").map(|h| PathBuf::from(h).join("Android/Sdk")));
    for dir in sdk_dirs {
        let candidate = dir.join("platform-tools/adb");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("adb")
}

fn run(cmd: &mut Command) -> Result<Output, String> {
    let out = cmd.output().map_err(|e| {
        trf!(
            "Cannot run adb ({e}). Install it: sudo dnf install android-tools",
            "Impossible de lancer adb ({e}). Installez-le : sudo dnf install android-tools"
        )
    })?;
    if out.status.success() {
        Ok(out)
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if msg.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_owned() } else { msg })
    }
}

/// Téléphones connectés à adb (aucun si adb n'est pas installé).
fn adb_devices() -> Vec<Target> {
    let Ok(out) = run(Command::new(adb()).args(["devices", "-l"])) else { return vec![] };
    parse_adb_devices(&String::from_utf8_lossy(&out.stdout))
}

/// Lit la sortie de `adb devices -l` : les appareils prêts (`device`).
fn parse_adb_devices(text: &str) -> Vec<Target> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?;
            let rest: Vec<&str> = words.collect();
            (rest.first() == Some(&"device")).then(|| {
                let model = rest.iter().find_map(|w| w.strip_prefix("model:")).unwrap_or("").replace('_', " ");
                Target::Adb { serial: serial.to_owned(), model }
            })
        })
        .collect()
}

/// Ce qu'il faut copier sur le téléphone pour l'image de fond `image` :
/// ses tuiles si elles existent (seule façon d'afficher une très grande
/// carte), sinon l'image elle-même si elle est assez petite. Renvoie le
/// fichier local et son nom sur le téléphone.
pub fn map_file_for(image: &Path) -> Option<(PathBuf, String)> {
    let name = image.file_name()?.to_string_lossy().into_owned();
    let tiles = carto_tiles::tiles_path_for(image);
    if tiles.is_file() {
        return Some((tiles, format!("{name}.{}", carto_tiles::EXTENSION)));
    }
    let [w, h] = carto_ui::background::image_size(image).ok()?;
    (w as u64 * h as u64 <= carto_ui::background::MAX_SINGLE_IMAGE_PIXELS).then(|| (image.to_owned(), name))
}

/// Prépare le plan pour le téléphone : sur le téléphone, la carte (image ou
/// tuiles) est à côté du plan, et l'image référencée par son seul nom. Sans
/// carte à envoyer, la référence est retirée. Renvoie le JSON du plan et le
/// fichier de carte à copier (local, nom sur le téléphone).
pub fn prepare(plan: &Plan, image: Option<PathBuf>) -> (String, Option<(PathBuf, String)>) {
    let mut plan = plan.clone();
    let map = image.as_deref().and_then(map_file_for);
    match (&mut plan.background, &image, &map) {
        (Some(bg), Some(path), Some(_)) => {
            bg.file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        }
        _ => plan.background = None,
    }
    (plan.to_json(), map)
}

/// Téléphone auquel envoyer un plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Visible sur le réseau local.
    Wifi(Found),
    /// Connecté à adb : numéro de série, modèle.
    Adb { serial: String, model: String },
}

impl Target {
    pub fn name(&self) -> &str {
        match self {
            Target::Wifi(f) => &f.name,
            Target::Adb { model, serial } if model.is_empty() => serial,
            Target::Adb { model, .. } => model,
        }
    }

    /// Par où passe l'envoi.
    pub fn via(&self) -> String {
        match self {
            Target::Wifi(f) => trf!("Wi-Fi, {}", "Wi-Fi, {}", f.addr.ip()),
            Target::Adb { serial, .. } => format!("adb, {serial}"),
        }
    }

    /// Désigné par `query` (`--to`) : son nom (sans tenir compte de la
    /// casse), son adresse ou son numéro de série.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim();
        self.name().eq_ignore_ascii_case(query)
            || match self {
                Target::Wifi(f) => f.addr.ip().to_string() == query || f.addr.to_string() == query,
                Target::Adb { serial, .. } => serial == query,
            }
    }
}

/// Où en est un envoi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// Le téléphone demande à la personne si elle accepte.
    Waiting,
    /// Part envoyée, de 0 à 1.
    Sent(f32),
}

/// Les téléphones joignables : visibles sur le Wi-Fi, ou connectés à adb.
/// Bloquant (une ou deux secondes).
pub fn find_phones() -> Vec<Target> {
    let file = remembered_file();
    let extra: Vec<SocketAddr> = file
        .as_deref()
        .and_then(|f| fs::read_to_string(f).ok())
        .map(|t| t.lines().filter_map(parse_addr).collect())
        .unwrap_or_default();
    let adb = std::thread::spawn(adb_devices);
    let mut found: Vec<Target> =
        transfer::scan(transfer::local_ipv4(), &extra, WIFI_TIMEOUT).into_iter().map(Target::Wifi).collect();
    found.extend(adb.join().unwrap_or_default());
    found
}

/// Nom de cet ordinateur, montré sur le téléphone.
fn computer_name() -> String {
    let host = fs::read_to_string("/proc/sys/kernel/hostname").or_else(|_| fs::read_to_string("/etc/hostname"));
    host.ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| tr!("Computer", "Ordinateur").to_owned())
}

/// Copie le plan (`contents`) sur le téléphone `target` sous le nom
/// `file_name`, et la carte avant lui si elle est donnée (le téléphone ouvre
/// le plan dès qu'il arrive : la carte doit déjà être là). Bloquant : à
/// appeler hors du fil de l'interface. Renvoie où le plan est arrivé.
pub fn send(
    target: &Target,
    contents: String,
    file_name: String,
    map: Option<(PathBuf, String)>,
    progress: &dyn Fn(Progress),
) -> Result<String, String> {
    match target {
        Target::Wifi(found) => {
            let phone = Phone::connect(found.addr, WIFI_TIMEOUT).map_err(|e| {
                trf!(
                    "{} no longer answers ({e}): is the app still open and visible?",
                    "{} ne répond plus ({e}) : l'appli est-elle toujours ouverte et visible ?",
                    found.name
                )
            })?;
            let result = send_wifi(phone, contents, &file_name, map, progress)?;
            remember(found.addr);
            Ok(result)
        }
        Target::Adb { serial, .. } => send_adb(&adb(), serial, contents, &file_name, map),
    }
}

/// `$XDG_CONFIG_HOME/cartographer/phone` : adresses des téléphones déjà
/// atteints par le Wi-Fi (une par ligne, port facultatif), essayées en plus
/// des voisins de l'ordinateur.
fn remembered_file() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("phone"))
}

fn remember(addr: SocketAddr) {
    let Some(file) = remembered_file() else { return };
    let text = fs::read_to_string(&file).unwrap_or_default();
    if text.lines().filter_map(parse_addr).any(|a| a == addr) {
        return;
    }
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let ip = addr.ip().to_string();
    lines.push(&ip);
    let keep = lines.len().saturating_sub(8);
    let _ = fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
    let _ = fs::write(&file, lines[keep..].join("\n") + "\n");
}

fn parse_addr(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    text.parse().ok().or_else(|| text.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, transfer::PORT)))
}

fn send_wifi(
    mut phone: Phone,
    contents: String,
    file_name: &str,
    map: Option<(PathBuf, String)>,
    progress: &dyn Fn(Progress),
) -> Result<String, String> {
    let map = match map {
        Some((local, name)) => {
            let file = File::open(&local).map_err(|e| format!("{} : {e}", local.display()))?;
            let size = file.metadata().map_err(|e| e.to_string())?.len();
            Some((file, size, name))
        }
        None => None,
    };
    let total = contents.len() as u64 + map.as_ref().map_or(0, |m| m.1);
    progress(Progress::Waiting);
    if !phone.offer(file_name, total, &computer_name())? {
        return Err(trf!("Refused on “{}”.", "Refusé sur « {} ».", phone.name));
    }
    let total = total.max(1);
    let mut done = 0;
    let mut report = |sent: u64| progress(Progress::Sent((done + sent) as f32 / total as f32));
    if let Some((mut file, size, name)) = map {
        phone.send(&name, size, &mut file, &mut report)?;
        done = size;
    }
    let mut report = |sent: u64| progress(Progress::Sent((done + sent) as f32 / total as f32));
    phone.send(file_name, contents.len() as u64, &mut contents.as_bytes(), &mut report)?;
    Ok(format!("{file_name} → {}", phone.name))
}

fn send_adb(
    adb: &Path,
    serial: &str,
    contents: String,
    file_name: &str,
    map: Option<(PathBuf, String)>,
) -> Result<String, String> {
    let dir = carto_core::phone_plans_dir();
    let remote = format!("{dir}/{file_name}");
    run(Command::new(adb).args(["-s", serial, "shell", "mkdir", "-p", &dir]))?;

    if let Some((local, name)) = &map {
        run(Command::new(adb).args(["-s", serial, "push"]).arg(local).arg(format!("{dir}/{name}")))?;
    }

    let local = env::temp_dir().join(format!("cartographer-{}-{file_name}", std::process::id()));
    std::fs::write(&local, contents).map_err(|e| e.to_string())?;
    let result = run(Command::new(adb).args(["-s", serial, "push"]).arg(&local).arg(&remote));
    let _ = std::fs::remove_file(&local);
    result.map(|_| remote)
}

/// Nom de fichier sûr pour le téléphone, tiré du nom du plan.
pub fn file_name_for(plan_name: &str) -> String {
    let mut s: String =
        plan_name.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if s.is_empty() {
        s = "plan".into();
    }
    format!("{s}.{}", carto_core::plan::EXTENSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adb_list() {
        let text = "List of devices attached\n\
                    R5CT123 device usb:1-2 product:dm3q model:SM_S918B device:dm3q transport_id:3\n\
                    192.168.0.42:40123 unauthorized transport_id:4\n\n";
        assert_eq!(parse_adb_devices(text), [Target::Adb { serial: "R5CT123".into(), model: "SM S918B".into() }]);
        let t = &parse_adb_devices(text)[0];
        assert!(t.matches("sm s918b") && t.matches("R5CT123") && !t.matches("Pixel"));
    }

    #[test]
    fn addresses() {
        assert_eq!(parse_addr("192.168.1.42\n"), Some(SocketAddr::from(([192, 168, 1, 42], transfer::PORT))));
        assert_eq!(parse_addr("10.0.0.2:4000"), Some(SocketAddr::from(([10, 0, 0, 2], 4000))));
        assert_eq!(parse_addr("téléphone"), None);
    }

    #[test]
    fn prepare_for_phone() {
        let dir = env::temp_dir().join(format!("carto-phone-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("carte.png");
        let mut plan = Plan::sample();
        plan.background = Some(carto_core::Background {
            file: image.display().to_string(),
            size: [10, 10],
            offset: [0.0, 0.0],
            scale: 1.0,
        });
        // Avec l'image : référencée par son nom.
        // Petite image sans tuiles : envoyée telle quelle.
        image::save_buffer(&image, &[0u8; 4 * 3], 2, 2, image::ColorType::Rgb8).unwrap();
        let (json, map) = prepare(&plan, Some(image.clone()));
        assert_eq!(Plan::from_json(&json).unwrap().background.unwrap().file, "carte.png");
        assert_eq!(map, Some((image.clone(), "carte.png".to_owned())));
        // Avec des tuiles : ce sont elles qui partent.
        let tiles = carto_tiles::tiles_path_for(&image);
        std::fs::write(&tiles, b"t").unwrap();
        let (_, map) = prepare(&plan, Some(image.clone()));
        assert_eq!(map, Some((tiles, "carte.png.cartotiles".to_owned())));
        // Sans : plus de référence.
        let (json, map) = prepare(&plan, None);
        assert!(Plan::from_json(&json).unwrap().background.is_none());
        assert_eq!(map, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name_for("Niveau -1 / Ouest"), "Niveau_-1___Ouest.cartograph");
        assert_eq!(file_name_for("  "), "plan.cartograph");
        assert_eq!(file_name_for("Égout"), "Égout.cartograph");
    }
}
