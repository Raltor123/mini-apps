//! Lecture des processus depuis /proc et regroupement « à la Windows ».

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

use crate::desktop::DesktopIndex;
use crate::sway::Window;
use crate::util;

#[derive(Clone, Debug, Default)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub user: String,
    pub name: String,
    pub cmdline: String,
    pub state: char,
    pub threads: u32,
    pub kernel: bool,
    /// Pourcentage de la capacité CPU totale de la machine (0..100).
    pub cpu: f32,
    /// Mémoire privée approximative (résident - partagé), en octets.
    pub mem: u64,
    pub disk_read: f64,
    pub disk_write: f64,
    pub gpu: f32,
    pub gpu_mem: u64,
    pub start_secs: f64,
}

impl Proc {
    pub fn state_label(&self) -> &'static str {
        match self.state {
            'R' => "En cours",
            'S' => "En veille",
            'D' => "Attente E/S",
            'T' | 't' => "Suspendu",
            'Z' => "Zombie",
            'I' => "Inactif",
            'X' => "Mort",
            _ => "?",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Apps,
    Background,
    System,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Apps => "Applications",
            Category::Background => "Processus en arrière-plan",
            Category::System => "Processus système",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub category: Category,
    /// Identifiant stable : PID racine (ou -2 pour les threads noyau).
    pub key: i32,
    pub name: String,
    pub subtitle: String,
    /// (pid, profondeur) dans l'ordre de l'arbre ; la racine en premier.
    pub pids: Vec<(i32, usize)>,
    pub cpu: f32,
    pub mem: u64,
    pub disk: f64,
    pub gpu: f32,
    pub gpu_mem: u64,
    pub suspended: bool,
}

#[derive(Clone, Default)]
pub struct ProcSnapshot {
    pub procs: HashMap<i32, Proc>,
    pub groups: Vec<Group>,
    pub total_threads: u64,
    /// pdev -> moteur -> temps GPU cumulé (ns), toutes applications confondues.
    pub gpu_engines: HashMap<String, HashMap<String, u64>>,
}

struct Prev {
    start: u64,
    ticks: u64,
    io_r: u64,
    io_w: u64,
    gpu: HashMap<String, u64>,
}

pub struct ProcScanner {
    prev: HashMap<i32, Prev>,
    last: Option<Instant>,
    tck: f64,
    page: u64,
    ncpu: f64,
    users: HashMap<u32, String>,
    desktop: DesktopIndex,
    my_uid: u32,
    boot_time: f64,
}

/// Processus « pivots » : on ne regroupe pas leurs enfants sous eux.
fn is_hub(p: &Proc) -> bool {
    if p.pid <= 2 || p.kernel {
        return true;
    }
    matches!(
        p.name.as_str(),
        "systemd"
            | "sway"
            | "Hyprland"
            | "niri"
            | "river"
            | "labwc"
            | "wayfire"
            | "kwin_wayland"
            | "kwin_x11"
            | "gnome-shell"
            | "gnome-session-b"
            | "plasmashell"
            | "Xwayland"
            | "Xorg"
            | "greetd"
            | "sddm"
            | "gdm"
            | "lightdm"
            | "login"
            | "sshd"
            | "uwsm"
            | "dbus-broker"
            | "dbus-daemon"
    )
}

fn parse_size(v: &str) -> u64 {
    let mut it = v.split_whitespace();
    let n: u64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    match it.next() {
        Some("KiB") | Some("kB") => n * 1024,
        Some("MiB") => n * 1024 * 1024,
        Some("GiB") => n * 1024 * 1024 * 1024,
        _ => n,
    }
}

struct DrmClient {
    pdev: String,
    id: u64,
    engines: HashMap<String, u64>,
    vram: u64,
}

fn drm_clients(pid: i32) -> Vec<DrmClient> {
    let mut out: Vec<DrmClient> = Vec::new();
    let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return out;
    };
    for e in rd.flatten() {
        let Ok(target) = std::fs::read_link(e.path()) else { continue };
        if !target.as_os_str().as_encoded_bytes().starts_with(b"/dev/dri/") {
            continue;
        }
        let fd = e.file_name();
        let Ok(info) = std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{}", fd.to_string_lossy()))
        else {
            continue;
        };
        let mut c = DrmClient { pdev: String::new(), id: u64::MAX, engines: HashMap::new(), vram: 0 };
        let mut vram_res = None;
        let mut vram_legacy = None;
        for line in info.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            let v = v.trim();
            if k == "drm-client-id" {
                c.id = v.parse().unwrap_or(u64::MAX);
            } else if k == "drm-pdev" {
                c.pdev = v.to_owned();
            } else if let Some(engine) = k.strip_prefix("drm-engine-") {
                if engine.starts_with("capacity") {
                    continue;
                }
                let ns: u64 = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                c.engines.insert(engine.to_owned(), ns);
            } else if k == "drm-resident-vram" {
                vram_res = Some(parse_size(v));
            } else if k == "drm-memory-vram" {
                vram_legacy = Some(parse_size(v));
            }
        }
        c.vram = vram_res.or(vram_legacy).unwrap_or(0);
        if c.id == u64::MAX {
            continue;
        }
        if !out.iter().any(|o| o.id == c.id && o.pdev == c.pdev) {
            out.push(c);
        }
    }
    out
}

impl ProcScanner {
    pub fn new(ncpu: usize) -> Self {
        let uptime: f64 = util::read_str("/proc/uptime")
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
            .unwrap_or(0.0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        ProcScanner {
            prev: HashMap::new(),
            last: None,
            tck: util::clk_tck(),
            page: util::page_size(),
            ncpu: ncpu.max(1) as f64,
            users: util::users(),
            desktop: DesktopIndex::load(),
            my_uid: unsafe { libc::getuid() },
            boot_time: now - uptime,
        }
    }

    pub fn boot_time(&self) -> f64 {
        self.boot_time
    }

    pub fn scan(&mut self, windows: &[Window]) -> ProcSnapshot {
        let now = Instant::now();
        let elapsed = self.last.map(|l| now.duration_since(l).as_secs_f64()).unwrap_or(0.0);
        self.last = Some(now);

        let mut procs = HashMap::new();
        let mut new_prev = HashMap::new();
        let mut total_threads = 0u64;
        let mut global_clients: HashMap<(String, u64), HashMap<String, u64>> = HashMap::new();

        let Ok(rd) = std::fs::read_dir("/proc") else {
            return ProcSnapshot::default();
        };
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
                continue;
            };
            let Some((mut p, ticks, start)) = self.read_proc(pid) else { continue };
            total_threads += p.threads as u64;
            let (io_r, io_w) = read_io(pid);

            let mut gpu_map: HashMap<String, u64> = HashMap::new();
            if !p.kernel {
                for c in drm_clients(pid) {
                    for (eng, ns) in &c.engines {
                        *gpu_map.entry(eng.clone()).or_default() += ns;
                    }
                    p.gpu_mem += c.vram;
                    let g = global_clients.entry((c.pdev.clone(), c.id)).or_default();
                    for (eng, ns) in c.engines {
                        let v = g.entry(eng).or_default();
                        *v = (*v).max(ns);
                    }
                }
            }

            if let Some(prev) = self.prev.get(&pid).filter(|pr| pr.start == start)
                && elapsed > 0.0
            {
                let dt = ticks.saturating_sub(prev.ticks) as f64 / self.tck;
                p.cpu = ((dt / elapsed / self.ncpu) * 100.0).min(100.0) as f32;
                p.disk_read = io_r.saturating_sub(prev.io_r) as f64 / elapsed;
                p.disk_write = io_w.saturating_sub(prev.io_w) as f64 / elapsed;
                let mut best = 0.0f64;
                for (eng, ns) in &gpu_map {
                    let before = prev.gpu.get(eng).copied().unwrap_or(*ns);
                    let pct = ns.saturating_sub(before) as f64 / (elapsed * 1e9) * 100.0;
                    best = best.max(pct);
                }
                p.gpu = best.min(100.0) as f32;
            }
            p.start_secs = start as f64 / self.tck;
            new_prev.insert(pid, Prev { start, ticks, io_r, io_w, gpu: gpu_map });
            procs.insert(pid, p);
        }
        self.prev = new_prev;

        let mut gpu_engines: HashMap<String, HashMap<String, u64>> = HashMap::new();
        for ((pdev, _), engines) in global_clients {
            let g = gpu_engines.entry(pdev).or_default();
            for (eng, ns) in engines {
                *g.entry(eng).or_default() += ns;
            }
        }

        let groups = self.group(&procs, windows);
        ProcSnapshot { procs, groups, total_threads, gpu_engines }
    }

    fn read_proc(&self, pid: i32) -> Option<(Proc, u64, u64)> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let open = stat.find('(')?;
        let close = stat.rfind(')')?;
        let comm = stat[open + 1..close].to_owned();
        let f: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        let state = f.first()?.chars().next().unwrap_or('?');
        let ppid: i32 = f.get(1)?.parse().ok()?;
        let flags: u64 = f.get(6)?.parse().ok()?;
        let threads: u32 = f.get(17)?.parse().ok()?;
        let utime: u64 = f.get(11)?.parse().ok()?;
        let stime: u64 = f.get(12)?.parse().ok()?;
        let start: u64 = f.get(19)?.parse().ok()?;
        let kernel = flags & 0x0020_0000 != 0 || ppid == 2 || pid == 2;

        let uid = std::fs::metadata(format!("/proc/{pid}")).ok()?.uid();
        let user = self.users.get(&uid).cloned().unwrap_or_else(|| uid.to_string());

        let mut cmdline = String::new();
        let mut name = comm.clone();
        if !kernel
            && let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline"))
        {
            let args: Vec<String> = raw
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            cmdline = args.join(" ");
            // Le comm est tronqué à 15 caractères : on prend le nom complet si possible
            // (utile pour les .exe lancés via wine).
            if let Some(arg0) = args.first() {
                let base = arg0.rsplit(['/', '\\']).next().unwrap_or(arg0);
                let base = base.split(' ').next().unwrap_or(base);
                if (base.len() > comm.len() && base.starts_with(&comm))
                    || (comm.len() >= 15 && base.to_lowercase().starts_with(&comm.to_lowercase()))
                {
                    name = base.to_owned();
                }
            }
        }

        let mut mem = 0;
        if let Some(statm) = util::read_str(format!("/proc/{pid}/statm")) {
            let v: Vec<u64> = statm.split_whitespace().filter_map(|s| s.parse().ok()).collect();
            if v.len() >= 3 {
                mem = v[1].saturating_sub(v[2]) * self.page;
            }
        }

        let p = Proc {
            pid,
            ppid,
            uid,
            user,
            name,
            cmdline,
            state,
            threads,
            kernel,
            mem,
            ..Default::default()
        };
        Some((p, utime + stime, start))
    }

    fn category_of(&self, p: &Proc) -> Category {
        if p.uid == self.my_uid && self.my_uid != 0 { Category::Background } else { Category::System }
    }

    fn group(&mut self, procs: &HashMap<i32, Proc>, windows: &[Window]) -> Vec<Group> {
        // Fenêtres par PID propriétaire.
        let mut win_by_pid: HashMap<i32, Vec<&Window>> = HashMap::new();
        for w in windows {
            if procs.contains_key(&w.pid) {
                win_by_pid.entry(w.pid).or_default().push(w);
            }
        }

        // Sans sway : on se rabat sur les scopes systemd « app-*.scope ».
        let mut scope_names: HashMap<i32, String> = HashMap::new();
        if win_by_pid.is_empty() {
            let mut best: HashMap<String, (f64, i32)> = HashMap::new();
            for p in procs.values() {
                if p.uid != self.my_uid || p.kernel {
                    continue;
                }
                let cg = read_cgroup(p.pid);
                let leaf = cg.rsplit('/').next().unwrap_or("").to_owned();
                if leaf.starts_with("app-") && leaf.ends_with(".scope") {
                    let e = best.entry(leaf).or_insert((f64::MAX, p.pid));
                    if p.start_secs < e.0 {
                        *e = (p.start_secs, p.pid);
                    }
                }
            }
            for (leaf, (_, pid)) in best {
                scope_names.insert(pid, scope_app_name(&leaf));
            }
        }
        let is_app_root = |pid: i32| win_by_pid.contains_key(&pid) || scope_names.contains_key(&pid);

        // Enfants par parent (triés par PID pour la stabilité).
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for p in procs.values() {
            children.entry(p.ppid).or_default().push(p.pid);
        }
        for v in children.values_mut() {
            v.sort_unstable();
        }

        let mut assigned: HashSet<i32> = HashSet::new();
        let mut groups = Vec::new();

        // Collecte récursive d'un sous-arbre, en s'arrêtant aux autres applications.
        fn collect(
            pid: i32,
            depth: usize,
            children: &HashMap<i32, Vec<i32>>,
            stop: &dyn Fn(i32) -> bool,
            assigned: &mut HashSet<i32>,
            out: &mut Vec<(i32, usize)>,
        ) {
            if !assigned.insert(pid) {
                return;
            }
            out.push((pid, depth));
            if let Some(ch) = children.get(&pid) {
                for &c in ch {
                    if !stop(c) {
                        collect(c, depth + 1, children, stop, assigned, out);
                    }
                }
            }
        }

        // 1) Applications : chaque processus possédant une fenêtre devient un groupe,
        //    avec ses descendants (sauf ceux qui ont eux-mêmes une fenêtre).
        let mut app_roots: Vec<i32> = win_by_pid.keys().chain(scope_names.keys()).copied().collect();
        app_roots.sort_unstable();
        app_roots.dedup();
        for root in app_roots {
            let mut pids = Vec::new();
            let stop = |c: i32| is_app_root(c) || procs.get(&c).is_some_and(is_hub);
            collect(root, 0, &children, &stop, &mut assigned, &mut pids);
            let p = &procs[&root];
            let (name, subtitle) = if root == std::process::id() as i32 {
                ("Gestionnaire des tâches".to_owned(), String::new())
            } else if let Some(ws) = win_by_pid.get(&root) {
                let w = ws[0];
                let pretty = self.desktop.name_for(&w.app_id).map(str::to_owned);
                let name = match pretty {
                    Some(n) => n,
                    None if w.app_id.is_empty() || w.app_id.to_lowercase().ends_with(".exe") => {
                        if w.title.is_empty() { p.name.clone() } else { w.title.clone() }
                    }
                    None => self.desktop.name_for(&p.name).map(str::to_owned).unwrap_or_else(|| {
                        let mut c = w.app_id.rsplit('.').next().unwrap_or(&w.app_id).chars();
                        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                    }),
                };
                let titles: Vec<&str> = ws.iter().map(|w| w.title.as_str()).filter(|t| *t != name).collect();
                let mut sub = titles.join(" · ");
                if ws.len() > 1 {
                    sub = format!("{} fenêtres — {sub}", ws.len());
                }
                (name, sub)
            } else {
                let n = scope_names[&root].clone();
                (self.desktop.name_for(&n).map(str::to_owned).unwrap_or(n), String::new())
            };
            groups.push(make_group(Category::Apps, root, name, subtitle, pids, procs));
        }

        // 2) Threads noyau : un seul groupe.
        let mut kthreads: Vec<(i32, usize)> = procs
            .values()
            .filter(|p| p.kernel && !assigned.contains(&p.pid))
            .map(|p| (p.pid, if p.pid == 2 { 0 } else { 1 }))
            .collect();
        if !kthreads.is_empty() {
            kthreads.sort_unstable_by_key(|(pid, d)| (*d, *pid));
            for (pid, _) in &kthreads {
                assigned.insert(*pid);
            }
            let n = kthreads.len();
            groups.push(make_group(
                Category::System,
                -2,
                "Threads du noyau".into(),
                format!("{n} threads"),
                kthreads,
                procs,
            ));
        }

        // 3) Le reste : on remonte l'arbre jusqu'au premier ancêtre dont le parent est un pivot
        //    (ou appartient à une autre catégorie).
        let mut roots: Vec<i32> = Vec::new();
        for p in procs.values() {
            if assigned.contains(&p.pid) {
                continue;
            }
            let cat = self.category_of(p);
            let mut cur = p;
            if !is_hub(cur) {
                while let Some(parent) = procs.get(&cur.ppid) {
                    if is_hub(parent) || assigned.contains(&parent.pid) || self.category_of(parent) != cat {
                        break;
                    }
                    cur = parent;
                }
            }
            roots.push(cur.pid);
        }
        roots.sort_unstable();
        roots.dedup();
        for root in roots {
            if assigned.contains(&root) {
                continue;
            }
            let p = &procs[&root];
            let cat = self.category_of(p);
            let mut pids = Vec::new();
            let stop = |c: i32| {
                procs.get(&c).is_none_or(|cp| is_hub(cp) || self.category_of(cp) != cat || is_app_root(c))
            };
            if is_hub(p) {
                assigned.insert(root);
                pids.push((root, 0));
            } else {
                collect(root, 0, &children, &stop, &mut assigned, &mut pids);
            }
            let cg = read_cgroup(root);
            let unit = cg
                .rsplit('/')
                .find(|s| s.ends_with(".service") || s.ends_with(".scope"))
                .unwrap_or("")
                .to_owned();
            let name = self.desktop.name_for(&p.name).map(str::to_owned).unwrap_or_else(|| p.name.clone());
            groups.push(make_group(cat, root, name, unit, pids, procs));
        }
        groups
    }
}

fn make_group(
    category: Category,
    key: i32,
    name: String,
    subtitle: String,
    pids: Vec<(i32, usize)>,
    procs: &HashMap<i32, Proc>,
) -> Group {
    let mut g = Group {
        category,
        key,
        name,
        subtitle,
        pids,
        cpu: 0.0,
        mem: 0,
        disk: 0.0,
        gpu: 0.0,
        gpu_mem: 0,
        suspended: false,
    };
    let mut all_stopped = true;
    for (pid, _) in &g.pids {
        if let Some(p) = procs.get(pid) {
            g.cpu += p.cpu;
            g.mem += p.mem;
            g.disk += p.disk_read + p.disk_write;
            g.gpu += p.gpu;
            g.gpu_mem += p.gpu_mem;
            all_stopped &= matches!(p.state, 'T' | 't');
        }
    }
    g.gpu = g.gpu.min(100.0);
    g.suspended = all_stopped && !g.pids.is_empty();
    g
}

fn read_io(pid: i32) -> (u64, u64) {
    let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/io")) else {
        return (0, 0);
    };
    let (mut r, mut w) = (0, 0);
    for line in s.lines() {
        if let Some(v) = line.strip_prefix("read_bytes: ") {
            r = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("write_bytes: ") {
            w = v.trim().parse().unwrap_or(0);
        }
    }
    (r, w)
}

pub fn read_cgroup(pid: i32) -> String {
    util::read_str(format!("/proc/{pid}/cgroup"))
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("0::").map(str::to_owned)))
        .unwrap_or_default()
}

/// "app-gnome-org.mozilla.firefox-1234.scope" -> "org.mozilla.firefox"
fn scope_app_name(leaf: &str) -> String {
    let s = leaf.trim_start_matches("app-").trim_end_matches(".scope");
    let s = s.rsplit_once('-').filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit())).map(|(a, _)| a).unwrap_or(s);
    let s = s
        .strip_prefix("gnome-")
        .or_else(|| s.strip_prefix("kde-"))
        .or_else(|| s.strip_prefix("flatpak-"))
        .unwrap_or(s);
    s.replace("\\x2d", "-")
}

/// Envoie un signal. Retourne les PID pour lesquels la permission a été refusée.
pub fn send_signal(pids: &[i32], sig: i32) -> Result<(), (Vec<i32>, String)> {
    let mut denied = Vec::new();
    let mut last_err = String::new();
    for &pid in pids {
        if pid <= 1 {
            continue;
        }
        let r = unsafe { libc::kill(pid, sig) };
        if r != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EPERM) {
                denied.push(pid);
            } else if err.raw_os_error() != Some(libc::ESRCH) {
                last_err = err.to_string();
            }
        }
    }
    if denied.is_empty() && last_err.is_empty() {
        Ok(())
    } else {
        Err((denied, last_err))
    }
}

/// Réessaie avec pkexec (fenêtre d'authentification polkit).
pub fn send_signal_privileged(pids: Vec<i32>, sig_name: &'static str) {
    std::thread::spawn(move || {
        let mut cmd = std::process::Command::new("pkexec");
        cmd.arg("kill").arg("-s").arg(sig_name);
        for p in pids {
            cmd.arg(p.to_string());
        }
        let _ = cmd.status();
    });
}
