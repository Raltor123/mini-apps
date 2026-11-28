//! Logique de l'application, sans aucune dépendance à l'interface : ouvrir, enregistrer,
//! recadrer, coller, lancer un débruitage. Tout ce qui s'y passe se teste sans fenêtre.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use grain_core::{Anchor, Document, LayerId, Rect, RgbaImage, Transform};
use grain_core::{tr, trf};
use grain_denoise::{Hooks, JpegModel, Params, Post, Preset};
use grain_io::clipboard::Backend;
use grain_io::{LoadedImage, SaveOptions};

use crate::jobs::Job;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Move,
    Crop,
}

/// Moteur de débruitage choisi dans la boîte de dialogue.
#[derive(Clone, Debug, PartialEq)]
pub enum Engine {
    /// Moteur classique : déblocage JPEG, moyennes non locales, chrominance guidée.
    Classic,
    /// Réseau de neurones ONNX (voir la crate `grain-nn`).
    Network(grain_nn::ModelRef),
}

/// Réglages de la boîte de dialogue de débruitage.
#[derive(Clone, Debug, PartialEq)]
pub struct DenoiseOptions {
    pub engine: Engine,
    /// Réseau : relevé d'exposition avant le réseau (défait après).
    pub net_pre_lift: grain_nn::PreLift,
    /// Réseau : 0 = image d'origine, 1 = sortie du réseau.
    pub net_blend: f32,
    /// Réseau : retirer d'abord les blocs JPEG (déblocage seul, sans lissage).
    pub net_deblock: bool,
    /// Réseau : processeur, GPU (Vulkan) ou l'un puis l'autre.
    pub net_device: grain_nn::Device,
    pub preset: Preset,
    pub strength: f32,
    pub chroma: f32,
    pub detail: f32,
    /// Qualité JPEG supposée quand le fichier n'en dit rien (`None` : pas de déblocage).
    pub assume_qf: Option<u32>,
    pub lift_ev: f32,
    pub grain: f32,
}

impl DenoiseOptions {
    pub fn from_preset(preset: Preset) -> Self {
        let p = Params::preset(preset);
        Self {
            engine: Engine::Classic,
            net_pre_lift: grain_nn::PreLift::Auto,
            net_blend: 1.0,
            net_deblock: true,
            net_device: grain_nn::Device::Auto,
            preset,
            strength: p.strength,
            chroma: p.chroma,
            detail: p.detail,
            assume_qf: None,
            lift_ev: 0.0,
            grain: 0.0,
        }
    }

    fn params(&self, model: Option<JpegModel>) -> Params {
        let mut p = Params::preset(self.preset);
        p.strength = self.strength;
        p.chroma = self.chroma;
        p.detail = self.detail;
        p.jpeg = model.or_else(|| self.assume_qf.map(JpegModel::from_quality));
        p
    }
}

impl Default for DenoiseOptions {
    fn default() -> Self {
        Self::from_preset(Preset::Balanced)
    }
}

pub enum JobOutput {
    Denoised { layer: LayerId, image: RgbaImage },
    ClipboardNew(LoadedImage),
    ClipboardLayer(LoadedImage),
    Copied,
}

pub struct Notice {
    pub text: String,
    pub error: bool,
}

pub struct AppState {
    pub doc: Document,
    /// Fichier OpenRaster auquel « Enregistrer » écrit.
    pub path: Option<PathBuf>,
    saved_version: u64,
    pub active: Option<LayerId>,
    pub tool: Tool,
    /// Sélection de recadrage, en coordonnées du monde.
    pub selection: Option<Rect>,
    /// Ce qu'on sait de la compression JPEG des pixels de certains calques.
    models: HashMap<LayerId, JpegModel>,
    pub job: Option<Job<JobOutput>>,
    pub notice: Option<Notice>,
    /// Incrémenté à chaque remplacement du document (ouvrir, nouveau) : la vue se recadre.
    pub generation: u64,
}

fn stem(path: &Path) -> String {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or(tr!("Layer", "Calque")).to_owned()
}

fn is_ora(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ora"))
}

impl AppState {
    pub fn new() -> Self {
        let doc = Document::new(1280, 720, Some([255, 255, 255, 255])).expect("taille par défaut valide");
        let active = doc.layers().last().map(|l| l.id);
        Self {
            saved_version: doc.version(),
            doc,
            path: None,
            active,
            tool: Tool::Move,
            selection: None,
            models: HashMap::new(),
            job: None,
            notice: None,
            generation: 0,
        }
    }

    fn info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { text: text.into(), error: false });
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { text: text.into(), error: true });
    }

    pub fn is_dirty(&self) -> bool {
        self.doc.version() != self.saved_version
    }

    pub fn title(&self) -> String {
        let name = self.path.as_ref().map_or(tr!("Untitled", "Sans titre").to_owned(), |p| stem(p));
        format!("{}{} — Grain", name, if self.is_dirty() { " •" } else { "" })
    }

    fn replace_document(&mut self, doc: Document, path: Option<PathBuf>, model: Option<JpegModel>) {
        self.active = doc.layers().last().map(|l| l.id);
        self.models.clear();
        if let (Some(m), Some(l)) = (model, doc.layers().first()) {
            self.models.insert(l.id, m);
        }
        self.saved_version = doc.version();
        self.doc = doc;
        self.path = path;
        self.selection = None;
        self.generation += 1;
    }

    // ------------------------------------------------------------ fichiers

    fn read_any(path: &Path) -> Result<(Document, Option<JpegModel>), String> {
        if is_ora(path) {
            return grain_io::load_document(path).map(|d| (d, None)).map_err(|e| e.to_string());
        }
        let l = grain_io::load_image(path).map_err(|e| e.to_string())?;
        let model = l.jpeg.as_ref().and_then(|j| {
            Some(JpegModel::from_tables(*j.luma_table()?, j.chroma_table().copied(), j.subsampling() == "4:2:0"))
        });
        let mut doc = Document::from_image(&l.image, &stem(path)).map_err(|e| e.to_string())?;
        doc.set_icc(l.icc);
        Ok((doc, model))
    }

    pub fn open_path(&mut self, path: &Path) {
        match Self::read_any(path) {
            Ok((doc, model)) => {
                // Une image ordinaire n'est pas un projet : « Enregistrer » demandera un nom .ora.
                let project = is_ora(path).then(|| path.to_owned());
                let msg =
                    trf!("“{}” opened: {} × {}", "« {} » ouvert : {} × {}", stem(path), doc.canvas().w, doc.canvas().h);
                self.replace_document(doc, project, model);
                self.info(msg);
            }
            Err(e) => self.fail(trf!("Cannot open {}: {e}", "Impossible d'ouvrir {} : {e}", path.display())),
        }
    }

    /// Enregistre sous `path` : `.ora` garde les calques et devient le fichier courant ;
    /// les autres formats reçoivent l'image aplatie (export).
    pub fn save_to(&mut self, path: &Path) {
        match grain_io::save_document(path, &self.doc, &SaveOptions::default()) {
            Ok(()) => {
                if is_ora(path) {
                    self.path = Some(path.to_owned());
                    self.saved_version = self.doc.version();
                }
                self.info(trf!("Saved: {}", "Enregistré : {}", path.display()));
            }
            Err(e) => self.fail(trf!("Save failed: {e}", "Échec de l'enregistrement : {e}")),
        }
    }

    /// Chemin de « Enregistrer », s'il y en a un.
    pub fn save_target(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    // ------------------------------------------------------------ documents et calques

    pub fn new_document(&mut self, width: u32, height: u32, background: [u8; 4]) {
        match Document::new(width, height, Some(background)) {
            Ok(doc) => {
                self.replace_document(doc, None, None);
                self.info(trf!("New image {width} × {height}", "Nouvelle image {width} × {height}"));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn add_layer_from_image(&mut self, img: &RgbaImage, name: &str) {
        match self.doc.add_layer_from_image(img, name, None) {
            Ok(id) => self.active = Some(id),
            Err(e) => self.fail(e.to_string()),
        }
    }

    fn check_active(&mut self) -> Option<LayerId> {
        let id = self.active.filter(|&id| self.doc.layer(id).is_some());
        if id.is_none() {
            self.fail(tr!("No active layer", "Aucun calque actif"));
        }
        id
    }

    pub fn new_layer(&mut self) {
        match self.doc.add_empty_layer(tr!("Layer", "Calque")) {
            Ok(id) => self.active = Some(id),
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn flatten(&mut self) {
        match self.doc.flatten() {
            Ok(id) => {
                self.active = Some(id);
                self.models.clear();
                self.info(tr!("Image flattened", "Image aplatie"));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn delete_active(&mut self) {
        let Some(id) = self.check_active() else { return };
        let idx = self.doc.index_of(id).unwrap_or(0);
        match self.doc.delete_layer(id) {
            Ok(()) => {
                let n = self.doc.layers().len();
                self.active = (n > 0).then(|| self.doc.layers()[idx.min(n - 1)].id);
                self.models.remove(&id);
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn duplicate_active(&mut self) {
        let Some(id) = self.check_active() else { return };
        match self.doc.duplicate_layer(id) {
            Ok(new) => self.active = Some(new),
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn move_active(&mut self, up: bool) {
        let Some(id) = self.check_active() else { return };
        let Ok(i) = self.doc.index_of(id) else { return };
        let to = if up { i + 1 } else { i.wrapping_sub(1) };
        if to < self.doc.layers().len()
            && let Err(e) = self.doc.move_layer(id, to)
        {
            self.fail(e.to_string());
        }
    }

    pub fn undo(&mut self) {
        if self.doc.undo() {
            self.after_history_change();
        }
    }

    pub fn redo(&mut self) {
        if self.doc.redo() {
            self.after_history_change();
        }
    }

    fn after_history_change(&mut self) {
        if self.active.is_none_or(|id| self.doc.layer(id).is_none()) {
            self.active = self.doc.layers().last().map(|l| l.id);
        }
        self.selection = None;
    }

    // ------------------------------------------------------------ image entière

    /// Applique la sélection comme nouveau cadre.
    pub fn apply_crop(&mut self, delete_outside: bool) {
        let Some(r) = self.selection else {
            self.fail(tr!("No selection to crop to", "Aucune sélection à recadrer"));
            return;
        };
        match self.doc.crop(r, delete_outside) {
            Ok(()) => {
                if delete_outside {
                    self.models.clear(); // la grille 8×8 n'est plus alignée
                }
                self.selection = None;
                self.info(trf!("Cropped: {} × {}", "Recadré : {} × {}", r.w, r.h));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn resize_image(&mut self, w: u32, h: u32) {
        match self.doc.resize_image(w, h) {
            Ok(()) => {
                self.models.clear();
                self.info(trf!("Image resized: {w} × {h}", "Image redimensionnée : {w} × {h}"));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn resize_canvas(&mut self, w: u32, h: u32, anchor: Anchor) {
        match self.doc.resize_canvas(w, h, anchor) {
            Ok(()) => self.info(trf!("Canvas: {w} × {h}", "Canevas : {w} × {h}")),
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Tourne ou retourne toute l'image.
    pub fn transform_image(&mut self, t: Transform) {
        // Un débruitage en cours rendrait un calque dans l'ancienne orientation.
        if self.busy() {
            self.fail(tr!("Wait for the current task to finish", "Attendez la fin de la tâche en cours"));
            return;
        }
        match self.doc.transform_image(t) {
            Ok(()) => {
                // La grille 8×8 et le sous-échantillonnage du JPEG ne correspondent plus aux pixels.
                self.models.clear();
                self.selection = None;
                let c = self.doc.canvas();
                self.info(trf!("{}: {} × {}", "{} : {} × {}", t.label(), c.w, c.h));
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    // ------------------------------------------------------------ tâches

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn start(&mut self, job: Job<JobOutput>) {
        self.job = Some(job);
        self.notice = None;
    }

    /// Qualité JPEG connue pour le calque actif, ou `None`.
    pub fn known_model(&self) -> Option<&JpegModel> {
        self.active.and_then(|id| self.models.get(&id))
    }

    pub fn start_denoise(&mut self, opts: &DenoiseOptions) {
        if self.busy() {
            return;
        }
        let Some(id) = self.check_active() else { return };
        let Some(layer) = self.doc.layer(id) else { return };
        if layer.props.locked {
            self.fail(tr!("The layer is locked", "Le calque est verrouillé"));
            return;
        }
        let image = layer.raster.to_image();
        let post = Post { lift_ev: opts.lift_ev, grain: opts.grain, dither: opts.lift_ev > 0.0, ..Post::default() };
        if let Engine::Network(model) = &opts.engine {
            // Échec rapide et lisible (modèle absent, ONNX Runtime absent) avant de lancer le fil.
            if let Err(e) = grain_nn::resolve(model).and(grain_nn::runtime::init_runtime().map(|_| ())) {
                self.fail(e.to_string());
                return;
            }
            // Passe classique réduite au déblocage JPEG : le réseau ne voit plus les blocs de 8 × 8
            // et les marches de quantification, qu'il prendrait pour du détail dans les noirs.
            let pre_pass = opts.net_deblock.then(|| {
                let mut q = Params::preset(opts.preset);
                q.strength = 0.0;
                q.chroma = 0.0;
                q.jpeg = self.models.get(&id).cloned().or_else(|| opts.assume_qf.map(JpegModel::from_quality));
                q
            });
            let params = grain_nn::NnParams {
                model: model.clone(),
                pre_lift: opts.net_pre_lift,
                strength: opts.net_blend,
                device: opts.net_device,
                pre_pass,
                ..grain_nn::NnParams::default()
            };
            self.start(Job::spawn(tr!("Denoising (neural network)", "Débruitage (réseau de neurones)"), move |ctl| {
                ctl.set_stage(tr!("Loading the model", "Chargement du modèle"));
                let what = std::sync::Mutex::new(String::from(tr!("Neural network", "Réseau de neurones")));
                let on_backend = |b: &grain_nn::Backend, _why: Option<&str>| {
                    *what.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                        trf!("Neural network ({})", "Réseau de neurones ({})", b.label());
                };
                let progress = |done: usize, total: usize| {
                    let what = what.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                    ctl.set_stage(&trf!("{what}: tile {done} of {total}", "{what} : tuile {done} sur {total}"));
                };
                let hooks = grain_nn::NnHooks {
                    progress: Some(&progress),
                    cancel: Some(ctl.cancel_flag()),
                    on_backend: Some(&on_backend),
                };
                let out = grain_nn::denoise(&image, &params, &hooks).map_err(|e| e.to_string())?;
                Ok(JobOutput::Denoised { layer: id, image: out.to_rgba8(&post) })
            }));
            return;
        }
        let params = opts.params(self.models.get(&id).cloned());
        self.start(Job::spawn(tr!("Denoising", "Débruitage"), move |ctl| {
            let on_stage = |s: grain_denoise::Stage| ctl.set_stage(s.label());
            let hooks = Hooks { on_stage: Some(&on_stage), cancel: Some(ctl.cancel_flag()) };
            let out = grain_denoise::denoise(&image, &params, &hooks).map_err(|e| e.to_string())?;
            Ok(JobOutput::Denoised { layer: id, image: out.to_rgba8(&post) })
        }));
    }

    fn clipboard_job(&mut self, label: &str, new_doc: bool) {
        if self.busy() {
            return;
        }
        self.start(Job::spawn(label, move |_| {
            let l = Backend::detect().read_image().map_err(|e| e.to_string())?;
            Ok(if new_doc { JobOutput::ClipboardNew(l) } else { JobOutput::ClipboardLayer(l) })
        }));
    }

    pub fn paste_as_layer(&mut self) {
        self.clipboard_job(tr!("Reading the clipboard", "Lecture du presse-papiers"), false);
    }

    pub fn new_from_clipboard(&mut self) {
        self.clipboard_job(tr!("Reading the clipboard", "Lecture du presse-papiers"), true);
    }

    pub fn copy_to_clipboard(&mut self) {
        if self.busy() {
            return;
        }
        match self.doc.render() {
            Ok(img) => {
                self.start(Job::spawn(tr!("Copying to the clipboard", "Copie dans le presse-papiers"), move |_| {
                    Backend::detect().write_image(&img).map_err(|e| e.to_string())?;
                    Ok(JobOutput::Copied)
                }))
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub fn cancel_job(&mut self) {
        if let Some(j) = &self.job {
            j.cancel();
        }
    }

    /// À appeler à chaque image : termine la tâche si elle est finie. Rend vrai si le document a pu changer.
    pub fn poll_job(&mut self) -> bool {
        let Some(job) = &self.job else { return false };
        let Some(res) = job.poll() else { return false };
        let label = job.label.clone();
        self.job = None;
        match res {
            Ok(out) => self.finish(out),
            // Message d'annulation de grain-denoise ou grain-nn, dans l'une ou l'autre langue.
            Err(e) if e.contains("cancelled") || e.contains("annulée") => {
                self.info(trf!("{label}: cancelled", "{label} : annulé"))
            }
            Err(e) => self.fail(trf!("{label}: {e}", "{label} : {e}")),
        }
        true
    }

    fn finish(&mut self, out: JobOutput) {
        match out {
            JobOutput::Denoised { layer, image } => {
                match self.doc.replace_layer_image(layer, tr!("Denoising", "Débruitage"), &image, None) {
                    Ok(()) => {
                        self.models.remove(&layer);
                        self.info(tr!(
                            "Denoising done (Ctrl+Z to undo)",
                            "Débruitage terminé (Ctrl+Z pour revenir en arrière)"
                        ));
                    }
                    Err(e) => self.fail(e.to_string()),
                }
            }
            JobOutput::ClipboardNew(l) => match Document::from_image(&l.image, tr!("Clipboard", "Presse-papiers")) {
                Ok(mut doc) => {
                    doc.set_icc(l.icc);
                    let msg = trf!(
                        "New image from the clipboard: {} × {}",
                        "Nouvelle image depuis le presse-papiers : {} × {}",
                        doc.canvas().w,
                        doc.canvas().h
                    );
                    self.replace_document(doc, None, None);
                    self.info(msg);
                }
                Err(e) => self.fail(e.to_string()),
            },
            JobOutput::ClipboardLayer(l) => {
                self.add_layer_from_image(&l.image, tr!("Pasted", "Collage"));
                self.info(tr!("Pasted as a new layer", "Collé comme nouveau calque"));
            }
            JobOutput::Copied => self.info(tr!("Image copied to the clipboard", "Image copiée dans le presse-papiers")),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("grain-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    fn wait_job(s: &mut AppState) {
        let t = Instant::now();
        while s.busy() {
            s.poll_job();
            assert!(t.elapsed() < Duration::from_secs(20), "tâche trop longue");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn dark_jpeg(path: &Path) {
        let mut img = image::RgbImage::new(96, 64);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let n = ((x * 7919 + y * 104_729) % 4) as u8;
            *p = image::Rgb([6 + n, 5 + n / 2, 7 + n]);
        }
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 75).encode_image(&img).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn starts_with_a_white_canvas_and_an_active_layer() {
        let s = AppState::new();
        assert_eq!(s.doc.layers().len(), 1);
        assert!(s.active.is_some());
        assert!(!s.is_dirty());
        assert!(s.title().starts_with("Untitled"));
    }

    #[test]
    fn dirty_flag_follows_edits_and_saves() {
        let mut s = AppState::new();
        s.add_layer_from_image(&RgbaImage::filled(4, 4, [1, 2, 3, 255]).unwrap(), "x");
        assert!(s.is_dirty() && s.title().contains('•'));
        let path = tmp("proj.ora");
        s.save_to(&path);
        assert!(!s.is_dirty());
        assert_eq!(s.save_target(), Some(path.as_path()));
        s.undo();
        assert!(s.is_dirty());
        // Un export PNG ne fait pas oublier les modifications.
        s.save_to(&tmp("export.png"));
        assert!(s.is_dirty());
        assert_eq!(s.save_target(), Some(path.as_path()));
    }

    #[test]
    fn opening_a_jpeg_remembers_its_tables_and_denoise_uses_then_drops_them() {
        let path = tmp("nuit.jpg");
        dark_jpeg(&path);
        let mut s = AppState::new();
        s.open_path(&path);
        assert!(s.notice.as_ref().is_some_and(|n| !n.error), "{:?}", s.notice.as_ref().map(|n| &n.text));
        assert_eq!((s.doc.canvas().w, s.doc.canvas().h), (96, 64));
        assert!(s.known_model().is_some(), "les tables du JPEG doivent être retenues");
        assert!(s.save_target().is_none(), "une image ordinaire n'est pas un projet");

        s.start_denoise(&DenoiseOptions { lift_ev: 3.0, ..DenoiseOptions::default() });
        assert!(s.busy());
        wait_job(&mut s);
        assert!(s.notice.as_ref().is_some_and(|n| !n.error), "{:?}", s.notice.as_ref().map(|n| &n.text));
        assert!(s.known_model().is_none(), "après débruitage, les pixels ne sont plus ceux du JPEG");
        let lum = |s: &AppState| f64::from(s.doc.layers()[0].raster.pixel(40, 30)[1]);
        assert!(lum(&s) > 15.0, "image éclaircie, vu {}", lum(&s));
        assert_eq!(s.doc.undo_name(), Some("Denoising"));
        s.undo();
        assert!(lum(&s) < 12.0);
    }

    fn blur_fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../grain-nn/tests/data/blur3_t64.onnx")
    }

    #[test]
    fn network_denoise_with_a_missing_model_fails_readably_and_changes_nothing() {
        let mut s = AppState::new();
        s.new_document(64, 64, [20, 20, 20, 255]);
        let v = s.doc.version();
        s.start_denoise(&DenoiseOptions {
            engine: Engine::Network(grain_nn::ModelRef::File("/nulle/part/modele.onnx".into())),
            ..DenoiseOptions::default()
        });
        wait_job(&mut s);
        let n = s.notice.as_ref().expect("un message est attendu");
        assert!(n.error, "{}", n.text);
        assert!(n.text.contains("not found"), "{}", n.text);
        assert_eq!(s.doc.version(), v);
    }

    #[test]
    fn network_denoise_runs_through_the_job_and_is_one_undo_step() {
        // Nécessite libonnxruntime.so : sinon l'essai est ignoré (voir aussi grain-nn/tests/onnx.rs).
        if let Err(e) = grain_nn::runtime::init_runtime() {
            eprintln!("essai ignoré : {e}");
            return;
        }
        let path = tmp("reseau.jpg");
        dark_jpeg(&path);
        let mut s = AppState::new();
        s.open_path(&path);
        let before = s.doc.layers()[0].raster.pixel(40, 30);
        s.start_denoise(&DenoiseOptions {
            engine: Engine::Network(grain_nn::ModelRef::File(blur_fixture())),
            net_pre_lift: grain_nn::PreLift::Off,
            net_deblock: true,
            net_device: grain_nn::Device::Cpu,
            ..DenoiseOptions::default()
        });
        assert!(s.busy());
        wait_job(&mut s);
        let n = s.notice.as_ref().expect("un message est attendu");
        assert!(!n.error, "{}", n.text);
        assert_eq!(s.doc.undo_name(), Some("Denoising"));
        assert_ne!(s.doc.layers()[0].raster.pixel(40, 30), before, "le calque doit avoir changé");
        s.undo();
        assert_eq!(s.doc.layers()[0].raster.pixel(40, 30), before);
    }

    #[test]
    fn cancelling_a_denoise_leaves_the_document_untouched() {
        let mut s = AppState::new();
        s.new_document(1500, 1000, [20, 20, 20, 255]);
        let v = s.doc.version();
        s.start_denoise(&DenoiseOptions::default());
        s.cancel_job();
        wait_job(&mut s);
        assert_eq!(s.doc.version(), v);
        assert!(
            s.notice.as_ref().is_some_and(|n| n.text.contains("cancelled")),
            "{:?}",
            s.notice.as_ref().map(|n| &n.text)
        );
    }

    #[test]
    fn crop_uses_the_selection_and_clears_it() {
        let mut s = AppState::new();
        s.new_document(200, 100, [9, 9, 9, 255]);
        s.apply_crop(false);
        assert!(s.notice.as_ref().unwrap().error, "sans sélection : erreur lisible");
        s.selection = Some(Rect::new(10, 10, 50, 40));
        s.apply_crop(false);
        assert_eq!(s.doc.canvas(), Rect::new(10, 10, 50, 40));
        assert!(s.selection.is_none());
        s.undo();
        assert_eq!(s.doc.canvas(), Rect::new(0, 0, 200, 100));
    }

    #[test]
    fn rotating_swaps_the_canvas_and_drops_the_selection() {
        let mut s = AppState::new();
        s.new_document(200, 100, [9, 9, 9, 255]);
        s.selection = Some(Rect::new(10, 10, 50, 40));
        s.transform_image(Transform::RotateCcw);
        assert_eq!(s.doc.canvas(), Rect::new(0, 0, 100, 200));
        assert!(s.selection.is_none(), "la sélection ne désigne plus la même zone");
        assert!(!s.notice.as_ref().unwrap().error);
        s.transform_image(Transform::FlipHorizontal);
        s.undo();
        s.undo();
        assert_eq!(s.doc.canvas(), Rect::new(0, 0, 200, 100));
    }

    #[test]
    fn layer_operations_keep_a_valid_active_layer() {
        let mut s = AppState::new();
        s.add_layer_from_image(&RgbaImage::filled(4, 4, [1, 1, 1, 255]).unwrap(), "a");
        s.add_layer_from_image(&RgbaImage::filled(4, 4, [2, 2, 2, 255]).unwrap(), "b");
        assert_eq!(s.doc.layers().len(), 3);
        s.duplicate_active();
        assert_eq!(s.doc.layers().len(), 4);
        let top = s.active.unwrap();
        s.move_active(false);
        assert_eq!(s.doc.index_of(top).unwrap(), 2);
        s.move_active(true);
        s.move_active(true); // déjà tout en haut : sans effet
        assert_eq!(s.doc.index_of(top).unwrap(), 3);
        for _ in 0..4 {
            s.delete_active();
        }
        assert!(s.doc.layers().is_empty() && s.active.is_none());
        s.delete_active();
        assert!(s.notice.as_ref().unwrap().error);
        for _ in 0..4 {
            s.undo();
        }
        assert_eq!(s.doc.layers().len(), 4);
        assert!(s.active.is_some());
    }

    #[test]
    fn unreadable_files_give_a_message_and_keep_the_document() {
        let bad = tmp("pas-une-image.jpg");
        std::fs::write(&bad, b"hello").unwrap();
        let mut s = AppState::new();
        s.add_layer_from_image(&RgbaImage::filled(2, 2, [1, 1, 1, 255]).unwrap(), "a");
        s.open_path(&bad);
        assert!(s.notice.as_ref().unwrap().error);
        assert_eq!(s.doc.layers().len(), 2, "le document en cours est conservé");
        s.open_path(&tmp("absent.png"));
        assert!(s.notice.as_ref().unwrap().text.contains("absent.png"));
    }

    #[test]
    fn denoise_refuses_locked_layers() {
        let mut s = AppState::new();
        let id = s.active.unwrap();
        let mut p = s.doc.layer(id).unwrap().props.clone();
        p.locked = true;
        s.doc.set_layer_props(id, p).unwrap();
        s.start_denoise(&DenoiseOptions::default());
        assert!(!s.busy());
        assert!(s.notice.as_ref().unwrap().text.contains("locked"));
    }
}
