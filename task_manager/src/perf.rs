//! Statistiques matérielles : CPU, mémoire, disques, réseau, GPU.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::util::{read_i64, read_str, read_u64};

pub const HISTORY: usize = 60;

#[derive(Clone, Default)]
pub struct History(pub VecDeque<f32>);

impl History {
    pub fn push(&mut self, v: f32) {
        if self.0.len() >= HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }
    pub fn last(&self) -> f32 {
        self.0.back().copied().unwrap_or(0.0)
    }
    pub fn max(&self) -> f32 {
        self.0.iter().copied().fold(0.0, f32::max)
    }
}

// ---------------------------------------------------------------- CPU

#[derive(Clone, Default)]
pub struct CacheInfo {
    pub level: u32,
    pub kind: String,
    pub size_kb: u64,
    pub instances: usize,
}

#[derive(Clone, Default)]
pub struct CpuStatic {
    pub model: String,
    pub vendor: String,
    pub sockets: usize,
    pub cores: usize,
    pub threads: usize,
    pub caches: Vec<CacheInfo>,
    pub min_mhz: f64,
    pub max_mhz: f64,
    pub base_mhz: Option<f64>,
    pub virtualization: Option<&'static str>,
    pub governor: String,
    pub driver: String,
    pub arch: String,
    pub family_model: String,
    pub microcode: String,
    pub flags_count: usize,
    pub interesting_flags: Vec<String>,
    /// Pour chaque CPU logique : (cœur physique, socket)
    pub topology: Vec<(usize, usize)>,
}

#[derive(Clone, Default)]
pub struct CpuDyn {
    pub total: History,
    pub per_core: Vec<History>,
    pub user_pct: f32,
    pub system_pct: f32,
    pub iowait_pct: f32,
    pub freq_mhz: Vec<f64>,
    pub temps: Vec<(String, f64)>,
    pub load: [f64; 3],
    pub uptime: u64,
    pub ctxt_rate: f64,
    pub intr_rate: f64,
    pub procs: usize,
    pub threads: u64,
    pub handles: u64,
    pub power_w: Option<f64>,
}

// ---------------------------------------------------------------- Mémoire

#[derive(Clone, Default)]
pub struct MemDyn {
    pub info: HashMap<String, u64>,
    pub used_hist: History,
    pub swap_hist: History,
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

impl MemDyn {
    pub fn get(&self, k: &str) -> u64 {
        self.info.get(k).copied().unwrap_or(0)
    }
}

// ---------------------------------------------------------------- Disques

#[derive(Clone, Default)]
pub struct Mount {
    pub device: String,
    pub mountpoint: String,
    pub fstype: String,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Default)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub kind: String,
    pub size: u64,
    pub serial: String,
    pub firmware: String,
    pub removable: bool,
    pub active: History,
    pub read: History,
    pub write: History,
    pub read_rate: f64,
    pub write_rate: f64,
    pub read_total: u64,
    pub write_total: u64,
    pub read_iops: f64,
    pub write_iops: f64,
    pub avg_resp_ms: f64,
    pub temp: Option<f64>,
    pub mounts: Vec<Mount>,
    pub scheduler: String,
}

// ---------------------------------------------------------------- Réseau

#[derive(Clone, Default)]
pub struct NetIf {
    pub name: String,
    pub kind: String,
    pub up: bool,
    pub mac: String,
    pub mtu: u64,
    pub speed: Option<i64>,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub rx: History,
    pub tx: History,
    pub rx_rate: f64,
    pub tx_rate: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub driver: String,
    pub wifi_quality: Option<f64>,
    pub wifi_signal: Option<f64>,
    pub virtual_if: bool,
}

// ---------------------------------------------------------------- GPU

#[derive(Clone, Default)]
pub struct Gpu {
    pub card: String,
    pub name: String,
    pub vendor: String,
    pub driver: String,
    pub pci_slot: String,
    pub pci_id: String,
    pub vbios: String,
    pub usage: History,
    pub engines: Vec<(String, History)>,
    pub mem_busy: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub vram_hist: History,
    pub gtt_used: Option<u64>,
    pub gtt_total: Option<u64>,
    pub temps: Vec<(String, f64)>,
    pub power_w: Option<f64>,
    pub power_cap_w: Option<f64>,
    pub fan_rpm: Option<u64>,
    pub fan_pct: Option<f64>,
    pub core_mhz: Option<f64>,
    pub mem_mhz: Option<f64>,
    pub voltage_mv: Option<f64>,
    pub sclk_levels: Vec<String>,
    pub mclk_levels: Vec<String>,
    pub pcie_link: String,
    pub pcie_max: String,
    pub perf_level: String,
}

#[derive(Clone, Default)]
pub struct PerfSnapshot {
    pub cpu_static: CpuStatic,
    pub cpu: CpuDyn,
    pub mem: MemDyn,
    pub disks: Vec<Disk>,
    pub nets: Vec<NetIf>,
    pub gpus: Vec<Gpu>,
    pub hostname: String,
    pub kernel: String,
}

// ---------------------------------------------------------------- Collecteur

struct DiskPrev {
    rd: u64,
    rd_sec: u64,
    wr: u64,
    wr_sec: u64,
    ticks: u64,
    time_in_q: u64,
}

pub struct PerfCollector {
    pub snap: PerfSnapshot,
    last: Option<Instant>,
    cpu_prev: Vec<[u64; 10]>,
    ctxt_prev: Option<(u64, u64)>,
    disk_prev: HashMap<String, DiskPrev>,
    net_prev: HashMap<String, (u64, u64)>,
    gpu_eng_prev: HashMap<String, HashMap<String, u64>>,
    energy_prev: Option<(u64, Instant)>,
    pci_ids: HashMap<String, String>,
}

impl PerfCollector {
    pub fn new() -> Self {
        let cpu_static = cpu_static();
        let n = cpu_static.threads;
        let mut snap = PerfSnapshot {
            cpu_static,
            hostname: read_str("/proc/sys/kernel/hostname").unwrap_or_default(),
            kernel: read_str("/proc/sys/kernel/osrelease").unwrap_or_default(),
            ..Default::default()
        };
        snap.cpu.per_core = vec![History::default(); n];
        PerfCollector {
            snap,
            last: None,
            cpu_prev: Vec::new(),
            ctxt_prev: None,
            disk_prev: HashMap::new(),
            net_prev: HashMap::new(),
            gpu_eng_prev: HashMap::new(),
            energy_prev: None,
            pci_ids: HashMap::new(),
        }
    }

    pub fn ncpu(&self) -> usize {
        self.snap.cpu_static.threads
    }

    pub fn update(
        &mut self,
        nprocs: usize,
        threads: u64,
        gpu_engines: &HashMap<String, HashMap<String, u64>>,
    ) {
        let now = Instant::now();
        let elapsed = self.last.map(|l| now.duration_since(l).as_secs_f64()).unwrap_or(0.0);
        self.last = Some(now);
        self.update_cpu(elapsed);
        self.snap.cpu.procs = nprocs;
        self.snap.cpu.threads = threads;
        self.update_mem();
        self.update_disks(elapsed);
        self.update_nets(elapsed);
        self.update_gpus(elapsed, gpu_engines);
    }

    fn update_cpu(&mut self, elapsed: f64) {
        let Some(stat) = read_str("/proc/stat") else { return };
        let mut rows: Vec<[u64; 10]> = Vec::new();
        let mut ctxt: u64 = 0;
        let mut intr: u64 = 0;
        for line in stat.lines() {
            if line.starts_with("cpu") {
                let mut it = line.split_whitespace();
                it.next();
                let mut r = [0u64; 10];
                for (i, v) in it.take(10).enumerate() {
                    r[i] = v.parse().unwrap_or(0);
                }
                rows.push(r);
            } else if let Some(v) = line.strip_prefix("ctxt ") {
                ctxt = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("intr ") {
                intr = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
        }
        let c = &mut self.snap.cpu;
        if self.cpu_prev.len() == rows.len() {
            for (i, (now, prev)) in rows.iter().zip(&self.cpu_prev).enumerate() {
                // user nice system idle iowait irq softirq steal guest guest_nice
                let d: Vec<f64> = (0..8).map(|k| now[k].saturating_sub(prev[k]) as f64).collect();
                let total: f64 = d.iter().sum();
                let busy = total - d[3] - d[4];
                let pct = if total > 0.0 { (busy / total * 100.0) as f32 } else { 0.0 };
                if i == 0 {
                    c.total.push(pct);
                    if total > 0.0 {
                        c.user_pct = ((d[0] + d[1]) / total * 100.0) as f32;
                        c.system_pct = ((d[2] + d[5] + d[6]) / total * 100.0) as f32;
                        c.iowait_pct = (d[4] / total * 100.0) as f32;
                    }
                } else if let Some(h) = c.per_core.get_mut(i - 1) {
                    h.push(pct);
                }
            }
        }
        if c.per_core.len() < rows.len().saturating_sub(1) {
            c.per_core.resize(rows.len() - 1, History::default());
        }
        self.cpu_prev = rows;
        if let Some((pc, pi)) = self.ctxt_prev
            && elapsed > 0.0
        {
            c.ctxt_rate = ctxt.saturating_sub(pc) as f64 / elapsed;
            c.intr_rate = intr.saturating_sub(pi) as f64 / elapsed;
        }
        self.ctxt_prev = Some((ctxt, intr));

        c.freq_mhz = (0..self.snap.cpu_static.threads)
            .map(|i| {
                read_u64(format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq"))
                    .map(|k| k as f64 / 1000.0)
                    .unwrap_or(0.0)
            })
            .collect();
        if c.freq_mhz.iter().all(|f| *f == 0.0)
            && let Some(ci) = read_str("/proc/cpuinfo")
        {
            c.freq_mhz = ci
                .lines()
                .filter(|l| l.starts_with("cpu MHz"))
                .filter_map(|l| l.split(':').nth(1)?.trim().parse().ok())
                .collect();
        }

        if let Some(l) = read_str("/proc/loadavg") {
            let v: Vec<f64> = l.split_whitespace().take(3).filter_map(|s| s.parse().ok()).collect();
            if v.len() == 3 {
                c.load = [v[0], v[1], v[2]];
            }
        }
        c.uptime = read_str("/proc/uptime")
            .and_then(|s| s.split('.').next().and_then(|v| v.parse().ok()))
            .unwrap_or(0);
        c.handles = read_str("/proc/sys/fs/file-nr")
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
            .unwrap_or(0);
        c.temps = cpu_temps();

        // Puissance via RAPL si lisible.
        let energy = ["/sys/class/powercap/intel-rapl:0/energy_uj", "/sys/class/powercap/amd-rapl:0/energy_uj"]
            .iter()
            .find_map(read_u64);
        c.power_w = None;
        if let Some(e) = energy {
            let now = Instant::now();
            if let Some((pe, pt)) = self.energy_prev {
                let dt = now.duration_since(pt).as_secs_f64();
                if dt > 0.0 && e >= pe {
                    c.power_w = Some((e - pe) as f64 / 1e6 / dt);
                }
            }
            self.energy_prev = Some((e, now));
        }
    }

    fn update_mem(&mut self) {
        let Some(s) = read_str("/proc/meminfo") else { return };
        let m = &mut self.snap.mem;
        m.info.clear();
        for line in s.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let kb: u64 = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let mult = if v.trim_end().ends_with("kB") { 1024 } else { 1 };
                m.info.insert(k.to_owned(), kb * mult);
            }
        }
        m.total = m.get("MemTotal");
        m.available = m.get("MemAvailable");
        m.used = m.total.saturating_sub(m.available);
        m.swap_total = m.get("SwapTotal");
        m.swap_used = m.swap_total.saturating_sub(m.get("SwapFree"));
        let pct = if m.total > 0 { m.used as f32 / m.total as f32 * 100.0 } else { 0.0 };
        m.used_hist.push(pct);
        let spct = if m.swap_total > 0 { m.swap_used as f32 / m.swap_total as f32 * 100.0 } else { 0.0 };
        m.swap_hist.push(spct);
    }

    fn update_disks(&mut self, elapsed: f64) {
        let Some(ds) = read_str("/proc/diskstats") else { return };
        let mounts = read_mounts();
        let mut seen = Vec::new();
        for line in ds.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 14 {
                continue;
            }
            let name = f[2].to_owned();
            let sys = PathBuf::from(format!("/sys/block/{name}"));
            if !sys.exists()
                || name.starts_with("loop")
                || name.starts_with("ram")
                || name.starts_with("dm-")
                || name.starts_with("md")
                || name.starts_with("sr")
            {
                continue;
            }
            if read_u64(sys.join("size")).unwrap_or(0) == 0 {
                continue;
            }
            let v = |i: usize| f[i].parse::<u64>().unwrap_or(0);
            let cur = DiskPrev { rd: v(3), rd_sec: v(5), wr: v(7), wr_sec: v(9), ticks: v(12), time_in_q: v(13) };
            let idx = match self.snap.disks.iter().position(|d| d.name == name) {
                Some(i) => i,
                None => {
                    self.snap.disks.push(disk_static(&name, &sys));
                    self.snap.disks.len() - 1
                }
            };
            seen.push(name.clone());
            let d = &mut self.snap.disks[idx];
            d.read_total = cur.rd_sec * 512;
            d.write_total = cur.wr_sec * 512;
            if let Some(p) = self.disk_prev.get(&name)
                && elapsed > 0.0
            {
                d.read_rate = cur.rd_sec.saturating_sub(p.rd_sec) as f64 * 512.0 / elapsed;
                d.write_rate = cur.wr_sec.saturating_sub(p.wr_sec) as f64 * 512.0 / elapsed;
                d.read_iops = cur.rd.saturating_sub(p.rd) as f64 / elapsed;
                d.write_iops = cur.wr.saturating_sub(p.wr) as f64 / elapsed;
                let ios = cur.rd.saturating_sub(p.rd) + cur.wr.saturating_sub(p.wr);
                d.avg_resp_ms =
                    if ios > 0 { cur.time_in_q.saturating_sub(p.time_in_q) as f64 / ios as f64 } else { 0.0 };
                let active = (cur.ticks.saturating_sub(p.ticks) as f64 / (elapsed * 1000.0) * 100.0).min(100.0);
                d.active.push(active as f32);
                d.read.push(d.read_rate as f32);
                d.write.push(d.write_rate as f32);
            }
            d.temp = disk_temp(&sys);
            d.mounts = mounts
                .iter()
                .filter(|m| belongs_to_disk(&m.device, &name))
                .cloned()
                .collect();
            self.disk_prev.insert(name, cur);
        }
        self.snap.disks.retain(|d| seen.contains(&d.name));
    }

    fn update_nets(&mut self, elapsed: f64) {
        let Some(s) = read_str("/proc/net/dev") else { return };
        let addrs = if_addrs();
        let wireless = read_str("/proc/net/wireless").unwrap_or_default();
        let mut seen = Vec::new();
        for line in s.lines().skip(2) {
            let Some((name, rest)) = line.split_once(':') else { continue };
            let name = name.trim().to_owned();
            if name == "lo" {
                continue;
            }
            let v: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if v.len() < 16 {
                continue;
            }
            let sys = PathBuf::from(format!("/sys/class/net/{name}"));
            let virtual_if = !sys.join("device").exists();
            let up = read_str(sys.join("operstate")).is_some_and(|s| s == "up" || s == "unknown")
                && read_u64(sys.join("carrier")).unwrap_or(0) == 1;
            // On masque les interfaces virtuelles inactives (veth, docker, …)
            if virtual_if && !up {
                continue;
            }
            let idx = match self.snap.nets.iter().position(|n| n.name == name) {
                Some(i) => i,
                None => {
                    let kind = if sys.join("wireless").exists() || sys.join("phy80211").exists() {
                        "Wi-Fi"
                    } else if virtual_if {
                        if name.starts_with("wg") || name.starts_with("tun") || name.starts_with("tailscale") {
                            "VPN"
                        } else {
                            "Virtuelle"
                        }
                    } else {
                        "Ethernet"
                    };
                    let driver = std::fs::read_link(sys.join("device/driver"))
                        .ok()
                        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
                        .unwrap_or_default();
                    self.snap.nets.push(NetIf { name: name.clone(), kind: kind.into(), driver, virtual_if, ..Default::default() });
                    self.snap.nets.len() - 1
                }
            };
            seen.push(name.clone());
            let n = &mut self.snap.nets[idx];
            n.up = up;
            n.mac = read_str(sys.join("address")).unwrap_or_default();
            n.mtu = read_u64(sys.join("mtu")).unwrap_or(0);
            n.speed = read_i64(sys.join("speed")).filter(|s| *s > 0);
            n.rx_total = v[0];
            n.rx_packets = v[1];
            n.rx_errors = v[2];
            n.tx_total = v[8];
            n.tx_packets = v[9];
            n.tx_errors = v[10];
            if let Some((prx, ptx)) = self.net_prev.get(&name)
                && elapsed > 0.0
            {
                n.rx_rate = v[0].saturating_sub(*prx) as f64 / elapsed;
                n.tx_rate = v[8].saturating_sub(*ptx) as f64 / elapsed;
                n.rx.push(n.rx_rate as f32);
                n.tx.push(n.tx_rate as f32);
            }
            self.net_prev.insert(name.clone(), (v[0], v[8]));
            n.ipv4 = addrs.get(&name).map(|a| a.0.clone()).unwrap_or_default();
            n.ipv6 = addrs.get(&name).map(|a| a.1.clone()).unwrap_or_default();
            n.wifi_quality = None;
            n.wifi_signal = None;
            for wl in wireless.lines() {
                if let Some((wn, rest)) = wl.split_once(':')
                    && wn.trim() == name
                {
                    let f: Vec<f64> =
                        rest.split_whitespace().filter_map(|x| x.trim_end_matches('.').parse().ok()).collect();
                    if f.len() >= 3 {
                        n.wifi_quality = Some(f[1] / 70.0 * 100.0);
                        n.wifi_signal = Some(f[2]);
                    }
                }
            }
        }
        self.snap.nets.retain(|n| seen.contains(&n.name));
        self.snap.nets.sort_by_key(|n| (n.virtual_if, !n.up, n.name.clone()));
    }

    fn update_gpus(&mut self, elapsed: f64, engines: &HashMap<String, HashMap<String, u64>>) {
        if self.snap.gpus.is_empty() {
            self.discover_gpus();
        }
        let nvidia = nvidia_query();
        for g in &mut self.snap.gpus {
            let dev = PathBuf::from(format!("/sys/class/drm/{}/device", g.card));
            // Moteurs (depuis fdinfo de tous les processus)
            let mut total_busy: Option<f32> = None;
            if let Some(eng) = engines.get(&g.pci_slot) {
                let prev = self.gpu_eng_prev.entry(g.pci_slot.clone()).or_default();
                if elapsed > 0.0 {
                    for (name, ns) in eng {
                        let before = prev.get(name).copied().unwrap_or(*ns);
                        let pct = (ns.saturating_sub(before) as f64 / (elapsed * 1e9) * 100.0).min(100.0) as f32;
                        let label = engine_label(name);
                        match g.engines.iter_mut().find(|(n, _)| *n == label) {
                            Some((_, h)) => h.push(pct),
                            None => {
                                let mut h = History::default();
                                h.push(pct);
                                g.engines.push((label, h));
                            }
                        }
                        total_busy = Some(total_busy.unwrap_or(0.0).max(pct));
                    }
                    g.engines.sort_by(|a, b| a.0.cmp(&b.0));
                }
                *prev = eng.clone();
            }

            if g.driver == "amdgpu" {
                let busy = read_u64(dev.join("gpu_busy_percent")).map(|v| v as f32);
                g.usage.push(busy.or(total_busy).unwrap_or(0.0));
                g.mem_busy = read_u64(dev.join("mem_busy_percent")).map(|v| v as f32);
                g.vram_used = read_u64(dev.join("mem_info_vram_used"));
                g.vram_total = read_u64(dev.join("mem_info_vram_total"));
                g.gtt_used = read_u64(dev.join("mem_info_gtt_used"));
                g.gtt_total = read_u64(dev.join("mem_info_gtt_total"));
                g.sclk_levels = read_levels(&dev.join("pp_dpm_sclk"));
                g.mclk_levels = read_levels(&dev.join("pp_dpm_mclk"));
                g.perf_level = read_str(dev.join("power_dpm_force_performance_level")).unwrap_or_default();
            } else if g.driver == "nvidia" {
                if let Some(n) = &nvidia {
                    let f = |k: &str| n.get(k).and_then(|v| v.parse::<f64>().ok());
                    g.usage.push(f("utilization.gpu").unwrap_or(0.0) as f32);
                    g.mem_busy = f("utilization.memory").map(|v| v as f32);
                    g.vram_used = f("memory.used").map(|v| (v * 1024.0 * 1024.0) as u64);
                    g.vram_total = f("memory.total").map(|v| (v * 1024.0 * 1024.0) as u64);
                    g.temps = f("temperature.gpu").map(|t| vec![("GPU".into(), t)]).unwrap_or_default();
                    g.power_w = f("power.draw");
                    g.power_cap_w = f("power.limit");
                    g.core_mhz = f("clocks.gr");
                    g.mem_mhz = f("clocks.mem");
                    g.fan_pct = f("fan.speed");
                    if let Some(name) = n.get("name") {
                        g.name = name.clone();
                    }
                } else {
                    g.usage.push(total_busy.unwrap_or(0.0));
                }
            } else {
                g.usage.push(total_busy.unwrap_or(0.0));
                // Intel i915 / xe
                let card = PathBuf::from(format!("/sys/class/drm/{}", g.card));
                g.core_mhz = read_u64(card.join("gt_act_freq_mhz"))
                    .or_else(|| read_u64(card.join("gt_cur_freq_mhz")))
                    .or_else(|| read_u64(dev.join("tile0/gt0/freq0/act_freq")))
                    .map(|v| v as f64);
            }
            if let Some(u) = g.vram_used
                && let Some(t) = g.vram_total.filter(|t| *t > 0)
            {
                g.vram_hist.push(u as f32 / t as f32 * 100.0);
            }

            if let Some(hw) = find_hwmon(&dev) {
                let temps = hwmon_temps(&hw);
                if !temps.is_empty() {
                    g.temps = temps;
                }
                g.power_w = read_u64(hw.join("power1_average"))
                    .or_else(|| read_u64(hw.join("power1_input")))
                    .map(|v| v as f64 / 1e6)
                    .or(g.power_w);
                g.power_cap_w = read_u64(hw.join("power1_cap")).map(|v| v as f64 / 1e6).or(g.power_cap_w);
                g.fan_rpm = read_u64(hw.join("fan1_input"));
                if let (Some(pwm), Some(max)) = (read_u64(hw.join("pwm1")), read_u64(hw.join("pwm1_max")).or(Some(255))) {
                    g.fan_pct = Some(pwm as f64 / max as f64 * 100.0);
                }
                if let Some(f) = read_u64(hw.join("freq1_input")) {
                    g.core_mhz = Some(f as f64 / 1e6);
                }
                if let Some(f) = read_u64(hw.join("freq2_input")) {
                    g.mem_mhz = Some(f as f64 / 1e6);
                }
                g.voltage_mv = read_u64(hw.join("in0_input")).map(|v| v as f64);
            }
            let speed = read_str(dev.join("current_link_speed")).unwrap_or_default();
            let width = read_str(dev.join("current_link_width")).unwrap_or_default();
            if !speed.is_empty() {
                g.pcie_link = format!("{speed} x{width}");
                g.pcie_max = format!(
                    "{} x{}",
                    read_str(dev.join("max_link_speed")).unwrap_or_default(),
                    read_str(dev.join("max_link_width")).unwrap_or_default()
                );
            }
        }
    }

    fn discover_gpus(&mut self) {
        let Ok(rd) = std::fs::read_dir("/sys/class/drm") else { return };
        let mut cards: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("card") && !n.contains('-'))
            .collect();
        cards.sort();
        if self.pci_ids.is_empty() {
            self.pci_ids = load_pci_ids();
        }
        for card in cards {
            let dev = PathBuf::from(format!("/sys/class/drm/{card}/device"));
            let uevent = read_str(dev.join("uevent")).unwrap_or_default();
            let get = |k: &str| {
                uevent.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim_start_matches('=').to_owned()))
            };
            let driver = get("DRIVER").unwrap_or_default();
            let pci_id = get("PCI_ID").unwrap_or_default();
            let slot = get("PCI_SLOT_NAME").unwrap_or_default();
            let lookup = pci_id.to_lowercase().replace(':', " ");
            let vendor_id = lookup.split(' ').next().unwrap_or("").to_owned();
            let vendor = self.pci_ids.get(&vendor_id).cloned().unwrap_or_else(|| match vendor_id.as_str() {
                "1002" => "AMD".into(),
                "10de" => "NVIDIA".into(),
                "8086" => "Intel".into(),
                _ => vendor_id.clone(),
            });
            let mut name = self.pci_ids.get(&lookup).cloned().unwrap_or_else(|| format!("GPU {pci_id}"));
            if let Some(sub) = get("PCI_SUBSYS_ID") {
                let key = format!("{lookup} {}", sub.to_lowercase().replace(':', " "));
                if let Some(n) = self.pci_ids.get(&key) {
                    name = format!("{name} ({n})");
                }
            }
            self.snap.gpus.push(Gpu {
                card,
                name,
                vendor: short_vendor(&vendor),
                driver,
                pci_slot: slot,
                pci_id,
                vbios: read_str(dev.join("vbios_version")).unwrap_or_default(),
                ..Default::default()
            });
        }
    }
}

fn short_vendor(v: &str) -> String {
    if v.contains("AMD") || v.contains("ATI") {
        "AMD".into()
    } else if v.contains("NVIDIA") {
        "NVIDIA".into()
    } else if v.contains("Intel") {
        "Intel".into()
    } else {
        v.into()
    }
}

fn engine_label(name: &str) -> String {
    match name {
        "gfx" | "render" | "rcs" => "3D".into(),
        "compute" | "ccs" => "Calcul".into(),
        "dma" | "copy" | "bcs" => "Copie".into(),
        "dec" | "video" | "vcs" => "Décodage vidéo".into(),
        "enc" | "video-enhance" | "vecs" => "Encodage vidéo".into(),
        "jpeg" => "JPEG".into(),
        other => other.to_owned(),
    }
}

fn read_levels(p: &Path) -> Vec<String> {
    read_str(p).map(|s| s.lines().map(|l| l.trim().to_owned()).collect()).unwrap_or_default()
}

fn find_hwmon(dev: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dev.join("hwmon")).ok()?.flatten().map(|e| e.path()).next()
}

fn hwmon_temps(hw: &Path) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for i in 1..=10 {
        if let Some(t) = read_i64(hw.join(format!("temp{i}_input"))) {
            let label = read_str(hw.join(format!("temp{i}_label"))).unwrap_or_else(|| format!("temp{i}"));
            out.push((label, t as f64 / 1000.0));
        }
    }
    out
}

fn cpu_temps() -> Vec<(String, f64)> {
    let Ok(rd) = std::fs::read_dir("/sys/class/hwmon") else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let name = read_str(p.join("name")).unwrap_or_default();
        if matches!(name.as_str(), "k10temp" | "coretemp" | "zenpower" | "cpu_thermal" | "k8temp") {
            out.extend(hwmon_temps(&p));
        }
    }
    out
}

fn cpu_static() -> CpuStatic {
    let mut s = CpuStatic::default();
    let info = read_str("/proc/cpuinfo").unwrap_or_default();
    let mut phys = std::collections::HashSet::new();
    let mut cores = std::collections::HashSet::new();
    let mut family = String::new();
    let mut model = String::new();
    let mut stepping = String::new();
    for line in info.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "model name" if s.model.is_empty() => s.model = v.to_owned(),
            "vendor_id" if s.vendor.is_empty() => s.vendor = v.to_owned(),
            "cpu family" if family.is_empty() => family = v.to_owned(),
            "model" if model.is_empty() => model = v.to_owned(),
            "stepping" if stepping.is_empty() => stepping = v.to_owned(),
            "microcode" if s.microcode.is_empty() => s.microcode = v.to_owned(),
            "flags" if s.flags_count == 0 => {
                let flags: Vec<&str> = v.split_whitespace().collect();
                s.flags_count = flags.len();
                if flags.contains(&"svm") {
                    s.virtualization = Some("AMD-V");
                } else if flags.contains(&"vmx") {
                    s.virtualization = Some("VT-x");
                }
                for f in ["sse4_2", "avx", "avx2", "avx512f", "aes", "sha_ni", "fma", "bmi2"] {
                    if flags.contains(&f) {
                        s.interesting_flags.push(f.to_uppercase());
                    }
                }
            }
            _ => {}
        }
    }
    s.family_model = format!("Famille {family}, modèle {model}, stepping {stepping}");
    let mut i = 0;
    loop {
        let base = PathBuf::from(format!("/sys/devices/system/cpu/cpu{i}"));
        if !base.exists() {
            break;
        }
        let pkg = read_u64(base.join("topology/physical_package_id")).unwrap_or(0) as usize;
        let core = read_u64(base.join("topology/core_id")).unwrap_or(i as u64) as usize;
        phys.insert(pkg);
        cores.insert((pkg, core));
        s.topology.push((core, pkg));
        i += 1;
    }
    s.threads = i.max(1);
    s.sockets = phys.len().max(1);
    s.cores = cores.len().max(1);
    let cf = PathBuf::from("/sys/devices/system/cpu/cpu0/cpufreq");
    s.min_mhz = read_u64(cf.join("cpuinfo_min_freq")).unwrap_or(0) as f64 / 1000.0;
    s.max_mhz = read_u64(cf.join("cpuinfo_max_freq")).unwrap_or(0) as f64 / 1000.0;
    s.base_mhz = read_u64(cf.join("base_frequency")).map(|v| v as f64 / 1000.0);
    s.governor = read_str(cf.join("scaling_governor")).unwrap_or_default();
    s.driver = read_str(cf.join("scaling_driver")).unwrap_or_default();
    s.arch = std::env::consts::ARCH.to_owned();

    // Caches : on compte les instances distinctes (shared_cpu_list) sur tous les CPU.
    let mut caches: HashMap<(u32, String), (u64, std::collections::HashSet<String>)> = HashMap::new();
    for cpu in 0..s.threads {
        let dir = PathBuf::from(format!("/sys/devices/system/cpu/cpu{cpu}/cache"));
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("index")) {
                continue;
            }
            let level = read_u64(p.join("level")).unwrap_or(0) as u32;
            let kind = read_str(p.join("type")).unwrap_or_default();
            let size = read_str(p.join("size")).unwrap_or_default();
            let kb: u64 = if let Some(k) = size.strip_suffix('K') {
                k.parse().unwrap_or(0)
            } else if let Some(m) = size.strip_suffix('M') {
                m.parse::<u64>().unwrap_or(0) * 1024
            } else {
                size.parse().unwrap_or(0) / 1024
            };
            let shared = read_str(p.join("shared_cpu_list")).unwrap_or_default();
            let entry = caches.entry((level, kind)).or_insert((kb, Default::default()));
            entry.1.insert(shared);
        }
    }
    let mut cv: Vec<CacheInfo> = caches
        .into_iter()
        .map(|((level, kind), (size_kb, set))| CacheInfo { level, kind, size_kb, instances: set.len() })
        .collect();
    cv.sort_by(|a, b| (a.level, &a.kind).cmp(&(b.level, &b.kind)));
    s.caches = cv;
    s
}

fn disk_static(name: &str, sys: &Path) -> Disk {
    let dev = sys.join("device");
    let model = read_str(dev.join("model")).unwrap_or_default();
    let vendor = read_str(dev.join("vendor")).unwrap_or_default();
    let rotational = read_u64(sys.join("queue/rotational")).unwrap_or(0) == 1;
    let removable = read_u64(sys.join("removable")).unwrap_or(0) == 1;
    let real = std::fs::canonicalize(sys).unwrap_or_default().to_string_lossy().into_owned();
    let kind = if name.starts_with("nvme") {
        "SSD (NVMe)"
    } else if name.starts_with("zram") {
        "zram (RAM compressée)"
    } else if real.contains("/usb") {
        "USB"
    } else if name.starts_with("mmcblk") {
        "Carte SD/eMMC"
    } else if rotational {
        "HDD"
    } else {
        "SSD"
    };
    let model = if vendor.is_empty() || model.starts_with(&vendor) {
        model
    } else {
        format!("{vendor} {model}")
    };
    let scheduler = read_str(sys.join("queue/scheduler"))
        .and_then(|s| s.split_whitespace().find(|w| w.starts_with('[')).map(|w| w.trim_matches(['[', ']']).to_owned()))
        .unwrap_or_default();
    Disk {
        name: name.to_owned(),
        model: if model.is_empty() { name.to_owned() } else { model },
        kind: kind.into(),
        size: read_u64(sys.join("size")).unwrap_or(0) * 512,
        serial: read_str(dev.join("serial")).unwrap_or_default(),
        firmware: read_str(dev.join("firmware_rev")).or_else(|| read_str(dev.join("rev"))).unwrap_or_default(),
        removable,
        scheduler,
        ..Default::default()
    }
}

fn disk_temp(sys: &Path) -> Option<f64> {
    let dev = std::fs::canonicalize(sys.join("device")).ok()?;
    // nvme : /sys/block/nvme0n1/device -> .../nvme/nvme0 ; hwmon dans ce dossier
    for base in [dev.clone(), dev.join("device")] {
        if let Some(hw) = find_hwmon(&base)
            && let Some(t) = read_i64(hw.join("temp1_input"))
        {
            return Some(t as f64 / 1000.0);
        }
    }
    None
}

fn read_mounts() -> Vec<Mount> {
    let Some(s) = read_str("/proc/mounts") else { return Vec::new() };
    let mut out: Vec<Mount> = Vec::new();
    for line in s.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 || !f[0].starts_with("/dev/") {
            continue;
        }
        let mp = f[1].replace("\\040", " ");
        if out.iter().any(|m| m.device == f[0]) {
            continue; // sous-volumes btrfs : un seul point de montage suffit
        }
        let Ok(c) = std::ffi::CString::new(mp.clone()) else { continue };
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            continue;
        }
        out.push(Mount {
            device: f[0].to_owned(),
            mountpoint: mp,
            fstype: f[2].to_owned(),
            total: st.f_blocks as u64 * st.f_frsize as u64,
            free: st.f_bavail as u64 * st.f_frsize as u64,
        });
    }
    out
}

/// Vérifie si un périphérique (partition, dm-crypt, LVM…) repose sur le disque `disk`.
fn belongs_to_disk(device: &str, disk: &str) -> bool {
    let Ok(real) = std::fs::canonicalize(device) else { return false };
    let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    fn walk(name: &str, disk: &str, depth: u32) -> bool {
        if depth > 5 {
            return false;
        }
        if name == disk || Path::new(&format!("/sys/block/{disk}/{name}")).exists() {
            return true;
        }
        if let Ok(rd) = std::fs::read_dir(format!("/sys/class/block/{name}/slaves")) {
            for e in rd.flatten() {
                if walk(&e.file_name().to_string_lossy(), disk, depth + 1) {
                    return true;
                }
            }
        }
        false
    }
    walk(&name, disk, 0)
}

fn if_addrs() -> HashMap<String, (Vec<String>, Vec<String>)> {
    let mut out: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            cur = ifa.ifa_next;
            if ifa.ifa_addr.is_null() {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
            let fam = (*ifa.ifa_addr).sa_family as i32;
            if fam == libc::AF_INET {
                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = std::net::Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr));
                out.entry(name).or_default().0.push(ip.to_string());
            } else if fam == libc::AF_INET6 {
                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                let ip = std::net::Ipv6Addr::from(sa.sin6_addr.s6_addr);
                out.entry(name).or_default().1.push(ip.to_string());
            }
        }
        libc::freeifaddrs(ifap);
    }
    out
}

fn load_pci_ids() -> HashMap<String, String> {
    let mut out = HashMap::new();
    let content = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"]
        .iter()
        .find_map(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    // On ne garde que les fabricants de cartes graphiques pour limiter la mémoire.
    let wanted = ["1002", "10de", "8086", "1af4", "15ad", "1234", "1414", "5143", "1ed5"];
    let mut vendor = String::new();
    let mut device = String::new();
    for line in content.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with("C ") {
            break;
        }
        if !line.starts_with('\t') {
            let (id, name) = line.split_once("  ").unwrap_or((line, ""));
            vendor = id.trim().to_owned();
            if wanted.contains(&vendor.as_str()) {
                out.insert(vendor.clone(), name.trim().to_owned());
            }
        } else if !wanted.contains(&vendor.as_str()) {
            continue;
        } else if let Some(rest) = line.strip_prefix("\t\t") {
            let (ids, name) = rest.split_once("  ").unwrap_or((rest, ""));
            out.insert(format!("{vendor} {device} {}", ids.trim()), name.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix('\t') {
            let (id, name) = rest.split_once("  ").unwrap_or((rest, ""));
            device = id.trim().to_owned();
            // Le nom entre crochets est le nom commercial.
            let name = name.trim();
            let pretty = match (name.find('['), name.rfind(']')) {
                (Some(a), Some(b)) if b > a => name[a + 1..b].to_owned(),
                _ => name.to_owned(),
            };
            out.insert(format!("{vendor} {device}"), pretty);
        }
    }
    out
}

fn nvidia_query() -> Option<HashMap<String, String>> {
    if !Path::new("/proc/driver/nvidia").exists() {
        return None;
    }
    let fields = "name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu,power.draw,power.limit,clocks.gr,clocks.mem,fan.speed";
    let out = std::process::Command::new("nvidia-smi")
        .arg(format!("--query-gpu={fields}"))
        .arg("--format=csv,noheader,nounits")
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout).lines().next()?.to_owned();
    Some(fields.split(',').map(str::to_owned).zip(line.split(", ").map(|s| s.trim().to_owned())).collect())
}
