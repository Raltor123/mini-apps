//! Analyse parallèle d'une arborescence de fichiers.

use crate::mounts::{self, Mount};
use crate::tree::{ExtStat, NO_EXT, NO_NODE, Node, NodeId, SortKey, Tree, finalize_exts};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
}

pub struct ScanResult {
    pub tree: Tree,
    pub elapsed: Duration,
    pub errors: u64,
    pub cancelled: bool,
    pub excluded: Vec<PathBuf>,
}

pub struct ScanHandle {
    pub progress: Arc<Progress>,
    pub receiver: std::sync::mpsc::Receiver<Result<ScanResult, String>>,
    pub started: Instant,
}

impl ScanHandle {
    pub fn cancel(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

/// Lance l'analyse dans un fil d'exécution séparé.
pub fn start(root: PathBuf, cross_mounts: bool, ctx: eframe::egui::Context) -> ScanHandle {
    let progress = Arc::new(Progress::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let p = progress.clone();
    std::thread::Builder::new()
        .name("scan".into())
        .stack_size(256 << 20)
        .spawn(move || {
            let res = run(&root, cross_mounts, &p);
            let _ = tx.send(res);
            ctx.request_repaint();
        })
        .expect("impossible de créer le fil d'analyse");
    ScanHandle { progress, receiver: rx, started: Instant::now() }
}

enum Kind {
    File,
    Dir { children: Vec<Entry>, error: bool },
}

struct Entry {
    name: Box<OsStr>,
    size: u64,
    alloc: u64,
    mtime: i64,
    kind: Kind,
}

struct Ctx<'a> {
    progress: &'a Progress,
    excluded: HashSet<PathBuf>,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
}

/// Points de montage à ne pas traverser pendant l'analyse de `root`.
fn excluded_mounts(root: &Path, cross_mounts: bool) -> HashSet<PathBuf> {
    let all = mounts::read_mounts();
    let root_source = mounts::mount_of(&all, root).map(|m| m.source.clone());
    all.iter()
        .filter(|m: &&Mount| m.mount_point != root && m.mount_point.starts_with(root))
        .filter(|m| {
            m.is_pseudo()
                || m.is_network()
                || (!cross_mounts && Some(&m.source) != root_source.as_ref())
        })
        .map(|m| m.mount_point.clone())
        .collect()
}

fn run(root: &Path, cross_mounts: bool, progress: &Progress) -> Result<ScanResult, String> {
    let started = Instant::now();
    let root = fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let md = fs::symlink_metadata(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !md.is_dir() {
        return Err(format!("{} n'est pas un dossier", root.display()));
    }
    let ctx = Ctx {
        progress,
        excluded: excluded_mounts(&root, cross_mounts),
        hardlinks: Mutex::new(HashSet::new()),
    };

    let pool = rayon::ThreadPoolBuilder::new()
        .stack_size(32 << 20)
        .build()
        .map_err(|e| e.to_string())?;
    let (children, error) = pool.install(|| scan_dir(&root, &ctx));

    let root_entry = Entry {
        name: root.as_os_str().into(),
        size: 0,
        alloc: md.blocks() * 512,
        mtime: md.mtime(),
        kind: Kind::Dir { children, error },
    };

    let mut builder = Builder {
        nodes: Vec::with_capacity(progress.files.load(Ordering::Relaxed) as usize + 1024),
        ext_map: HashMap::new(),
        exts: Vec::new(),
    };
    builder.add(root_entry, NO_NODE);
    let Builder { mut nodes, exts, .. } = builder;
    let exts = finalize_exts(&mut nodes, exts);
    let mut tree = Tree { nodes, exts, root_path: root, generation: 0 };
    tree.sort_children(SortKey::Size, true);

    let mut excluded: Vec<PathBuf> = ctx.excluded.into_iter().collect();
    excluded.sort();
    Ok(ScanResult {
        tree,
        elapsed: started.elapsed(),
        errors: progress.errors.load(Ordering::Relaxed),
        cancelled: progress.cancel.load(Ordering::Relaxed),
        excluded,
    })
}

fn scan_dir(path: &Path, ctx: &Ctx) -> (Vec<Entry>, bool) {
    let progress = ctx.progress;
    if progress.cancel.load(Ordering::Relaxed) {
        return (Vec::new(), false);
    }
    if let Ok(mut cur) = progress.current.try_lock() {
        cur.clear();
        cur.push_str(&path.to_string_lossy());
    }
    let read = match fs::read_dir(path) {
        Ok(r) => r,
        Err(_) => {
            progress.errors.fetch_add(1, Ordering::Relaxed);
            return (Vec::new(), true);
        }
    };

    let mut error = false;
    let mut entries = Vec::new();
    let mut subdirs = Vec::new();
    let mut bytes = 0u64;
    let mut files = 0u64;
    for de in read {
        let Ok(de) = de else {
            error = true;
            progress.errors.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        // DirEntry::metadata ne suit pas les liens symboliques.
        let Ok(md) = de.metadata() else {
            error = true;
            progress.errors.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let name: Box<OsStr> = de.file_name().into_boxed_os_str();
        if md.is_dir() {
            let p = de.path();
            if ctx.excluded.contains(&p) {
                continue;
            }
            subdirs.push((name, p, md));
        } else {
            let (mut size, mut alloc) = (md.len(), md.blocks() * 512);
            // Les liens physiques ne sont comptés qu'une fois.
            if md.nlink() > 1 && !ctx.hardlinks.lock().unwrap().insert((md.dev(), md.ino())) {
                size = 0;
                alloc = 0;
            }
            bytes += alloc;
            files += 1;
            entries.push(Entry { name, size, alloc, mtime: md.mtime(), kind: Kind::File });
        }
    }
    progress.files.fetch_add(files, Ordering::Relaxed);
    progress.bytes.fetch_add(bytes, Ordering::Relaxed);
    progress.dirs.fetch_add(subdirs.len() as u64, Ordering::Relaxed);

    let dirs: Vec<Entry> = subdirs
        .into_par_iter()
        .map(|(name, p, md)| {
            let (children, error) = scan_dir(&p, ctx);
            Entry {
                name,
                size: 0,
                alloc: md.blocks() * 512,
                mtime: md.mtime(),
                kind: Kind::Dir { children, error },
            }
        })
        .collect();
    entries.extend(dirs);
    (entries, error)
}

/// Extension d'un fichier, en ignorant les suffixes de version
/// numériques (`libfoo.so.1.2` donne `.so`).
fn extension_of(name: &str) -> String {
    let mut rest = name;
    while let Some((stem, ext)) = rest.rsplit_once('.') {
        if stem.is_empty() || ext.is_empty() {
            break;
        }
        if ext.bytes().all(|b| b.is_ascii_digit()) {
            rest = stem;
            continue;
        }
        if ext.len() <= 16 {
            return format!(".{}", ext.to_lowercase());
        }
        break;
    }
    "(sans extension)".to_string()
}

struct Builder {
    nodes: Vec<Node>,
    ext_map: HashMap<String, u32>,
    exts: Vec<ExtStat>,
}

impl Builder {
    fn ext_index(&mut self, name: &OsStr) -> u32 {
        let ext = extension_of(&name.to_string_lossy());
        if let Some(&i) = self.ext_map.get(&ext) {
            return i;
        }
        let i = self.exts.len() as u32;
        self.exts.push(ExtStat { name: ext.clone(), size: 0, alloc: 0, count: 0, color: [0; 3] });
        self.ext_map.insert(ext, i);
        i
    }

    fn add(&mut self, entry: Entry, parent: NodeId) -> NodeId {
        let id = self.nodes.len() as NodeId;
        let Entry { name, size, alloc, mtime, kind } = entry;
        match kind {
            Kind::File => {
                let ext = self.ext_index(&name);
                let e = &mut self.exts[ext as usize];
                e.size += size;
                e.alloc += alloc;
                e.count += 1;
                self.nodes.push(Node {
                    name,
                    parent,
                    children: Vec::new(),
                    size,
                    alloc,
                    files: 1,
                    dirs: 0,
                    mtime,
                    is_dir: false,
                    ext,
                    error: false,
                });
            }
            Kind::Dir { children, error } => {
                self.nodes.push(Node {
                    name,
                    parent,
                    children: Vec::with_capacity(children.len()),
                    size,
                    alloc,
                    files: 0,
                    dirs: 0,
                    mtime,
                    is_dir: true,
                    ext: NO_EXT,
                    error,
                });
                let (mut size, mut alloc, mut files, mut dirs, mut mtime) = (size, alloc, 0, 0, mtime);
                let mut ids = Vec::with_capacity(children.len());
                for child in children {
                    let cid = self.add(child, id);
                    let c = &self.nodes[cid as usize];
                    size += c.size;
                    alloc += c.alloc;
                    files += c.files;
                    dirs += c.dirs + u64::from(c.is_dir);
                    mtime = mtime.max(c.mtime);
                    ids.push(cid);
                }
                let n = &mut self.nodes[id as usize];
                n.children = ids;
                n.size = size;
                n.alloc = alloc;
                n.files = files;
                n.dirs = dirs;
                n.mtime = mtime;
            }
        }
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension_of("photo.JPG"), ".jpg");
        assert_eq!(extension_of("libc.so.6"), ".so");
        assert_eq!(extension_of("libx.so.1.2.3"), ".so");
        assert_eq!(extension_of(".bashrc"), "(sans extension)");
        assert_eq!(extension_of("Makefile"), "(sans extension)");
        assert_eq!(extension_of("core.12345"), "(sans extension)");
        assert_eq!(extension_of("a.tar.gz"), ".gz");
    }

    #[test]
    fn scan_temp_dir() {
        let base = std::env::temp_dir().join(format!("sv_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/b/big.bin"), vec![1u8; 100_000]).unwrap();
        fs::write(base.join("a/small.txt"), b"hello").unwrap();
        fs::write(base.join("root.TXT"), b"hi").unwrap();
        fs::hard_link(base.join("a/b/big.bin"), base.join("link.bin")).unwrap();

        let progress = Progress::default();
        let res = run(&base, false, &progress).unwrap();
        let t = &res.tree;
        let root = t.node(Tree::ROOT);
        assert_eq!(root.files, 4);
        assert_eq!(root.dirs, 2);
        // Le lien physique n'est compté qu'une fois.
        assert_eq!(root.size, 100_007);
        // Le plus gros enfant vient en premier.
        assert_eq!(t.node(root.children[0]).size, 100_000);
        assert_eq!(t.exts.iter().find(|e| e.name == ".txt").unwrap().count, 2);
        assert!(t.path(root.children[0]).starts_with(&t.root_path));
        fs::remove_dir_all(&base).unwrap();
    }
}
