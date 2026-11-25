//! Onglets « Processus » (groupés) et « Détails » (liste brute).

use std::collections::HashSet;

use eframe::egui::{self, Align, Color32, Key, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};

use super::App;
use crate::i18n::{tr, trf};
use crate::perf::PerfSnapshot;
use crate::procs::{Category, Group, Proc, ProcSnapshot};
use crate::util::{fmt_bytes, fmt_duration, fmt_rate};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortCol {
    Name,
    Status,
    Cpu,
    Mem,
    Disk,
    Gpu,
    GpuMem,
    Pid,
    User,
    Threads,
    Ppid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sel {
    Group(i32),
    Proc(i32),
}

pub struct TasksState {
    search: String,
    sort: SortCol,
    desc: bool,
    expanded: HashSet<i32>,
    collapsed: HashSet<Category>,
    selected: Option<Sel>,
}

impl Default for TasksState {
    fn default() -> Self {
        TasksState {
            search: String::new(),
            sort: SortCol::Cpu,
            desc: true,
            expanded: HashSet::new(),
            // Seules les applications sont visibles au démarrage.
            collapsed: HashSet::from([Category::Background, Category::System]),
            selected: None,
        }
    }
}

pub struct DetailsState {
    search: String,
    sort: SortCol,
    desc: bool,
    selected: Option<i32>,
}

impl Default for DetailsState {
    fn default() -> Self {
        DetailsState { search: String::new(), sort: SortCol::Cpu, desc: true, selected: None }
    }
}

enum Action {
    Signal(Vec<i32>, i32, String),
    Toggle(i32),
    Copy(String),
    Select(Sel),
    ToggleSection(Category),
}

/// Fond « chaleur » façon Windows : plus la valeur est forte, plus c'est orangé.
fn heat(ui: &egui::Ui, frac: f32) -> Option<Color32> {
    if frac <= 0.005 {
        return None;
    }
    let f = frac.clamp(0.0, 1.0);
    let a = (25.0 + f * 160.0) as u8;
    Some(if ui.visuals().dark_mode {
        Color32::from_rgba_unmultiplied(255, 150, 0, a / 2)
    } else {
        Color32::from_rgba_unmultiplied(255, 190, 40, a)
    })
}

fn value_cell(ui: &mut egui::Ui, text: String, frac: f32) {
    if let Some(c) = heat(ui, frac) {
        ui.painter().rect_filled(ui.max_rect().expand2(egui::vec2(4.0, 1.0)), 0.0, c);
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add(egui::Label::new(text).truncate());
    });
}

fn header(ui: &mut egui::Ui, title: &str, total: &str, col: SortCol, sort: &mut SortCol, desc: &mut bool, right: bool) {
    let arrow = if *sort == col { if *desc { " ⏷" } else { " ⏶" } } else { "" };
    let layout = if right { Layout::top_down(Align::Max) } else { Layout::top_down(Align::Min) };
    // Toute la case est cliquable, pas seulement le texte.
    let cell = ui.max_rect().expand2(egui::vec2(ui.spacing().item_spacing.x / 2.0, 2.0));
    let resp = ui.interact(cell, ui.scope_id().with(("sort_header", title)), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(cell, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if *sort == col {
        ui.painter().rect_filled(cell, 2.0, ui.visuals().selection.bg_fill.gamma_multiply(0.15));
    }
    ui.with_layout(layout, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if !total.is_empty() {
            ui.label(RichText::new(total).strong().size(14.0));
        }
        ui.label(RichText::new(format!("{title}{arrow}")).weak().size(12.0));
    });
    if resp.clicked() {
        if *sort == col {
            *desc = !*desc;
        } else {
            *sort = col;
            *desc = !matches!(col, SortCol::Name | SortCol::User | SortCol::Status);
        }
    }
}

fn fmt_pct(v: f32) -> String {
    if v < 0.05 { "0 %".into() } else { format!("{v:.1} %") }
}

fn proc_matches(p: &Proc, q: &str) -> bool {
    q.is_empty()
        || p.name.to_lowercase().contains(q)
        || p.pid.to_string() == q
        || p.cmdline.to_lowercase().contains(q)
        || p.user.to_lowercase() == q
}

fn context_items(
    ui: &mut egui::Ui,
    term: &[i32],
    kill: &[i32],
    name: &str,
    pid: Option<i32>,
    cmd: Option<&str>,
    out: &mut Option<Action>,
) {
    let enabled = !kill.is_empty();
    if ui.add_enabled(enabled, egui::Button::new(tr!("Stop signal (SIGTERM)", "Signal d'arrêt (SIGTERM)"))).clicked() {
        *out = Some(Action::Signal(term.to_vec(), libc::SIGTERM, name.to_owned()));
        ui.close();
    }
    if ui.add_enabled(enabled, egui::Button::new(tr!("Kill (SIGKILL)", "Tuer (SIGKILL)"))).clicked() {
        *out = Some(Action::Signal(kill.to_vec(), libc::SIGKILL, name.to_owned()));
        ui.close();
    }
    ui.separator();
    if ui.add_enabled(enabled, egui::Button::new(tr!("Suspend (SIGSTOP)", "Suspendre (SIGSTOP)"))).clicked() {
        *out = Some(Action::Signal(kill.to_vec(), libc::SIGSTOP, name.to_owned()));
        ui.close();
    }
    if ui.add_enabled(enabled, egui::Button::new(tr!("Resume (SIGCONT)", "Reprendre (SIGCONT)"))).clicked() {
        *out = Some(Action::Signal(kill.to_vec(), libc::SIGCONT, name.to_owned()));
        ui.close();
    }
    ui.separator();
    if let Some(pid) = pid
        && ui.button(tr!("Copy PID", "Copier le PID")).clicked()
    {
        *out = Some(Action::Copy(pid.to_string()));
        ui.close();
    }
    if !kill.is_empty() && ui.button(tr!("Copy all PIDs", "Copier tous les PID")).clicked() {
        *out = Some(Action::Copy(kill.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(" ")));
        ui.close();
    }
    if let Some(c) = cmd
        && !c.is_empty()
        && ui.button(tr!("Copy command line", "Copier la ligne de commande")).clicked()
    {
        *out = Some(Action::Copy(c.to_owned()));
        ui.close();
    }
}

/// PIDs ciblés par la sélection : (nom, pids pour SIGTERM, pids pour SIGKILL).
fn targets(sel: Sel, snap: &ProcSnapshot) -> Option<(String, Vec<i32>, Vec<i32>)> {
    match sel {
        Sel::Group(key) => {
            let g = snap.groups.iter().find(|g| g.key == key)?;
            group_targets(g)
        }
        Sel::Proc(pid) => {
            let p = snap.procs.get(&pid)?;
            if p.kernel {
                return None;
            }
            Some((format!("{} ({pid})", p.name), vec![pid], vec![pid]))
        }
    }
}

fn group_targets(g: &Group) -> Option<(String, Vec<i32>, Vec<i32>)> {
    if g.key < 0 {
        return None;
    }
    let all: Vec<i32> = g.pids.iter().map(|(p, _)| *p).collect();
    // Une application gère elle-même la fermeture de ses enfants : SIGTERM à la racine.
    let term = if g.category == Category::Apps { vec![g.key] } else { all.clone() };
    Some((g.name.clone(), term, all))
}

fn action_buttons(app: &mut App, ui: &mut egui::Ui, target: Option<(String, Vec<i32>, Vec<i32>)>) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let enabled = target.is_some();
        let kill = ui
            .add_enabled(enabled, egui::Button::new(RichText::new("☠ Kill").strong()).min_size(egui::vec2(90.0, 28.0)))
            .on_hover_text(tr!(
                "Kills the process immediately (SIGKILL) — Shift+Del",
                "Tue immédiatement le processus (SIGKILL) — Maj+Suppr"
            ));
        let term = ui
            .add_enabled(
                enabled,
                egui::Button::new(RichText::new(tr!("⏻ Stop signal", "⏻ Signal d'arrêt")).strong())
                    .min_size(egui::vec2(140.0, 28.0)),
            )
            .on_hover_text(tr!(
                "Asks the program to close cleanly (SIGTERM) — Del",
                "Demande au programme de se fermer proprement (SIGTERM) — Suppr"
            ));
        let keys_ok = !ui.ctx().egui_wants_keyboard_input();
        let (del, shift) = ui.input(|i| (i.key_pressed(Key::Delete), i.modifiers.shift));
        if let Some((name, t, k)) = target {
            if term.clicked() || (keys_ok && del && !shift) {
                app.signal(&t, libc::SIGTERM, &name);
            } else if kill.clicked() || (keys_ok && del && shift) {
                app.signal(&k, libc::SIGKILL, &name);
            }
            ui.label(RichText::new(name).strong());
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| super::status_bar(app, ui));
    });
}

// ======================================================================= Processus

pub fn processes_tab(app: &mut App, ui: &mut egui::Ui, snap: &ProcSnapshot, perf: &PerfSnapshot) {
    let target = app.tasks.selected.and_then(|s| targets(s, snap));
    egui::Panel::bottom("tasks_bottom").show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| action_buttons(app, ui, target));
        ui.add_space(4.0);
    });

    let mut action = None;
    egui::CentralPanel::default_margins().show(ui, |ui| {
        let st = &mut app.tasks;
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut st.search)
                    .hint_text(tr!("Search (name, PID, command)…", "Rechercher (nom, PID, commande)…"))
                    .desired_width(280.0),
            );
            if !st.search.is_empty() && ui.small_button("✕").clicked() {
                st.search.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(tr!("Collapse all", "Tout réduire")).clicked() {
                    st.expanded.clear();
                }
                let napps = snap.groups.iter().filter(|g| g.category == Category::Apps).count();
                ui.weak(trf!(
                    "{} processes · {} apps · {} threads",
                    "{} processus · {} applications · {} threads",
                    snap.procs.len(),
                    napps,
                    snap.total_threads
                ));
            });
        });
        ui.add_space(4.0);

        let q = st.search.trim().to_lowercase();
        let mem_total = perf.mem.total.max(1) as f32;

        // Construction des lignes.
        enum Row<'a> {
            Section(Category, usize),
            Group(&'a Group, bool),
            Proc(&'a Group, &'a Proc, usize),
        }
        let mut rows: Vec<Row> = Vec::new();
        for cat in [Category::Apps, Category::Background, Category::System] {
            let mut groups: Vec<&Group> = snap
                .groups
                .iter()
                .filter(|g| g.category == cat)
                .filter(|g| {
                    q.is_empty()
                        || g.name.to_lowercase().contains(&q)
                        || g.subtitle.to_lowercase().contains(&q)
                        || g.pids.iter().any(|(p, _)| snap.procs.get(p).is_some_and(|p| proc_matches(p, &q)))
                })
                .collect();
            if groups.is_empty() {
                continue;
            }
            sort_groups(&mut groups, st.sort, st.desc);
            rows.push(Row::Section(cat, groups.len()));
            if st.collapsed.contains(&cat) && q.is_empty() {
                continue;
            }
            for g in groups {
                let expandable = g.pids.len() > 1 || g.category == Category::Apps;
                let child_match = !q.is_empty()
                    && !g.name.to_lowercase().contains(&q)
                    && g.pids.iter().any(|(p, _)| snap.procs.get(p).is_some_and(|p| proc_matches(p, &q)));
                let open = expandable && (st.expanded.contains(&g.key) || child_match);
                rows.push(Row::Group(g, expandable));
                if open {
                    for (pid, depth) in &g.pids {
                        if let Some(p) = snap.procs.get(pid) {
                            rows.push(Row::Proc(g, p, *depth));
                        }
                    }
                }
            }
        }

        let cpu_total = perf.cpu.total.last();
        let mem_pct = perf.mem.used as f32 / mem_total * 100.0;
        let disk_pct = perf.disks.iter().map(|d| d.active.last()).fold(0.0, f32::max);
        let gpu_pct = perf.gpus.iter().map(|g| g.usage.last()).fold(0.0, f32::max);

        let selected = st.selected;
        let row_h = 24.0;
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(240.0).clip(true))
            .column(Column::initial(80.0).at_least(40.0).clip(true))
            .column(Column::initial(70.0).at_least(50.0))
            .column(Column::initial(95.0).at_least(60.0))
            .column(Column::initial(90.0).at_least(60.0))
            .column(Column::initial(65.0).at_least(45.0))
            .column(Column::initial(85.0).at_least(50.0))
            .column(Column::initial(65.0).at_least(45.0))
            .header(36.0, |mut h| {
                h.col(|ui| header(ui, tr!("Name", "Nom"), "", SortCol::Name, &mut st.sort, &mut st.desc, false));
                h.col(|ui| header(ui, tr!("Status", "Statut"), "", SortCol::Status, &mut st.sort, &mut st.desc, false));
                h.col(|ui| {
                    header(
                        ui,
                        tr!("CPU", "Processeur"),
                        &format!("{cpu_total:.0} %"),
                        SortCol::Cpu,
                        &mut st.sort,
                        &mut st.desc,
                        true,
                    )
                });
                h.col(|ui| {
                    header(
                        ui,
                        tr!("Memory", "Mémoire"),
                        &format!("{mem_pct:.0} %"),
                        SortCol::Mem,
                        &mut st.sort,
                        &mut st.desc,
                        true,
                    )
                });
                h.col(|ui| {
                    header(
                        ui,
                        tr!("Disk", "Disque"),
                        &format!("{disk_pct:.0} %"),
                        SortCol::Disk,
                        &mut st.sort,
                        &mut st.desc,
                        true,
                    )
                });
                h.col(|ui| {
                    header(ui, "GPU", &format!("{gpu_pct:.0} %"), SortCol::Gpu, &mut st.sort, &mut st.desc, true)
                });
                h.col(|ui| {
                    header(ui, tr!("GPU mem.", "Mém. GPU"), "", SortCol::GpuMem, &mut st.sort, &mut st.desc, true)
                });
                h.col(|ui| header(ui, "PID", "", SortCol::Pid, &mut st.sort, &mut st.desc, true));
            })
            .body(|body| {
                body.rows(row_h, rows.len(), |mut row| {
                    let r = &rows[row.index()];
                    match r {
                        Row::Section(cat, n) => {
                            let collapsed = st.collapsed.contains(cat);
                            row.col(|ui| {
                                let arrow = if collapsed { "⏵" } else { "⏷" };
                                ui.label(RichText::new(format!("{arrow} {} ({n})", cat.label())).strong().size(14.0));
                            });
                            for _ in 0..7 {
                                row.col(|_| {});
                            }
                            if row.response().clicked() {
                                action = Some(Action::ToggleSection(*cat));
                            }
                        }
                        Row::Group(g, expandable) => {
                            row.set_selected(selected == Some(Sel::Group(g.key)));
                            let open = st.expanded.contains(&g.key);
                            row.col(|ui| {
                                ui.add_space(4.0);
                                if *expandable {
                                    let arrow = if open { "⏷" } else { "⏵" };
                                    let btn = egui::Button::new(RichText::new(arrow).size(14.0))
                                        .frame(false)
                                        .min_size(egui::vec2(20.0, 20.0));
                                    if ui
                                        .add(btn)
                                        .on_hover_text(if open {
                                            tr!("Collapse", "Réduire")
                                        } else {
                                            tr!("Expand", "Développer")
                                        })
                                        .clicked()
                                    {
                                        action = Some(Action::Toggle(g.key));
                                    }
                                } else {
                                    ui.add_space(18.0);
                                }
                                let count =
                                    if g.pids.len() > 1 { format!(" ({})", g.pids.len()) } else { String::new() };
                                ui.add(
                                    egui::Label::new(RichText::new(format!("{}{count}", g.name)).strong()).truncate(),
                                );
                                if !g.subtitle.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&g.subtitle).weak()).truncate());
                                }
                            });
                            row.col(|ui| {
                                if g.suspended {
                                    ui.colored_label(Color32::from_rgb(0, 140, 220), tr!("⏸ Suspended", "⏸ Suspendu"));
                                }
                            });
                            row.col(|ui| value_cell(ui, fmt_pct(g.cpu), g.cpu / 50.0));
                            row.col(|ui| value_cell(ui, fmt_bytes(g.mem as f64), g.mem as f32 / mem_total * 8.0));
                            row.col(|ui| value_cell(ui, fmt_rate(g.disk), g.disk as f32 / 50e6));
                            row.col(|ui| value_cell(ui, fmt_pct(g.gpu), g.gpu / 50.0));
                            row.col(|ui| {
                                value_cell(
                                    ui,
                                    if g.gpu_mem > 0 { fmt_bytes(g.gpu_mem as f64) } else { String::new() },
                                    0.0,
                                )
                            });
                            row.col(|ui| {
                                if g.key > 0 {
                                    value_cell(ui, g.key.to_string(), 0.0);
                                }
                            });
                            let resp = row.response();
                            if (resp.clicked() || resp.secondary_clicked()) && action.is_none() {
                                action = Some(Action::Select(Sel::Group(g.key)));
                            }
                            if resp.double_clicked() && *expandable {
                                action = Some(Action::Toggle(g.key));
                            }
                            let root_cmd = snap.procs.get(&g.key).map(|p| p.cmdline.as_str());
                            resp.context_menu(|ui| {
                                ui.label(RichText::new(&g.name).strong());
                                ui.separator();
                                let (t, k) = group_targets(g).map(|(_, t, k)| (t, k)).unwrap_or_default();
                                let mut a = None;
                                context_items(ui, &t, &k, &g.name, (g.key > 0).then_some(g.key), root_cmd, &mut a);
                                if *expandable {
                                    ui.separator();
                                    if ui
                                        .button(if open {
                                            tr!("Collapse", "Réduire")
                                        } else {
                                            tr!("Expand", "Développer")
                                        })
                                        .clicked()
                                    {
                                        a = Some(Action::Toggle(g.key));
                                        ui.close();
                                    }
                                }
                                if a.is_some() {
                                    action = a;
                                }
                            });
                        }
                        Row::Proc(_g, p, depth) => {
                            row.set_selected(selected == Some(Sel::Proc(p.pid)));
                            row.col(|ui| {
                                ui.add_space(28.0 + *depth as f32 * 14.0);
                                ui.add(egui::Label::new(&p.name).truncate()).on_hover_text(&p.cmdline);
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(p.state_label()).weak()).truncate());
                            });
                            row.col(|ui| value_cell(ui, fmt_pct(p.cpu), p.cpu / 50.0));
                            row.col(|ui| value_cell(ui, fmt_bytes(p.mem as f64), p.mem as f32 / mem_total * 8.0));
                            let d = p.disk_read + p.disk_write;
                            row.col(|ui| value_cell(ui, fmt_rate(d), d as f32 / 50e6));
                            row.col(|ui| value_cell(ui, fmt_pct(p.gpu), p.gpu / 50.0));
                            row.col(|ui| {
                                value_cell(
                                    ui,
                                    if p.gpu_mem > 0 { fmt_bytes(p.gpu_mem as f64) } else { String::new() },
                                    0.0,
                                )
                            });
                            row.col(|ui| value_cell(ui, p.pid.to_string(), 0.0));
                            let resp = row.response();
                            if resp.clicked() || resp.secondary_clicked() {
                                action = Some(Action::Select(Sel::Proc(p.pid)));
                            }
                            resp.context_menu(|ui| {
                                ui.label(RichText::new(format!("{} ({})", p.name, p.pid)).strong());
                                ui.separator();
                                let pids = if p.kernel { vec![] } else { vec![p.pid] };
                                let mut a = None;
                                context_items(ui, &pids, &pids, &p.name, Some(p.pid), Some(&p.cmdline), &mut a);
                                if a.is_some() {
                                    action = a;
                                }
                            });
                        }
                    }
                });
            });
    });

    match action {
        Some(Action::Toggle(k)) => {
            if !app.tasks.expanded.remove(&k) {
                app.tasks.expanded.insert(k);
            }
        }
        Some(Action::ToggleSection(c)) => {
            if !app.tasks.collapsed.remove(&c) {
                app.tasks.collapsed.insert(c);
            }
        }
        Some(Action::Select(s)) => app.tasks.selected = Some(s),
        Some(Action::Copy(t)) => ui.ctx().copy_text(t),
        Some(Action::Signal(pids, sig, name)) => app.signal(&pids, sig, &name),
        None => {}
    }
}

fn sort_groups(groups: &mut [&Group], col: SortCol, desc: bool) {
    groups.sort_by(|a, b| {
        let o = match col {
            SortCol::Cpu => a.cpu.total_cmp(&b.cpu),
            SortCol::Mem => a.mem.cmp(&b.mem),
            SortCol::Disk => a.disk.total_cmp(&b.disk),
            SortCol::Gpu => a.gpu.total_cmp(&b.gpu),
            SortCol::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
            SortCol::Pid => a.key.cmp(&b.key),
            SortCol::Status => a.suspended.cmp(&b.suspended),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        let o = if desc { o.reverse() } else { o };
        o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(a.key.cmp(&b.key))
    });
}

// ======================================================================= Détails

pub fn details_tab(app: &mut App, ui: &mut egui::Ui, snap: &ProcSnapshot, perf: &PerfSnapshot, boot_time: f64) {
    let target = app.details.selected.and_then(|pid| targets(Sel::Proc(pid), snap));
    egui::Panel::bottom("details_bottom").show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| action_buttons(app, ui, target));
        ui.add_space(4.0);
    });
    let mut action = None;
    egui::CentralPanel::default_margins().show(ui, |ui| {
        let st = &mut app.details;
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut st.search).hint_text(tr!("Filter…", "Filtrer…")).desired_width(280.0),
            );
            if !st.search.is_empty() && ui.small_button("✕").clicked() {
                st.search.clear();
            }
        });
        ui.add_space(4.0);
        let q = st.search.trim().to_lowercase();
        let mut list: Vec<&Proc> = snap.procs.values().filter(|p| proc_matches(p, &q)).collect();
        list.sort_by(|a, b| {
            let o = match st.sort {
                SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortCol::Pid => a.pid.cmp(&b.pid),
                SortCol::Ppid => a.ppid.cmp(&b.ppid),
                SortCol::Status => a.state.cmp(&b.state),
                SortCol::User => a.user.cmp(&b.user),
                SortCol::Cpu => a.cpu.total_cmp(&b.cpu),
                SortCol::Mem => a.mem.cmp(&b.mem),
                SortCol::Threads => a.threads.cmp(&b.threads),
                SortCol::Disk => (a.disk_read + a.disk_write).total_cmp(&(b.disk_read + b.disk_write)),
                SortCol::Gpu => a.gpu.total_cmp(&b.gpu),
                SortCol::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
            };
            let o = if st.desc { o.reverse() } else { o };
            o.then(a.pid.cmp(&b.pid))
        });
        let mem_total = perf.mem.total.max(1) as f32;
        let now =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let selected = st.selected;
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(170.0).at_least(80.0).clip(true))
            .column(Column::initial(60.0))
            .column(Column::initial(60.0))
            .column(Column::initial(85.0).clip(true))
            .column(Column::initial(80.0).clip(true))
            .column(Column::initial(60.0))
            .column(Column::initial(85.0))
            .column(Column::initial(85.0))
            .column(Column::initial(55.0))
            .column(Column::initial(55.0))
            .column(Column::initial(75.0))
            .column(Column::remainder().at_least(150.0).clip(true))
            .header(24.0, |mut h| {
                h.col(|ui| header(ui, tr!("Name", "Nom"), "", SortCol::Name, &mut st.sort, &mut st.desc, false));
                h.col(|ui| header(ui, "PID", "", SortCol::Pid, &mut st.sort, &mut st.desc, true));
                h.col(|ui| header(ui, "PPID", "", SortCol::Ppid, &mut st.sort, &mut st.desc, true));
                h.col(|ui| header(ui, tr!("Status", "Statut"), "", SortCol::Status, &mut st.sort, &mut st.desc, false));
                h.col(|ui| {
                    header(ui, tr!("User", "Utilisateur"), "", SortCol::User, &mut st.sort, &mut st.desc, false)
                });
                h.col(|ui| header(ui, "CPU", "", SortCol::Cpu, &mut st.sort, &mut st.desc, true));
                h.col(|ui| {
                    header(ui, tr!("Private mem.", "Mém. privée"), "", SortCol::Mem, &mut st.sort, &mut st.desc, true)
                });
                h.col(|ui| header(ui, tr!("Disk", "Disque"), "", SortCol::Disk, &mut st.sort, &mut st.desc, true));
                h.col(|ui| header(ui, "GPU", "", SortCol::Gpu, &mut st.sort, &mut st.desc, true));
                h.col(|ui| header(ui, "Threads", "", SortCol::Threads, &mut st.sort, &mut st.desc, true));
                h.col(|ui| {
                    header(ui, tr!("Running time", "Durée"), "", SortCol::Pid, &mut st.sort, &mut st.desc, true)
                });
                h.col(|ui| {
                    header(
                        ui,
                        tr!("Command line", "Ligne de commande"),
                        "",
                        SortCol::Name,
                        &mut st.sort,
                        &mut st.desc,
                        false,
                    )
                });
            })
            .body(|body| {
                body.rows(22.0, list.len(), |mut row| {
                    let p = list[row.index()];
                    row.set_selected(selected == Some(p.pid));
                    row.col(|ui| {
                        ui.add(egui::Label::new(&p.name).truncate());
                    });
                    row.col(|ui| value_cell(ui, p.pid.to_string(), 0.0));
                    row.col(|ui| value_cell(ui, p.ppid.to_string(), 0.0));
                    row.col(|ui| {
                        ui.label(p.state_label());
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(&p.user).truncate());
                    });
                    row.col(|ui| value_cell(ui, fmt_pct(p.cpu), p.cpu / 50.0));
                    row.col(|ui| value_cell(ui, fmt_bytes(p.mem as f64), p.mem as f32 / mem_total * 8.0));
                    let d = p.disk_read + p.disk_write;
                    row.col(|ui| value_cell(ui, fmt_rate(d), d as f32 / 50e6));
                    row.col(|ui| value_cell(ui, fmt_pct(p.gpu), p.gpu / 50.0));
                    row.col(|ui| value_cell(ui, p.threads.to_string(), 0.0));
                    row.col(|ui| {
                        let age = (now - (boot_time + p.start_secs)).max(0.0) as u64;
                        value_cell(ui, fmt_duration(age), 0.0)
                    });
                    row.col(|ui| {
                        let c = if p.cmdline.is_empty() { format!("[{}]", p.name) } else { p.cmdline.clone() };
                        ui.add(egui::Label::new(RichText::new(c).monospace().size(11.5)).truncate());
                    });
                    let resp = row.response();
                    if resp.clicked() || resp.secondary_clicked() {
                        action = Some(Action::Select(Sel::Proc(p.pid)));
                    }
                    resp.context_menu(|ui| {
                        ui.label(RichText::new(format!("{} ({})", p.name, p.pid)).strong());
                        ui.separator();
                        let pids = if p.kernel { vec![] } else { vec![p.pid] };
                        let mut a = None;
                        context_items(ui, &pids, &pids, &p.name, Some(p.pid), Some(&p.cmdline), &mut a);
                        if a.is_some() {
                            action = a;
                        }
                    });
                });
            });
    });
    match action {
        Some(Action::Select(Sel::Proc(pid))) => app.details.selected = Some(pid),
        Some(Action::Copy(t)) => ui.ctx().copy_text(t),
        Some(Action::Signal(pids, sig, name)) => app.signal(&pids, sig, &name),
        _ => {}
    }
}
