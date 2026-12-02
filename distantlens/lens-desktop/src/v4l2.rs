//! Caméra virtuelle : un périphérique v4l2loopback (`/dev/videoN`) dans
//! lequel on écrit les images ; les applis (OBS, navigateur, visio) le
//! voient comme une webcam.
//!
//! Le module se charge avec `exclusive_caps=1` (sinon Firefox et Chrome
//! l'ignorent) et `card_label="Distantlens"` : voir `make v4l2loopback`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use crate::frame::Yuv420;

/// Nom donné au périphérique (`card_label`).
pub const LABEL: &str = "Distantlens";

const V4L2_BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const V4L2_FIELD_NONE: u32 = 1;
const V4L2_COLORSPACE_SRGB: u32 = 8;
/// `YU12` : I420.
const V4L2_PIX_FMT_YUV420: u32 = u32::from_le_bytes(*b"YU12");

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

/// `union` de `struct v4l2_format` : 200 octets, alignés sur 8 (elle
/// contient des pointeurs).
#[repr(C)]
union FormatUnion {
    pix: PixFormat,
    raw: [u64; 25],
}

#[repr(C)]
struct Format {
    type_: u32,
    fmt: FormatUnion,
}

#[repr(C)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

/// Numéro d'ioctl, comme la macro `_IOC` du noyau.
const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | nr
}
const IOC_READ: u32 = 2;
const IOC_RW: u32 = 3;
const VIDIOC_QUERYCAP: u32 = ioc(IOC_READ, 0, size_of::<Capability>());
const VIDIOC_G_FMT: u32 = ioc(IOC_RW, 4, size_of::<Format>());
const VIDIOC_S_FMT: u32 = ioc(IOC_RW, 5, size_of::<Format>());

fn ioctl<T>(file: &File, request: u32, arg: &mut T) -> io::Result<()> {
    // SAFETY : `arg` est la structure attendue par cette requête.
    let r = unsafe { libc::ioctl(file.as_raw_fd(), request as libc::c_ulong, arg as *mut T) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Pilote d'un périphérique vidéo (« v4l2 loopback » pour les nôtres).
fn driver(path: &Path) -> Option<String> {
    let file = OpenOptions::new().read(true).write(true).open(path).ok()?;
    // SAFETY : structure C sans invariant, remplie par le noyau.
    let mut cap: Capability = unsafe { std::mem::zeroed() };
    ioctl(&file, VIDIOC_QUERYCAP, &mut cap).ok()?;
    let _ = (cap.version, cap.capabilities, cap.device_caps, cap.reserved, &cap.card, &cap.bus_info);
    Some(c_string(&cap.driver))
}

/// Périphérique à utiliser : celui nommé « Distantlens », sinon le premier
/// périphérique v4l2loopback. `None` si le module n'est pas chargé.
pub fn find_device() -> Option<PathBuf> {
    let mut devices: Vec<(PathBuf, String)> = fs::read_dir("/sys/class/video4linux")
        .ok()?
        .flatten()
        .filter_map(|e| {
            // Sans les guillemets qu'une option mal écrite laisse dans le nom.
            let name = fs::read_to_string(e.path().join("name")).ok()?.trim().trim_matches('"').to_owned();
            Some((PathBuf::from("/dev").join(e.file_name()), name))
        })
        .collect();
    devices.sort();
    if let Some((path, _)) = devices.iter().find(|(_, name)| name == LABEL) {
        return Some(path.clone());
    }
    // Sinon un autre périphérique v4l2loopback, sauf celui d'OBS (sa caméra
    // virtuelle a besoin d'un périphérique libre).
    devices
        .into_iter()
        .filter(|(_, name)| !name.starts_with("OBS"))
        .map(|(p, _)| p)
        .find(|p| driver(p).is_some_and(|d| d.starts_with("v4l2 loopback")))
}

/// Caméra virtuelle ouverte, à une définition donnée.
pub struct Output {
    file: File,
    pub path: PathBuf,
    pub width: usize,
    pub height: usize,
}

/// Un autre programme (OBS, navigateur…) a le périphérique ouvert. On ne
/// voit que les programmes du même utilisateur : ce sont eux qui lisent la
/// webcam en pratique.
pub fn used_by_others(path: &Path) -> bool {
    let me = std::process::id().to_string();
    let Ok(procs) = std::fs::read_dir("/proc") else { return false };
    procs.flatten().any(|p| {
        let name = p.file_name();
        let pid = name.to_string_lossy();
        pid.bytes().all(|b| b.is_ascii_digit())
            && pid != me
            && std::fs::read_dir(p.path().join("fd"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|t| t == path))
    })
}

impl Output {
    /// Ouvre `path` et y annonce des images I420 de `width`×`height`.
    pub fn open(path: &Path, width: usize, height: usize) -> io::Result<Output> {
        let file = OpenOptions::new().write(true).open(path)?;
        let mut output = Output { file, path: path.to_owned(), width: 0, height: 0 };
        match output.set_size(width, height) {
            Ok(()) => Ok(output),
            // Une appli lit déjà la caméra (le service a redémarré sous
            // OBS…) : on garde la définition en place, les images y seront
            // mises à l'échelle.
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                let (w, h) = output.current_size()?;
                if w == 0 || h == 0 {
                    return Err(e);
                }
                (output.width, output.height) = (w, h);
                Ok(output)
            }
            Err(e) => Err(e),
        }
    }

    /// Définition annoncée actuellement par le périphérique.
    fn current_size(&self) -> io::Result<(usize, usize)> {
        let mut format = Format { type_: V4L2_BUF_TYPE_VIDEO_OUTPUT, fmt: FormatUnion { raw: [0; 25] } };
        ioctl(&self.file, VIDIOC_G_FMT, &mut format)?;
        // SAFETY : pour une sortie vidéo, le noyau remplit `pix`.
        let pix = unsafe { format.fmt.pix };
        Ok((pix.width as usize & !1, pix.height as usize & !1))
    }

    /// Annonce une autre définition, sans refermer le périphérique. Échoue
    /// (`EBUSY`) si une appli le lit déjà : la définition reste alors la même.
    pub fn set_size(&mut self, width: usize, height: usize) -> io::Result<()> {
        let pix = PixFormat {
            width: width as u32,
            height: height as u32,
            pixelformat: V4L2_PIX_FMT_YUV420,
            field: V4L2_FIELD_NONE,
            bytesperline: width as u32,
            sizeimage: Yuv420::len_for(width, height) as u32,
            colorspace: V4L2_COLORSPACE_SRGB,
            ..PixFormat::default()
        };
        let mut format = Format { type_: V4L2_BUF_TYPE_VIDEO_OUTPUT, fmt: FormatUnion { raw: [0; 25] } };
        format.fmt.pix = pix;
        ioctl(&self.file, VIDIOC_S_FMT, &mut format)?;
        (self.width, self.height) = (width, height);
        Ok(())
    }

    /// Écrit une image ; mise à l'échelle (bandes noires) si elle n'a pas
    /// la définition annoncée.
    pub fn write(&mut self, frame: &Yuv420) -> io::Result<()> {
        if (frame.width, frame.height) == (self.width, self.height) {
            self.file.write_all(&frame.data)
        } else {
            self.file.write_all(&frame.fitted(self.width, self.height).data)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_struct_sizes() {
        assert_eq!(size_of::<Format>(), 208);
        assert_eq!(size_of::<Capability>(), 104);
        assert_eq!(VIDIOC_S_FMT, 0xC0D0_5605);
        assert_eq!(VIDIOC_G_FMT, 0xC0D0_5604);
        assert_eq!(VIDIOC_QUERYCAP, 0x8068_5600);
        assert_eq!(V4L2_PIX_FMT_YUV420, 0x3231_5559);
    }
}
