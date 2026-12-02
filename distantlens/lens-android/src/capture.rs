//! Capture vidéo sur Android : caméra (Camera2 du NDK) → encodeur H.264
//! matériel (MediaCodec). La caméra dessine directement dans la surface
//! d'entrée de l'encodeur : aucune image ne passe par le processeur.

use std::ffi::{CStr, CString, c_int, c_void};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use lens_core::{CameraInfo, Facing, Packet, StreamSettings};
use ndk_sys as sys;

use crate::source::{Running, Sink, VideoSource};

// ndk-sys déclare les fonctions de la caméra sans lier leur bibliothèque.
#[link(name = "camera2ndk")]
unsafe extern "C" {}

/// Format « privé » : celui que la caméra fournit à un encodeur vidéo.
const AIMAGE_FORMAT_PRIVATE: i32 = 0x22;
/// `MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface`.
const COLOR_FORMAT_SURFACE: i32 = 0x7F00_0789;
/// `AVCProfileBaseline` : décodable partout (openh264 côté ordinateur).
const AVC_PROFILE_BASELINE: i32 = 1;
const CONFIGURE_FLAG_ENCODE: u32 = 1;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;
const BUFFER_FLAG_CODEC_CONFIG: u32 = 2;
const BUFFER_FLAG_END_OF_STREAM: u32 = 4;
/// Intervalle entre deux images clés, en secondes (plus une à la demande).
const KEY_FRAME_INTERVAL_S: i32 = 2;
/// Attente maximale d'un morceau de vidéo, en microsecondes.
const DEQUEUE_TIMEOUT_US: i64 = 50_000;

fn ok(status: sys::camera_status_t, what: &str) -> Result<(), String> {
    if status.0 == 0 { Ok(()) } else { Err(format!("{what} : erreur caméra {}", status.0)) }
}

fn media_ok(status: sys::media_status_t, what: &str) -> Result<(), String> {
    if status.0 == 0 { Ok(()) } else { Err(format!("{what} : erreur MediaCodec {}", status.0)) }
}

struct Manager(*mut sys::ACameraManager);

impl Manager {
    fn new() -> Result<Manager, String> {
        let m = unsafe { sys::ACameraManager_create() };
        if m.is_null() { Err("ACameraManager_create".into()) } else { Ok(Manager(m)) }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        unsafe { sys::ACameraManager_delete(self.0) }
    }
}

/// Lit une entrée des caractéristiques d'une caméra.
unsafe fn entry(
    meta: *const sys::ACameraMetadata,
    tag: sys::acamera_metadata_tag,
) -> Option<sys::ACameraMetadata_const_entry> {
    let mut e: sys::ACameraMetadata_const_entry = unsafe { std::mem::zeroed() };
    let status = unsafe { sys::ACameraMetadata_getConstEntry(meta, tag.0, &mut e) };
    (status.0 == 0 && e.count > 0).then_some(e)
}

unsafe fn i32s(e: &sys::ACameraMetadata_const_entry) -> &[i32] {
    unsafe { std::slice::from_raw_parts(e.data.i32_, e.count as usize) }
}

/// Description d'une caméra, ou `None` si elle ne peut pas filmer pour un
/// encodeur (capteur de profondeur…).
fn describe(manager: &Manager, id: &CStr) -> Option<CameraInfo> {
    let mut meta = ptr::null_mut();
    let status = unsafe { sys::ACameraManager_getCameraCharacteristics(manager.0, id.as_ptr(), &mut meta) };
    if status.0 != 0 || meta.is_null() {
        return None;
    }
    type Tag = sys::acamera_metadata_tag;
    let info = unsafe {
        let facing = match entry(meta, Tag::ACAMERA_LENS_FACING).map(|e| *e.data.u8_) {
            Some(0) => Facing::Front,
            Some(1) => Facing::Back,
            _ => Facing::External,
        };
        let focal_mm = entry(meta, Tag::ACAMERA_LENS_INFO_AVAILABLE_FOCAL_LENGTHS).map_or(0.0, |e| *e.data.f);
        let orientation = entry(meta, Tag::ACAMERA_SENSOR_ORIENTATION).map_or(0, |e| *e.data.i32_ as u32);
        // Quadruplets (format, largeur, hauteur, entrée ?).
        let mut sizes: Vec<(u32, u32)> = entry(meta, Tag::ACAMERA_SCALER_AVAILABLE_STREAM_CONFIGURATIONS)
            .map(|e| {
                i32s(&e)
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|c| c[0] == AIMAGE_FORMAT_PRIVATE && c[3] == 0 && c[1] > 0 && c[2] > 0)
                    .map(|c| (c[1] as u32, c[2] as u32))
                    .collect()
            })
            .unwrap_or_default();
        sizes.sort_unstable_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)).then(b.0.cmp(&a.0)));
        sizes.dedup();
        let fps_ranges = entry(meta, Tag::ACAMERA_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
            .map(|e| i32s(&e).as_chunks::<2>().0.iter().map(|c| (c[0].max(0) as u32, c[1].max(0) as u32)).collect())
            .unwrap_or_default();
        sys::ACameraMetadata_free(meta);
        CameraInfo { id: id.to_string_lossy().into_owned(), facing, focal_mm, orientation, sizes, fps_ranges }
    };
    (!info.sizes.is_empty()).then_some(info)
}

/// Les caméras du téléphone que l'on peut utiliser.
fn list_cameras() -> Result<Vec<CameraInfo>, String> {
    let manager = Manager::new()?;
    let mut list = ptr::null_mut();
    ok(unsafe { sys::ACameraManager_getCameraIdList(manager.0, &mut list) }, "liste des caméras")?;
    let ids: Vec<CString> = unsafe {
        let l = &*list;
        let ids = (0..l.numCameras as usize).map(|i| CStr::from_ptr(*l.cameraIds.add(i)).to_owned()).collect();
        sys::ACameraManager_deleteCameraIdList(list);
        ids
    };
    Ok(ids.iter().filter_map(|id| describe(&manager, id)).collect())
}

/// Caméras du NDK.
pub struct NdkSource;

impl VideoSource for NdkSource {
    fn cameras(&self) -> Vec<CameraInfo> {
        list_cameras().map(lens_core::camera::distinct).unwrap_or_else(|e| {
            log::error!("{e}");
            vec![]
        })
    }

    fn start(&self, camera: &CameraInfo, settings: &StreamSettings, sink: Sink) -> Result<Box<dyn Running>, String> {
        Capture::start(camera, settings, sink).map(|c| Box::new(c) as Box<dyn Running>)
    }
}

struct CodecPtr(*mut sys::AMediaCodec);
// SAFETY : MediaCodec s'utilise depuis n'importe quel fil.
unsafe impl Send for CodecPtr {}

/// Capture en cours : s'arrête quand on la lâche.
struct Capture {
    manager: Option<Manager>,
    codec: *mut sys::AMediaCodec,
    window: *mut sys::ANativeWindow,
    device: *mut sys::ACameraDevice,
    container: *mut sys::ACaptureSessionOutputContainer,
    output: *mut sys::ACaptureSessionOutput,
    target: *mut sys::ACameraOutputTarget,
    request: *mut sys::ACaptureRequest,
    session: *mut sys::ACameraCaptureSession,
    // Lus par la caméra tant que l'appareil et la session sont ouverts.
    device_callbacks: Box<sys::ACameraDevice_StateCallbacks>,
    session_callbacks: Box<sys::ACameraCaptureSession_stateCallbacks>,
    /// Caméra déconnectée ou en erreur (prise par une autre appli…).
    failed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

// SAFETY : les objets du NDK s'utilisent depuis n'importe quel fil ; la
// capture n'est manipulée que par un fil à la fois.
unsafe impl Send for Capture {}

unsafe extern "C" fn on_disconnected(ctx: *mut c_void, _device: *mut sys::ACameraDevice) {
    log::warn!("caméra déconnectée");
    unsafe { (*(ctx as *const AtomicBool)).store(true, Ordering::Relaxed) };
}

unsafe extern "C" fn on_error(ctx: *mut c_void, _device: *mut sys::ACameraDevice, error: c_int) {
    log::error!("erreur de la caméra {error}");
    unsafe { (*(ctx as *const AtomicBool)).store(true, Ordering::Relaxed) };
}

unsafe extern "C" fn on_session_state(_ctx: *mut c_void, _session: *mut sys::ACameraCaptureSession) {}

impl Capture {
    fn start(cam: &CameraInfo, s: &StreamSettings, sink: Sink) -> Result<Capture, String> {
        let failed = Arc::new(AtomicBool::new(false));
        let ctx = Arc::as_ptr(&failed) as *mut c_void;
        let mut c = Capture {
            manager: None,
            codec: ptr::null_mut(),
            window: ptr::null_mut(),
            device: ptr::null_mut(),
            container: ptr::null_mut(),
            output: ptr::null_mut(),
            target: ptr::null_mut(),
            request: ptr::null_mut(),
            session: ptr::null_mut(),
            device_callbacks: Box::new(sys::ACameraDevice_StateCallbacks {
                context: ctx,
                onDisconnected: Some(on_disconnected),
                onError: Some(on_error),
            }),
            session_callbacks: Box::new(sys::ACameraCaptureSession_stateCallbacks {
                context: ctx,
                onClosed: Some(on_session_state),
                onReady: Some(on_session_state),
                onActive: Some(on_session_state),
            }),
            failed,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        };
        // En cas d'erreur, `c` est lâché et Drop libère ce qui a été créé.
        c.start_encoder(s)?;
        c.start_camera(cam, s)?;
        c.start_output(sink);
        log::info!(
            "capture : caméra {} · {}×{} · {} im/s · {} kbit/s",
            cam.id,
            s.width,
            s.height,
            s.fps,
            s.bitrate_kbps
        );
        Ok(c)
    }

    fn start_encoder(&mut self, s: &StreamSettings) -> Result<(), String> {
        unsafe {
            self.codec = sys::AMediaCodec_createEncoderByType(c"video/avc".as_ptr());
            if self.codec.is_null() {
                return Err("pas d'encodeur H.264".into());
            }
            let format = sys::AMediaFormat_new();
            sys::AMediaFormat_setString(format, c"mime".as_ptr(), c"video/avc".as_ptr());
            for (key, value) in [
                (c"width", s.width as i32),
                (c"height", s.height as i32),
                (c"bitrate", (s.bitrate_kbps * 1000) as i32),
                (c"frame-rate", s.fps as i32),
                (c"i-frame-interval", KEY_FRAME_INTERVAL_S),
                (c"color-format", COLOR_FORMAT_SURFACE),
                (c"profile", AVC_PROFILE_BASELINE),
                // Temps réel : l'encodeur passe avant le reste.
                (c"priority", 0),
                // SPS/PPS devant chaque image clé : l'ordinateur peut prendre
                // le flux en route.
                (c"prepend-sps-pps-to-idr-frames", 1),
            ] {
                sys::AMediaFormat_setInt32(format, key.as_ptr(), value);
            }
            let status =
                sys::AMediaCodec_configure(self.codec, format, ptr::null_mut(), ptr::null_mut(), CONFIGURE_FLAG_ENCODE);
            sys::AMediaFormat_delete(format);
            media_ok(status, "configuration de l'encodeur")?;
            media_ok(sys::AMediaCodec_createInputSurface(self.codec, &mut self.window), "surface de l'encodeur")?;
            media_ok(sys::AMediaCodec_start(self.codec), "démarrage de l'encodeur")?;
        }
        Ok(())
    }

    fn start_camera(&mut self, cam: &CameraInfo, s: &StreamSettings) -> Result<(), String> {
        let manager = Manager::new()?;
        let id = CString::new(cam.id.as_str()).map_err(|e| e.to_string())?;
        unsafe {
            ok(
                sys::ACameraManager_openCamera(manager.0, id.as_ptr(), &mut *self.device_callbacks, &mut self.device),
                "ouverture de la caméra",
            )?;
            self.manager = Some(manager);
            ok(sys::ACaptureSessionOutputContainer_create(&mut self.container), "sorties")?;
            ok(sys::ACaptureSessionOutput_create(self.window, &mut self.output), "sortie")?;
            ok(sys::ACaptureSessionOutputContainer_add(self.container, self.output), "sortie")?;
            ok(sys::ACameraOutputTarget_create(self.window, &mut self.target), "cible")?;
            ok(
                sys::ACameraDevice_createCaptureRequest(
                    self.device,
                    sys::ACameraDevice_request_template::TEMPLATE_RECORD,
                    &mut self.request,
                ),
                "requête",
            )?;
            ok(sys::ACaptureRequest_addTarget(self.request, self.target), "cible")?;
            let (min, max) = cam.fps_range_for(s.fps).unwrap_or((s.fps, s.fps));
            let range = [min as i32, max as i32];
            ok(
                sys::ACaptureRequest_setEntry_i32(
                    self.request,
                    sys::acamera_metadata_tag::ACAMERA_CONTROL_AE_TARGET_FPS_RANGE.0,
                    2,
                    range.as_ptr(),
                ),
                "cadence",
            )?;
            ok(
                sys::ACameraDevice_createCaptureSession(
                    self.device,
                    self.container,
                    &*self.session_callbacks,
                    &mut self.session,
                ),
                "session de capture",
            )?;
            let mut requests = [self.request];
            ok(
                sys::ACameraCaptureSession_setRepeatingRequest(
                    self.session,
                    ptr::null_mut(),
                    1,
                    requests.as_mut_ptr(),
                    ptr::null_mut(),
                ),
                "lancement de la capture",
            )?;
        }
        Ok(())
    }

    /// Fil qui relève la vidéo encodée et la passe à `sink`.
    fn start_output(&mut self, mut sink: Sink) {
        let codec = CodecPtr(self.codec);
        let stop = self.stop.clone();
        let failed = self.failed.clone();
        self.thread = Some(std::thread::spawn(move || {
            let codec = codec;
            while !stop.load(Ordering::Relaxed) {
                if failed.load(Ordering::Relaxed) {
                    sink(Err("la caméra a été coupée (prise par une autre appli ?)".into()));
                    break;
                }
                let mut info: sys::AMediaCodecBufferInfo = unsafe { std::mem::zeroed() };
                let idx = unsafe { sys::AMediaCodec_dequeueOutputBuffer(codec.0, &mut info, DEQUEUE_TIMEOUT_US) };
                if idx < 0 {
                    continue; // rien pour l'instant, ou changement de format
                }
                let mut size = 0usize;
                let buf = unsafe { sys::AMediaCodec_getOutputBuffer(codec.0, idx as usize, &mut size) };
                let (offset, len) = (info.offset.max(0) as usize, info.size.max(0) as usize);
                if !buf.is_null() && len > 0 && offset + len <= size {
                    let data = unsafe { std::slice::from_raw_parts(buf.add(offset), len) }.to_vec();
                    sink(Ok(Packet {
                        pts_us: info.presentationTimeUs.max(0) as u64,
                        config: info.flags & BUFFER_FLAG_CODEC_CONFIG != 0,
                        key: info.flags & BUFFER_FLAG_KEY_FRAME != 0,
                        data,
                    }));
                }
                unsafe { sys::AMediaCodec_releaseOutputBuffer(codec.0, idx as usize, false) };
                if info.flags & BUFFER_FLAG_END_OF_STREAM != 0 {
                    break;
                }
            }
        }));
    }
}

impl Capture {
    /// Paramètre de l'encodeur modifiable en cours de route.
    fn set_codec_param(&self, key: &std::ffi::CStr, value: i32) {
        unsafe {
            let params = sys::AMediaFormat_new();
            sys::AMediaFormat_setInt32(params, key.as_ptr(), value);
            sys::AMediaCodec_setParameters(self.codec, params);
            sys::AMediaFormat_delete(params);
        }
    }
}

impl Running for Capture {
    fn request_key_frame(&self) {
        self.set_codec_param(c"request-sync", 0);
    }

    fn set_bitrate(&self, kbps: u32) {
        self.set_codec_param(c"video-bitrate", (kbps * 1000) as i32);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            // La caméra d'abord : plus rien n'arrive dans l'encodeur.
            if !self.session.is_null() {
                sys::ACameraCaptureSession_stopRepeating(self.session);
                sys::ACameraCaptureSession_close(self.session);
            }
            if !self.device.is_null() {
                sys::ACameraDevice_close(self.device);
            }
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            if !self.codec.is_null() {
                sys::AMediaCodec_stop(self.codec);
                sys::AMediaCodec_delete(self.codec);
            }
            if !self.request.is_null() {
                sys::ACaptureRequest_free(self.request);
            }
            if !self.target.is_null() {
                sys::ACameraOutputTarget_free(self.target);
            }
            if !self.output.is_null() {
                sys::ACaptureSessionOutput_free(self.output);
            }
            if !self.container.is_null() {
                sys::ACaptureSessionOutputContainer_free(self.container);
            }
            if !self.window.is_null() {
                sys::ANativeWindow_release(self.window);
            }
        }
        self.manager = None;
        log::info!("capture arrêtée");
    }
}
