//! Interface graphique principale.

use crate::mounts::{self, DiskSpace, Mount};
use crate::scan::{self, ScanHandle};
use crate::tree::{Metric, NO_NODE, NodeId, SortKey, Tree};
use crate::treemap::{self, ItemKind};
use crate::util::{format_count, format_size, format_time, percent};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, Layout, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, pos2,
};
use egui_extras::{Column, TableBuilder};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

const ROW_HEIGHT: f32 = 18.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tree,
    Files,
}

/// Actions déclenchées depuis l'interface, appliquées après le rendu.
enum Action {
    Select(NodeId),
    Reveal(NodeId),
    Toggle(NodeId),
    Zoom(NodeId),
    Open(PathBuf),
    Copy(String),
    AskTrash(NodeId),
    Sort(SortKey),
}

struct ScanInfo {
    elapsed: Duration,
    errors: u64,
    cancelled: bool,
    excluded: Vec<PathBuf>,
}

pub struct App {
    mounts: Vec<Mount>,
    path_input: String,
    cross_mounts: bool,
    scan: Option<ScanHandle>,
    scan_info: Option<ScanInfo>,
    message: Option<String>,
    disk: Option<DiskSpace>,

    tree: Option<Tree>,
    metric: Metric,
    sort: (SortKey, bool),
    selected: Option<NodeId>,
    expanded: Vec<bool>,
    rows: Vec<(NodeId, u16)>,
    rows_dirty: bool,
    scroll_to_selected: bool,
    tab: Tab,

    treemap_root: NodeId,
    layout: treemap::Layout,
    ext_selected: Option<u32>,

    file_filter: String,
    file_list: Vec<NodeId>,
    file_list_dirty: bool,

    confirm_trash: Option<NodeId>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        let mounts = mounts::user_mounts(&mounts::read_mounts());
        let path = initial
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut app = Self {
            mounts,
            path_input: path.to_string_lossy().into_owned(),
            cross_mounts: false,
            scan: None,
            scan_info: None,
            message: None,
            disk: mounts::disk_space(&path),
            tree: None,
            metric: Metric::Alloc,
            sort: (SortKey::Alloc, true),
            selected: None,
            expanded: Vec::new(),
            rows: Vec::new(),
            rows_dirty: true,
            scroll_to_selected: false,
            tab: Tab::Tree,
            treemap_root: Tree::ROOT,
            layout: treemap::Layout::default(),
            ext_selected: None,
            file_filter: String::new(),
            file_list: Vec::new(),
            file_list_dirty: true,
            confirm_trash: None,
        };
        if initial.is_some() {
            app.start_scan(&cc.egui_ctx);
        }
        app
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if let Some(s) = &self.scan {
            s.cancel();
        }
        let path = PathBuf::from(self.path_input.trim());
        self.disk = mounts::disk_space(&path);
        self.message = None;
        self.scan = Some(scan::start(path, self.cross_mounts, ctx.clone()));
    }

    fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(handle) = &self.scan else { return };
        match handle.receiver.try_recv() {
            Ok(Ok(result)) => {
                let mut tree = result.tree;
                if self.sort != (SortKey::Size, true) {
                    tree.sort_children(self.sort.0, self.sort.1);
                }
                self.expanded = vec![false; tree.nodes.len()];
                self.expanded[Tree::ROOT as usize] = true;
                // Déplie automatiquement le plus gros enfant s'il est seul à dominer.
                self.disk = mounts::disk_space(&tree.root_path);
                self.path_input = tree.root_path.to_string_lossy().into_owned();
                self.tree = Some(tree);
                self.selected = Some(Tree::ROOT);
                self.treemap_root = Tree::ROOT;
                self.ext_selected = None;
                self.rows_dirty = true;
                self.file_list_dirty = true;
                self.layout.invalidate();
                self.scan_info = Some(ScanInfo {
                    elapsed: result.elapsed,
                    errors: result.errors,
                    cancelled: result.cancelled,
                    excluded: result.excluded,
                });
                self.scan = None;
            }
            Ok(Err(e)) => {
                self.message = Some(e);
                self.scan = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.message = Some("L'analyse s'est arrêtée de façon inattendue".into());
                self.scan = None;
            }
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(tree) = &self.tree else { return };
        let mut stack: Vec<(NodeId, u16)> = vec![(Tree::ROOT, 0)];
        while let Some((id, depth)) = stack.pop() {
            self.rows.push((id, depth));
            if self.expanded[id as usize] {
                for &c in tree.node(id).children.iter().rev() {
                    stack.push((c, depth + 1));
                }
            }
        }
        self.rows_dirty = false;
    }

    fn rebuild_file_list(&mut self) {
        self.file_list.clear();
        self.file_list_dirty = false;
        let Some(tree) = &self.tree else { return };
        let filter = self.file_filter.trim().to_lowercase();
        let mut stack = vec![Tree::ROOT];
        let mut files = Vec::new();
        while let Some(id) = stack.pop() {
            let n = tree.node(id);
            if n.is_dir {
                stack.extend(n.children.iter().copied());
            } else if filter.is_empty() || n.name_str().to_lowercase().contains(&filter) {
                files.push(id);
            }
        }
        let metric = self.metric;
        files.par_sort_unstable_by(|&a, &b| metric.of(tree.node(b)).cmp(&metric.of(tree.node(a))));
        self.file_list = files;
    }

    /// Sélectionne un nœud et déplie l'arborescence jusqu'à lui.
    fn reveal(&mut self, id: NodeId) {
        let Some(tree) = &self.tree else { return };
        for a in tree.ancestry(id) {
            if a != id {
                self.expanded[a as usize] = true;
            }
        }
        self.selected = Some(id);
        self.rows_dirty = true;
        self.scroll_to_selected = true;
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Select(id) => self.selected = Some(id),
            Action::Reveal(id) => self.reveal(id),
            Action::Toggle(id) => {
                let e = &mut self.expanded[id as usize];
                *e = !*e;
                self.rows_dirty = true;
            }
            Action::Zoom(id) => {
                if let Some(tree) = &self.tree {
                    let n = tree.node(id);
                    self.treemap_root = if n.is_dir || n.parent == NO_NODE { id } else { n.parent };
                }
            }
            Action::Open(path) => {
                if let Err(e) = std::process::Command::new("xdg-open").arg(&path).spawn() {
                    self.message = Some(format!("Impossible d'ouvrir {} : {e}", path.display()));
                }
            }
            Action::Copy(_) => {}
            Action::AskTrash(id) => self.confirm_trash = Some(id),
            Action::Sort(key) => {
                let desc = if self.sort.0 == key { !self.sort.1 } else { key != SortKey::Name };
                self.sort = (key, desc);
                if let Some(tree) = &mut self.tree {
                    tree.sort_children(key, desc);
                }
                self.rows_dirty = true;
                self.scroll_to_selected = true;
            }
        }
    }

    fn trash(&mut self, id: NodeId) {
        let Some(tree) = &mut self.tree else { return };
        let path = tree.path(id);
        let out = std::process::Command::new("gio").arg("trash").arg("--").arg(&path).output();
        match out {
            Ok(o) if o.status.success() => {
                let parent = tree.node(id).parent;
                tree.detach(id);
                if self.selected.is_some_and(|s| tree.is_ancestor_or_self(id, s) || s == id) {
                    self.selected = Some(parent);
                }
                if !tree.is_ancestor_or_self(Tree::ROOT, self.treemap_root) {
                    self.treemap_root = parent;
                }
                self.rows_dirty = true;
                self.file_list_dirty = true;
                self.disk = mounts::disk_space(&tree.root_path);
                self.message = Some(format!("{} a été mis à la corbeille", path.display()));
            }
            Ok(o) => {
                self.message = Some(format!(
                    "Échec de la mise à la corbeille de {} : {}",
                    path.display(),
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
            Err(e) => self.message = Some(format!("Impossible de lancer « gio trash » : {e}")),
        }
    }

    // ------------------------------------------------------------------ UI

    fn top_bar(&mut self, ui: &mut Ui) {
        let scanning = self.scan.is_some();
        ui.horizontal(|ui| {
            ui.label("Dossier :");
            let current = self.path_input.clone();
            egui::ComboBox::from_id_salt("mounts")
                .selected_text("Disques")
                .width(90.0)
                .show_ui(ui, |ui| {
                    for m in &self.mounts {
                        let space = mounts::disk_space(&m.mount_point)
                            .map(|d| format!("  ({} / {})", format_size(d.used()), format_size(d.total)))
                            .unwrap_or_default();
                        let label = format!("{}  [{}]{}", m.mount_point.display(), m.fs_type, space);
                        let p = m.mount_point.to_string_lossy().into_owned();
                        if ui.selectable_label(current == p, label).clicked() {
                            self.path_input = p;
                            self.disk = mounts::disk_space(&m.mount_point);
                        }
                    }
                });
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.path_input)
                    .desired_width(320.0)
                    .hint_text("/chemin/à/analyser"),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button("📂 Parcourir…").clicked()
                && let Some(dir) = rfd::FileDialog::new()
                    .set_directory(self.path_input.trim())
                    .pick_folder()
            {
                self.path_input = dir.to_string_lossy().into_owned();
                self.disk = mounts::disk_space(&dir);
            }
            ui.checkbox(&mut self.cross_mounts, "Traverser les autres disques montés")
                .on_hover_text(
                    "Inclure les points de montage d'autres périphériques situés sous ce dossier.\n\
                     Les systèmes virtuels (/proc, /sys, tmpfs…) et réseau sont toujours ignorés.",
                );
            if scanning {
                if ui.button("⏹ Arrêter").clicked()
                    && let Some(s) = &self.scan
                {
                    s.cancel();
                }
            } else if ui.button(RichText::new("🔍 Analyser").strong()).clicked() || enter {
                self.start_scan(ui.ctx());
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            // Progression / résultat de l'analyse.
            ui.vertical(|ui| {
                ui.set_width(420.0);
                if let Some(s) = &self.scan {
                    let p = &s.progress;
                    let bytes = p.bytes.load(Ordering::Relaxed);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "Analyse… {} fichiers, {} dossiers, {} — {:.1} s",
                            format_count(p.files.load(Ordering::Relaxed)),
                            format_count(p.dirs.load(Ordering::Relaxed)),
                            format_size(bytes),
                            s.started.elapsed().as_secs_f32()
                        ));
                    });
                    let frac = self
                        .disk
                        .filter(|d| d.used() > 0)
                        .map(|d| (bytes as f32 / d.used() as f32).min(1.0))
                        .unwrap_or(0.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(410.0));
                    let cur = p.current.lock().map(|c| c.clone()).unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(cur).small().weak()).truncate());
                } else if let Some(info) = &self.scan_info {
                    let what = if info.cancelled { "Analyse interrompue" } else { "Analyse terminée" };
                    ui.label(format!("{what} en {:.2} secondes", info.elapsed.as_secs_f32()));
                    ui.add(egui::ProgressBar::new(1.0).desired_width(410.0));
                    if info.errors > 0 {
                        ui.label(
                            RichText::new(format!(
                                "⚠ {} élément(s) illisible(s) (droits insuffisants ?)",
                                format_count(info.errors)
                            ))
                            .small()
                            .color(Color32::from_rgb(230, 180, 80)),
                        )
                        .on_hover_text("Lancez le programme avec sudo pour analyser les dossiers protégés.");
                    }
                } else {
                    ui.label("Choisissez un dossier puis cliquez sur « Analyser ».");
                }
            });
            ui.separator();
            // Informations sur le disque.
            if let Some(d) = self.disk {
                egui::Grid::new("disk").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                    ui.label("Espace total :");
                    ui.strong(format_size(d.total));
                    ui.end_row();
                    ui.label("Espace utilisé :");
                    ui.strong(format!("{}  ({:.2} %)", format_size(d.used()), percent(d.used(), d.total)));
                    ui.end_row();
                    ui.label("Espace libre :");
                    ui.strong(format!("{}  ({:.2} %)", format_size(d.free), percent(d.free, d.total)));
                    ui.end_row();
                });
                ui.separator();
            }
            ui.vertical(|ui| {
                ui.label("Mesure :");
                ui.horizontal(|ui| {
                    let before = self.metric;
                    ui.selectable_value(&mut self.metric, Metric::Alloc, "Taille sur disque")
                        .on_hover_text("Espace réellement occupé (blocs alloués)");
                    ui.selectable_value(&mut self.metric, Metric::Size, "Taille apparente")
                        .on_hover_text("Taille des fichiers telle que rapportée par ls");
                    if before != self.metric {
                        self.file_list_dirty = true;
                    }
                });
            });
        });
        if let Some(msg) = &self.message {
            ui.colored_label(Color32::from_rgb(240, 170, 90), msg);
        }
        ui.add_space(2.0);
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let Some(tree) = &self.tree else {
                ui.label("Aucune analyse");
                return;
            };
            if let Some(id) = self.selected {
                let n = tree.node(id);
                ui.label(format!(
                    "Fichiers sélectionnés : {}   Taille : {}   Sur disque : {}",
                    format_count(n.files),
                    format_size(n.size),
                    format_size(n.alloc)
                ));
                ui.separator();
                ui.add(egui::Label::new(RichText::new(tree.path(id).to_string_lossy()).weak()).truncate());
            }
            if let Some(info) = &self.scan_info
                && !info.excluded.is_empty()
            {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let list: Vec<String> =
                        info.excluded.iter().map(|p| p.display().to_string()).collect();
                    ui.weak(format!("{} point(s) de montage ignoré(s)", list.len()))
                        .on_hover_text(list.join("\n"));
                });
            }
        });
    }

    fn sort_header(&self, ui: &mut Ui, label: &str, key: SortKey, actions: &mut Vec<Action>) {
        let arrow = if self.sort.0 == key { if self.sort.1 { " ⏷" } else { " ⏶" } } else { "" };
        let text = RichText::new(format!("{label}{arrow}")).strong();
        if ui.add(egui::Label::new(text).sense(Sense::click()).truncate()).clicked() {
            actions.push(Action::Sort(key));
        }
    }

    fn tree_table(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(tree) = &self.tree else {
            ui.centered_and_justified(|ui| {
                ui.weak("Lancez une analyse pour afficher l'arborescence.");
            });
            return;
        };
        let metric = self.metric;
        let mut table = TableBuilder::new(ui)
            .id_salt("tree_table")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(330.0).at_least(120.0).clip(true))
            .column(Column::initial(90.0).at_least(60.0))
            .column(Column::initial(85.0).at_least(50.0))
            .column(Column::initial(85.0).at_least(50.0))
            .column(Column::initial(75.0).at_least(40.0))
            .column(Column::initial(75.0).at_least(40.0))
            .column(Column::initial(70.0).at_least(40.0))
            .column(Column::remainder().at_least(80.0).clip(true));
        if self.scroll_to_selected {
            if let Some(idx) = self.selected.and_then(|s| self.rows.iter().position(|r| r.0 == s)) {
                table = table.scroll_to_row(idx, Some(Align::Center));
            }
            self.scroll_to_selected = false;
        }
        let rows = &self.rows;
        let expanded = &self.expanded;
        let selected = self.selected;
        table
            .header(20.0, |mut h| {
                h.col(|ui| self.sort_header(ui, "Dossier", SortKey::Name, actions));
                h.col(|ui| {
                    ui.strong("% du parent");
                });
                h.col(|ui| self.sort_header(ui, "Taille", SortKey::Size, actions));
                h.col(|ui| self.sort_header(ui, "Sur disque", SortKey::Alloc, actions));
                h.col(|ui| self.sort_header(ui, "Éléments", SortKey::Items, actions));
                h.col(|ui| self.sort_header(ui, "Fichiers", SortKey::Files, actions));
                h.col(|ui| self.sort_header(ui, "Dossiers", SortKey::Dirs, actions));
                h.col(|ui| self.sort_header(ui, "Modifié", SortKey::Modified, actions));
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    let (id, depth) = rows[row.index()];
                    let n = tree.node(id);
                    row.set_selected(selected == Some(id));
                    row.col(|ui| {
                        ui.add_space(f32::from(depth) * 14.0);
                        if n.is_dir && !n.children.is_empty() {
                            let icon = if expanded[id as usize] { "⏷" } else { "⏵" };
                            if ui.add(egui::Label::new(icon).sense(Sense::click())).clicked() {
                                actions.push(Action::Toggle(id));
                            }
                        } else {
                            ui.add_space(12.0);
                        }
                        let (icon, color) = if n.is_dir {
                            ("🗀", Color32::from_rgb(240, 200, 60))
                        } else {
                            ("🗋", Color32::from_gray(200))
                        };
                        ui.colored_label(color, icon);
                        let name = n.name_str();
                        let text = if n.error {
                            RichText::new(format!("{name}  ⚠")).color(Color32::from_rgb(230, 180, 80))
                        } else {
                            RichText::new(name)
                        };
                        ui.add(egui::Label::new(text).selectable(false).truncate());
                    });
                    row.col(|ui| {
                        let total = if n.parent == NO_NODE { metric.of(n) } else { metric.of(tree.node(n.parent)) };
                        percent_bar(ui, percent(metric.of(n), total));
                    });
                    row.col(|ui| right_label(ui, format_size(n.size)));
                    row.col(|ui| right_label(ui, format_size(n.alloc)));
                    if n.is_dir {
                        row.col(|ui| right_label(ui, format_count(n.items())));
                        row.col(|ui| right_label(ui, format_count(n.files)));
                        row.col(|ui| right_label(ui, format_count(n.dirs)));
                    } else {
                        row.col(|_| {});
                        row.col(|_| {});
                        row.col(|_| {});
                    }
                    row.col(|ui| {
                        ui.label(format_time(n.mtime));
                    });
                    let resp = row.response();
                    if resp.double_clicked() && n.is_dir {
                        actions.push(Action::Toggle(id));
                    } else if resp.clicked() || resp.secondary_clicked() {
                        actions.push(Action::Select(id));
                    }
                    resp.context_menu(|ui| context_menu(ui, tree, id, actions));
                });
            });
    }

    fn files_table(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.label("Filtrer :");
            if ui
                .add(egui::TextEdit::singleline(&mut self.file_filter).hint_text("nom de fichier…"))
                .changed()
            {
                self.file_list_dirty = true;
            }
            ui.weak(format!("{} fichier(s)", format_count(self.file_list.len() as u64)));
        });
        if self.file_list_dirty {
            self.rebuild_file_list();
        }
        let Some(tree) = &self.tree else { return };
        let list = &self.file_list;
        let selected = self.selected;
        let metric = self.metric;
        let total = metric.of(tree.node(Tree::ROOT));
        TableBuilder::new(ui)
            .id_salt("files_table")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(260.0).at_least(100.0).clip(true))
            .column(Column::initial(85.0))
            .column(Column::initial(85.0))
            .column(Column::initial(75.0))
            .column(Column::initial(120.0))
            .column(Column::remainder().at_least(100.0).clip(true))
            .header(20.0, |mut h| {
                h.col(|ui| {
                    ui.strong("Nom");
                });
                h.col(|ui| {
                    ui.strong("Taille");
                });
                h.col(|ui| {
                    ui.strong("Sur disque");
                });
                h.col(|ui| {
                    ui.strong("% total");
                });
                h.col(|ui| {
                    ui.strong("Modifié");
                });
                h.col(|ui| {
                    ui.strong("Dossier");
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, list.len(), |mut row| {
                    let id = list[row.index()];
                    let n = tree.node(id);
                    row.set_selected(selected == Some(id));
                    row.col(|ui| {
                        let c = tree.exts[n.ext as usize].color;
                        swatch(ui, Color32::from_rgb(c[0], c[1], c[2]));
                        ui.add(egui::Label::new(n.name_str()).selectable(false).truncate());
                    });
                    row.col(|ui| right_label(ui, format_size(n.size)));
                    row.col(|ui| right_label(ui, format_size(n.alloc)));
                    row.col(|ui| right_label(ui, format!("{:.2} %", percent(metric.of(n), total))));
                    row.col(|ui| {
                        ui.label(format_time(n.mtime));
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(tree.path(n.parent).to_string_lossy()).weak())
                                .selectable(false)
                                .truncate(),
                        );
                    });
                    let resp = row.response();
                    if resp.double_clicked() {
                        actions.push(Action::Reveal(id));
                        actions.push(Action::Zoom(n.parent));
                    } else if resp.clicked() || resp.secondary_clicked() {
                        actions.push(Action::Select(id));
                    }
                    resp.context_menu(|ui| context_menu(ui, tree, id, actions));
                });
            });
    }

    fn ext_table(&mut self, ui: &mut Ui) {
        let Some(tree) = &self.tree else { return };
        let metric = self.metric;
        let total = metric.of(tree.node(Tree::ROOT));
        let mut order: Vec<u32> = (0..tree.exts.len() as u32).filter(|&i| tree.exts[i as usize].count > 0).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(metric.of_ext(&tree.exts[i as usize])));
        let mut clicked = None;
        TableBuilder::new(ui)
            .id_salt("ext_table")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(130.0).at_least(60.0).clip(true))
            .column(Column::initial(75.0))
            .column(Column::initial(80.0))
            .column(Column::remainder().at_least(50.0))
            .header(20.0, |mut h| {
                h.col(|ui| {
                    ui.strong("Extension");
                });
                h.col(|ui| {
                    ui.strong("%");
                });
                h.col(|ui| {
                    ui.strong("Taille");
                });
                h.col(|ui| {
                    ui.strong("Fichiers");
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, order.len(), |mut row| {
                    let i = order[row.index()];
                    let e = &tree.exts[i as usize];
                    row.set_selected(self.ext_selected == Some(i));
                    row.col(|ui| {
                        swatch(ui, Color32::from_rgb(e.color[0], e.color[1], e.color[2]));
                        ui.add(egui::Label::new(&e.name).selectable(false).truncate());
                    });
                    row.col(|ui| percent_bar(ui, percent(metric.of_ext(e), total)));
                    row.col(|ui| right_label(ui, format_size(metric.of_ext(e))));
                    row.col(|ui| right_label(ui, format_count(e.count)));
                    if row.response().clicked() {
                        clicked = Some(i);
                    }
                });
            });
        if let Some(i) = clicked {
            self.ext_selected = if self.ext_selected == Some(i) { None } else { Some(i) };
        }
    }

    fn treemap_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(tree) = &self.tree else {
            ui.centered_and_justified(|ui| {
                ui.weak("La carte des tailles s'affichera ici.");
            });
            return;
        };
        // Fil d'Ariane du dossier affiché.
        ui.horizontal(|ui| {
            let chain = tree.ancestry(self.treemap_root);
            if ui.add_enabled(chain.len() > 1, egui::Button::new("⬆").small()).on_hover_text("Dossier parent").clicked() {
                actions.push(Action::Zoom(chain[chain.len() - 2]));
            }
            for (i, &id) in chain.iter().enumerate() {
                if i > 0 {
                    ui.weak("›");
                }
                let name = tree.node(id).name_str();
                if ui.link(name).clicked() {
                    actions.push(Action::Zoom(id));
                }
            }
            if let Some(e) = self.ext_selected {
                ui.separator();
                ui.label(format!("Extension mise en évidence : {}", tree.exts[e as usize].name));
                if ui.small_button("✖").clicked() {
                    self.ext_selected = None;
                }
            }
        });

        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        self.layout.update(tree, self.treemap_root, rect, self.metric, self.ext_selected);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_gray(20));
        painter.add(Shape::Mesh(self.layout.mesh.clone()));

        let font = FontId::proportional(11.0);
        for &(header, id) in &self.layout.labels {
            let clip = painter.with_clip_rect(header.intersect(rect));
            clip.rect_filled(header, CornerRadius::ZERO, Color32::from_gray(58));
            let n = tree.node(id);
            let text = if header.width() > 160.0 {
                format!("{}  ({})", n.name_str(), format_size(self.metric.of(n)))
            } else {
                n.name_str().into_owned()
            };
            clip.text(header.left_center() + egui::vec2(3.0, 0.0), Align2::LEFT_CENTER, text, font.clone(), Color32::from_gray(225));
        }

        if let Some(sel) = self.selected
            && let Some(r) = self.layout.rect_of(tree, sel)
        {
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
        }

        let hovered = resp.hover_pos().and_then(|p| self.layout.hit(p).copied());
        if let Some(item) = hovered {
            painter.rect_stroke(item.rect, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_white_alpha(160)), StrokeKind::Inside);
        }
        if resp.clicked()
            && let Some(item) = hovered
        {
            actions.push(Action::Reveal(item.node));
        }
        if resp.double_clicked()
            && let Some(item) = hovered
        {
            let n = tree.node(item.node);
            if n.is_dir && item.node != self.treemap_root {
                actions.push(Action::Zoom(item.node));
            }
        }
        if resp.secondary_clicked()
            && let Some(item) = hovered
        {
            actions.push(Action::Reveal(item.node));
        }
        if let Some(item) = hovered {
            let n = tree.node(item.node);
            let resp = resp.clone();
            resp.on_hover_ui_at_pointer(|ui| {
                if item.kind == ItemKind::Rest {
                    ui.label("Nombreux petits éléments");
                    ui.weak(tree.path(item.node).to_string_lossy());
                    return;
                }
                ui.strong(n.name_str());
                ui.weak(tree.path(item.node).to_string_lossy());
                ui.label(format!("Taille : {}   Sur disque : {}", format_size(n.size), format_size(n.alloc)));
                if n.is_dir {
                    ui.label(format!("{} fichiers, {} dossiers", format_count(n.files), format_count(n.dirs)));
                } else {
                    ui.label(format!("Type : {}", tree.exts[n.ext as usize].name));
                }
            });
        }
        if let Some(sel) = self.selected {
            resp.context_menu(|ui| context_menu(ui, tree, sel, actions));
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if ctx.egui_wants_keyboard_input() || self.tab != Tab::Tree || self.tree.is_none() {
            return;
        }
        let Some(sel) = self.selected else { return };
        let Some(idx) = self.rows.iter().position(|r| r.0 == sel) else { return };
        let tree = self.tree.as_ref().unwrap();
        ctx.input(|i| {
            if i.key_pressed(Key::ArrowDown) && idx + 1 < self.rows.len() {
                actions.push(Action::Reveal(self.rows[idx + 1].0));
            }
            if i.key_pressed(Key::ArrowUp) && idx > 0 {
                actions.push(Action::Reveal(self.rows[idx - 1].0));
            }
            let n = tree.node(sel);
            if i.key_pressed(Key::ArrowRight) && n.is_dir && !self.expanded[sel as usize] {
                actions.push(Action::Toggle(sel));
            }
            if i.key_pressed(Key::ArrowLeft) {
                if n.is_dir && self.expanded[sel as usize] {
                    actions.push(Action::Toggle(sel));
                } else if n.parent != NO_NODE {
                    actions.push(Action::Reveal(n.parent));
                }
            }
            if i.key_pressed(Key::Enter) {
                actions.push(Action::Zoom(sel));
            }
            if i.key_pressed(Key::Backspace) {
                let p = tree.node(self.treemap_root).parent;
                if p != NO_NODE {
                    actions.push(Action::Zoom(p));
                }
            }
            if i.key_pressed(Key::Delete) && sel != Tree::ROOT {
                actions.push(Action::AskTrash(sel));
            }
        });
    }

    fn trash_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.confirm_trash else { return };
        let Some(tree) = &self.tree else { return };
        let n = tree.node(id);
        let path = tree.path(id);
        let mut decision = None;
        egui::Modal::new(egui::Id::unique("confirm_trash")).show(ctx, |ui| {
            ui.set_max_width(500.0);
            ui.heading("Mettre à la corbeille ?");
            ui.add_space(6.0);
            ui.label(RichText::new(path.to_string_lossy()).monospace());
            ui.label(format!(
                "{} — {} fichier(s)",
                format_size(n.alloc),
                format_count(n.files)
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("🗑 Mettre à la corbeille").color(Color32::from_rgb(255, 120, 100))).clicked() {
                    decision = Some(true);
                }
                if ui.button("Annuler").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(true) => {
                self.confirm_trash = None;
                self.trash(id);
            }
            Some(false) => self.confirm_trash = None,
            None => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_scan(&ctx);
        let mut actions = Vec::new();
        self.handle_keys(&ctx, &mut actions);
        if self.rows_dirty {
            self.rebuild_rows();
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("treemap")
            .resizable(true)
            .default_size(320.0)
            .size_range(120.0..=2000.0)
            .show(ui, |ui| self.treemap_panel(ui, &mut actions));
        egui::Panel::right("exts")
            .resizable(true)
            .default_size(380.0)
            .show(ui, |ui| self.ext_table(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Tree, "Arborescence");
                ui.selectable_value(&mut self.tab, Tab::Files, "Plus gros fichiers");
            });
            ui.separator();
            match self.tab {
                Tab::Tree => self.tree_table(ui, &mut actions),
                Tab::Files => self.files_table(ui, &mut actions),
            }
        });
        self.trash_dialog(&ctx);

        for action in actions {
            if let Action::Copy(text) = &action {
                ctx.copy_text(text.clone());
            }
            self.apply(action);
        }
    }
}

fn context_menu(ui: &mut Ui, tree: &Tree, id: NodeId, actions: &mut Vec<Action>) {
    let n = tree.node(id);
    let path = tree.path(id);
    if ui.button("Ouvrir").clicked() {
        actions.push(Action::Open(path.clone()));
        ui.close();
    }
    let folder: &Path = if n.is_dir { &path } else { path.parent().unwrap_or(&path) };
    if ui.button("Ouvrir le dossier contenant").clicked() {
        let target = if n.is_dir { path.parent().unwrap_or(&path) } else { folder };
        actions.push(Action::Open(target.to_path_buf()));
        ui.close();
    }
    if ui.button("Copier le chemin").clicked() {
        actions.push(Action::Copy(path.to_string_lossy().into_owned()));
        ui.close();
    }
    if ui.button("Afficher dans la carte").clicked() {
        actions.push(Action::Reveal(id));
        actions.push(Action::Zoom(id));
        ui.close();
    }
    if id != Tree::ROOT {
        ui.separator();
        if ui.button("🗑 Mettre à la corbeille…").clicked() {
            actions.push(Action::AskTrash(id));
            ui.close();
        }
    }
}

fn right_label(ui: &mut Ui, text: String) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(text);
    });
}

fn swatch(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(2), color);
}

fn percent_bar(ui: &mut Ui, pct: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT - 3.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(2), Color32::from_gray(45));
    let fill = egui::Rect::from_min_max(rect.min, pos2(rect.min.x + rect.width() * (pct / 100.0).clamp(0.0, 1.0), rect.max.y));
    painter.rect_filled(fill, CornerRadius::same(2), Color32::from_rgb(75, 110, 160));
    painter.text(rect.right_center() - egui::vec2(4.0, 0.0), Align2::RIGHT_CENTER, format!("{pct:.1} %"), FontId::proportional(12.0), Color32::from_gray(230));
}
