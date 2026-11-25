//! Lecture des points de montage (/proc/self/mountinfo) et de l'espace disque (statvfs).

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Mount {
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub source: String,
}

/// Systèmes de fichiers virtuels / en mémoire qui ne représentent pas de l'espace disque.
const PSEUDO_FS: &[&str] = &[
    "proc", "sysfs", "devtmpfs", "devpts", "tmpfs", "ramfs", "cgroup", "cgroup2", "securityfs",
    "debugfs", "tracefs", "pstore", "bpf", "mqueue", "hugetlbfs", "configfs", "fusectl", "autofs",
    "binfmt_misc", "efivarfs", "selinuxfs", "rpc_pipefs", "nsfs", "overlay", "squashfs",
    "fuse.portal", "fuse.gvfsd-fuse", "fuse.snapfuse", "nfsd", "devfs",
];

/// Systèmes de fichiers réseau : potentiellement très lents à parcourir.
const NETWORK_FS: &[&str] = &[
    "nfs", "nfs4", "cifs", "smb3", "smbfs", "fuse.sshfs", "9p", "fuse.rclone", "davfs", "ceph",
    "glusterfs",
];

impl Mount {
    pub fn is_pseudo(&self) -> bool {
        PSEUDO_FS.contains(&self.fs_type.as_str())
    }

    pub fn is_network(&self) -> bool {
        NETWORK_FS.contains(&self.fs_type.as_str())
    }
}

/// Décode les échappements octaux de mountinfo (`\040` pour une espace, etc.).
fn unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b))
        {
            let v = (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            out.push(v);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn read_mounts() -> Vec<Mount> {
    let Ok(content) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return vec![Mount {
            mount_point: PathBuf::from("/"),
            fs_type: "unknown".into(),
            source: String::new(),
        }];
    };
    let mut mounts = Vec::new();
    for line in content.lines() {
        // Format : id parent maj:min root mount_point options [optional...] - fstype source superopts
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let left: Vec<&str> = left.split(' ').collect();
        let right: Vec<&str> = right.split(' ').collect();
        if left.len() < 5 || right.len() < 2 {
            continue;
        }
        mounts.push(Mount {
            mount_point: PathBuf::from(unescape(left[4])),
            fs_type: right[0].to_string(),
            source: unescape(right[1]),
        });
    }
    mounts
}

/// Points de montage « réels » proposés dans la liste déroulante.
pub fn user_mounts(mounts: &[Mount]) -> Vec<Mount> {
    let mut out: Vec<Mount> = Vec::new();
    for m in mounts {
        if m.is_pseudo() {
            continue;
        }
        let p = m.mount_point.to_string_lossy();
        if p.starts_with("/proc") || p.starts_with("/sys") || p.starts_with("/dev") {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|e| e.mount_point == m.mount_point) {
            *existing = m.clone();
        } else {
            out.push(m.clone());
        }
    }
    out.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    out
}

/// Le point de montage qui contient `path` (le préfixe le plus long).
pub fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    mounts
        .iter()
        .filter(|m| path.starts_with(&m.mount_point))
        .max_by_key(|m| m.mount_point.as_os_str().len())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DiskSpace {
    pub total: u64,
    pub free: u64,
}

impl DiskSpace {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }
}

pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` est une chaîne C valide et `st` est une structure possédée.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        let frsize = st.f_frsize as u64;
        Some(DiskSpace {
            total: st.f_blocks as u64 * frsize,
            free: st.f_bavail as u64 * frsize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_spaces() {
        assert_eq!(unescape("/run/media/a\\040b"), "/run/media/a b");
        assert_eq!(unescape("/plain"), "/plain");
    }

    #[test]
    fn root_is_mounted() {
        let mounts = read_mounts();
        assert!(mount_of(&mounts, Path::new("/usr")).is_some());
    }
}
