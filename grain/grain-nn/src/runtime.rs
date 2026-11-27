//! ONNX Runtime chargé à l'exécution, et un [`TileModel`] bâti dessus.
//!
//! Le crate `ort` plante (panique) si la bibliothèque est absente ou trop ancienne. On fait donc
//! d'abord nous-mêmes la vérification avec `libloading` pour rendre une erreur lisible, et ce
//! n'est qu'ensuite qu'on laisse `ort` charger la même bibliothèque.
//!
//! # GPU
//!
//! Le calcul sur carte graphique passe par le *plugin* WebGPU d'ONNX Runtime
//! (`libonnxruntime_providers_webgpu.so`, paquet pip `onnxruntime-ep-webgpu`), qui s'appuie sur
//! Dawn et donc sur Vulkan : il marche avec n'importe quelle carte dotée d'un pilote Vulkan, RADV
//! compris. Il demande ONNX Runtime ≥ 1.24.4. Le plugin est enregistré à la demande, au premier
//! modèle chargé avec [`Device::Gpu`] ou [`Device::Auto`] ; s'il manque ou ne voit aucune carte,
//! `Auto` retombe sur le processeur et `Gpu` rend une erreur qui dit pourquoi.

use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;
use ort::memory::DeviceType;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::{Tensor, ValueType};

use crate::tiling::TileModel;
use crate::{Error, Result};
use grain_core::{tr, trf};

/// Où faire tourner le réseau.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Device {
    /// Le GPU s'il est utilisable, sinon le processeur.
    #[default]
    Auto,
    Cpu,
    /// Le GPU, ou une erreur.
    Gpu,
}

impl Device {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => tr!("Auto (GPU if possible)", "Auto (GPU si possible)"),
            Self::Cpu => tr!("Processor", "Processeur"),
            Self::Gpu => tr!("Graphics card", "Carte graphique"),
        }
    }
}

/// Ce sur quoi un modèle tourne réellement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    Cpu,
    Gpu,
}

impl Backend {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Cpu => tr!("processor", "processeur"),
            Self::Gpu => "GPU (Vulkan)",
        }
    }
}

/// Version mineure minimale de la bibliothèque (celle que le crate `ort` demande).
pub fn required_minor() -> u32 {
    ort::MINOR_VERSION
}

/// Version mineure minimale d'ONNX Runtime pour le plugin WebGPU.
pub const GPU_MIN_MINOR: u32 = 24;

#[repr(C)]
struct OrtApiBase {
    get_api: unsafe extern "C" fn(u32) -> *const c_void,
    get_version_string: unsafe extern "C" fn() -> *const c_char,
}

/// Emplacements essayés quand `ORT_DYLIB_PATH` n'est pas défini.
const SEARCH: &[&str] = &[
    "libonnxruntime.so",
    "/usr/lib/libonnxruntime.so",
    "/usr/lib64/libonnxruntime.so",
    "/usr/local/lib/libonnxruntime.so",
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so",
];

const PLUGIN_FILE: &str = "libonnxruntime_providers_webgpu.so";

/// Dossier où `grain gpu install` range ONNX Runtime et son plugin WebGPU :
/// `$GRAIN_GPU_DIR`, sinon `$XDG_DATA_HOME/grain/gpu`, sinon `~/.local/share/grain/gpu`.
pub fn gpu_dir() -> PathBuf {
    gpu_dir_from(
        std::env::var_os("GRAIN_GPU_DIR").map(PathBuf::from),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn gpu_dir_from(grain: Option<PathBuf>, xdg: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    if let Some(d) = grain.filter(|d| !d.as_os_str().is_empty()) {
        return d;
    }
    if let Some(d) = xdg.filter(|d| d.is_absolute()) {
        return d.join("grain").join("gpu");
    }
    home.unwrap_or_else(|| PathBuf::from(".")).join(".local/share/grain/gpu")
}

/// `libonnxruntime.so.X.Y.Z` rangé par `grain gpu install` (arborescence d'une roue pip).
fn bundled_ort(gpu_dir: &Path) -> Option<PathBuf> {
    let capi = gpu_dir.join("onnxruntime").join("capi");
    let mut found: Vec<PathBuf> = std::fs::read_dir(capi)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix("libonnxruntime.so."))
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
        })
        .collect();
    found.sort();
    found.pop()
}

/// Bibliothèques ONNX Runtime à essayer, dans l'ordre : `ORT_DYLIB_PATH`, celle de
/// `grain gpu install`, puis les emplacements du système.
fn ort_candidates(env_path: Option<String>, gpu_dir: &Path) -> Vec<String> {
    if let Some(p) = env_path.filter(|p| !p.is_empty()) {
        return vec![p];
    }
    let mut v: Vec<String> = bundled_ort(gpu_dir).into_iter().map(|p| p.to_string_lossy().into_owned()).collect();
    v.extend(SEARCH.iter().map(|s| (*s).to_string()));
    v
}

/// Emplacements possibles du plugin WebGPU, du plus précis au plus général.
fn plugin_candidates(explicit: Option<PathBuf>, ort_path: &Path, gpu_dir: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = explicit.filter(|p| !p.as_os_str().is_empty()) {
        v.push(p);
    }
    if let Some(dir) = ort_path.parent() {
        // Installation système : à côté de libonnxruntime.
        v.push(dir.join(PLUGIN_FILE));
        // Roue pip : <site>/onnxruntime/capi/libonnxruntime.so.X → <site>/onnxruntime_ep_webgpu/.
        if let Some(site) = dir.parent().and_then(Path::parent) {
            v.push(site.join("onnxruntime_ep_webgpu").join(PLUGIN_FILE));
        }
    }
    v.push(gpu_dir.join("onnxruntime_ep_webgpu").join(PLUGIN_FILE));
    v.push(gpu_dir.join(PLUGIN_FILE));
    for d in ["/usr/lib", "/usr/lib64", "/usr/local/lib", "/usr/lib/onnxruntime"] {
        v.push(Path::new(d).join(PLUGIN_FILE));
    }
    v
}

/// Chemin du plugin WebGPU installé, s'il y en a un.
pub fn find_plugin(ort_path: &Path) -> Option<PathBuf> {
    let explicit = std::env::var_os("GRAIN_WEBGPU_LIB").map(PathBuf::from);
    plugin_candidates(explicit, ort_path, &gpu_dir()).into_iter().find(|p| p.is_file())
}

struct Runtime {
    path: PathBuf,
    version: String,
    env: Environment,
    /// Résultat de l'enregistrement du plugin WebGPU (fait au plus une fois).
    gpu: OnceLock<std::result::Result<(), String>>,
}

static INIT: OnceLock<std::result::Result<Runtime, String>> = OnceLock::new();

fn runtime() -> Result<&'static Runtime> {
    INIT.get_or_init(init_inner).as_ref().map_err(|e| Error::Runtime(e.clone()))
}

/// Charge et vérifie ONNX Runtime ; rend son chemin et sa version. Se fait une seule fois.
pub fn init_runtime() -> Result<(PathBuf, String)> {
    runtime().map(|r| (r.path.clone(), r.version.clone()))
}

fn hint() -> &'static str {
    tr!(
        "Install ONNX Runtime (Arch: `sudo pacman -S onnxruntime`, or `grain gpu install`) \
         or point to its library with the ORT_DYLIB_PATH variable.",
        "Installez ONNX Runtime (Arch : `sudo pacman -S onnxruntime`, ou `grain gpu install`) \
         ou indiquez sa bibliothèque avec la variable ORT_DYLIB_PATH."
    )
}

fn init_inner() -> std::result::Result<Runtime, String> {
    let candidates = ort_candidates(std::env::var("ORT_DYLIB_PATH").ok(), &gpu_dir());
    let (path, version) = probe(&candidates)?;
    let c = path.clone();
    let env = catch_unwind(AssertUnwindSafe(|| -> std::result::Result<Environment, String> {
        ort::init_from(&c).map_err(|e| e.to_string())?.build().map_err(|e| e.to_string())
    }))
    .map_err(|_| trf!("cannot load ONNX Runtime ({})", "chargement d'ONNX Runtime ({}) impossible", path.display()))?
    .map_err(|e| trf!("ONNX Runtime initialization: {e}", "initialisation d'ONNX Runtime : {e}"))?;
    Ok(Runtime { path, version, env, gpu: OnceLock::new() })
}

/// Cherche parmi `candidates` une bibliothèque ONNX Runtime assez récente ; rend son chemin et
/// sa version. Ne touche pas à `ort`.
fn probe(candidates: &[String]) -> std::result::Result<(PathBuf, String), String> {
    let mut last_err = String::from(tr!("no path to try", "aucun chemin à essayer"));
    for c in candidates {
        // SAFETY : on ne fait que charger la bibliothèque et lire deux symboles C documentés.
        let lib = match unsafe { libloading::Library::new(c) } {
            Ok(l) => l,
            Err(e) => {
                last_err = trf!("{c}: {e}", "{c} : {e}");
                continue;
            }
        };
        let version = unsafe {
            let getter: libloading::Symbol<unsafe extern "C" fn() -> *const OrtApiBase> =
                match lib.get(b"OrtGetApiBase") {
                    Ok(g) => g,
                    Err(e) => {
                        last_err = trf!("{c} is not ONNX Runtime: {e}", "{c} n'est pas ONNX Runtime : {e}");
                        continue;
                    }
                };
            let base = getter();
            if base.is_null() {
                last_err = trf!("{c}: OrtGetApiBase returned NULL", "{c} : OrtGetApiBase a rendu NULL");
                continue;
            }
            let _ = (*base).get_api; // lu par ort ; on ne s'en sert pas ici
            CStr::from_ptr(((*base).get_version_string)()).to_string_lossy().into_owned()
        };
        let minor = minor_of(&version);
        if minor < required_minor() {
            return Err(trf!(
                "ONNX Runtime {version} ({c}) is too old: Grain needs at least 1.{}. {}",
                "ONNX Runtime {version} ({c}) est trop ancien : Grain demande au moins 1.{}. {}",
                required_minor(),
                hint()
            ));
        }
        return Ok((PathBuf::from(c), version));
    }
    Err(trf!("ONNX Runtime not found ({last_err}). {}", "ONNX Runtime introuvable ({last_err}). {}", hint()))
}

fn minor_of(version: &str) -> u32 {
    version.split('.').nth(1).and_then(|m| m.parse::<u32>().ok()).unwrap_or(0)
}

fn gpu_hint() -> &'static str {
    tr!(
        "Install the plugin with `grain gpu install` (or `pip install onnxruntime \
         onnxruntime-ep-webgpu`, then GRAIN_WEBGPU_LIB and ORT_DYLIB_PATH).",
        "Installez le plugin avec `grain gpu install` (ou `pip install onnxruntime \
         onnxruntime-ep-webgpu`, puis GRAIN_WEBGPU_LIB et ORT_DYLIB_PATH)."
    )
}

/// Enregistre le plugin WebGPU auprès d'ONNX Runtime (une seule fois par processus).
fn register_gpu(rt: &Runtime) -> std::result::Result<(), String> {
    rt.gpu
        .get_or_init(|| {
            if minor_of(&rt.version) < GPU_MIN_MINOR {
                return Err(trf!(
                    "ONNX Runtime {} is too old for the GPU (1.{GPU_MIN_MINOR}.4 at least). {}",
                    "ONNX Runtime {} est trop ancien pour le GPU (1.{GPU_MIN_MINOR}.4 au moins). {}",
                    rt.version,
                    gpu_hint()
                ));
            }
            let plugin = find_plugin(&rt.path).ok_or_else(|| {
                trf!(
                    "WebGPU plugin not found ({PLUGIN_FILE}). {}",
                    "plugin WebGPU introuvable ({PLUGIN_FILE}). {}",
                    gpu_hint()
                )
            })?;
            catch_unwind(AssertUnwindSafe(|| rt.env.register_ep_library("webgpu", &plugin)))
                .map_err(|_| {
                    trf!(
                        "the WebGPU plugin ({}) crashed while loading",
                        "le plugin WebGPU ({}) a planté au chargement",
                        plugin.display()
                    )
                })?
                .map_err(|e| trf!("WebGPU plugin {}: {e}", "plugin WebGPU {} : {e}", plugin.display()))
        })
        .clone()
}

/// Le GPU que Dawn expose, s'il y en a un.
fn pick_gpu(rt: &Runtime) -> std::result::Result<ort::device::Device<'_>, String> {
    register_gpu(rt)?;
    rt.env
        .devices()
        .find(|d| {
            d.ep().is_ok_and(|e| e.to_ascii_lowercase().contains("webgpu"))
                && d.hardware_device().ty() == DeviceType::GPU
        })
        .ok_or_else(|| {
            tr!(
                "the WebGPU plugin sees no graphics card (no Vulkan driver? try \
                 `vulkaninfo --summary`; on Arch: vulkan-icd-loader and vulkan-radeon)",
                "le plugin WebGPU ne voit aucune carte graphique (pilote Vulkan absent ? essayez \
                 `vulkaninfo --summary` ; sous Arch : vulkan-icd-loader et vulkan-radeon)"
            )
            .to_string()
        })
}

/// `Ok(())` si un GPU est utilisable pour les réseaux ; sinon la raison, lisible.
pub fn gpu_check() -> std::result::Result<(), String> {
    let rt = runtime().map_err(|e| e.to_string())?;
    pick_gpu(rt).map(|_| ())
}

/// Un modèle ONNX prêt à tourner.
pub struct OnnxModel {
    session: Mutex<Session>,
    input_name: String,
    static_tile: Option<usize>,
    backend: Backend,
    fallback: Option<String>,
    pub path: PathBuf,
}

fn to_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Model(trf!("{what}: {e}", "{what} : {e}"))
}

/// Crée la session : sur le GPU `gpu` s'il est donné, sinon sur le processeur.
fn build_session(
    rt: &Runtime,
    path: &Path,
    threads: Option<usize>,
    gpu: Option<ort::device::Device<'_>>,
) -> Result<Session> {
    catch_unwind(AssertUnwindSafe(|| -> ort::Result<Session> {
        let mut b = Session::builder(&rt.env)?.with_optimization_level(GraphOptimizationLevel::Level3)?;
        match gpu {
            Some(dev) => b = b.with_devices([dev], None)?,
            None => {
                if let Some(t) = threads.filter(|&t| t > 0) {
                    b = b.with_intra_threads(t)?;
                }
            }
        }
        b.commit_from_file(path)
    }))
    .map_err(|_| {
        Error::Runtime(
            tr!("ONNX Runtime failed while loading the model", "ONNX Runtime a échoué au chargement du modèle").into(),
        )
    })?
    .map_err(|e| to_err(tr!("reading the model", "lecture du modèle"), e))
}

impl OnnxModel {
    /// Charge `path`. `threads` = nombre de fils de calcul sur le processeur (`None` : laisser
    /// ONNX Runtime choisir) ; `device` = où calculer.
    pub fn load(path: &Path, threads: Option<usize>, device: Device) -> Result<Self> {
        let rt = runtime()?;
        if !path.is_file() {
            return Err(Error::Model(trf!("model not found: {}", "modèle introuvable : {}", path.display())));
        }
        let mut fallback = None;
        let mut loaded: Option<(Session, Backend)> = None;
        if device != Device::Cpu {
            let attempt =
                pick_gpu(rt).and_then(|dev| build_session(rt, path, threads, Some(dev)).map_err(|e| e.to_string()));
            match attempt {
                Ok(s) => loaded = Some((s, Backend::Gpu)),
                Err(e) if device == Device::Gpu => {
                    return Err(Error::Runtime(trf!("GPU unavailable: {e}", "GPU indisponible : {e}")));
                }
                Err(e) => fallback = Some(e),
            }
        }
        let (session, backend) = match loaded {
            Some(l) => l,
            None => (build_session(rt, path, threads, None)?, Backend::Cpu),
        };

        let input = session
            .inputs()
            .first()
            .ok_or_else(|| Error::Model(tr!("the model has no input", "le modèle n'a aucune entrée").into()))?;
        let static_tile = match input.dtype() {
            ValueType::Tensor { shape, .. } => {
                if shape.len() != 4 || shape[1] != 3 {
                    return Err(Error::Model(trf!(
                        "expected input [1, 3, H, W], the model declares {:?}",
                        "entrée attendue [1, 3, H, W], le modèle déclare {:?}",
                        shape.iter().collect::<Vec<_>>()
                    )));
                }
                (shape[2] > 0 && shape[2] == shape[3]).then(|| shape[2] as usize)
            }
            _ => {
                return Err(Error::Model(
                    tr!("the model input is not a tensor", "l'entrée du modèle n'est pas un tenseur").into(),
                ));
            }
        };
        let input_name = input.name().to_string();
        Ok(Self { input_name, session: Mutex::new(session), static_tile, backend, fallback, path: path.to_path_buf() })
    }

    /// Côté de tuile imposé par le graphe (graphe exporté à taille fixe), s'il y en a un.
    pub fn static_tile(&self) -> Option<usize> {
        self.static_tile
    }

    /// Ce sur quoi le modèle tourne réellement.
    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    /// Pourquoi le GPU n'a pas été utilisé, en mode [`Device::Auto`].
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback.as_deref()
    }
}

impl TileModel for OnnxModel {
    fn infer(&self, chw: &[f32], tile: usize) -> Result<Vec<f32>> {
        let tensor = Tensor::from_array(([1usize, 3, tile, tile], chw.to_vec().into_boxed_slice()))
            .map_err(|e| to_err(tr!("creating the input tensor", "création du tenseur d'entrée"), e))?;
        let mut session = self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let outputs = session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|e| to_err(tr!("inference", "inférence"), e))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| to_err(tr!("reading the output", "lecture de la sortie"), e))?;
        if data.len() != 3 * tile * tile {
            return Err(Error::Model(trf!(
                "output of shape {:?}, expected [1, 3, {tile}, {tile}] (does the model change the size?)",
                "sortie de forme {:?}, attendu [1, 3, {tile}, {tile}] (le modèle change-t-il la taille ?)",
                shape.iter().collect::<Vec<_>>()
            )));
        }
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_round_trip() {
        assert_eq!(Device::parse("Auto"), Some(Device::Auto));
        assert_eq!(Device::parse(" gpu "), Some(Device::Gpu));
        assert_eq!(Device::parse("CPU"), Some(Device::Cpu));
        assert_eq!(Device::parse("vulkan"), None);
        assert_eq!(Device::default(), Device::Auto);
    }

    #[test]
    fn gpu_directory_follows_the_documented_order() {
        let h = Some(PathBuf::from("/home/u"));
        assert_eq!(gpu_dir_from(Some("/g".into()), Some("/x".into()), h.clone()), PathBuf::from("/g"));
        assert_eq!(gpu_dir_from(None, Some("/x".into()), h.clone()), PathBuf::from("/x/grain/gpu"));
        assert_eq!(gpu_dir_from(None, Some("rel".into()), h.clone()), PathBuf::from("/home/u/.local/share/grain/gpu"));
        assert_eq!(gpu_dir_from(Some("".into()), None, h), PathBuf::from("/home/u/.local/share/grain/gpu"));
    }

    #[test]
    fn the_bundled_runtime_is_found_in_a_pip_layout_and_ranks_before_the_system() {
        let dir = std::env::temp_dir().join(format!("grain_gpu_dir_{}", std::process::id()));
        let capi = dir.join("onnxruntime/capi");
        std::fs::create_dir_all(&capi).unwrap();
        for f in [
            "libonnxruntime.so.1.31.1",
            "libonnxruntime_providers_shared.so",
            "onnxruntime_pybind11_state.so",
            "libonnxruntime.so.txt",
        ] {
            std::fs::write(capi.join(f), b"x").unwrap();
        }
        assert_eq!(bundled_ort(&dir), Some(capi.join("libonnxruntime.so.1.31.1")));
        let c = ort_candidates(None, &dir);
        assert_eq!(c[0], capi.join("libonnxruntime.so.1.31.1").to_string_lossy());
        assert_eq!(c[1], "libonnxruntime.so", "le système vient ensuite");
        // ORT_DYLIB_PATH l'emporte sur tout, et une valeur vide est ignorée.
        assert_eq!(ort_candidates(Some("/mon/libort.so".into()), &dir), vec!["/mon/libort.so".to_string()]);
        assert_eq!(ort_candidates(Some(String::new()), &dir)[0], c[0]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(bundled_ort(&dir), None);
    }

    #[test]
    fn the_webgpu_plugin_is_searched_next_to_the_runtime_then_in_the_bundle() {
        let ort = Path::new("/venv/lib/python3.13/site-packages/onnxruntime/capi/libonnxruntime.so.1.31.1");
        let c = plugin_candidates(Some("/ici/plugin.so".into()), ort, Path::new("/g"));
        assert_eq!(c[0], PathBuf::from("/ici/plugin.so"), "la variable explicite d'abord");
        assert!(c.contains(&PathBuf::from(
            "/venv/lib/python3.13/site-packages/onnxruntime_ep_webgpu/libonnxruntime_providers_webgpu.so"
        )));
        assert!(c.contains(&PathBuf::from("/g/onnxruntime_ep_webgpu/libonnxruntime_providers_webgpu.so")));
        assert!(c.contains(&PathBuf::from("/usr/lib/libonnxruntime_providers_webgpu.so")));
        // Une bibliothèque donnée sans dossier ne fait pas planter la recherche.
        assert!(!plugin_candidates(None, Path::new("libonnxruntime.so"), Path::new("/g")).is_empty());
    }

    #[test]
    fn a_runtime_too_old_for_the_plugin_is_reported_before_trying_to_load_it() {
        assert_eq!(minor_of("1.31.1"), 31);
        assert_eq!(minor_of("1.22.0"), 22);
        assert_eq!(minor_of("n'importe quoi"), 0);
        assert!(minor_of("1.23.2") < GPU_MIN_MINOR);
    }

    #[test]
    fn a_missing_library_gives_an_actionable_message() {
        let e = probe(&["/nulle/part/libonnxruntime.so".to_string()]).unwrap_err();
        assert!(e.contains("not found") && e.contains("pacman -S onnxruntime"), "{e}");
        let e = probe(&[]).unwrap_err();
        assert!(e.contains("not found"), "{e}");
    }

    #[test]
    fn a_library_that_is_not_onnx_runtime_is_rejected() {
        // libc est chargeable partout mais n'exporte pas OrtGetApiBase.
        let e = probe(&["libc.so.6".to_string()]).unwrap_err();
        assert!(e.contains("is not ONNX Runtime"), "{e}");
    }
}
