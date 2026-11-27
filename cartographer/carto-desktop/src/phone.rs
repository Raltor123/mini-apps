//! Envoi d'un plan au téléphone : par le Wi-Fi si l'appli est ouverte sur un
//! téléphone du même réseau ([`carto_core::transfer`]), sinon par `adb`
//! (USB ou débogage sans fil).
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
use carto_core::transfer::{self, Phone};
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

/// Numéro de série du téléphone à utiliser, ou un message expliquant
/// pourquoi aucun n'est disponible.
fn pick_device(adb: &Path) -> Result<String, String> {
    let out = run(Command::new(adb).arg("devices"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let devices: Vec<(&str, &str)> =
        text.lines().skip(1).filter_map(|l| l.split_once('\t')).map(|(s, st)| (s.trim(), st.trim())).collect();
    if let Some((serial, _)) = devices.iter().find(|(_, st)| *st == "device") {
        return Ok((*serial).to_owned());
    }
    if devices.iter().any(|(_, st)| *st == "unauthorized") {
        return Err(tr!(
            "Phone not authorized: unlock it and accept the “Allow USB debugging” prompt.",
            "Téléphone non autorisé : déverrouillez-le et acceptez « Autoriser le débogage USB »."
        )
        .to_owned());
    }
    Err(tr!(
        "No phone found. Plug it in over USB with USB debugging enabled.",
        "Aucun téléphone détecté. Branchez-le en USB avec le débogage USB activé."
    )
    .to_owned())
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

/// Copie le plan (`contents`) sur le téléphone sous le nom `file_name`, et
/// l'image de fond avant lui si elle est donnée (le téléphone ouvre le plan
/// dès qu'il arrive : l'image doit déjà être là). `progress` reçoit la part
/// envoyée, de 0 à 1 (Wi-Fi seulement). Bloquant : à appeler hors du fil de
/// l'interface. Renvoie où le plan est arrivé.
pub fn send(
    contents: String,
    file_name: String,
    map: Option<(PathBuf, String)>,
    progress: &dyn Fn(f32),
) -> Result<String, String> {
    if let Some(phone) = find_wifi_phone() {
        return send_wifi(phone, contents, &file_name, map, progress);
    }
    let adb = adb();
    let Ok(serial) = pick_device(&adb) else {
        return Err(tr!(
            "No phone found: open Cartographer on the phone, on the same Wi-Fi as this computer.",
            "Aucun téléphone trouvé : ouvrez Cartographer sur le téléphone, sur le même Wi-Fi que \
             l'ordinateur."
        )
        .to_owned());
    };
    send_adb(&adb, &serial, contents, &file_name, map)
}

/// `$XDG_CONFIG_HOME/cartographer/phone` : adresse du dernier téléphone
/// atteint par le Wi-Fi, essayée en premier (`192.168.1.42`, port facultatif).
fn remembered_file() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("phone"))
}

fn parse_addr(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    text.parse().ok().or_else(|| text.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, transfer::PORT)))
}

/// L'appli ouverte sur un téléphone du réseau local : d'abord à l'adresse
/// retenue, sinon en cherchant parmi les voisins de l'ordinateur.
fn find_wifi_phone() -> Option<Phone> {
    let file = remembered_file();
    let remembered = file.as_deref().and_then(|f| fs::read_to_string(f).ok()).and_then(|t| parse_addr(&t));
    if let Some(phone) = remembered.and_then(|a| Phone::connect(a, WIFI_TIMEOUT).ok()) {
        return Some(phone);
    }
    let phone = Phone::scan(transfer::local_ipv4()?, WIFI_TIMEOUT)?;
    if let Some(f) = &file
        && Some(phone.addr) != remembered
    {
        let _ = fs::create_dir_all(f.parent().unwrap_or(Path::new(".")));
        let _ = fs::write(f, format!("{}\n", phone.addr.ip()));
    }
    Some(phone)
}

fn send_wifi(
    mut phone: Phone,
    contents: String,
    file_name: &str,
    map: Option<(PathBuf, String)>,
    progress: &dyn Fn(f32),
) -> Result<String, String> {
    let map = match map {
        Some((local, name)) => {
            let file = File::open(&local).map_err(|e| format!("{} : {e}", local.display()))?;
            let size = file.metadata().map_err(|e| e.to_string())?.len();
            Some((file, size, name))
        }
        None => None,
    };
    let total = (contents.len() as u64 + map.as_ref().map_or(0, |m| m.1)).max(1);
    let mut done = 0;
    let mut report = |sent: u64| progress((done + sent) as f32 / total as f32);
    if let Some((mut file, size, name)) = map {
        phone.send(&name, size, &mut file, &mut report)?;
        done = size;
    }
    let mut report = |sent: u64| progress((done + sent) as f32 / total as f32);
    phone.send(file_name, contents.len() as u64, &mut contents.as_bytes(), &mut report)?;
    Ok(format!("{} ({})", file_name, phone.addr.ip()))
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
