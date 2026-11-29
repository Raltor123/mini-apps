//! Interface graphique principale.

use crate::i18n::{self, tr, trf};
use crate::mounts::{self, DiskSpace, Mount};
use crate::scan::{self, Msg, ScanHandle};
use crate::tree::{Metric, NO_NODE, NodeId, SortKey, Tree, assign_ext_colors};
use crate::treemap::{self, ItemKind};
use crate::util::{format_count, format_size, format_time, percent};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, Layout, Modifiers, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, pos2,
};
use egui_extras::{Column, TableBuilder};
use rayon::prelude::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const ROW_HEIGHT: f32 = 18.0;
/// Temps maximal passé à intégrer les résultats de l'analyse à chaque image.
const INGEST_BUDGET: Duration = Duration::from_millis(25);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tree,
    Files,
}

/// Actions déclenchées depuis l'interface, appliquées après le rendu.
enum Action {
    /// Clic sur un élément, avec Ctrl / Maj pour la sélection multiple.
    Click {
        id: NodeId,
        mods: Modifiers,
        list: ListKind,
    },
    /// Clic droit : ne change la sélection que si l'élément n'en fait pas partie.
    RightClick(NodeId),
    SelectAll(ListKind),
    ClearSelection,
    ScrollToSelected,
    Reveal(NodeId),
    Toggle(NodeId),
    Zoom(NodeId),
    Open(PathBuf),
    /// Copie le chemin de l'élément, ou de toute la sélection s'il en fait partie.
    CopyPaths(NodeId),
    /// Ouvre la fenêtre de suppression pour l'élément, ou toute la sélection s'il en fait partie.
    AskRemove(NodeId),
    Sort(SortKey),
}

/// Façon de supprimer des éléments.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RemoveMode {
    /// Déplacement dans la corbeille (récupérable).
    Trash,
    /// Suppression définitive (irréversible).
    Delete,
}

/// Liste dans laquelle un clic a eu lieu (pour la sélection par plage avec Maj).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Tree,
    Files,
    Map,
}

/// Résumé de la sélection, recalculé uniquement quand elle change.
#[derive(Default)]
struct SelectionSummary {
    count: usize,
    files: u64,
    size: u64,
    alloc: u64,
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
    /// Élément actif (curseur clavier, contour blanc dans la carte).
    selected: Option<NodeId>,
    /// Ensemble des éléments sélectionnés (contient toujours `selected`).
    multi: HashSet<NodeId>,
    /// Point de départ d'une sélection par plage (Maj + clic).
    anchor: Option<NodeId>,
    summary: SelectionSummary,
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
    /// Dernière reconstruction de la liste des fichiers (limitée pendant l'analyse).
    file_list_built: Instant,
    /// Dernière attribution des couleurs d'extensions pendant l'analyse.
    colors_updated: Instant,

    /// Éléments en attente de suppression (fenêtre de confirmation ouverte).
    confirm_remove: Option<Vec<NodeId>>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        let path =
            initial.or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("/"));
        let mut app = Self::blank(path);
        app.start_scan(&cc.egui_ctx);
        app
    }

    fn blank(path: PathBuf) -> Self {
        let mounts = mounts::user_mounts(&mounts::read_mounts());
        Self {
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
            multi: HashSet::new(),
            anchor: None,
            summary: SelectionSummary::default(),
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
            file_list_built: Instant::now(),
            colors_updated: Instant::now(),
            confirm_remove: None,
        }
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

    /// Intègre les résultats arrivés depuis la dernière image : l'arbre et la
    /// carte se construisent pendant l'analyse.
    fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(mut handle) = self.scan.take() else { return };
        let deadline = Instant::now() + INGEST_BUDGET;
        let mut grew = false;
        let mut finished = None;
        loop {
            match handle.receiver.try_recv() {
                Ok(Msg::Root(tree)) => self.set_tree(tree),
                Ok(Msg::Dir(listing)) => {
                    if let Some(tree) = &mut self.tree {
                        handle.assembler.add(tree, listing);
                        grew = true;
                    }
                }
                Ok(Msg::Done(summary)) => {
                    finished = Some(Ok(summary));
                    break;
                }
                Ok(Msg::Failed(e)) => {
                    finished = Some(Err(e));
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    finished =
                        Some(Err(
                            tr!("The scan stopped unexpectedly", "L'analyse s'est arrêtée de façon inattendue").into()
                        ));
                    break;
                }
            }
            if Instant::now() >= deadline {
                // Il reste des résultats : on les traitera à l'image suivante.
                ctx.request_repaint();
                break;
            }
        }

        if let Some(tree) = &mut self.tree
            && grew
        {
            tree.generation += 1;
            self.expanded.resize(tree.nodes.len(), false);
            if self.colors_updated.elapsed() > Duration::from_millis(1500) {
                assign_ext_colors(&mut tree.exts);
                self.colors_updated = Instant::now();
            }
            self.rows_dirty = true;
            self.file_list_dirty = true;
            if self.multi.len() > 1 {
                self.update_summary();
            }
        }

        match finished {
            None => self.scan = Some(handle),
            Some(Ok(summary)) => {
                if let Some(tree) = &mut self.tree {
                    assign_ext_colors(&mut tree.exts);
                    tree.sort_children(self.sort.0, self.sort.1);
                    self.disk = mounts::disk_space(&tree.root_path);
                }
                self.rows_dirty = true;
                self.file_list_dirty = true;
                self.scan_info = Some(ScanInfo {
                    elapsed: summary.elapsed,
                    errors: summary.errors,
                    cancelled: summary.cancelled,
                    excluded: summary.excluded,
                });
            }
            Some(Err(e)) => self.message = Some(e),
        }
    }

    /// Remplace l'arbre affiché par celui d'une nouvelle analyse (encore vide).
    fn set_tree(&mut self, tree: Tree) {
        self.expanded = vec![false; tree.nodes.len()];
        self.expanded[Tree::ROOT as usize] = true;
        self.disk = mounts::disk_space(&tree.root_path);
        self.path_input = tree.root_path.to_string_lossy().into_owned();
        self.tree = Some(tree);
        self.select_single(Tree::ROOT);
        self.summary = SelectionSummary::default();
        self.treemap_root = Tree::ROOT;
        self.ext_selected = None;
        self.confirm_remove = None;
        self.scan_info = None;
        self.rows_dirty = true;
        self.file_list_dirty = true;
        self.colors_updated = Instant::now();
        self.layout.invalidate();
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(tree) = &mut self.tree else { return };
        // Pendant l'analyse, l'arbre n'est pas encore trié : on trie à la volée
        // les seuls dossiers affichés.
        let live = self.scan.is_some();
        let mut stack: Vec<(NodeId, u16)> = vec![(Tree::ROOT, 0)];
        while let Some((id, depth)) = stack.pop() {
            self.rows.push((id, depth));
            if self.expanded[id as usize] {
                if live {
                    tree.sort_dir(id, self.sort.0, self.sort.1);
                }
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
        self.file_list_built = Instant::now();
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
        self.select_single(id);
        self.rows_dirty = true;
        self.scroll_to_selected = true;
    }

    fn select_single(&mut self, id: NodeId) {
        self.multi.clear();
        self.multi.insert(id);
        self.selected = Some(id);
        self.anchor = Some(id);
    }

    /// Identifiants de la liste visible, dans l'ordre d'affichage.
    fn list_ids(&self, list: ListKind) -> Vec<NodeId> {
        match list {
            ListKind::Tree => self.rows.iter().map(|r| r.0).collect(),
            ListKind::Files => self.file_list.clone(),
            ListKind::Map => Vec::new(),
        }
    }

    fn click(&mut self, id: NodeId, mods: Modifiers, list: ListKind) {
        if mods.shift
            && let Some(anchor) = self.anchor
        {
            let ids = self.list_ids(list);
            let a = ids.iter().position(|&x| x == anchor);
            let b = ids.iter().position(|&x| x == id);
            if let (Some(a), Some(b)) = (a, b) {
                if !mods.command {
                    self.multi.clear();
                }
                self.multi.extend(ids[a.min(b)..=a.max(b)].iter().copied());
                self.selected = Some(id);
                return;
            }
        }
        if mods.command || mods.shift {
            if !self.multi.insert(id) {
                self.multi.remove(&id);
            }
            self.selected = Some(id);
            self.anchor = Some(id);
        } else {
            self.select_single(id);
        }
    }

    /// L'élément seul, ou toute la sélection s'il en fait partie (triée dans l'ordre de l'arbre).
    fn selection_for(&self, id: NodeId) -> Vec<NodeId> {
        if self.multi.contains(&id) {
            let mut v: Vec<NodeId> = self.multi.iter().copied().collect();
            v.sort_unstable();
            v
        } else {
            vec![id]
        }
    }

    /// Retire les éléments contenus dans un autre élément de la liste
    /// (inutile de supprimer un fichier si son dossier l'est déjà).
    fn without_nested(tree: &Tree, ids: &[NodeId]) -> Vec<NodeId> {
        let set: HashSet<NodeId> = ids.iter().copied().collect();
        ids.iter()
            .copied()
            .filter(|&id| {
                let mut p = tree.node(id).parent;
                while p != NO_NODE {
                    if set.contains(&p) {
                        return false;
                    }
                    p = tree.node(p).parent;
                }
                true
            })
            .collect()
    }

    fn update_summary(&mut self) {
        let Some(tree) = &self.tree else { return };
        let ids: Vec<NodeId> = self.multi.iter().copied().collect();
        let top = Self::without_nested(tree, &ids);
        let mut s = SelectionSummary { count: self.multi.len(), ..Default::default() };
        for id in top {
            let n = tree.node(id);
            s.files += n.files;
            s.size += n.size;
            s.alloc += n.alloc;
        }
        self.summary = s;
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Click { id, mods, list } => self.click(id, mods, list),
            Action::RightClick(id) => {
                if !self.multi.contains(&id) {
                    self.select_single(id);
                }
            }
            Action::SelectAll(list) => {
                self.multi = self.list_ids(list).into_iter().collect();
                if let Some(s) = self.selected {
                    self.multi.insert(s);
                }
            }
            Action::ClearSelection => {
                if let Some(s) = self.selected {
                    self.select_single(s);
                }
            }
            Action::ScrollToSelected => self.scroll_to_selected = true,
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
                    self.message = Some(trf!("Cannot open {}: {e}", "Impossible d'ouvrir {} : {e}", path.display()));
                }
            }
            Action::CopyPaths(_) => {}
            Action::AskRemove(_) if self.scan.is_some() => {
                self.message = Some(
                    tr!(
                        "Wait for the scan to finish (or stop it) before deleting.",
                        "Attendez la fin de l'analyse (ou arrêtez-la) avant de supprimer."
                    )
                    .into(),
                );
            }
            Action::AskRemove(id) => {
                if let Some(tree) = &self.tree {
                    let ids: Vec<NodeId> = self.selection_for(id).into_iter().filter(|&i| i != Tree::ROOT).collect();
                    let targets = Self::without_nested(tree, &ids);
                    if !targets.is_empty() {
                        self.confirm_remove = Some(targets);
                    }
                }
            }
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

    fn remove(&mut self, ids: Vec<NodeId>, mode: RemoveMode) {
        let Some(tree) = &mut self.tree else { return };
        let paths: Vec<PathBuf> = ids.iter().map(|&id| tree.path(id)).collect();
        let mut errors = String::new();
        match mode {
            RemoveMode::Trash => {
                for chunk in paths.chunks(256) {
                    match std::process::Command::new("gio").arg("trash").arg("--").args(chunk).output() {
                        Ok(o) => errors.push_str(&String::from_utf8_lossy(&o.stderr)),
                        Err(e) => {
                            self.message =
                                Some(trf!("Cannot run “gio trash”: {e}", "Impossible de lancer « gio trash » : {e}"));
                            return;
                        }
                    }
                }
            }
            RemoveMode::Delete => {
                for p in &paths {
                    if let Err(e) = delete_path(p) {
                        errors.push_str(&format!("{} : {e}\n", p.display()));
                    }
                }
            }
        }

        // Où replacer la sélection et la carte si elles se trouvaient dans un élément supprimé.
        let fallback = |tree: &Tree, node: NodeId| {
            ids.iter()
                .zip(&paths)
                .find(|(id, p)| tree.is_ancestor_or_self(**id, node) && std::fs::symlink_metadata(p).is_err())
                .map(|(id, _)| tree.node(*id).parent)
        };
        let new_selected = self.selected.and_then(|s| fallback(tree, s));
        let new_map_root = fallback(tree, self.treemap_root);

        let (mut done, mut failed, mut freed) = (0u64, 0u64, 0u64);
        for (&id, p) in ids.iter().zip(&paths) {
            // On vérifie sur le disque plutôt que de se fier aux codes de retour.
            if std::fs::symlink_metadata(p).is_err() {
                freed += tree.node(id).alloc;
                tree.detach(id);
                done += 1;
            } else {
                failed += 1;
            }
        }

        if let Some(s) = new_selected {
            self.selected = Some(s);
            self.anchor = Some(s);
        }
        if let Some(r) = new_map_root {
            self.treemap_root = r;
        }
        self.multi.retain(|&id| tree.is_ancestor_or_self(Tree::ROOT, id));
        if self.multi.is_empty()
            && let Some(s) = self.selected
        {
            self.multi.insert(s);
        }
        self.rows_dirty = true;
        self.file_list_dirty = true;
        self.disk = mounts::disk_space(&tree.root_path);
        let freed = format_size(freed);
        let mut msg = match mode {
            RemoveMode::Trash => {
                trf!(
                    "{done} item(s) moved to the trash ({freed} freed)",
                    "{done} élément(s) mis à la corbeille ({freed} libérés)"
                )
            }
            RemoveMode::Delete => trf!(
                "{done} item(s) permanently deleted ({freed} freed)",
                "{done} élément(s) supprimé(s) définitivement ({freed} libérés)"
            ),
        };
        if failed > 0 {
            let first = errors.lines().next().unwrap_or("").trim();
            msg.push_str(&trf!(" — {failed} failure(s): {first}", " — {failed} échec(s) : {first}"));
            if mode == RemoveMode::Delete {
                msg.push_str(tr!(
                    " (scan again: some folders may have been partly emptied)",
                    " (relancez l'analyse : certains dossiers ont pu être vidés en partie)"
                ));
            }
        }
        self.message = Some(msg);
        self.update_summary();
    }

    // ------------------------------------------------------------------ UI

    fn top_bar(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let scanning = self.scan.is_some();
        ui.horizontal(|ui| {
            ui.label(tr!("Folder:", "Dossier :"));
            let current = self.path_input.clone();
            egui::ComboBox::from_id_salt("mounts").selected_text(tr!("Drives", "Disques")).width(90.0).show_ui(
                ui,
                |ui| {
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
                },
            );
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.path_input)
                    .desired_width(320.0)
                    .hint_text(tr!("/path/to/scan", "/chemin/à/analyser")),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button(tr!("📂 Browse…", "📂 Parcourir…")).clicked()
                && let Some(dir) = rfd::FileDialog::new()
                    // Avec une fenêtre parente, le gestionnaire de fenêtres (sway…) traite
                    // le sélecteur comme un dialogue et l'affiche en flottant.
                    .set_parent(frame)
                    .set_directory(self.path_input.trim())
                    .pick_folder()
            {
                self.path_input = dir.to_string_lossy().into_owned();
                self.disk = mounts::disk_space(&dir);
            }
            ui.checkbox(
                &mut self.cross_mounts,
                tr!("Cross into other mounted drives", "Traverser les autres disques montés"),
            )
            .on_hover_text(tr!(
                "Include the mount points of other devices located under this folder.\n\
                     Virtual (/proc, /sys, tmpfs…) and network file systems are always skipped.",
                "Inclure les points de montage d'autres périphériques situés sous ce dossier.\n\
                     Les systèmes virtuels (/proc, /sys, tmpfs…) et réseau sont toujours ignorés."
            ));
            if scanning {
                if ui.button(tr!("⏹ Stop", "⏹ Arrêter")).clicked()
                    && let Some(s) = &self.scan
                {
                    s.cancel();
                }
            } else if ui.button(RichText::new(tr!("🔍 Scan", "🔍 Analyser")).strong()).clicked() || enter {
                self.start_scan(ui.ctx());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), settings_menu);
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
                        ui.label(trf!(
                            "Scanning… {} files, {} folders, {} — {:.1} s",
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
                    let secs = info.elapsed.as_secs_f32();
                    ui.label(if info.cancelled {
                        trf!("Scan stopped after {secs:.2} seconds", "Analyse interrompue en {secs:.2} secondes")
                    } else {
                        trf!("Scan completed in {secs:.2} seconds", "Analyse terminée en {secs:.2} secondes")
                    });
                    ui.add(egui::ProgressBar::new(1.0).desired_width(410.0));
                    if info.errors > 0 {
                        ui.label(
                            RichText::new(trf!(
                                "⚠ {} unreadable item(s) (insufficient permissions?)",
                                "⚠ {} élément(s) illisible(s) (droits insuffisants ?)",
                                format_count(info.errors)
                            ))
                            .small()
                            .color(Color32::from_rgb(230, 180, 80)),
                        )
                        .on_hover_text(tr!(
                            "Run the program with sudo to scan protected folders.",
                            "Lancez le programme avec sudo pour analyser les dossiers protégés."
                        ));
                    }
                } else {
                    ui.label(tr!(
                        "Choose a folder, then click “Scan”.",
                        "Choisissez un dossier puis cliquez sur « Analyser »."
                    ));
                }
            });
            ui.separator();
            // Informations sur le disque.
            if let Some(d) = self.disk {
                egui::Grid::new("disk").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                    ui.label(tr!("Total space:", "Espace total :"));
                    ui.strong(format_size(d.total));
                    ui.end_row();
                    ui.label(tr!("Used space:", "Espace utilisé :"));
                    ui.strong(format!("{}  ({:.2} %)", format_size(d.used()), percent(d.used(), d.total)));
                    ui.end_row();
                    ui.label(tr!("Free space:", "Espace libre :"));
                    ui.strong(format!("{}  ({:.2} %)", format_size(d.free), percent(d.free, d.total)));
                    ui.end_row();
                });
                ui.separator();
            }
            ui.vertical(|ui| {
                ui.label(tr!("Measure:", "Mesure :"));
                ui.horizontal(|ui| {
                    let before = self.metric;
                    ui.selectable_value(&mut self.metric, Metric::Alloc, tr!("Size on disk", "Taille sur disque"))
                        .on_hover_text(tr!(
                            "Space actually used (allocated blocks)",
                            "Espace réellement occupé (blocs alloués)"
                        ));
                    ui.selectable_value(&mut self.metric, Metric::Size, tr!("Apparent size", "Taille apparente"))
                        .on_hover_text(tr!(
                            "File size as reported by ls",
                            "Taille des fichiers telle que rapportée par ls"
                        ));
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
                ui.label(tr!("No scan", "Aucune analyse"));
                return;
            };
            if self.multi.len() > 1 {
                let s = &self.summary;
                ui.label(trf!(
                    "{} items selected — Files: {}   Size: {}   On disk: {}",
                    "{} éléments sélectionnés — Fichiers : {}   Taille : {}   Sur disque : {}",
                    format_count(s.count as u64),
                    format_count(s.files),
                    format_size(s.size),
                    format_size(s.alloc)
                ));
                ui.separator();
                ui.weak(tr!(
                    "Ctrl+click: add/remove · Shift+click: range · Del: delete · Esc: deselect",
                    "Ctrl+clic : ajouter/retirer · Maj+clic : plage · Suppr : supprimer · Échap : désélectionner"
                ));
            } else if let Some(id) = self.selected {
                let n = tree.node(id);
                ui.label(trf!(
                    "Selected files: {}   Size: {}   On disk: {}",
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
                    let list: Vec<String> = info.excluded.iter().map(|p| p.display().to_string()).collect();
                    ui.weak(trf!("{} mount point(s) skipped", "{} point(s) de montage ignoré(s)", list.len()))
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
                ui.weak(tr!("Run a scan to show the folder tree.", "Lancez une analyse pour afficher l'arborescence."));
            });
            return;
        };
        let metric = self.metric;
        let mods = ui.input(|i| i.modifiers);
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
        let multi = &self.multi;
        table
            .header(20.0, |mut h| {
                h.col(|ui| self.sort_header(ui, tr!("Folder", "Dossier"), SortKey::Name, actions));
                h.col(|ui| {
                    ui.strong(tr!("% of parent", "% du parent"));
                });
                h.col(|ui| self.sort_header(ui, tr!("Size", "Taille"), SortKey::Size, actions));
                h.col(|ui| self.sort_header(ui, tr!("On disk", "Sur disque"), SortKey::Alloc, actions));
                h.col(|ui| self.sort_header(ui, tr!("Items", "Éléments"), SortKey::Items, actions));
                h.col(|ui| self.sort_header(ui, tr!("Files", "Fichiers"), SortKey::Files, actions));
                h.col(|ui| self.sort_header(ui, tr!("Folders", "Dossiers"), SortKey::Dirs, actions));
                h.col(|ui| self.sort_header(ui, tr!("Modified", "Modifié"), SortKey::Modified, actions));
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    let (id, depth) = rows[row.index()];
                    let n = tree.node(id);
                    row.set_selected(multi.contains(&id));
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
                    } else if resp.clicked() {
                        actions.push(Action::Click { id, mods, list: ListKind::Tree });
                    } else if resp.secondary_clicked() {
                        actions.push(Action::RightClick(id));
                    }
                    let count = if multi.contains(&id) { multi.len() } else { 1 };
                    resp.context_menu(|ui| context_menu(ui, tree, id, count, actions));
                });
            });
    }

    fn files_table(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.label(tr!("Filter:", "Filtrer :"));
            if ui
                .add(egui::TextEdit::singleline(&mut self.file_filter).hint_text(tr!("file name…", "nom de fichier…")))
                .changed()
            {
                self.file_list_dirty = true;
            }
            ui.weak(trf!("{} file(s)", "{} fichier(s)", format_count(self.file_list.len() as u64)));
        });
        // Pendant l'analyse, la liste n'est reconstruite qu'une fois par seconde.
        if self.file_list_dirty && (self.scan.is_none() || self.file_list_built.elapsed() > Duration::from_secs(1)) {
            self.rebuild_file_list();
        }
        let Some(tree) = &self.tree else { return };
        let list = &self.file_list;
        let multi = &self.multi;
        let mods = ui.input(|i| i.modifiers);
        let metric = self.metric;
        let total = metric.of(tree.node(Tree::ROOT));
        let mut table = TableBuilder::new(ui);
        if self.scroll_to_selected {
            if let Some(idx) = self.selected.and_then(|s| list.iter().position(|&r| r == s)) {
                table = table.scroll_to_row(idx, Some(Align::Center));
            }
            self.scroll_to_selected = false;
        }
        table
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
                    ui.strong(tr!("Name", "Nom"));
                });
                h.col(|ui| {
                    ui.strong(tr!("Size", "Taille"));
                });
                h.col(|ui| {
                    ui.strong(tr!("On disk", "Sur disque"));
                });
                h.col(|ui| {
                    ui.strong(tr!("% of total", "% total"));
                });
                h.col(|ui| {
                    ui.strong(tr!("Modified", "Modifié"));
                });
                h.col(|ui| {
                    ui.strong(tr!("Folder", "Dossier"));
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, list.len(), |mut row| {
                    let id = list[row.index()];
                    let n = tree.node(id);
                    row.set_selected(multi.contains(&id));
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
                    } else if resp.clicked() {
                        actions.push(Action::Click { id, mods, list: ListKind::Files });
                    } else if resp.secondary_clicked() {
                        actions.push(Action::RightClick(id));
                    }
                    let count = if multi.contains(&id) { multi.len() } else { 1 };
                    resp.context_menu(|ui| context_menu(ui, tree, id, count, actions));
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
                    ui.strong(tr!("Extension", "Extension"));
                });
                h.col(|ui| {
                    ui.strong("%");
                });
                h.col(|ui| {
                    ui.strong(tr!("Size", "Taille"));
                });
                h.col(|ui| {
                    ui.strong(tr!("Files", "Fichiers"));
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, order.len(), |mut row| {
                    let i = order[row.index()];
                    let e = &tree.exts[i as usize];
                    row.set_selected(self.ext_selected == Some(i));
                    row.col(|ui| {
                        swatch(ui, Color32::from_rgb(e.color[0], e.color[1], e.color[2]));
                        ui.add(egui::Label::new(e.label()).selectable(false).truncate());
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
                ui.weak(tr!("The size map will appear here.", "La carte des tailles s'affichera ici."));
            });
            return;
        };
        // Fil d'Ariane du dossier affiché.
        ui.horizontal(|ui| {
            let chain = tree.ancestry(self.treemap_root);
            if ui
                .add_enabled(chain.len() > 1, egui::Button::new("⬆").small())
                .on_hover_text(tr!("Parent folder", "Dossier parent"))
                .clicked()
            {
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
                ui.label(trf!(
                    "Highlighted extension: {}",
                    "Extension mise en évidence : {}",
                    tree.exts[e as usize].label()
                ));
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
            clip.text(
                header.left_center() + egui::vec2(3.0, 0.0),
                Align2::LEFT_CENTER,
                text,
                font.clone(),
                Color32::from_gray(225),
            );
        }
        self.layout.paint_names(&painter, tree);

        if self.multi.len() > 1 {
            let stroke = Stroke::new(2.0, Color32::from_rgb(120, 200, 255));
            for it in &self.layout.items {
                if it.kind != ItemKind::Rest && self.multi.contains(&it.node) {
                    painter.rect_stroke(it.rect, CornerRadius::ZERO, stroke, StrokeKind::Inside);
                }
            }
        }
        if let Some(sel) = self.selected
            && let Some(r) = self.layout.rect_of(tree, sel)
        {
            painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
        }

        let hovered = resp.hover_pos().and_then(|p| self.layout.hit(p).copied());
        if let Some(item) = hovered {
            painter.rect_stroke(
                item.rect,
                CornerRadius::ZERO,
                Stroke::new(1.0, Color32::from_white_alpha(160)),
                StrokeKind::Inside,
            );
        }
        let mods = ui.input(|i| i.modifiers);
        if resp.clicked()
            && let Some(item) = hovered
        {
            if mods.command || mods.shift {
                actions.push(Action::Click { id: item.node, mods, list: ListKind::Map });
            } else {
                actions.push(Action::Reveal(item.node));
            }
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
            if self.multi.contains(&item.node) {
                actions.push(Action::RightClick(item.node));
            } else {
                actions.push(Action::Reveal(item.node));
            }
        }
        if let Some(item) = hovered {
            let n = tree.node(item.node);
            let resp = resp.clone();
            resp.on_hover_ui_at_pointer(|ui| {
                if item.kind == ItemKind::Rest {
                    ui.label(tr!("Many small items", "Nombreux petits éléments"));
                    ui.weak(tree.path(item.node).to_string_lossy());
                    return;
                }
                ui.strong(n.name_str());
                ui.weak(tree.path(item.node).to_string_lossy());
                ui.label(trf!(
                    "Size: {}   On disk: {}",
                    "Taille : {}   Sur disque : {}",
                    format_size(n.size),
                    format_size(n.alloc)
                ));
                if n.is_dir {
                    ui.label(trf!(
                        "{} files, {} folders",
                        "{} fichiers, {} dossiers",
                        format_count(n.files),
                        format_count(n.dirs)
                    ));
                } else {
                    ui.label(trf!("Type: {}", "Type : {}", tree.exts[n.ext as usize].label()));
                }
            });
        }
        if let Some(sel) = self.selected {
            let count = if self.multi.contains(&sel) { self.multi.len() } else { 1 };
            resp.context_menu(|ui| context_menu(ui, tree, sel, count, actions));
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if ctx.egui_wants_keyboard_input() || self.confirm_remove.is_some() {
            return;
        }
        let Some(tree) = self.tree.as_ref() else { return };
        let Some(sel) = self.selected else { return };
        let list = match self.tab {
            Tab::Tree => ListKind::Tree,
            Tab::Files => ListKind::Files,
        };
        let ids = self.list_ids(list);
        let idx = ids.iter().position(|&r| r == sel);
        ctx.input(|i| {
            let mods = i.modifiers;
            // Haut / Bas, avec Maj pour étendre la sélection.
            let target = if i.key_pressed(Key::ArrowDown) {
                idx.filter(|&k| k + 1 < ids.len()).map(|k| ids[k + 1])
            } else if i.key_pressed(Key::ArrowUp) {
                idx.filter(|&k| k > 0).map(|k| ids[k - 1])
            } else {
                None
            };
            if let Some(t) = target {
                if mods.shift {
                    actions.push(Action::Click { id: t, mods: Modifiers::SHIFT, list });
                    actions.push(Action::ScrollToSelected);
                } else {
                    actions.push(Action::Reveal(t));
                }
            }
            if mods.command && i.key_pressed(Key::A) {
                actions.push(Action::SelectAll(list));
            }
            if i.key_pressed(Key::Escape) {
                actions.push(Action::ClearSelection);
            }
            if i.key_pressed(Key::Delete) {
                actions.push(Action::AskRemove(sel));
            }
            if list != ListKind::Tree {
                return;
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
        });
    }

    /// Fenêtre de résumé : corbeille ou suppression définitive.
    fn remove_dialog(&mut self, ctx: &egui::Context) {
        let Some(ids) = &self.confirm_remove else { return };
        let Some(tree) = &self.tree else { return };
        let (files, alloc) = ids.iter().fold((0, 0), |(f, a), &id| {
            let n = tree.node(id);
            (f + n.files, a + n.alloc)
        });
        let danger = Color32::from_rgb(255, 110, 90);
        // None : pas encore de choix ; Some(None) : annulé ; Some(Some(mode)) : confirmé.
        let mut decision: Option<Option<RemoveMode>> = None;
        egui::Modal::new(egui::Id::unique("confirm_remove")).show(ctx, |ui| {
            ui.set_max_width(600.0);
            if ids.len() == 1 {
                ui.heading(tr!("Delete this item?", "Supprimer cet élément ?"));
            } else {
                ui.heading(trf!("Delete {} items?", "Supprimer {} éléments ?", ids.len()));
            }
            ui.add_space(6.0);
            const SHOWN: usize = 10;
            for &id in ids.iter().take(SHOWN) {
                let n = tree.node(id);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tree.path(id).to_string_lossy()).monospace());
                    ui.weak(format_size(n.alloc));
                });
            }
            if ids.len() > SHOWN {
                ui.weak(trf!("… and {} more", "… et {} autre(s)", ids.len() - SHOWN));
            }
            ui.add_space(4.0);
            ui.strong(trf!(
                "Total: {} — {} file(s)",
                "Total : {} — {} fichier(s)",
                format_size(alloc),
                format_count(files)
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let trash =
                    ui.button(RichText::new(tr!("🗑 Move to trash", "🗑 Mettre à la corbeille")).strong()).on_hover_text(
                        tr!("Can be restored from the trash (Enter)", "Récupérable depuis la corbeille (Entrée)"),
                    );
                // Entrée choisit la corbeille, jamais la suppression définitive.
                if trash.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    decision = Some(Some(RemoveMode::Trash));
                }
                let del = egui::Button::new(
                    RichText::new(tr!("❌ Delete permanently", "❌ Supprimer définitivement")).color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(150, 35, 30));
                let tip = tr!("Cannot be undone: bypasses the trash", "Irréversible : ne passe pas par la corbeille");
                if ui.add(del).on_hover_text(tip).clicked() {
                    decision = Some(Some(RemoveMode::Delete));
                }
                if ui.button(tr!("Cancel", "Annuler")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    decision = Some(None);
                }
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(tr!(
                    "⚠ “Delete permanently” cannot be undone: the files do not go to the trash.",
                    "⚠ « Supprimer définitivement » est irréversible : les fichiers ne passent pas par la corbeille."
                ))
                .small()
                .color(danger),
            );
        });
        match decision {
            Some(Some(mode)) => {
                if let Some(ids) = self.confirm_remove.take() {
                    self.remove(ids, mode);
                }
            }
            Some(None) => self.confirm_remove = None,
            None => {}
        }
    }
}

/// Supprime un fichier, un lien ou un dossier et tout son contenu (sans suivre les liens).
fn delete_path(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_scan(&ctx);
        let mut actions = Vec::new();
        self.handle_keys(&ctx, &mut actions);
        if self.rows_dirty {
            self.rebuild_rows();
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui, frame);
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("treemap")
            .resizable(true)
            .default_size(320.0)
            .size_range(120.0..=2000.0)
            .show(ui, |ui| self.treemap_panel(ui, &mut actions));
        egui::Panel::right("exts").resizable(true).default_size(380.0).show(ui, |ui| self.ext_table(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Tree, tr!("Tree", "Arborescence"));
                ui.selectable_value(&mut self.tab, Tab::Files, tr!("Largest files", "Plus gros fichiers"));
            });
            ui.separator();
            match self.tab {
                Tab::Tree => self.tree_table(ui, &mut actions),
                Tab::Files => self.files_table(ui, &mut actions),
            }
        });
        self.remove_dialog(&ctx);

        let changed = !actions.is_empty();
        for action in actions {
            if let (Action::CopyPaths(id), Some(tree)) = (&action, &self.tree) {
                let paths: Vec<String> =
                    self.selection_for(*id).into_iter().map(|i| tree.path(i).to_string_lossy().into_owned()).collect();
                ctx.copy_text(paths.join("\n"));
            }
            self.apply(action);
        }
        if changed {
            self.update_summary();
        }
    }
}

/// Menu contextuel. `count` est le nombre d'éléments concernés (sélection multiple).
fn context_menu(ui: &mut Ui, tree: &Tree, id: NodeId, count: usize, actions: &mut Vec<Action>) {
    let path = tree.path(id);
    if count > 1 {
        ui.weak(trf!("{count} items selected", "{count} éléments sélectionnés"));
        ui.separator();
    }
    if ui.button(tr!("Open", "Ouvrir")).clicked() {
        actions.push(Action::Open(path.clone()));
        ui.close();
    }
    if ui.button(tr!("Open containing folder", "Ouvrir le dossier contenant")).clicked() {
        let target: &Path = path.parent().unwrap_or(&path);
        actions.push(Action::Open(target.to_path_buf()));
        ui.close();
    }
    let copy = if count > 1 {
        trf!("Copy the {count} paths", "Copier les {count} chemins")
    } else {
        tr!("Copy path", "Copier le chemin").into()
    };
    if ui.button(copy).clicked() {
        actions.push(Action::CopyPaths(id));
        ui.close();
    }
    if ui.button(tr!("Show in map", "Afficher dans la carte")).clicked() {
        actions.push(Action::Reveal(id));
        actions.push(Action::Zoom(id));
        ui.close();
    }
    if id != Tree::ROOT || count > 1 {
        ui.separator();
        let label = if count > 1 {
            trf!("🗑 Delete the {count} items…", "🗑 Supprimer les {count} éléments…")
        } else {
            tr!("🗑 Delete…", "🗑 Supprimer…").into()
        };
        if ui.button(label).on_hover_text(tr!("Del", "Suppr")).clicked() {
            actions.push(Action::AskRemove(id));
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
    let fill =
        egui::Rect::from_min_max(rect.min, pos2(rect.min.x + rect.width() * (pct / 100.0).clamp(0.0, 1.0), rect.max.y));
    painter.rect_filled(fill, CornerRadius::same(2), Color32::from_rgb(75, 110, 160));
    painter.text(
        rect.right_center() - egui::vec2(4.0, 0.0),
        Align2::RIGHT_CENTER,
        format!("{pct:.1} %"),
        FontId::proportional(12.0),
        Color32::from_gray(230),
    );
}

/// Bouton ⚙ des réglages, avec son menu. L'engrenage est dessiné : les
/// polices embarquées d'egui n'ont pas ce symbole.
fn settings_menu(ui: &mut egui::Ui) {
    let h = ui.spacing().interact_size.y;
    let button = egui::Button::new("").min_size(egui::vec2(h * 1.2, h));
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, _) = egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, i18n::menu);
    let color = ui.style().interact(&response).fg_stroke.color;
    paint_gear(ui.painter(), response.rect.center(), h * 0.36, color);
    response.on_hover_text(tr!("Settings", "Réglages"));
}

/// Engrenage à huit dents de rayon `r`.
fn paint_gear(painter: &egui::Painter, center: egui::Pos2, r: f32, color: egui::Color32) {
    const TEETH: usize = 8;
    let step = std::f32::consts::TAU / TEETH as f32;
    let points = (0..TEETH)
        .flat_map(|i| {
            [(0.0, 0.72), (0.18, 1.0), (0.5, 1.0), (0.68, 0.72)].map(|(frac, radius)| {
                let a = (i as f32 + frac) * step;
                center + egui::vec2(a.cos(), a.sin()) * r * radius
            })
        })
        .collect();
    let stroke = egui::Stroke::new(r * 0.2, color);
    painter.add(egui::Shape::closed_line(points, stroke));
    painter.circle_stroke(center, r * 0.3, stroke);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{ExtStat, NO_EXT, Node};
    use std::ffi::OsStr;

    fn node(name: &str, parent: NodeId, children: Vec<NodeId>) -> Node {
        Node {
            name: OsStr::new(name).into(),
            parent,
            is_dir: !children.is_empty(),
            children,
            size: 10,
            alloc: 10,
            files: 1,
            dirs: 0,
            mtime: 0,
            ext: NO_EXT,
            error: false,
        }
    }

    /// root(0) -> a(1) -> [a1(3), a2(4)] ; root -> b(2)
    fn app() -> App {
        let mut app = App::blank(PathBuf::from("/r"));
        app.tree = Some(Tree {
            nodes: vec![
                node("/r", NO_NODE, vec![1, 2]),
                node("a", 0, vec![3, 4]),
                node("b", 0, vec![]),
                node("a1", 1, vec![]),
                node("a2", 1, vec![]),
            ],
            exts: vec![ExtStat { name: String::new(), size: 0, alloc: 0, count: 0, color: [0; 3] }],
            root_path: PathBuf::from("/r"),
            generation: 0,
        });
        app.expanded = vec![true; 5];
        app.rebuild_rows();
        app.select_single(0);
        app
    }

    fn sel(app: &App) -> Vec<NodeId> {
        let mut v: Vec<NodeId> = app.multi.iter().copied().collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn click_modifiers() {
        let mut a = app();
        // Ordre des lignes : r, a, a1, a2, b
        assert_eq!(a.list_ids(ListKind::Tree), vec![0, 1, 3, 4, 2]);
        a.click(3, Modifiers::NONE, ListKind::Tree);
        assert_eq!(sel(&a), vec![3]);
        a.click(2, Modifiers::COMMAND, ListKind::Tree);
        assert_eq!(sel(&a), vec![2, 3]);
        a.click(3, Modifiers::COMMAND, ListKind::Tree);
        assert_eq!(sel(&a), vec![2]);
        // Le Ctrl+clic a placé l'ancre sur a1 : la plage va de a à a1.
        a.click(1, Modifiers::SHIFT, ListKind::Tree);
        assert_eq!(sel(&a), vec![1, 3]);
        assert_eq!(a.selected, Some(1));
        // Une nouvelle plage depuis la même ancre remplace la précédente : a1, a2, b
        a.click(2, Modifiers::SHIFT, ListKind::Tree);
        assert_eq!(sel(&a), vec![2, 3, 4]);
        // Ctrl+Maj ajoute la plage à la sélection existante.
        a.click(0, Modifiers::SHIFT | Modifiers::COMMAND, ListKind::Tree);
        assert_eq!(sel(&a), vec![0, 1, 2, 3, 4]);
        a.apply(Action::ClearSelection);
        assert_eq!(sel(&a), vec![0]);
    }

    #[test]
    fn trash_targets_skip_nested_and_root() {
        let mut a = app();
        a.apply(Action::SelectAll(ListKind::Tree));
        a.apply(Action::AskRemove(3));
        // La racine est exclue, a1/a2 sont déjà couverts par a.
        assert_eq!(a.confirm_remove, Some(vec![1, 2]));
        // Un élément hors sélection n'est traité que seul.
        a.select_single(1);
        a.apply(Action::AskRemove(2));
        assert_eq!(a.confirm_remove, Some(vec![2]));
    }

    #[test]
    fn summary_counts_each_file_once() {
        let mut a = app();
        a.multi = [1, 3, 2].into_iter().collect();
        a.update_summary();
        assert_eq!(a.summary.count, 3);
        // a (10) + b (10) ; a1 est inclus dans a.
        assert_eq!(a.summary.size, 20);
    }

    #[test]
    fn permanent_delete_updates_tree() {
        let base = std::env::temp_dir().join(format!("cartoctet_delete_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a/deep")).unwrap();
        std::fs::write(base.join("a/deep/f"), b"x").unwrap();
        std::fs::write(base.join("b"), b"y").unwrap();
        std::fs::write(base.join("keep"), b"z").unwrap();
        // Un lien vers un dossier ne doit pas être suivi.
        std::os::unix::fs::symlink(base.join("a"), base.join("link")).unwrap();

        let mut a = app();
        a.tree = Some(Tree {
            nodes: vec![
                node("/", NO_NODE, vec![1, 2, 3, 4]),
                node("a", 0, vec![5]),
                node("b", 0, vec![]),
                node("keep", 0, vec![]),
                node("link", 0, vec![]),
                node("deep", 1, vec![]),
            ],
            exts: vec![],
            root_path: base.clone(),
            generation: 0,
        });
        a.expanded = vec![true; 6];
        a.select_single(5);
        a.remove(vec![4, 1, 2], RemoveMode::Delete);

        assert!(!base.join("a").exists() && !base.join("b").exists());
        assert!(std::fs::symlink_metadata(base.join("link")).is_err());
        assert!(base.join("keep").exists());
        let t = a.tree.as_ref().unwrap();
        assert_eq!(t.node(Tree::ROOT).children, vec![3]);
        // La sélection était dans un dossier supprimé : elle remonte à son parent.
        assert_eq!(a.selected, Some(Tree::ROOT));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
