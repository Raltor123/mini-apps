//! Image de fond du plan (la carte), sous deux formes :
//!
//! - **tuiles** (`carte.png.cartotiles`, voir `carto_tiles`) : seules les
//!   tuiles visibles sont chargées, au niveau de détail adapté au zoom. C'est
//!   ce qui permet d'afficher des cartes de plusieurs gigaoctets ;
//! - **image simple** : décodée en entière, pour les petites images qui n'ont
//!   pas (encore) de tuiles.
//!
//! [`MapLayer`] choisit entre les deux et dessine la carte sous le graphe.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use carto_core::Background;
use carto_tiles::{TileKey, TileSet, tiles_path_for};
use egui::{Color32, ColorImage, Painter, Pos2, Rect, Shape, TextureHandle, TextureOptions, pos2};

use crate::View;

/// Au-delà de ce nombre de pixels, une image sans tuiles n'est pas chargée
/// en entier : il faut d'abord la découper.
pub const MAX_SINGLE_IMAGE_PIXELS: u64 = 40_000_000;

/// Taille en pixels d'une image, lue dans son en-tête (sans la décoder).
pub fn image_size(path: &Path) -> Result<[u32; 2], String> {
    let (w, h) = image::image_dimensions(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok([w, h])
}

/// Dessine la portion `uv` d'une texture sur le rectangle `img` (en pixels
/// de l'image de fond, niveau 0), en suivant la vue (y compris sa rotation).
fn draw_textured(
    painter: &Painter,
    texture: egui::TextureId,
    view: &View,
    rect: Rect,
    bg: &Background,
    img: Rect,
    uv: Rect,
) {
    let to_screen = |p: Pos2| view.to_screen(rect, [bg.offset[0] + p.x * bg.scale, bg.offset[1] + p.y * bg.scale]);
    let corners = [img.left_top(), img.right_top(), img.right_bottom(), img.left_bottom()];
    let uvs = [uv.left_top(), uv.right_top(), uv.right_bottom(), uv.left_bottom()];
    let mut mesh = egui::Mesh::with_texture(texture);
    for (c, uv) in corners.into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex { pos: to_screen(c), uv, color: Color32::WHITE });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

// --- Image simple -----------------------------------------------------------

enum SingleState {
    Loading(Receiver<Result<ColorImage, String>>),
    Ready(TextureHandle),
    Failed(String),
}

struct SingleImage {
    state: SingleState,
}

impl SingleImage {
    fn load(ctx: &egui::Context, path: &Path) -> Self {
        let (tx, rx) = channel();
        let path = path.to_owned();
        let max_side = ctx.input(|i| i.max_texture_side);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(decode_single(&path, max_side));
            ctx.request_repaint();
        });
        SingleImage { state: SingleState::Loading(rx) }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let SingleState::Loading(rx) = &self.state
            && let Ok(result) = rx.try_recv()
        {
            self.state = match result {
                Ok(image) => SingleState::Ready(ctx.load_texture("background", image, TextureOptions::LINEAR)),
                Err(e) => SingleState::Failed(e),
            };
        }
    }

    fn paint(&self, painter: &Painter, view: &View, rect: Rect, bg: &Background) -> bool {
        let SingleState::Ready(texture) = &self.state else { return false };
        let img = Rect::from_min_size(Pos2::ZERO, egui::vec2(bg.size[0] as f32, bg.size[1] as f32));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        draw_textured(painter, texture.id(), view, rect, bg, img, uv);
        true
    }
}

fn decode_single(path: &Path, max_side: usize) -> Result<ColorImage, String> {
    let image = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (w, h) = (image.width() as usize, image.height() as usize);
    let image = if w.max(h) > max_side {
        image.resize(max_side as u32, max_side as u32, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

// --- Tuiles -----------------------------------------------------------------

/// File d'attente partagée avec les fils de décodage.
#[derive(Default)]
struct Queue {
    /// Tuiles voulues, la plus urgente d'abord. Remplacée à chaque image.
    wanted: Vec<TileKey>,
    /// Tuiles en cours de décodage.
    in_flight: HashSet<TileKey>,
    stop: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;
type Decoded = (TileKey, Result<ColorImage, String>);

struct CachedTile {
    texture: TextureHandle,
    last_used: u64,
}

struct TiledImage {
    set: Arc<TileSet>,
    cache: HashMap<TileKey, CachedTile>,
    shared: Shared,
    rx: Receiver<Decoded>,
    frame: u64,
    budget: usize,
    error: Option<String>,
}

impl TiledImage {
    fn new(ctx: &egui::Context, set: TileSet, workers: usize, budget: usize) -> Self {
        // Budget donné en tuiles de 512 px : plus de tuiles si elles sont plus petites.
        let ts = set.tile_size.max(1) as usize;
        let budget = (budget * (512 * 512) / (ts * ts)).max(budget);
        let set = Arc::new(set);
        let shared: Shared = Arc::default();
        let (tx, rx) = channel();
        for i in 0..workers.max(1) {
            let (set, shared, tx, ctx) = (set.clone(), shared.clone(), tx.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name(format!("tiles-{i}")).spawn(move || worker(set, shared, tx, ctx));
        }
        TiledImage { set, cache: HashMap::new(), shared, rx, frame: 0, budget, error: None }
    }

    fn top_level(&self) -> u32 {
        self.set.level_count() - 1
    }

    /// Rectangle d'une tuile en pixels de l'image (niveau 0).
    fn tile_area(&self, key: TileKey) -> Rect {
        let (x, y, w, h) = self.set.tile_rect(key);
        let f = (1u64 << key.level) as f32;
        let max = pos2(self.set.width as f32, self.set.height as f32);
        Rect::from_min_max(pos2(x as f32 * f, y as f32 * f), pos2((x + w) as f32 * f, (y + h) as f32 * f).min(max))
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let mut done = vec![];
        while let Ok((key, result)) = self.rx.try_recv() {
            done.push(key);
            match result {
                Ok(image) => {
                    let name = format!("tile-{}-{}-{}", key.level, key.x, key.y);
                    let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
                    self.cache.insert(key, CachedTile { texture, last_used: self.frame });
                }
                Err(e) => self.error = Some(e),
            }
        }
        if !done.is_empty() {
            let mut q = self.shared.0.lock().unwrap();
            for k in done {
                q.in_flight.remove(&k);
            }
        }
    }

    fn paint(&mut self, ctx: &egui::Context, painter: &Painter, view: &View, rect: Rect, bg: &Background) -> bool {
        self.poll(ctx);
        self.frame += 1;
        let frame = self.frame;
        let top = self.top_level();

        // Niveau : environ un pixel de tuile par pixel d'écran.
        let screen_px_per_image_px = view.zoom * bg.scale * ctx.pixels_per_point();
        let mut level = if screen_px_per_image_px >= 1.0 {
            0
        } else {
            ((1.0 / screen_px_per_image_px).log2().floor() as u32).min(top)
        };

        // Partie visible de l'image (pixels du niveau 0).
        let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].map(|c| {
            let p = view.to_plan(rect, c);
            pos2((p[0] - bg.offset[0]) / bg.scale, (p[1] - bg.offset[1]) / bg.scale)
        });
        let visible = Rect::from_points(&corners)
            .intersect(Rect::from_min_max(Pos2::ZERO, pos2(self.set.width as f32, self.set.height as f32)));
        if !visible.is_positive() {
            return !self.cache.is_empty();
        }

        // Tuiles visibles au niveau choisi (on remonte d'un niveau s'il y en a trop).
        let tiles = loop {
            let span = (self.set.tile_size as u64 * (1u64 << level)) as f32;
            let lv = &self.set.levels[level as usize];
            let x0 = (visible.min.x / span).floor().max(0.0) as u32;
            let y0 = (visible.min.y / span).floor().max(0.0) as u32;
            let x1 = ((visible.max.x / span).ceil() as u32).min(lv.cols);
            let y1 = ((visible.max.y / span).ceil() as u32).min(lv.rows);
            if (x1 - x0) * (y1 - y0) <= 300 || level == top {
                break (x0..x1).flat_map(|x| (y0..y1).map(move |y| TileKey { level, x, y })).collect::<Vec<_>>();
            }
            level += 1;
        };

        let mut missing = vec![];
        let mut drawn = false;
        for &key in &tiles {
            let area = self.tile_area(key);
            if let Some(t) = self.cache.get_mut(&key) {
                t.last_used = frame;
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                draw_textured(painter, t.texture.id(), view, rect, bg, area, uv);
                drawn = true;
                continue;
            }
            missing.push(key);
            // En attendant : la portion d'une tuile plus grossière déjà chargée.
            for up in key.level + 1..=top {
                let d = up - key.level;
                let parent = TileKey { level: up, x: key.x >> d, y: key.y >> d };
                let pa = self.tile_area(parent);
                if let Some(t) = self.cache.get_mut(&parent) {
                    t.last_used = frame;
                    let uv = Rect::from_min_max(
                        ((area.min - pa.min) / pa.size()).to_pos2(),
                        ((area.max - pa.min) / pa.size()).to_pos2(),
                    );
                    draw_textured(painter, t.texture.id(), view, rect, bg, area, uv);
                    drawn = true;
                    break;
                }
            }
        }

        // Demandes : les tuiles manquantes, la plus proche du centre d'abord,
        // et toujours le niveau le plus réduit (fond de secours).
        let center = visible.center();
        missing.sort_by(|a, b| {
            let da = self.tile_area(*a).center().distance_sq(center);
            let db = self.tile_area(*b).center().distance_sq(center);
            da.total_cmp(&db)
        });
        let top_level = &self.set.levels[top as usize];
        let base = (0..top_level.cols).flat_map(|x| (0..top_level.rows).map(move |y| TileKey { level: top, x, y }));
        let mut wanted: Vec<TileKey> = base.chain(missing).filter(|k| !self.cache.contains_key(k)).collect();
        wanted.dedup();
        {
            let (lock, cvar) = &*self.shared;
            let mut q = lock.lock().unwrap();
            wanted.retain(|k| !q.in_flight.contains(k));
            q.wanted = wanted;
            cvar.notify_all();
        }

        // Cache plein : on libère les tuiles vues il y a le plus longtemps
        // (jamais celles du niveau le plus réduit).
        if self.cache.len() > self.budget {
            let mut old: Vec<_> = self
                .cache
                .iter()
                .filter(|(k, t)| k.level != top && t.last_used != frame)
                .map(|(k, t)| (t.last_used, *k))
                .collect();
            old.sort();
            for (_, k) in old.into_iter().take(self.cache.len() - self.budget) {
                self.cache.remove(&k);
            }
        }
        drawn
    }

    fn is_loading(&self) -> bool {
        let q = self.shared.0.lock().unwrap();
        !q.wanted.is_empty() || !q.in_flight.is_empty()
    }
}

impl Drop for TiledImage {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        lock.lock().unwrap().stop = true;
        cvar.notify_all();
    }
}

fn worker(set: Arc<TileSet>, shared: Shared, tx: Sender<Decoded>, ctx: egui::Context) {
    let mut file = match File::open(&set.path) {
        Ok(f) => f,
        Err(e) => {
            let _ = tx.send((TileKey { level: 0, x: 0, y: 0 }, Err(format!("{}: {e}", set.path.display()))));
            return;
        }
    };
    loop {
        let key = {
            let (lock, cvar) = &*shared;
            let mut q = lock.lock().unwrap();
            loop {
                if q.stop {
                    return;
                }
                if !q.wanted.is_empty() {
                    let key = q.wanted.remove(0);
                    q.in_flight.insert(key);
                    break key;
                }
                q = cvar.wait(q).unwrap();
            }
        };
        let result = set
            .decode_tile(&mut file, key)
            .map(|(w, h, px)| ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px));
        if tx.send((key, result)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

// --- Couche « carte » -------------------------------------------------------

enum Source {
    None,
    Single(SingleImage),
    Tiled(TiledImage),
    /// Image trop grande pour être chargée sans tuiles.
    NeedsTiles,
    Failed(String),
}

/// Ce que la couche carte peut dire de son état.
pub enum LayerStatus<'a> {
    Empty,
    Loading,
    Ready { tiled: bool },
    NeedsTiles,
    Failed(&'a str),
}

/// La carte d'un plan : tuiles si elles existent, sinon l'image simple.
pub struct MapLayer {
    path: Option<PathBuf>,
    source: Source,
    workers: usize,
    budget: usize,
}

impl MapLayer {
    /// `workers` : fils de décodage des tuiles ; `budget` : nombre de tuiles
    /// de 512×512 px (1 Mo chacune) gardées en mémoire graphique ; des
    /// tuiles plus petites sont gardées en nombre équivalent.
    pub fn new(workers: usize, budget: usize) -> Self {
        MapLayer { path: None, source: Source::None, workers, budget }
    }

    /// À appeler à chaque image avec le chemin de l'image de fond (ou `None`).
    /// Les tuiles `<image>.cartotiles` sont préférées si elles existent ;
    /// l'image elle-même n'a alors pas besoin d'être là (téléphone).
    pub fn sync(&mut self, ctx: &egui::Context, image: Option<&Path>) {
        if self.path.as_deref() != image {
            self.path = image.map(Path::to_owned);
            self.source = match image {
                None => Source::None,
                Some(image) => self.open(ctx, image),
            };
        }
        if let Source::Single(s) = &mut self.source {
            s.poll(ctx);
        }
    }

    fn open(&self, ctx: &egui::Context, image: &Path) -> Source {
        let tiles = tiles_path_for(image);
        if tiles.is_file() {
            return match TileSet::open(&tiles) {
                Ok(set) => Source::Tiled(TiledImage::new(ctx, set, self.workers, self.budget)),
                Err(e) => Source::Failed(format!("{}: {e}", tiles.display())),
            };
        }
        if !image.is_file() {
            return Source::None;
        }
        match image_size(image) {
            Ok([w, h]) if w as u64 * h as u64 > MAX_SINGLE_IMAGE_PIXELS => Source::NeedsTiles,
            Ok(_) => Source::Single(SingleImage::load(ctx, image)),
            Err(e) => Source::Failed(e),
        }
    }

    /// Relit l'image ou les tuiles (fichiers modifiés, tuiles créées...).
    pub fn reload(&mut self) {
        self.path = None;
        self.source = Source::None;
    }

    pub fn status(&self) -> LayerStatus<'_> {
        match &self.source {
            Source::None => LayerStatus::Empty,
            Source::Single(s) => match &s.state {
                SingleState::Loading(_) => LayerStatus::Loading,
                SingleState::Ready(_) => LayerStatus::Ready { tiled: false },
                SingleState::Failed(e) => LayerStatus::Failed(e),
            },
            Source::Tiled(t) => match &t.error {
                Some(e) => LayerStatus::Failed(e),
                None if t.cache.is_empty() => LayerStatus::Loading,
                None => LayerStatus::Ready { tiled: true },
            },
            Source::NeedsTiles => LayerStatus::NeedsTiles,
            Source::Failed(e) => LayerStatus::Failed(e),
        }
    }

    /// Des tuiles sont-elles en cours de chargement ?
    pub fn is_loading(&self) -> bool {
        match &self.source {
            Source::Single(s) => matches!(s.state, SingleState::Loading(_)),
            Source::Tiled(t) => t.is_loading(),
            _ => false,
        }
    }

    /// Dessine la carte ; renvoie vrai si quelque chose a été dessiné.
    pub fn paint(&mut self, ctx: &egui::Context, painter: &Painter, view: &View, rect: Rect, bg: &Background) -> bool {
        match &mut self.source {
            Source::Single(s) => s.paint(painter, view, rect, bg),
            Source::Tiled(t) => t.paint(ctx, painter, view, rect, bg),
            _ => false,
        }
    }
}
