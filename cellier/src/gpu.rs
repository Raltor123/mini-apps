//! Cartes graphiques : détection et variables d'environnement qui envoient
//! un jeu sur l'une d'elles.
//!
//! Une carte se reconnaît à son adresse PCI (`0000:06:00.0`), qui reste la
//! même d'un démarrage à l'autre, contrairement à `card0` / `card1`.
//!
//! Sélection, selon le pilote de la carte voulue :
//! - **Mesa (AMD, Intel, nouveau)** : `DRI_PRIME=pci-0000_06_00_0` choisit la
//!   carte en OpenGL comme en Vulkan, et `MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE`
//!   cache les autres cartes Vulkan (DXVK et VKD3D n'ont plus le choix).
//! - **NVIDIA** : les variables du « PRIME render offload » du pilote
//!   propriétaire, en plus des deux précédentes.

use std::path::Path;

use crate::i18n::tr;

/// Valeur de `Game::gpu` : le jeu veut le choix automatique, même si les
/// réglages imposent une carte.
pub const AUTO: &str = "auto";

const PCI_DEVICES: &str = "/sys/bus/pci/devices";

/// Où se trouve la base des noms PCI (`hwdata` sur Arch et Fedora).
const PCI_IDS: [&str; 3] = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Amd,
    Nvidia,
    Intel,
    Other,
}

impl Vendor {
    fn from_id(id: u16) -> Vendor {
        match id {
            0x1002 => Vendor::Amd,
            0x10de => Vendor::Nvidia,
            0x8086 => Vendor::Intel,
            _ => Vendor::Other,
        }
    }

    fn name(self) -> Option<&'static str> {
        match self {
            Vendor::Amd => Some("AMD"),
            Vendor::Nvidia => Some("NVIDIA"),
            Vendor::Intel => Some("Intel"),
            Vendor::Other => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gpu {
    /// Adresse PCI complète : `0000:06:00.0`.
    pub slot: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub vendor: Vendor,
    /// Pilote du noyau : `amdgpu`, `nvidia`, `nouveau`, `i915`… ; vide s'il n'y en a pas.
    pub driver: String,
    /// Carte initialisée par le firmware au démarrage.
    pub boot: bool,
    /// Nom du modèle d'après la base PCI ; vide s'il n'y est pas.
    pub name: String,
}

impl Gpu {
    /// `06:00.0` pour `0000:06:00.0`.
    pub fn short_slot(&self) -> &str {
        self.slot.strip_prefix("0000:").unwrap_or(&self.slot)
    }

    /// `AMD Radeon RX 5600 OEM/5600 XT / 5700/5700 XT`, ou les identifiants si le modèle est inconnu.
    pub fn model(&self) -> String {
        let name = if self.name.is_empty() {
            format!("{:04x}:{:04x}", self.vendor_id, self.device_id)
        } else {
            self.name.clone()
        };
        match self.vendor.name() {
            Some(v) if !name.starts_with(v) => format!("{v} {name}"),
            _ => name,
        }
    }

    /// Texte des listes de choix : le modèle et l'adresse PCI.
    pub fn label(&self) -> String {
        format!("{} — {}", self.model(), self.short_slot())
    }

    /// Variables d'environnement qui envoient le jeu sur cette carte.
    pub fn env(&self) -> Vec<(String, String)> {
        let pci = format!("pci-{}", self.slot.replace([':', '.'], "_"));
        let mut env = vec![("DRI_PRIME", pci.as_str()), ("MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE", "1")];
        if self.vendor == Vendor::Nvidia {
            env.extend([
                ("__NV_PRIME_RENDER_OFFLOAD", "1"),
                ("__GLX_VENDOR_LIBRARY_NAME", "nvidia"),
                ("__VK_LAYER_NV_optimus", "NVIDIA_only"),
            ]);
        } else {
            env.push(("__GLX_VENDOR_LIBRARY_NAME", "mesa"));
        }
        env.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }
}

/// La carte à utiliser : celle du jeu, sinon celle des réglages. Vide : automatique.
pub fn effective<'a>(game: &'a str, settings: &'a str) -> &'a str {
    match game {
        "" => settings,
        AUTO => "",
        slot => slot,
    }
}

/// Variables de la carte `slot` parmi `gpus` ; rien si `slot` est vide ou introuvable.
pub fn env_for(slot: &str, gpus: &[Gpu]) -> Vec<(String, String)> {
    if slot.is_empty() {
        return Vec::new();
    }
    match gpus.iter().find(|g| g.slot.eq_ignore_ascii_case(slot)) {
        Some(g) => g.env(),
        None => {
            eprintln!(
                "cellier: {}",
                crate::i18n::trf!(
                    "graphics card {slot} not found, automatic choice",
                    "carte graphique {slot} introuvable, choix automatique"
                )
            );
            Vec::new()
        }
    }
}

/// Les cartes graphiques de l'ordinateur, sans leur nom (rapide : quelques lectures de `/sys`).
pub fn scan() -> Vec<Gpu> {
    scan_in(Path::new(PCI_DEVICES))
}

/// Les cartes graphiques avec le nom de leur modèle.
pub fn detect() -> Vec<Gpu> {
    let mut gpus = scan();
    if gpus.is_empty() {
        return gpus;
    }
    let ids = PCI_IDS.iter().find_map(|p| std::fs::read(p).ok()).map(|d| String::from_utf8_lossy(&d).into_owned());
    if let Some(text) = ids {
        for g in &mut gpus {
            g.name = lookup(&text, g.vendor_id, g.device_id).unwrap_or_default();
        }
    }
    gpus
}

/// Mention affichée quand aucune carte n'a été trouvée.
pub fn none_found() -> &'static str {
    tr!("No graphics card detected.", "Aucune carte graphique détectée.")
}

fn scan_in(root: &Path) -> Vec<Gpu> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut gpus: Vec<Gpu> = entries.flatten().filter_map(|e| read_gpu(&e.path())).collect();
    gpus.sort_by(|a, b| a.slot.cmp(&b.slot));
    gpus
}

fn read_hex(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
}

/// Un périphérique PCI de `/sys/bus/pci/devices`, s'il s'agit d'un contrôleur d'affichage (classe `03xxxx`).
fn read_gpu(dir: &Path) -> Option<Gpu> {
    if read_hex(&dir.join("class"))? >> 16 != 0x03 {
        return None;
    }
    let vendor_id = u16::try_from(read_hex(&dir.join("vendor"))?).ok()?;
    let device_id = u16::try_from(read_hex(&dir.join("device"))?).ok()?;
    let driver = std::fs::read_link(dir.join("driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    Some(Gpu {
        slot: dir.file_name()?.to_string_lossy().into_owned(),
        vendor_id,
        device_id,
        vendor: Vendor::from_id(vendor_id),
        driver,
        boot: read_hex(&dir.join("boot_vga")) == Some(1),
        name: String::new(),
    })
}

/// Nom du modèle dans `pci.ids` : `GP106 [GeForce GTX 1060 3GB]` → `GeForce GTX 1060 3GB`.
fn lookup(text: &str, vendor: u16, device: u16) -> Option<String> {
    let vendor_key = format!("{vendor:04x}  ");
    let device_key = format!("\t{device:04x}  ");
    let mut in_vendor = false;
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("C ") {
            break; // la liste des classes suit celle des fabricants
        }
        if !line.starts_with('\t') {
            if in_vendor {
                break; // fabricant suivant : le modèle n'est pas dans la base
            }
            in_vendor = line.starts_with(&vendor_key);
        } else if in_vendor && let Some(name) = line.strip_prefix(&device_key) {
            return Some(clean_name(name.trim()));
        }
    }
    None
}

fn clean_name(name: &str) -> String {
    match (name.rfind('['), name.strip_suffix(']')) {
        (Some(open), Some(inner)) => inner[open + 1..].trim().to_string(),
        _ => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: &str = "\
# comment
1002  Advanced Micro Devices, Inc. [AMD/ATI]
\t731f  Navi 10 [Radeon RX 5600 OEM/5600 XT / 5700/5700 XT]
\t\t1043 04e2  TUF 5700 XT
10de  NVIDIA Corporation
\t1c02  GP106 [GeForce GTX 1060 3GB]
\t1c03  GP106 [GeForce GTX 1060 6GB]
C 00  Unclassified device
\t00  Non-VGA unclassified device
";

    fn gpu(slot: &str, vendor_id: u16, device_id: u16, name: &str) -> Gpu {
        Gpu {
            slot: slot.into(),
            vendor_id,
            device_id,
            vendor: Vendor::from_id(vendor_id),
            driver: String::new(),
            boot: false,
            name: name.into(),
        }
    }

    #[test]
    fn names_from_pci_ids() {
        assert_eq!(lookup(IDS, 0x1002, 0x731f).as_deref(), Some("Radeon RX 5600 OEM/5600 XT / 5700/5700 XT"));
        assert_eq!(lookup(IDS, 0x10de, 0x1c02).as_deref(), Some("GeForce GTX 1060 3GB"));
        assert_eq!(lookup(IDS, 0x10de, 0x9999), None);
        assert_eq!(lookup(IDS, 0x1234, 0x1111), None);
        assert_eq!(clean_name("TigerLake-LP GT2 [Iris Xe Graphics]"), "Iris Xe Graphics");
        assert_eq!(clean_name("Some Plain Name"), "Some Plain Name");
    }

    #[test]
    fn labels() {
        let nv = gpu("0000:06:00.0", 0x10de, 0x1c02, "GeForce GTX 1060 3GB");
        assert_eq!(nv.label(), "NVIDIA GeForce GTX 1060 3GB — 06:00.0");
        let unknown = gpu("0000:03:00.0", 0x1234, 0x1111, "");
        assert_eq!(unknown.label(), "1234:1111 — 03:00.0");
    }

    #[test]
    fn mesa_env() {
        let amd = gpu("0000:03:00.0", 0x1002, 0x731f, "");
        let env = amd.env();
        assert!(env.contains(&("DRI_PRIME".into(), "pci-0000_03_00_0".into())));
        assert!(env.contains(&("MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE".into(), "1".into())));
        assert!(env.contains(&("__GLX_VENDOR_LIBRARY_NAME".into(), "mesa".into())));
        assert!(!env.iter().any(|(k, _)| k.starts_with("__NV")));
    }

    #[test]
    fn nvidia_env() {
        let env = gpu("0000:06:00.0", 0x10de, 0x1c02, "").env();
        assert!(env.contains(&("DRI_PRIME".into(), "pci-0000_06_00_0".into())));
        assert!(env.contains(&("__NV_PRIME_RENDER_OFFLOAD".into(), "1".into())));
        assert!(env.contains(&("__GLX_VENDOR_LIBRARY_NAME".into(), "nvidia".into())));
        assert!(env.contains(&("__VK_LAYER_NV_optimus".into(), "NVIDIA_only".into())));
    }

    #[test]
    fn game_overrides_settings() {
        assert_eq!(effective("", "0000:03:00.0"), "0000:03:00.0");
        assert_eq!(effective("0000:06:00.0", "0000:03:00.0"), "0000:06:00.0");
        assert_eq!(effective(AUTO, "0000:03:00.0"), "");
        assert_eq!(effective("", ""), "");
    }

    #[test]
    fn env_for_picks_the_slot() {
        let gpus = [gpu("0000:03:00.0", 0x1002, 0x731f, ""), gpu("0000:06:00.0", 0x10de, 0x1c02, "")];
        assert!(env_for("", &gpus).is_empty());
        assert!(env_for("0000:09:00.0", &gpus).is_empty());
        let env = env_for("0000:06:00.0", &gpus);
        assert!(env.contains(&("DRI_PRIME".into(), "pci-0000_06_00_0".into())));
    }

    #[test]
    fn scans_pci_devices() {
        let root = std::env::temp_dir().join(format!("cellier-gpu-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |slot: &str, class: &str, vendor: &str, device: &str| {
            let dir = root.join(slot);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("class"), class).unwrap();
            std::fs::write(dir.join("vendor"), vendor).unwrap();
            std::fs::write(dir.join("device"), device).unwrap();
            dir
        };
        let amd = write("0000:03:00.0", "0x030000\n", "0x1002\n", "0x731f\n");
        std::fs::write(amd.join("boot_vga"), "0\n").unwrap();
        std::os::unix::fs::symlink("../../../bus/pci/drivers/amdgpu", amd.join("driver")).unwrap();
        write("0000:06:00.0", "0x030000\n", "0x10de\n", "0x1c02\n");
        write("0000:00:1f.3", "0x040300\n", "0x8086\n", "0xa0c8\n"); // carte son : ignorée
        let gpus = scan_in(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(gpus.len(), 2);
        assert_eq!((gpus[0].slot.as_str(), gpus[0].vendor, gpus[0].device_id), ("0000:03:00.0", Vendor::Amd, 0x731f));
        assert_eq!(gpus[0].driver, "amdgpu");
        assert_eq!((gpus[1].slot.as_str(), gpus[1].vendor), ("0000:06:00.0", Vendor::Nvidia));
        assert!(gpus[1].driver.is_empty());
    }
}
