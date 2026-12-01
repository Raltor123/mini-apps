//! Trouver les téléphones et s'y connecter : par le Wi-Fi (voisins du
//! réseau local, adresses retenues) ou par adb (USB ou débogage sans fil,
//! avec `adb forward`).

use std::env;
use std::fs;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use lens_core::net::{self, ConnectError, Session};
use lens_core::protocol::Connect;
use lens_ui::{tr, trf};

/// Délai de réponse d'un voisin pendant la recherche.
const SCAN_TIMEOUT: Duration = Duration::from_millis(700);
/// Activité de l'appli sur le téléphone (lancée par adb au besoin).
const ACTIVITY: &str = "org.miniapps.distantlens/.MainActivity";

/// Un téléphone joignable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Wifi {
        addr: SocketAddr,
        name: String,
    },
    /// `name` : celui annoncé par l'appli, ou le modèle si elle n'écoute pas.
    Adb {
        serial: String,
        name: String,
        listening: bool,
    },
}

impl Target {
    pub fn name(&self) -> &str {
        match self {
            Target::Wifi { name, .. } | Target::Adb { name, .. } => name,
        }
    }

    /// Par où on le joint : « Wi-Fi 192.168.0.20 » ou « adb ».
    pub fn via(&self) -> String {
        match self {
            Target::Wifi { addr, .. } => format!("Wi-Fi {}", addr.ip()),
            Target::Adb { serial, .. } => format!("adb {serial}"),
        }
    }

    /// Clé retenue pour se reconnecter : `wifi <ip:port>` ou `adb <série>`.
    pub fn key(&self) -> String {
        match self {
            Target::Wifi { addr, .. } => format!("wifi {addr}"),
            Target::Adb { serial, .. } => format!("adb {serial}"),
        }
    }

    pub fn from_key(key: &str, name: &str) -> Option<Target> {
        let (kind, rest) = key.trim().split_once(' ')?;
        match kind {
            "wifi" => Some(Target::Wifi { addr: rest.parse().ok()?, name: name.to_owned() }),
            "adb" => Some(Target::Adb { serial: rest.to_owned(), name: name.to_owned(), listening: true }),
            _ => None,
        }
    }

    /// Correspond à `q` : nom, adresse ou numéro de série adb.
    pub fn matches(&self, q: &str) -> bool {
        let q = q.trim();
        self.name().eq_ignore_ascii_case(q)
            || match self {
                Target::Wifi { addr, .. } => addr.to_string() == q || addr.ip().to_string() == q,
                Target::Adb { serial, .. } => serial == q,
            }
    }
}

/// `$XDG_CONFIG_HOME/distantlens`.
pub fn config_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("distantlens"))
}

/// Qui se connecte : identifiant tiré au hasard la première fois (le
/// téléphone s'en sert pour « toujours accepter » cet ordinateur), et nom
/// de la machine.
pub fn me() -> Connect {
    let file = config_dir().map(|d| d.join("id"));
    let saved = file.as_deref().and_then(|f| fs::read_to_string(f).ok()).map(|s| s.trim().to_owned());
    let id = match saved.filter(|s| s.len() >= 16) {
        Some(id) => id,
        None => {
            let mut bytes = [0u8; 16];
            let random = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
            if random.is_err() {
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                bytes[..16].copy_from_slice(&t.as_nanos().to_le_bytes());
            }
            let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            if let Some(f) = &file {
                let _ = fs::create_dir_all(f.parent().unwrap());
                let _ = fs::write(f, &id);
            }
            id
        }
    };
    Connect { id, name: computer_name() }
}

fn computer_name() -> String {
    let host = fs::read_to_string("/proc/sys/kernel/hostname").or_else(|_| fs::read_to_string("/etc/hostname"));
    host.ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| tr!("Computer", "Ordinateur").to_owned())
}

/// adb du SDK Android s'il est là, sinon celui du système.
pub fn adb() -> PathBuf {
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

fn run(cmd: &mut Command) -> std::io::Result<Output> {
    cmd.stdin(Stdio::null()).output()
}

/// `adb -s <série> <args>` ; sa sortie si la commande a réussi.
fn adb_run(serial: &str, args: &[&str]) -> Option<String> {
    let out = run(Command::new(adb()).arg("-s").arg(serial).args(args)).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Appareils prêts dans `adb devices -l` : numéro de série et modèle.
fn parse_adb_devices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?;
            let rest: Vec<&str> = words.collect();
            (rest.first() == Some(&"device")).then(|| {
                let model = rest.iter().find_map(|w| w.strip_prefix("model:")).unwrap_or(serial).replace('_', " ");
                (serial.to_owned(), model)
            })
        })
        .collect()
}

/// Redirige un port local vers celui de l'appli sur le téléphone.
fn adb_forward(serial: &str) -> Option<SocketAddr> {
    let out = adb_run(serial, &["forward", "tcp:0", &format!("tcp:{}", lens_core::PORT)])?;
    let port: u16 = out.trim().parse().ok()?;
    Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

fn adb_phones() -> Vec<Target> {
    let Ok(out) = run(Command::new(adb()).args(["devices", "-l"])) else { return vec![] };
    parse_adb_devices(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .map(|(serial, model)| {
            let announced = adb_forward(&serial).and_then(|addr| net::probe(addr, SCAN_TIMEOUT).ok());
            let listening = announced.is_some();
            Target::Adb { serial, name: announced.filter(|n| !n.is_empty()).unwrap_or(model), listening }
        })
        .collect()
}

/// `$XDG_CONFIG_HOME/distantlens/phones` : adresses des téléphones déjà
/// joints par le Wi-Fi (une par ligne), essayées en plus des voisins.
fn remembered_file() -> Option<PathBuf> {
    Some(config_dir()?.join("phones"))
}

/// Retient l'adresse Wi-Fi d'un téléphone joint.
pub fn remember(target: &Target) {
    let (Target::Wifi { addr, .. }, Some(file)) = (target, remembered_file()) else { return };
    let text = fs::read_to_string(&file).unwrap_or_default();
    if text.lines().any(|l| l.trim() == addr.to_string()) {
        return;
    }
    let _ = fs::create_dir_all(file.parent().unwrap());
    let _ = fs::write(&file, format!("{text}{addr}\n"));
}

/// Tous les téléphones joignables : Wi-Fi et adb, cherchés en parallèle.
pub fn find_phones() -> Vec<Target> {
    let extra: Vec<SocketAddr> = remembered_file()
        .and_then(|f| fs::read_to_string(f).ok())
        .map(|t| t.lines().filter_map(|l| l.trim().parse().ok()).collect())
        .unwrap_or_default();
    let adb = std::thread::spawn(adb_phones);
    let mut found: Vec<Target> = net::scan(net::local_ipv4(), &extra, SCAN_TIMEOUT)
        .into_iter()
        .map(|f| Target::Wifi { addr: f.addr, name: f.name })
        .collect();
    found.extend(adb.join().unwrap_or_default());
    found
}

/// Échec d'une connexion.
#[derive(Debug)]
pub enum ConnectFailure {
    /// Refusée sur le téléphone : inutile de réessayer.
    Refused(String),
    /// Téléphone injoignable, appli fermée… : on peut réessayer.
    Other(String),
}

impl std::fmt::Display for ConnectFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectFailure::Refused(m) | ConnectFailure::Other(m) => f.write_str(m),
        }
    }
}

/// Se connecte au téléphone (par adb, lance l'appli si elle n'écoute pas)
/// et attend que la personne accepte.
pub fn connect(target: &Target, me: &Connect) -> Result<Session, ConnectFailure> {
    use ConnectFailure::{Other, Refused};
    let addr = match target {
        Target::Wifi { addr, .. } => *addr,
        Target::Adb { serial, .. } => {
            let addr =
                adb_forward(serial).ok_or_else(|| Other(tr!("adb forward failed", "échec d'adb forward").into()))?;
            if net::probe(addr, SCAN_TIMEOUT).is_err() {
                // L'appli n'est pas ouverte (ou pas visible) : on la lance.
                let _ = adb_run(serial, &["shell", "am", "start", "-n", ACTIVITY]);
                let start = Instant::now();
                while net::probe(addr, SCAN_TIMEOUT).is_err() {
                    if start.elapsed() > Duration::from_secs(8) {
                        return Err(Other(
                            tr!(
                                "Distantlens does not answer on the phone: is it installed and “Visible on the network”?",
                                "Distantlens ne répond pas sur le téléphone : est-elle installée et « Visible sur le réseau » ?"
                            )
                            .into(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
            addr
        }
    };
    match net::connect(addr, me) {
        Ok(session) => {
            remember(target);
            Ok(session)
        }
        Err(ConnectError::Refused) => Err(Refused(tr!("Refused on the phone.", "Refusé sur le téléphone.").into())),
        Err(ConnectError::Io(e)) => {
            Err(Other(trf!("{} does not answer ({e}).", "{} ne répond pas ({e}).", target.name())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adb_devices_output() {
        let text = "List of devices attached\n192.168.0.20:46791     device product:o1s model:SM_G991B device:o1s transport_id:2\nemulator-5554 offline\n";
        assert_eq!(parse_adb_devices(text), vec![("192.168.0.20:46791".to_owned(), "SM G991B".to_owned())]);
    }

    #[test]
    fn keys_round_trip() {
        for t in [
            Target::Wifi { addr: "192.168.0.20:38742".parse().unwrap(), name: "S21".into() },
            Target::Adb { serial: "R5CR10".into(), name: "S21".into(), listening: true },
        ] {
            assert_eq!(Target::from_key(&t.key(), "S21"), Some(t));
        }
    }
}
