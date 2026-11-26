//! Boussole du téléphone : capteur « vecteur de rotation » d'Android (fusion
//! magnétomètre + accéléromètre + gyroscope), lu par l'API C du NDK dans un
//! fil dédié.
//!
//! Le capteur n'est allumé que tant que l'interface le consulte : quand plus
//! aucune image n'est dessinée (appli en arrière-plan, écran éteint), il est
//! coupé au bout de quelques secondes pour ménager la batterie.

use std::ptr;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ndk_sys as sys;

use crate::heading::{AngleFilter, Heading, HeadingSource, heading_from_rotation_vector};

/// Période d'échantillonnage demandée (25 Hz).
const SAMPLE_PERIOD_US: i32 = 40_000;
/// Sans consultation pendant ce délai, le capteur est coupé.
const IDLE_AFTER: Duration = Duration::from_secs(3);
/// Part de chaque nouvelle mesure dans le cap lissé.
const SMOOTHING: f32 = 0.25;
/// Identifiant de la file d'événements auprès du `ALooper` du fil.
const LOOPER_IDENT: i32 = 1;

const UNKNOWN: u8 = 0;
const AVAILABLE: u8 = 1;
const UNAVAILABLE: u8 = 2;

pub struct SensorCompass {
    start: Instant,
    /// Dernière consultation, en millisecondes depuis `start`.
    last_wanted_ms: AtomicU64,
    available: AtomicU8,
    heading: Mutex<Option<Heading>>,
}

impl SensorCompass {
    /// Lance le fil du capteur. Renvoie tout de suite ; la disponibilité du
    /// capteur se lit ensuite avec [`HeadingSource::available`].
    pub fn start(package: &'static std::ffi::CStr) -> Arc<Self> {
        let compass = Arc::new(SensorCompass {
            start: Instant::now(),
            last_wanted_ms: AtomicU64::new(0),
            available: AtomicU8::new(UNKNOWN),
            heading: Mutex::new(None),
        });
        let worker = compass.clone();
        let spawned = std::thread::Builder::new().name("compass".into()).spawn(move || {
            // SAFETY : appels à l'API C des capteurs, tous depuis ce fil, avec
            // des pointeurs vérifiés non nuls.
            unsafe { worker.run(package) }
        });
        if let Err(e) = spawned {
            log::error!("compass thread: {e}");
            compass.available.store(UNAVAILABLE, Ordering::Relaxed);
        }
        compass
    }

    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn wanted(&self) -> bool {
        self.now_ms().saturating_sub(self.last_wanted_ms.load(Ordering::Relaxed)) < IDLE_AFTER.as_millis() as u64
    }

    unsafe fn run(&self, package: &std::ffi::CStr) {
        let (queue, sensor) = match unsafe { Self::open(package) } {
            Some(q) => q,
            None => {
                self.available.store(UNAVAILABLE, Ordering::Relaxed);
                return;
            }
        };
        self.available.store(AVAILABLE, Ordering::Relaxed);

        let mut enabled = false;
        let mut filter = AngleFilter::default();
        let mut events: [sys::ASensorEvent; 8] = unsafe { std::mem::zeroed() };
        loop {
            let wanted = self.wanted();
            if wanted != enabled {
                enabled = wanted;
                unsafe {
                    if enabled {
                        sys::ASensorEventQueue_enableSensor(queue, sensor);
                        sys::ASensorEventQueue_setEventRate(queue, sensor, SAMPLE_PERIOD_US);
                    } else {
                        sys::ASensorEventQueue_disableSensor(queue, sensor);
                    }
                }
                filter.reset();
                *self.heading.lock().unwrap() = None;
                log::info!("compass {}", if enabled { "on" } else { "off" });
            }

            // Réveil à chaque lot d'événements, ou toutes les 500 ms pour
            // réévaluer s'il faut allumer ou couper le capteur.
            let ident = unsafe { sys::ALooper_pollOnce(500, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
            if ident != LOOPER_IDENT {
                continue;
            }
            loop {
                let n = unsafe { sys::ASensorEventQueue_getEvents(queue, events.as_mut_ptr(), events.len()) };
                if n <= 0 {
                    break;
                }
                for event in &events[..n as usize] {
                    // SAFETY : pour un vecteur de rotation, l'union contient
                    // `data` : x, y, z, w, précision du cap (radians, -1 si inconnue).
                    let d = unsafe { event.__bindgen_anon_1.__bindgen_anon_1.data };
                    let w = (d[3] != 0.0).then_some(d[3]);
                    let Some(raw) = heading_from_rotation_vector(d[0], d[1], d[2], w) else { continue };
                    let deg = filter.update(raw, SMOOTHING);
                    let accuracy_deg = (d[4] > 0.0).then(|| d[4].to_degrees());
                    if enabled {
                        *self.heading.lock().unwrap() = Some(Heading { deg, accuracy_deg });
                    }
                }
            }
        }
    }

    /// Prépare le `ALooper` du fil, trouve le capteur et crée la file
    /// d'événements.
    unsafe fn open(package: &std::ffi::CStr) -> Option<(*mut sys::ASensorEventQueue, *const sys::ASensor)> {
        unsafe {
            let looper = sys::ALooper_prepare(sys::ALOOPER_PREPARE_ALLOW_NON_CALLBACKS as i32);
            let manager = sys::ASensorManager_getInstanceForPackage(package.as_ptr());
            if looper.is_null() || manager.is_null() {
                log::error!("compass: no looper or sensor manager");
                return None;
            }
            let mut sensor = sys::ASensorManager_getDefaultSensor(manager, sys::ASENSOR_TYPE_ROTATION_VECTOR);
            if sensor.is_null() {
                // Sans gyroscope : version magnétomètre + accéléromètre.
                sensor = sys::ASensorManager_getDefaultSensor(manager, sys::ASENSOR_TYPE_GEOMAGNETIC_ROTATION_VECTOR);
            }
            if sensor.is_null() {
                log::warn!("compass: no rotation vector sensor");
                return None;
            }
            let queue = sys::ASensorManager_createEventQueue(manager, looper, LOOPER_IDENT, None, ptr::null_mut());
            if queue.is_null() {
                log::error!("compass: cannot create event queue");
                return None;
            }
            Some((queue, sensor))
        }
    }
}

impl HeadingSource for SensorCompass {
    fn heading(&self) -> Option<Heading> {
        self.last_wanted_ms.store(self.now_ms(), Ordering::Relaxed);
        *self.heading.lock().unwrap()
    }

    fn available(&self) -> Option<bool> {
        match self.available.load(Ordering::Relaxed) {
            AVAILABLE => Some(true),
            UNAVAILABLE => Some(false),
            _ => None,
        }
    }
}
