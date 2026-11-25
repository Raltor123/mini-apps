//! Analyse parallèle d'une arborescence de fichiers.
//!
//! Chaque dossier lu est envoyé aussitôt à l'interface (message [`Msg::Dir`]),
//! qui l'ajoute à l'arbre avec un [`Assembler`] : la carte se remplit en direct.

use crate::i18n::trf;
use crate::mounts::{self, Mount};
use crate::tree::{ExtStat, NO_EXT, NO_NODE, Node, NodeId, Tree};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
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

/// Bilan envoyé à la fin de l'analyse.
pub struct ScanSummary {
    pub elapsed: Duration,
    pub errors: u64,
    pub cancelled: bool,
    pub excluded: Vec<PathBuf>,
}

/// Messages envoyés par l'analyse, dans cet ordre : `Root`, des `Dir`, puis `Done`
/// (ou `Failed` seul si le dossier ne peut pas être analysé).
pub enum Msg {
    /// Arbre ne contenant que le dossier racine.
    Root(Tree),
    Dir(Listing),
    Done(ScanSummary),
    Failed(String),
}

/// Contenu direct d'un dossier.
pub struct Listing {
    /// Identifiant du dossier (0 pour la racine, sinon attribué dans le `Listing` du parent).
    dir: u32,
    files: Vec<FileEntry>,
    subdirs: Vec<SubDir>,
    error: bool,
}

struct FileEntry {
    name: Box<OsStr>,
    ext: String,
    size: u64,
    alloc: u64,
    mtime: i64,
}

struct SubDir {
    id: u32,
    name: Box<OsStr>,
    alloc: u64,
    mtime: i64,
}

pub struct ScanHandle {
    pub progress: Arc<Progress>,
    pub receiver: Receiver<Msg>,
    pub assembler: Assembler,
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
        .spawn(move || {
            run(&root, cross_mounts, &p, &tx);
            ctx.request_repaint();
        })
        .expect("impossible de créer le fil d'analyse");
    ScanHandle { progress, receiver: rx, assembler: Assembler::new(), started: Instant::now() }
}

struct Ctx<'a> {
    progress: &'a Progress,
    excluded: HashSet<PathBuf>,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
    next_dir: AtomicU32,
    tx: &'a Sender<Msg>,
}

/// Points de montage à ne pas traverser pendant l'analyse de `root`.
fn excluded_mounts(root: &Path, cross_mounts: bool) -> HashSet<PathBuf> {
    let all = mounts::read_mounts();
    let root_source = mounts::mount_of(&all, root).map(|m| m.source.clone());
    all.iter()
        .filter(|m: &&Mount| m.mount_point != root && m.mount_point.starts_with(root))
        .filter(|m| m.is_pseudo() || m.is_network() || (!cross_mounts && Some(&m.source) != root_source.as_ref()))
        .map(|m| m.mount_point.clone())
        .collect()
}

fn run(root: &Path, cross_mounts: bool, progress: &Progress, tx: &Sender<Msg>) {
    let started = Instant::now();
    let prepared = fs::canonicalize(root)
        .and_then(|r| fs::symlink_metadata(&r).map(|md| (r, md)))
        .map_err(|e| format!("{}: {e}", root.display()))
        .and_then(|(r, md)| {
            if md.is_dir() {
                Ok((r, md))
            } else {
                Err(trf!("{} is not a folder", "{} n'est pas un dossier", r.display()))
            }
        });
    let (root, md) = match prepared {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(Msg::Failed(e));
            return;
        }
    };
    let pool = match rayon::ThreadPoolBuilder::new().stack_size(32 << 20).build() {
        Ok(p) => p,
        Err(e) => {
            let _ = tx.send(Msg::Failed(e.to_string()));
            return;
        }
    };

    let root_node = Node {
        name: root.as_os_str().into(),
        parent: NO_NODE,
        children: Vec::new(),
        size: 0,
        alloc: md.blocks() * 512,
        files: 0,
        dirs: 0,
        mtime: md.mtime(),
        is_dir: true,
        ext: NO_EXT,
        error: false,
    };
    let tree = Tree { nodes: vec![root_node], exts: Vec::new(), root_path: root.clone(), generation: 0 };
    if tx.send(Msg::Root(tree)).is_err() {
        return;
    }

    let ctx = Ctx {
        progress,
        excluded: excluded_mounts(&root, cross_mounts),
        hardlinks: Mutex::new(HashSet::new()),
        next_dir: AtomicU32::new(1),
        tx,
    };
    pool.install(|| scan_dir(&root, 0, &ctx));

    let mut excluded: Vec<PathBuf> = ctx.excluded.into_iter().collect();
    excluded.sort();
    let _ = tx.send(Msg::Done(ScanSummary {
        elapsed: started.elapsed(),
        errors: progress.errors.load(Ordering::Relaxed),
        cancelled: progress.cancel.load(Ordering::Relaxed),
        excluded,
    }));
}

fn scan_dir(path: &Path, dir: u32, ctx: &Ctx) {
    let progress = ctx.progress;
    if progress.cancel.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(mut cur) = progress.current.try_lock() {
        cur.clear();
        cur.push_str(&path.to_string_lossy());
    }
    let read = match fs::read_dir(path) {
        Ok(r) => r,
        Err(_) => {
            progress.errors.fetch_add(1, Ordering::Relaxed);
            let _ = ctx.tx.send(Msg::Dir(Listing { dir, files: Vec::new(), subdirs: Vec::new(), error: true }));
            return;
        }
    };

    let mut error = false;
    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    let mut paths = Vec::new();
    let mut bytes = 0u64;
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
            let id = ctx.next_dir.fetch_add(1, Ordering::Relaxed);
            subdirs.push(SubDir { id, name, alloc: md.blocks() * 512, mtime: md.mtime() });
            paths.push((id, p));
        } else {
            let (mut size, mut alloc) = (md.len(), md.blocks() * 512);
            // Les liens physiques ne sont comptés qu'une fois.
            if md.nlink() > 1 && !ctx.hardlinks.lock().unwrap().insert((md.dev(), md.ino())) {
                size = 0;
                alloc = 0;
            }
            bytes += alloc;
            let ext = extension_of(&name.to_string_lossy());
            files.push(FileEntry { name, ext, size, alloc, mtime: md.mtime() });
        }
    }
    progress.files.fetch_add(files.len() as u64, Ordering::Relaxed);
    progress.bytes.fetch_add(bytes, Ordering::Relaxed);
    progress.dirs.fetch_add(subdirs.len() as u64, Ordering::Relaxed);

    // Le contenu de ce dossier est envoyé avant que ses sous-dossiers ne soient
    // analysés : l'interface connaît donc toujours le parent d'un `Listing`.
    if ctx.tx.send(Msg::Dir(Listing { dir, files, subdirs, error })).is_err() {
        return; // Plus personne n'écoute.
    }
    paths.into_par_iter().for_each(|(id, p)| scan_dir(&p, id, ctx));
}

/// Construit l'arbre à partir des messages `Dir`, au fil de leur arrivée.
pub struct Assembler {
    /// Nœud correspondant à chaque identifiant de dossier.
    dir_nodes: Vec<NodeId>,
    ext_map: HashMap<String, u32>,
}

impl Assembler {
    pub fn new() -> Self {
        Self { dir_nodes: vec![Tree::ROOT], ext_map: HashMap::new() }
    }

    pub fn add(&mut self, tree: &mut Tree, listing: Listing) {
        let Listing { dir, files, subdirs, error } = listing;
        let Some(&parent) = self.dir_nodes.get(dir as usize) else { return };
        if parent == NO_NODE {
            return;
        }
        let (mut size, mut alloc, mut mtime) = (0u64, 0u64, i64::MIN);
        let (nfiles, ndirs) = (files.len() as u64, subdirs.len() as u64);
        let mut ids = Vec::with_capacity(files.len() + subdirs.len());

        for f in files {
            let ext = match self.ext_map.get(&f.ext) {
                Some(&i) => i,
                None => {
                    let i = tree.exts.len() as u32;
                    tree.exts.push(ExtStat { name: f.ext.clone(), size: 0, alloc: 0, count: 0, color: [0; 3] });
                    self.ext_map.insert(f.ext, i);
                    i
                }
            };
            let e = &mut tree.exts[ext as usize];
            e.size += f.size;
            e.alloc += f.alloc;
            e.count += 1;
            size += f.size;
            alloc += f.alloc;
            mtime = mtime.max(f.mtime);
            ids.push(tree.nodes.len() as NodeId);
            tree.nodes.push(Node {
                name: f.name,
                parent,
                children: Vec::new(),
                size: f.size,
                alloc: f.alloc,
                files: 1,
                dirs: 0,
                mtime: f.mtime,
                is_dir: false,
                ext,
                error: false,
            });
        }
        for d in subdirs {
            let id = tree.nodes.len() as NodeId;
            if self.dir_nodes.len() <= d.id as usize {
                self.dir_nodes.resize(d.id as usize + 1, NO_NODE);
            }
            self.dir_nodes[d.id as usize] = id;
            alloc += d.alloc;
            mtime = mtime.max(d.mtime);
            ids.push(id);
            tree.nodes.push(Node {
                name: d.name,
                parent,
                children: Vec::new(),
                size: 0,
                alloc: d.alloc,
                files: 0,
                dirs: 0,
                mtime: d.mtime,
                is_dir: true,
                ext: NO_EXT,
                error: false,
            });
        }

        let p = &mut tree.nodes[parent as usize];
        p.children.extend(ids);
        p.error |= error;
        // Les totaux remontent jusqu'à la racine.
        let mut cur = parent;
        while cur != NO_NODE {
            let n = &mut tree.nodes[cur as usize];
            n.size += size;
            n.alloc += alloc;
            n.files += nfiles;
            n.dirs += ndirs;
            n.mtime = n.mtime.max(mtime);
            cur = n.parent;
        }
    }
}

/// Extension d'un fichier, en ignorant les suffixes de version
/// numériques (`libfoo.so.1.2` donne `.so`). Chaîne vide si le fichier
/// n'a pas d'extension (voir `tree::ext_label`).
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
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension_of("photo.JPG"), ".jpg");
        assert_eq!(extension_of("libc.so.6"), ".so");
        assert_eq!(extension_of("libx.so.1.2.3"), ".so");
        assert_eq!(extension_of(".bashrc"), "");
        assert_eq!(extension_of("Makefile"), "");
        assert_eq!(extension_of("core.12345"), "");
        assert_eq!(extension_of("a.tar.gz"), ".gz");
    }

    /// Analyse complète sans interface : rejoue les messages comme le fait l'application.
    fn scan_sync(root: &Path) -> (Tree, ScanSummary) {
        let progress = Progress::default();
        let (tx, rx) = std::sync::mpsc::channel();
        run(root, false, &progress, &tx);
        drop(tx);
        let mut asm = Assembler::new();
        let mut tree = None;
        for msg in rx {
            match msg {
                Msg::Root(t) => tree = Some(t),
                Msg::Dir(l) => asm.add(tree.as_mut().unwrap(), l),
                Msg::Done(s) => return (tree.unwrap(), s),
                Msg::Failed(e) => panic!("{e}"),
            }
        }
        panic!("pas de message Done");
    }

    #[test]
    fn scan_temp_dir() {
        let base = std::env::temp_dir().join(format!("cartoctet_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/b/big.bin"), vec![1u8; 100_000]).unwrap();
        fs::write(base.join("a/small.txt"), b"hello").unwrap();
        fs::write(base.join("root.TXT"), b"hi").unwrap();
        fs::hard_link(base.join("a/b/big.bin"), base.join("link.bin")).unwrap();

        let (mut t, summary) = scan_sync(&base);
        assert!(!summary.cancelled);
        t.sort_children(crate::tree::SortKey::Size, true);
        let t = &t;
        let root = t.node(Tree::ROOT);
        assert_eq!(root.files, 4);
        assert_eq!(root.dirs, 2);
        // Le lien physique n'est compté qu'une fois.
        assert_eq!(root.size, 100_007);
        // Le plus gros enfant vient en premier.
        assert_eq!(t.node(root.children[0]).size, 100_000);
        assert_eq!(t.exts.iter().find(|e| e.name == ".txt").unwrap().count, 2);
        assert!(t.path(root.children[0]).starts_with(&t.root_path));
        // Les totaux de chaque dossier correspondent à ceux de ses enfants.
        let a = root.children.iter().map(|&c| t.node(c)).find(|n| n.name_str() == "a").unwrap();
        assert_eq!((a.files, a.dirs), (2, 1));
        assert!(a.alloc > 0 && a.mtime > 0);
        fs::remove_dir_all(&base).unwrap();
    }
}
