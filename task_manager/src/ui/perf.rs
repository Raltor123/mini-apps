//! Onglet « Performances ».

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Vec2};

use super::graph::{self, Series};
use crate::perf::{Disk, Gpu, History, NetIf, PerfSnapshot};
use crate::util::{fmt_bits, fmt_bytes, fmt_duration, fmt_mhz, fmt_rate};

#[derive(Clone, PartialEq, Eq, Default)]
pub enum Item {
    #[default]
    Cpu,
    Mem,
    Disk(String),
    Net(String),
    Gpu(String),
}

pub struct PerfState {
    item: Item,
    per_core: bool,
}

impl Default for PerfState {
    fn default() -> Self {
        PerfState { item: Item::Cpu, per_core: true }
    }
}

pub fn perf_tab(st: &mut PerfState, ui: &mut egui::Ui, p: &PerfSnapshot) {
    egui::Panel::left("perf_side").resizable(true).default_size(240.0).min_size(180.0).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(6.0);
            side_item(
                ui,
                st,
                Item::Cpu,
                "Processeur",
                &format!("{:.0} %  {}", p.cpu.total.last(), avg_freq(p)),
                &[Series::filled(&p.cpu.total, graph::CPU)],
                100.0,
            );
            let mem_txt = format!(
                "{}/{} ({:.0} %)",
                fmt_bytes(p.mem.used as f64),
                fmt_bytes(p.mem.total as f64),
                p.mem.used_hist.last()
            );
            side_item(ui, st, Item::Mem, "Mémoire", &mem_txt, &[Series::filled(&p.mem.used_hist, graph::MEM)], 100.0);
            for (i, g) in p.gpus.iter().enumerate() {
                let title = format!("GPU {i}");
                let temp = g.temps.first().map(|t| format!(" ({:.0} °C)", t.1)).unwrap_or_default();
                let txt = format!("{}\n{:.0} %{temp}", short(&g.name, 28), g.usage.last());
                side_item(
                    ui,
                    st,
                    Item::Gpu(g.card.clone()),
                    &title,
                    &txt,
                    &[Series::filled(&g.usage, graph::GPU)],
                    100.0,
                );
            }
            for d in &p.disks {
                let title = format!("Disque ({})", d.name);
                let txt = format!("{}\n{:.0} %", d.kind, d.active.last());
                side_item(
                    ui,
                    st,
                    Item::Disk(d.name.clone()),
                    &title,
                    &txt,
                    &[Series::filled(&d.active, graph::DISK)],
                    100.0,
                );
            }
            for n in &p.nets {
                let title = format!("{} ({})", n.kind, n.name);
                let txt = format!("E : {}  R : {}", fmt_bits(n.tx_rate), fmt_bits(n.rx_rate));
                let m = graph::nice_max(n.rx.max().max(n.tx.max()));
                side_item(
                    ui,
                    st,
                    Item::Net(n.name.clone()),
                    &title,
                    &txt,
                    &[Series::filled(&n.rx, graph::NET), Series::dashed(&n.tx, graph::NET)],
                    m,
                );
            }
        });
    });

    egui::CentralPanel::default_margins().show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match st.item.clone() {
            Item::Cpu => cpu_view(ui, st, p),
            Item::Mem => mem_view(ui, p),
            Item::Disk(n) => match p.disks.iter().find(|d| d.name == n) {
                Some(d) => disk_view(ui, d),
                None => st.item = Item::Cpu,
            },
            Item::Net(n) => match p.nets.iter().find(|x| x.name == n) {
                Some(x) => net_view(ui, x),
                None => st.item = Item::Cpu,
            },
            Item::Gpu(c) => match p.gpus.iter().find(|g| g.card == c) {
                Some(g) => gpu_view(ui, g),
                None => st.item = Item::Cpu,
            },
        });
    });
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_owned() }
}

fn avg_freq(p: &PerfSnapshot) -> String {
    let f = &p.cpu.freq_mhz;
    if f.is_empty() {
        return String::new();
    }
    fmt_mhz(f.iter().sum::<f64>() / f.len() as f64)
}

fn side_item(ui: &mut egui::Ui, st: &mut PerfState, item: Item, title: &str, text: &str, series: &[Series], max: f32) {
    let selected = st.item == item;
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 62.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 3.0, ui.visuals().selection.bg_fill.gamma_multiply(0.5));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 3.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let g = egui::Rect::from_min_size(rect.min + Vec2::new(6.0, 8.0), Vec2::new(70.0, 46.0));
    graph::paint_graph(ui, g, series, max, false, None);
    let tx = g.right() + 10.0;
    ui.painter().text(
        egui::pos2(tx, rect.top() + 9.0),
        egui::Align2::LEFT_TOP,
        title,
        egui::FontId::proportional(15.0),
        ui.visuals().strong_text_color(),
    );
    let mut y = rect.top() + 29.0;
    for line in text.lines() {
        ui.painter().text(
            egui::pos2(tx, y),
            egui::Align2::LEFT_TOP,
            short(line, ((width - 90.0) / 6.5).max(10.0) as usize),
            egui::FontId::proportional(12.0),
            ui.visuals().weak_text_color(),
        );
        y += 15.0;
    }
    if resp.clicked() {
        st.item = item;
    }
}

fn title(ui: &mut egui::Ui, left: &str, right: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(left).size(26.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(right).size(15.0)).truncate());
        });
    });
}

fn caption(ui: &mut egui::Ui, left: &str, right: &str) {
    ui.horizontal(|ui| {
        ui.weak(left);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.weak(right));
    });
}

/// Grande valeur avec libellé (style Windows).
fn big_stat(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.weak(label);
        ui.label(RichText::new(value).size(20.0));
    });
}

fn kv_grid(ui: &mut egui::Ui, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id).num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
        for (k, v) in rows {
            if v.is_empty() {
                continue;
            }
            ui.weak(*k);
            ui.label(v);
            ui.end_row();
        }
    });
}

fn big_stats_wrap(ui: &mut egui::Ui, stats: &[(&str, String)]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 28.0;
        for (k, v) in stats {
            if !v.is_empty() {
                big_stat(ui, k, v);
            }
        }
    });
}

fn graph_height(ui: &egui::Ui) -> f32 {
    (ui.available_height() * 0.45).clamp(160.0, 340.0)
}

// ------------------------------------------------------------------ CPU

fn cpu_view(ui: &mut egui::Ui, st: &mut PerfState, p: &PerfSnapshot) {
    let s = &p.cpu_static;
    let c = &p.cpu;
    title(ui, "Processeur", &s.model);
    ui.horizontal(|ui| {
        ui.weak("Affichage :");
        ui.selectable_value(&mut st.per_core, false, "Utilisation globale");
        ui.selectable_value(&mut st.per_core, true, "Processeurs logiques");
    });
    caption(ui, "% d'utilisation sur 60 secondes", "100 %");
    let w = ui.available_width();
    let h = graph_height(ui);
    if st.per_core && !c.per_core.is_empty() {
        let n = c.per_core.len();
        let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
        let rows = n.div_ceil(cols);
        let gap = 4.0;
        let cw = (w - gap * (cols - 1) as f32) / cols as f32;
        let ch = ((h - gap * (rows - 1) as f32) / rows as f32).max(40.0);
        egui::Grid::new("cores").spacing([gap, gap]).show(ui, |ui| {
            for (i, hist) in c.per_core.iter().enumerate() {
                let f = c.freq_mhz.get(i).copied().unwrap_or(0.0);
                let label = format!("CPU {i} · {:.0} % · {}", hist.last(), fmt_mhz(f));
                graph::graph(ui, Vec2::new(cw, ch), &[Series::filled(hist, graph::CPU)], 100.0, true, Some(&label));
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
    } else {
        graph::graph(ui, Vec2::new(w, h), &[Series::filled(&c.total, graph::CPU)], 100.0, true, None);
    }
    ui.add_space(10.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        big_stats_wrap(
            ui,
            &[
                ("Utilisation", format!("{:.0} %", c.total.last())),
                ("Vitesse", avg_freq(p)),
                ("Température", c.temps.first().map(|t| format!("{:.1} °C", t.1)).unwrap_or_default()),
            ],
        );
        big_stats_wrap(
            ui,
            &[
                ("Processus", c.procs.to_string()),
                ("Threads", c.threads.to_string()),
                ("Descripteurs", c.handles.to_string()),
            ],
        );
        big_stats_wrap(ui, &[("Temps d'activité", fmt_duration(c.uptime))]);
        ui.add_space(6.0);
        kv_grid(
            ui,
            "cpu_dyn",
            &[
                ("Utilisateur / Système", format!("{:.1} % / {:.1} %", c.user_pct, c.system_pct)),
                ("Attente E/S", format!("{:.1} %", c.iowait_pct)),
                ("Charge moyenne (1/5/15 min)", format!("{:.2} / {:.2} / {:.2}", c.load[0], c.load[1], c.load[2])),
                ("Changements de contexte", format!("{:.0} /s", c.ctxt_rate)),
                ("Interruptions", format!("{:.0} /s", c.intr_rate)),
                ("Puissance (RAPL)", c.power_w.map(|w| format!("{w:.1} W")).unwrap_or_default()),
            ],
        );
        for (k, v) in c.temps.iter().skip(1) {
            ui.horizontal(|ui| {
                ui.weak(format!("Température {k}"));
                ui.label(format!("{v:.1} °C"));
            });
        }

        let ui = &mut cols[1];
        let cache = |lvl: u32| -> String {
            let parts: Vec<String> = s
                .caches
                .iter()
                .filter(|c| c.level == lvl)
                .map(|c| {
                    let total = c.size_kb * c.instances as u64;
                    let kind = match c.kind.as_str() {
                        "Data" => " (données)",
                        "Instruction" => " (instructions)",
                        _ => "",
                    };
                    format!(
                        "{}{kind} — {}× {}",
                        fmt_bytes(total as f64 * 1024.0),
                        c.instances,
                        fmt_bytes(c.size_kb as f64 * 1024.0)
                    )
                })
                .collect();
            parts.join("\n")
        };
        kv_grid(
            ui,
            "cpu_static",
            &[
                ("Vitesse de base", s.base_mhz.map(fmt_mhz).unwrap_or_default()),
                (
                    "Fréquence min / max",
                    if s.max_mhz > 0.0 {
                        format!("{} / {}", fmt_mhz(s.min_mhz), fmt_mhz(s.max_mhz))
                    } else {
                        String::new()
                    },
                ),
                ("Sockets", s.sockets.to_string()),
                ("Cœurs", s.cores.to_string()),
                ("Processeurs logiques", s.threads.to_string()),
                (
                    "Virtualisation",
                    s.virtualization.map(|v| format!("{v} (disponible)")).unwrap_or_else(|| "Non disponible".into()),
                ),
                ("Cache L1", cache(1)),
                ("Cache L2", cache(2)),
                ("Cache L3", cache(3)),
                ("Fabricant", s.vendor.clone()),
                ("Identification", s.family_model.clone()),
                ("Microcode", s.microcode.clone()),
                ("Architecture", s.arch.clone()),
                ("Pilote de fréquence", s.driver.clone()),
                ("Gouverneur", s.governor.clone()),
                ("Extensions", s.interesting_flags.join(", ")),
                ("Noyau", format!("Linux {}", p.kernel)),
                ("Nom d'hôte", p.hostname.clone()),
            ],
        );
    });

    ui.add_space(10.0);
    ui.collapsing(RichText::new("Détail par processeur logique").strong(), |ui| {
        egui::Grid::new("core_table").striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
            ui.strong("CPU");
            ui.strong("Cœur");
            ui.strong("Utilisation");
            ui.strong("");
            ui.strong("Fréquence");
            ui.end_row();
            for (i, h) in c.per_core.iter().enumerate() {
                let (core, sock) = s.topology.get(i).copied().unwrap_or((i, 0));
                ui.label(format!("CPU {i}"));
                ui.label(if s.sockets > 1 { format!("{sock}:{core}") } else { core.to_string() });
                graph::bar(ui, 160.0, h.last() / 100.0, graph::CPU);
                ui.label(format!("{:.0} %", h.last()));
                ui.label(c.freq_mhz.get(i).map(|f| fmt_mhz(*f)).unwrap_or_default());
                ui.end_row();
            }
        });
    });
}

// ------------------------------------------------------------------ Mémoire

fn mem_view(ui: &mut egui::Ui, p: &PerfSnapshot) {
    let m = &p.mem;
    title(ui, "Mémoire", &fmt_bytes(m.total as f64));
    caption(ui, "Utilisation de la mémoire", &fmt_bytes(m.total as f64));
    let w = ui.available_width();
    graph::graph(ui, Vec2::new(w, graph_height(ui)), &[Series::filled(&m.used_hist, graph::MEM)], 100.0, true, None);
    ui.add_space(6.0);

    // Barre de composition.
    caption(ui, "Composition de la mémoire", "");
    let cached = m.get("Cached") + m.get("Buffers") + m.get("SReclaimable");
    let dirty = m.get("Dirty") + m.get("Writeback");
    let free = m.get("MemFree");
    let used = m.total.saturating_sub(free + cached);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::hover());
    let tot = m.total.max(1) as f32;
    let parts = [
        ("En cours d'utilisation", used, graph::MEM.gamma_multiply(0.7)),
        ("Modifiée (à écrire)", dirty, Color32::from_rgb(180, 120, 200)),
        ("Cache / tampons", cached.saturating_sub(dirty), graph::MEM.gamma_multiply(0.3)),
        ("Libre", free, Color32::TRANSPARENT),
    ];
    let mut x = rect.left();
    let mut hover = String::new();
    for (name, v, color) in parts {
        let wpart = v as f32 / tot * rect.width();
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(wpart, rect.height()));
        ui.painter().rect_filled(r, 0.0, color);
        ui.painter().line_segment([r.right_top(), r.right_bottom()], egui::Stroke::new(1.0, graph::MEM));
        if resp.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|pp| r.contains(pp)) {
            hover = format!("{name} : {}", fmt_bytes(v as f64));
        }
        x += wpart;
    }
    ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, graph::MEM), egui::StrokeKind::Inside);
    if !hover.is_empty() {
        resp.on_hover_text(hover);
    }
    ui.add_space(10.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        big_stats_wrap(ui, &[("Utilisée", fmt_bytes(m.used as f64)), ("Disponible", fmt_bytes(m.available as f64))]);
        big_stats_wrap(
            ui,
            &[
                (
                    "Validée",
                    format!("{} / {}", fmt_bytes(m.get("Committed_AS") as f64), fmt_bytes(m.get("CommitLimit") as f64)),
                ),
                ("En cache", fmt_bytes(cached as f64)),
            ],
        );
        if m.swap_total > 0 {
            ui.add_space(6.0);
            caption(ui, "Swap", &format!("{} / {}", fmt_bytes(m.swap_used as f64), fmt_bytes(m.swap_total as f64)));
            let w = ui.available_width();
            graph::graph(ui, Vec2::new(w, 70.0), &[Series::filled(&m.swap_hist, graph::MEM)], 100.0, true, None);
        }

        let ui = &mut cols[1];
        let b = |k: &str| fmt_bytes(m.get(k) as f64);
        let zswap = if m.get("Zswapped") > 0 { format!("{} → {}", b("Zswapped"), b("Zswap")) } else { String::new() };
        kv_grid(
            ui,
            "mem_kv",
            &[
                ("Total", b("MemTotal")),
                ("Libre", b("MemFree")),
                ("Cache de pages", b("Cached")),
                ("Tampons", b("Buffers")),
                ("Partagée (shmem/tmpfs)", b("Shmem")),
                ("Active / Inactive", format!("{} / {}", b("Active"), b("Inactive"))),
                ("Anonyme", b("AnonPages")),
                ("Projetée (mmap)", b("Mapped")),
                ("Modifiée (dirty)", b("Dirty")),
                ("En écriture", b("Writeback")),
                ("Slab (récupérable / non)", format!("{} / {}", b("SReclaimable"), b("SUnreclaim"))),
                ("Piles noyau", b("KernelStack")),
                ("Tables de pages", b("PageTables")),
                ("Vmalloc utilisé", b("VmallocUsed")),
                ("Huge pages transparentes", b("AnonHugePages")),
                ("Huge pages (total/libres)", format!("{} / {}", m.get("HugePages_Total"), m.get("HugePages_Free"))),
                ("Zswap (original → compressé)", zswap),
                ("Swap en cache", b("SwapCached")),
                ("Swap utilisé", format!("{} / {}", fmt_bytes(m.swap_used as f64), fmt_bytes(m.swap_total as f64))),
                (
                    "Matériel corrompu",
                    if m.get("HardwareCorrupted") > 0 { b("HardwareCorrupted") } else { String::new() },
                ),
            ],
        );
    });
}

// ------------------------------------------------------------------ Disque

fn disk_view(ui: &mut egui::Ui, d: &Disk) {
    title(ui, &format!("Disque ({})", d.name), &d.model);
    caption(ui, "Temps d'activité", "100 %");
    let w = ui.available_width();
    let h = graph_height(ui) * 0.7;
    graph::graph(ui, Vec2::new(w, h), &[Series::filled(&d.active, graph::DISK)], 100.0, true, None);
    ui.add_space(6.0);
    let m = graph::nice_max(d.read.max().max(d.write.max()));
    caption(ui, "Vitesse de transfert (— lecture, - - écriture)", &fmt_rate(m as f64));
    graph::graph(
        ui,
        Vec2::new(w, h * 0.6),
        &[Series::filled(&d.read, graph::DISK), Series::dashed(&d.write, graph::DISK)],
        m,
        true,
        None,
    );
    ui.add_space(10.0);
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        big_stats_wrap(
            ui,
            &[
                ("Temps d'activité", format!("{:.0} %", d.active.last())),
                ("Temps de réponse moyen", format!("{:.2} ms", d.avg_resp_ms)),
            ],
        );
        big_stats_wrap(
            ui,
            &[("Vitesse de lecture", fmt_rate(d.read_rate)), ("Vitesse d'écriture", fmt_rate(d.write_rate))],
        );
        big_stats_wrap(
            ui,
            &[
                ("IOPS lecture", format!("{:.0}", d.read_iops)),
                ("IOPS écriture", format!("{:.0}", d.write_iops)),
                ("Température", d.temp.map(|t| format!("{t:.0} °C")).unwrap_or_default()),
            ],
        );
        let ui = &mut cols[1];
        kv_grid(
            ui,
            "disk_kv",
            &[
                ("Capacité", fmt_bytes(d.size as f64)),
                ("Type", d.kind.clone()),
                ("Modèle", d.model.clone()),
                ("Numéro de série", d.serial.clone()),
                ("Micrologiciel", d.firmware.clone()),
                ("Amovible", if d.removable { "Oui".into() } else { "Non".into() }),
                ("Ordonnanceur E/S", d.scheduler.clone()),
                ("Total lu depuis le démarrage", fmt_bytes(d.read_total as f64)),
                ("Total écrit depuis le démarrage", fmt_bytes(d.write_total as f64)),
            ],
        );
    });
    if !d.mounts.is_empty() {
        ui.add_space(10.0);
        ui.label(RichText::new("Volumes montés").strong());
        egui::Grid::new("mounts").striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
            for h in ["Point de montage", "Périphérique", "Système", "Utilisation", "", "Libre", "Total"] {
                ui.strong(h);
            }
            ui.end_row();
            for m in &d.mounts {
                let used = m.total.saturating_sub(m.free);
                let frac = if m.total > 0 { used as f32 / m.total as f32 } else { 0.0 };
                ui.label(&m.mountpoint);
                ui.label(&m.device);
                ui.label(&m.fstype);
                graph::bar(ui, 140.0, frac, if frac > 0.9 { Color32::from_rgb(200, 50, 50) } else { graph::DISK });
                ui.label(format!("{:.0} %", frac * 100.0));
                ui.label(fmt_bytes(m.free as f64));
                ui.label(fmt_bytes(m.total as f64));
                ui.end_row();
            }
        });
    }
}

// ------------------------------------------------------------------ Réseau

fn net_view(ui: &mut egui::Ui, n: &NetIf) {
    title(ui, &n.kind, &n.name);
    let m = graph::nice_max(n.rx.max().max(n.tx.max()));
    caption(ui, "Débit (— réception, - - envoi)", &fmt_bits(m as f64));
    let w = ui.available_width();
    graph::graph(
        ui,
        Vec2::new(w, graph_height(ui)),
        &[Series::filled(&n.rx, graph::NET), Series::dashed(&n.tx, graph::NET)],
        m,
        true,
        None,
    );
    ui.add_space(10.0);
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        big_stats_wrap(ui, &[("Envoi", fmt_bits(n.tx_rate)), ("Réception", fmt_bits(n.rx_rate))]);
        big_stats_wrap(
            ui,
            &[("Envoyé (total)", fmt_bytes(n.tx_total as f64)), ("Reçu (total)", fmt_bytes(n.rx_total as f64))],
        );
        if let Some(q) = n.wifi_quality {
            big_stats_wrap(
                ui,
                &[
                    ("Qualité du signal", format!("{q:.0} %")),
                    ("Puissance", n.wifi_signal.map(|s| format!("{s:.0} dBm")).unwrap_or_default()),
                ],
            );
        }
        let ui = &mut cols[1];
        kv_grid(
            ui,
            "net_kv",
            &[
                ("Interface", n.name.clone()),
                ("Type de connexion", n.kind.clone()),
                ("État", if n.up { "Connecté".into() } else { "Déconnecté".into() }),
                ("Vitesse du lien", n.speed.map(|s| format!("{s} Mbit/s")).unwrap_or_default()),
                ("Adresse IPv4", n.ipv4.join("\n")),
                ("Adresse IPv6", n.ipv6.join("\n")),
                ("Adresse MAC", n.mac.clone()),
                ("MTU", n.mtu.to_string()),
                ("Pilote", n.driver.clone()),
                ("Paquets reçus / envoyés", format!("{} / {}", n.rx_packets, n.tx_packets)),
                ("Erreurs réception / envoi", format!("{} / {}", n.rx_errors, n.tx_errors)),
            ],
        );
    });
}

// ------------------------------------------------------------------ GPU

fn gpu_view(ui: &mut egui::Ui, g: &Gpu) {
    title(ui, "GPU", &g.name);
    let w = ui.available_width();
    let h = graph_height(ui);
    if g.engines.is_empty() {
        caption(ui, "Utilisation", "100 %");
        graph::graph(ui, Vec2::new(w, h), &[Series::filled(&g.usage, graph::GPU)], 100.0, true, None);
    } else {
        // Une vue globale + un graphique par moteur, comme Windows.
        let mut all: Vec<(&str, &History)> = vec![("Utilisation globale", &g.usage)];
        all.extend(g.engines.iter().map(|(n, h)| (n.as_str(), h)));
        let cols = if all.len() <= 2 {
            all.len()
        } else if all.len() <= 4 {
            2
        } else {
            3
        };
        let rows = all.len().div_ceil(cols);
        let gap = 6.0;
        let cw = (w - gap * (cols - 1) as f32) / cols as f32;
        let ch = ((h - (gap + 16.0) * rows as f32) / rows as f32).max(60.0);
        egui::Grid::new("gpu_engines").spacing([gap, gap]).show(ui, |ui| {
            for (i, (name, hist)) in all.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.set_width(cw);
                        ui.weak(*name);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.weak(format!("{:.0} %", hist.last()))
                        });
                    });
                    graph::graph(ui, Vec2::new(cw, ch), &[Series::filled(hist, graph::GPU)], 100.0, true, None);
                });
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
    }
    if let Some(total) = g.vram_total {
        ui.add_space(6.0);
        caption(ui, "Mémoire vidéo dédiée", &fmt_bytes(total as f64));
        graph::graph(ui, Vec2::new(w, 60.0), &[Series::filled(&g.vram_hist, graph::GPU)], 100.0, true, None);
    }
    ui.add_space(10.0);
    let opt = |v: Option<f64>, f: &dyn Fn(f64) -> String| v.map(f).unwrap_or_default();
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        big_stats_wrap(
            ui,
            &[
                ("Utilisation", format!("{:.0} %", g.usage.last())),
                (
                    "Mémoire dédiée",
                    match (g.vram_used, g.vram_total) {
                        (Some(u), Some(t)) => format!("{} / {}", fmt_bytes(u as f64), fmt_bytes(t as f64)),
                        _ => String::new(),
                    },
                ),
            ],
        );
        big_stats_wrap(
            ui,
            &[
                ("Température", g.temps.first().map(|t| format!("{:.0} °C", t.1)).unwrap_or_default()),
                ("Puissance", opt(g.power_w, &|w| format!("{w:.0} W"))),
                ("Fréquence", opt(g.core_mhz, &fmt_mhz)),
            ],
        );
        if !g.sclk_levels.is_empty() {
            ui.add_space(6.0);
            ui.collapsing("États de fréquence (cœur / mémoire)", |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        for l in &g.sclk_levels {
                            levels_line(ui, l);
                        }
                    });
                    ui.add_space(20.0);
                    ui.vertical(|ui| {
                        for l in &g.mclk_levels {
                            levels_line(ui, l);
                        }
                    });
                });
            });
        }
        let ui = &mut cols[1];
        let temps: Vec<String> = g.temps.iter().map(|(k, v)| format!("{k} : {v:.0} °C")).collect();
        kv_grid(
            ui,
            "gpu_kv",
            &[
                ("Fabricant", g.vendor.clone()),
                ("Pilote", g.driver.clone()),
                ("Emplacement PCI", g.pci_slot.clone()),
                ("ID PCI", g.pci_id.clone()),
                ("VBIOS", g.vbios.clone()),
                ("Charge mémoire (contrôleur)", g.mem_busy.map(|v| format!("{v:.0} %")).unwrap_or_default()),
                (
                    "Mémoire partagée (GTT)",
                    match (g.gtt_used, g.gtt_total) {
                        (Some(u), Some(t)) => format!("{} / {}", fmt_bytes(u as f64), fmt_bytes(t as f64)),
                        _ => String::new(),
                    },
                ),
                ("Températures", temps.join("\n")),
                ("Limite de puissance", opt(g.power_cap_w, &|w| format!("{w:.0} W"))),
                ("Fréquence mémoire", opt(g.mem_mhz, &fmt_mhz)),
                ("Tension cœur", opt(g.voltage_mv, &|v| format!("{v:.0} mV"))),
                (
                    "Ventilateur",
                    match (g.fan_rpm, g.fan_pct) {
                        (Some(r), Some(p)) => format!("{r} tr/min ({p:.0} %)"),
                        (Some(r), None) => format!("{r} tr/min"),
                        (None, Some(p)) => format!("{p:.0} %"),
                        _ => String::new(),
                    },
                ),
                ("Lien PCIe (actuel)", g.pcie_link.clone()),
                ("Lien PCIe (max)", g.pcie_max.clone()),
                ("Niveau de performance", g.perf_level.clone()),
            ],
        );
    });
}

fn levels_line(ui: &mut egui::Ui, l: &str) {
    if l.ends_with('*') {
        ui.label(RichText::new(l.trim_end_matches('*').trim()).strong().color(graph::GPU));
    } else {
        ui.weak(l);
    }
}
