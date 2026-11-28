//! Le document : canevas, pile de calques et historique.
//!
//! Toute modification passe par une [`Command`] réversible ; `Document::execute` l'applique et
//! l'enregistre. Les opérations de plus haut niveau (`crop`, `resize_image`, `transform_image`…)
//! valident leurs arguments **avant** de construire la commande, si bien qu'une erreur
//! laisse le document intact.
//!
//! Convention : les calques sont rangés du bas (indice 0) vers le haut. Le canevas est un
//! rectangle en coordonnées du monde ; les calques peuvent le dépasser, ce qui dépasse
//! n'est pas affiché mais n'est pas perdu (recadrage non destructif).

use crate::compose;
use crate::error::{Error, Result, check_size};
use crate::geometry::{Anchor, Rect, Transform};
use crate::history::{DEFAULT_LIMIT, Entry, History};
use crate::image::RgbaImage;
use crate::layer::{Layer, LayerId, LayerProps};
use crate::raster::{Raster, TILE_BYTES};
use crate::resample;
use crate::{tr, trf};

/// Modification élémentaire et réversible du document.
#[derive(Clone, Debug)]
pub enum Command {
    SetCanvas {
        old: Rect,
        new: Rect,
    },
    AddLayer {
        index: usize,
        layer: Layer,
    },
    RemoveLayer {
        index: usize,
        layer: Layer,
    },
    MoveLayer {
        from: usize,
        to: usize,
    },
    SetProps {
        id: LayerId,
        old: LayerProps,
        new: LayerProps,
    },
    SetRaster {
        id: LayerId,
        old: Raster,
        new: Raster,
        old_offset: (i32, i32),
        new_offset: (i32, i32),
    },
    /// Suite de commandes annulées d'un seul coup.
    Batch(Vec<Command>),
}

impl Command {
    /// La commande qui défait celle-ci.
    pub fn inverse(&self) -> Command {
        match self {
            Command::SetCanvas { old, new } => Command::SetCanvas { old: *new, new: *old },
            Command::AddLayer { index, layer } => Command::RemoveLayer { index: *index, layer: layer.clone() },
            Command::RemoveLayer { index, layer } => Command::AddLayer { index: *index, layer: layer.clone() },
            Command::MoveLayer { from, to } => Command::MoveLayer { from: *to, to: *from },
            Command::SetProps { id, old, new } => Command::SetProps { id: *id, old: new.clone(), new: old.clone() },
            Command::SetRaster { id, old, new, old_offset, new_offset } => Command::SetRaster {
                id: *id,
                old: new.clone(),
                new: old.clone(),
                old_offset: *new_offset,
                new_offset: *old_offset,
            },
            Command::Batch(cmds) => Command::Batch(cmds.iter().rev().map(Command::inverse).collect()),
        }
    }

    /// Mémoire que l'historique retient pour cette commande : les tuiles que le document
    /// courant n'a plus, ou n'aura plus après annulation.
    pub fn cost_bytes(&self) -> usize {
        const BASE: usize = 256;
        match self {
            Command::SetCanvas { .. } | Command::MoveLayer { .. } | Command::SetProps { .. } => BASE,
            Command::AddLayer { layer, .. } | Command::RemoveLayer { layer, .. } => {
                BASE + layer.raster.allocated_tiles() * TILE_BYTES
            }
            Command::SetRaster { old, new, .. } => {
                let tiles = if old.width() == new.width() && old.height() == new.height() {
                    old.changed_tiles(new)
                } else {
                    old.allocated_tiles()
                };
                BASE + tiles * TILE_BYTES
            }
            Command::Batch(cmds) => cmds.iter().map(Command::cost_bytes).sum(),
        }
    }

    fn apply(&self, doc: &mut Document) -> Result<()> {
        match self {
            Command::SetCanvas { new, .. } => doc.canvas = *new,
            Command::AddLayer { index, layer } => {
                if *index > doc.layers.len() {
                    return Err(Error::BadIndex(*index));
                }
                doc.layers.insert(*index, layer.clone());
            }
            Command::RemoveLayer { index, layer } => match doc.layers.get(*index) {
                Some(l) if l.id == layer.id => {
                    doc.layers.remove(*index);
                }
                _ => return Err(Error::LayerNotFound(layer.id)),
            },
            Command::MoveLayer { from, to } => {
                let n = doc.layers.len();
                if *from >= n {
                    return Err(Error::BadIndex(*from));
                }
                if *to >= n {
                    return Err(Error::BadIndex(*to));
                }
                let l = doc.layers.remove(*from);
                doc.layers.insert(*to, l);
            }
            Command::SetProps { id, new, .. } => doc.layer_mut(*id)?.props = new.clone(),
            Command::SetRaster { id, new, new_offset, .. } => {
                let l = doc.layer_mut(*id)?;
                l.raster = new.clone();
                l.props.offset = *new_offset;
            }
            Command::Batch(cmds) => {
                for (i, c) in cmds.iter().enumerate() {
                    if let Err(e) = c.apply(doc) {
                        for done in cmds[..i].iter().rev() {
                            let _ = done.inverse().apply(doc);
                        }
                        return Err(e);
                    }
                }
            }
        }
        doc.version += 1;
        Ok(())
    }
}

#[derive(Debug)]
pub struct Document {
    canvas: Rect,
    layers: Vec<Layer>,
    next_id: LayerId,
    version: u64,
    history: History<Command>,
    icc: Option<Vec<u8>>,
    /// Calque dont les propriétés sont en cours de réglage continu (curseur, glissement).
    live: Option<LayerId>,
}

impl Document {
    /// Nouveau document `width × height` avec un calque « Arrière-plan », rempli de
    /// `background` ou transparent.
    pub fn new(width: u32, height: u32, background: Option<[u8; 4]>) -> Result<Self> {
        check_size(width, height)?;
        let mut raster = Raster::new(width, height);
        if let Some(px) = background {
            raster.fill(px);
        }
        let layer = Layer::new(1, tr!("Background", "Arrière-plan"), raster, (0, 0));
        Ok(Self::from_parts(Rect::new(0, 0, width, height), vec![layer]))
    }

    /// Document dont l'unique calque est `img`.
    pub fn from_image(img: &RgbaImage, name: &str) -> Result<Self> {
        check_size(img.width, img.height)?;
        let layer = Layer::new(1, name, Raster::from_image(img), (0, 0));
        Ok(Self::from_parts(Rect::new(0, 0, img.width, img.height), vec![layer]))
    }

    /// Assemble un document (chargement d'un fichier). Les identifiants doivent être uniques.
    pub fn from_parts(canvas: Rect, layers: Vec<Layer>) -> Self {
        let next_id = layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        Self { canvas, layers, next_id, version: 0, history: History::new(DEFAULT_LIMIT), icc: None, live: None }
    }

    pub fn canvas(&self) -> Rect {
        self.canvas
    }

    /// Profil ICC d'origine, conservé tel quel et réécrit à l'export. Les pixels ne sont
    /// jamais convertis : un profil Display P3 reste du Display P3, ce qui garde les
    /// couleurs telles que le téléphone les a produites. Hors historique.
    pub fn icc(&self) -> Option<&[u8]> {
        self.icc.as_deref()
    }

    pub fn set_icc(&mut self, icc: Option<Vec<u8>>) {
        self.icc = icc;
    }

    /// Calques du bas vers le haut.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn index_of(&self, id: LayerId) -> Result<usize> {
        self.layers.iter().position(|l| l.id == id).ok_or(Error::LayerNotFound(id))
    }

    /// Compteur incrémenté à chaque modification (y compris annuler / rétablir) : l'interface
    /// s'en sert pour savoir quand recomposer l'affichage.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn layer_mut(&mut self, id: LayerId) -> Result<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id).ok_or(Error::LayerNotFound(id))
    }

    fn alloc_id(&mut self) -> LayerId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn unlocked(&self, id: LayerId) -> Result<&Layer> {
        let l = self.layer(id).ok_or(Error::LayerNotFound(id))?;
        if l.props.locked { Err(Error::LayerLocked(id)) } else { Ok(l) }
    }

    // ---------------------------------------------------------------- historique

    /// Applique une commande et l'enregistre sous `name`.
    pub fn execute(&mut self, name: impl Into<String>, cmd: Command) -> Result<()> {
        self.live = None;
        cmd.apply(self)?;
        let cost = cmd.cost_bytes();
        self.history.push(Entry { name: name.into(), item: cmd, cost });
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo_name(&self) -> Option<&str> {
        self.history.undo_name()
    }

    pub fn redo_name(&self) -> Option<&str> {
        self.history.redo_name()
    }

    pub fn history_bytes(&self) -> usize {
        self.history.bytes()
    }

    pub fn set_history_limit(&mut self, bytes: usize) {
        self.history.set_limit(bytes);
    }

    /// Annule la dernière action ; `false` s'il n'y en a pas.
    pub fn undo(&mut self) -> bool {
        self.live = None;
        let Some(entry) = self.history.pop_undo() else {
            return false;
        };
        match entry.item.inverse().apply(self) {
            Ok(()) => {
                self.history.push_redo(entry);
                true
            }
            Err(_) => {
                // Ne devrait pas arriver : les commandes s'appliquent dans l'ordre inverse
                // exact de leur enregistrement. En cas d'incohérence, on repart d'un historique vide.
                debug_assert!(false, "annulation impossible");
                self.history.clear();
                false
            }
        }
    }

    /// Rétablit la dernière action annulée ; `false` s'il n'y en a pas.
    pub fn redo(&mut self) -> bool {
        self.live = None;
        let Some(entry) = self.history.pop_redo() else {
            return false;
        };
        match entry.item.apply(self) {
            Ok(()) => {
                self.history.push_undo_keep_redo(entry);
                true
            }
            Err(_) => {
                debug_assert!(false, "rétablissement impossible");
                self.history.clear();
                false
            }
        }
    }

    // ---------------------------------------------------------------- calques

    fn push_layer(&mut self, name: &str, layer: Layer) -> Result<LayerId> {
        let id = layer.id;
        let index = self.layers.len();
        self.execute(name, Command::AddLayer { index, layer })?;
        Ok(id)
    }

    /// Ajoute un calque transparent de la taille du canevas, au-dessus des autres.
    pub fn add_empty_layer(&mut self, name: &str) -> Result<LayerId> {
        let id = self.alloc_id();
        let raster = Raster::new(self.canvas.w, self.canvas.h);
        let layer = Layer::new(id, name, raster, (self.canvas.x, self.canvas.y));
        self.push_layer(tr!("New layer", "Nouveau calque"), layer)
    }

    /// Ajoute `img` comme nouveau calque, au-dessus des autres. Sans `offset`, l'image est
    /// centrée sur le canevas (même si elle est plus grande : ce qui dépasse reste dans le calque).
    pub fn add_layer_from_image(&mut self, img: &RgbaImage, name: &str, offset: Option<(i32, i32)>) -> Result<LayerId> {
        check_size(img.width, img.height)?;
        let offset = offset.unwrap_or_else(|| {
            let x = i64::from(self.canvas.x) + (i64::from(self.canvas.w) - i64::from(img.width)) / 2;
            let y = i64::from(self.canvas.y) + (i64::from(self.canvas.h) - i64::from(img.height)) / 2;
            (x as i32, y as i32)
        });
        let id = self.alloc_id();
        let layer = Layer::new(id, name, Raster::from_image(img), offset);
        self.push_layer(tr!("Add layer", "Ajouter un calque"), layer)
    }

    pub fn duplicate_layer(&mut self, id: LayerId) -> Result<LayerId> {
        let index = self.index_of(id)?;
        let mut copy = self.layers[index].clone();
        copy.id = self.alloc_id();
        copy.props.name = trf!("{} copy", "{} copie", copy.props.name);
        let new_id = copy.id;
        self.execute(
            tr!("Duplicate layer", "Dupliquer le calque"),
            Command::AddLayer { index: index + 1, layer: copy },
        )?;
        Ok(new_id)
    }

    pub fn delete_layer(&mut self, id: LayerId) -> Result<()> {
        let index = self.index_of(id)?;
        let layer = self.layers[index].clone();
        self.execute(tr!("Delete layer", "Supprimer le calque"), Command::RemoveLayer { index, layer })
    }

    /// Déplace un calque à l'indice `to` (0 = tout en bas).
    pub fn move_layer(&mut self, id: LayerId, to: usize) -> Result<()> {
        let from = self.index_of(id)?;
        if to >= self.layers.len() {
            return Err(Error::BadIndex(to));
        }
        if from == to {
            return Ok(());
        }
        self.execute(tr!("Reorder layers", "Réordonner les calques"), Command::MoveLayer { from, to })
    }

    /// Change nom, position, opacité, mode, visibilité ou verrou. L'opacité est bornée à [0, 1].
    pub fn set_layer_props(&mut self, id: LayerId, mut props: LayerProps) -> Result<()> {
        props.opacity = if props.opacity.is_nan() { 1.0 } else { props.opacity.clamp(0.0, 1.0) };
        let old = self.layer(id).ok_or(Error::LayerNotFound(id))?.props.clone();
        if old == props {
            return Ok(());
        }
        self.execute(tr!("Layer properties", "Propriétés du calque"), Command::SetProps { id, old, new: props })
    }

    /// Comme [`set_layer_props`](Self::set_layer_props), mais pour un réglage continu : tant
    /// que l'appelant n'appelle pas [`end_live`](Self::end_live) et que rien d'autre ne
    /// modifie le document, tous les appels se fondent en **une seule** entrée d'historique.
    /// Un glissement de curseur ne remplit donc pas la pile d'annulation.
    pub fn set_layer_props_live(&mut self, id: LayerId, mut props: LayerProps) -> Result<()> {
        props.opacity = if props.opacity.is_nan() { 1.0 } else { props.opacity.clamp(0.0, 1.0) };
        if self.layer(id).ok_or(Error::LayerNotFound(id))?.props == props {
            return Ok(());
        }
        let extends = self.live == Some(id)
            && matches!(self.history.top_mut().map(|e| &e.item), Some(Command::SetProps { id: top, .. }) if *top == id);
        if !extends {
            self.set_layer_props(id, props)?;
            self.live = Some(id);
            return Ok(());
        }
        self.layer_mut(id)?.props = props.clone();
        if let Some(Entry { item: Command::SetProps { new, .. }, .. }) = self.history.top_mut() {
            *new = props;
        }
        self.version += 1;
        Ok(())
    }

    /// Termine un réglage continu : la modification suivante ouvrira une nouvelle entrée.
    pub fn end_live(&mut self) {
        self.live = None;
    }

    /// Déplace un calque de `(dx, dy)` pixels.
    pub fn move_layer_by(&mut self, id: LayerId, dx: i32, dy: i32) -> Result<()> {
        let old = self.unlocked(id)?.props.clone();
        let mut new = old.clone();
        new.offset = (old.offset.0.saturating_add(dx), old.offset.1.saturating_add(dy));
        if new == old {
            return Ok(());
        }
        self.execute(tr!("Move layer", "Déplacer le calque"), Command::SetProps { id, old, new })
    }

    /// Modifie les pixels d'un calque. Rien n'est enregistré si `f` ne change aucun pixel.
    pub fn edit_raster(&mut self, id: LayerId, name: &str, f: impl FnOnce(&mut Raster)) -> Result<()> {
        let layer = self.unlocked(id)?;
        let old = layer.raster.clone();
        let offset = layer.props.offset;
        let mut new = old.clone();
        f(&mut new);
        if new.width() == old.width() && new.height() == old.height() && new.changed_tiles(&old) == 0 {
            return Ok(());
        }
        self.execute(name, Command::SetRaster { id, old, new, old_offset: offset, new_offset: offset })
    }

    /// Remplace entièrement les pixels d'un calque (résultat d'un débruitage, par exemple).
    /// Sans `offset`, la position actuelle est conservée.
    pub fn replace_layer_image(
        &mut self,
        id: LayerId,
        name: &str,
        img: &RgbaImage,
        offset: Option<(i32, i32)>,
    ) -> Result<()> {
        check_size(img.width, img.height)?;
        let layer = self.unlocked(id)?;
        let old = layer.raster.clone();
        let old_offset = layer.props.offset;
        let new = Raster::from_image(img);
        self.execute(name, Command::SetRaster { id, old, new, old_offset, new_offset: offset.unwrap_or(old_offset) })
    }

    // ---------------------------------------------------------------- image entière

    /// Recadre le canevas sur `rect` (coordonnées du monde).
    ///
    /// Par défaut le recadrage est non destructif : seuls les bords du canevas bougent, et
    /// les pixels hors cadre restent dans les calques. Avec `delete_outside`, les calques
    /// sont aussi rognés et ceux qui sortent entièrement du cadre sont supprimés. Les
    /// calques verrouillés suivent : le verrou protège contre les retouches, pas contre
    /// les opérations sur l'image entière.
    pub fn crop(&mut self, rect: Rect, delete_outside: bool) -> Result<()> {
        if rect.is_empty() {
            return Err(Error::EmptyRect);
        }
        check_size(rect.w, rect.h)?;
        if rect == self.canvas && !delete_outside {
            return Ok(());
        }
        let mut cmds = vec![Command::SetCanvas { old: self.canvas, new: rect }];
        if delete_outside {
            let mut removed = Vec::new();
            for (index, layer) in self.layers.iter().enumerate() {
                match layer.bounds().intersect(&rect) {
                    None => removed.push(Command::RemoveLayer { index, layer: layer.clone() }),
                    Some(inter) if inter != layer.bounds() => {
                        let local = inter.translate(-layer.props.offset.0, -layer.props.offset.1);
                        let new = layer.raster.cropped(local).ok_or(Error::EmptyRect)?;
                        cmds.push(Command::SetRaster {
                            id: layer.id,
                            old: layer.raster.clone(),
                            new,
                            old_offset: layer.props.offset,
                            new_offset: (inter.x, inter.y),
                        });
                    }
                    Some(_) => {}
                }
            }
            // Du haut vers le bas, pour que les indices restent valables.
            cmds.extend(removed.into_iter().rev());
        }
        self.execute(tr!("Crop", "Recadrer"), Command::Batch(cmds))
    }

    /// Met toute l'image à l'échelle `new_w × new_h` (Lanczos3 en lumière linéaire).
    /// Chaque calque est redimensionné et repositionné proportionnellement.
    pub fn resize_image(&mut self, new_w: u32, new_h: u32) -> Result<()> {
        check_size(new_w, new_h)?;
        if new_w == self.canvas.w && new_h == self.canvas.h {
            return Ok(());
        }
        let sx = f64::from(new_w) / f64::from(self.canvas.w);
        let sy = f64::from(new_h) / f64::from(self.canvas.h);
        let (cx, cy) = (self.canvas.x, self.canvas.y);
        let edge = |v: i64, c: i32, s: f64| ((v - i64::from(c)) as f64 * s).round() as i64;

        // Calcule toutes les nouvelles géométries avant de rien filtrer : une taille
        // refusée n'a alors coûté aucun calcul.
        let mut plan = Vec::with_capacity(self.layers.len());
        for layer in &self.layers {
            let b = layer.bounds();
            let (l, r) = (edge(i64::from(b.x), cx, sx), edge(i64::from(b.x) + i64::from(b.w), cx, sx));
            let (t, bt) = (edge(i64::from(b.y), cy, sy), edge(i64::from(b.y) + i64::from(b.h), cy, sy));
            let w = u32::try_from((r - l).max(1)).map_err(|_| Error::BadSize { w: u32::MAX, h: 0 })?;
            let h = u32::try_from((bt - t).max(1)).map_err(|_| Error::BadSize { w: 0, h: u32::MAX })?;
            check_size(w, h)?;
            let off = ((i64::from(cx) + l) as i32, (i64::from(cy) + t) as i32);
            plan.push((w, h, off));
        }

        let mut cmds = vec![Command::SetCanvas { old: self.canvas, new: Rect::new(cx, cy, new_w, new_h) }];
        for (layer, (w, h, off)) in self.layers.iter().zip(plan) {
            let new = if layer.raster.allocated_tiles() == 0 {
                Raster::new(w, h)
            } else {
                Raster::from_image(&resample::resize(&layer.raster.to_image(), w, h)?)
            };
            cmds.push(Command::SetRaster {
                id: layer.id,
                old: layer.raster.clone(),
                new,
                old_offset: layer.props.offset,
                new_offset: off,
            });
        }
        self.execute(tr!("Resize image", "Redimensionner l'image"), Command::Batch(cmds))
    }

    /// Change la taille du canevas sans toucher aux pixels ; `anchor` dit quel bord reste fixe.
    pub fn resize_canvas(&mut self, new_w: u32, new_h: u32, anchor: Anchor) -> Result<()> {
        check_size(new_w, new_h)?;
        let new = anchor.place(self.canvas, new_w, new_h);
        if new == self.canvas {
            return Ok(());
        }
        self.execute(tr!("Resize canvas", "Redimensionner le canevas"), Command::SetCanvas { old: self.canvas, new })
    }

    /// Tourne ou retourne toute l'image : le canevas (dont le coin supérieur gauche reste en
    /// place) et chaque calque, y compris ce qui dépasse du canevas et les calques
    /// verrouillés, comme pour [`crop`](Self::crop). Les pixels sont recopiés tels quels :
    /// l'opération est exacte et quatre quarts de tour ramènent l'image d'origine.
    pub fn transform_image(&mut self, t: Transform) -> Result<()> {
        let (w, h) = t.size(self.canvas.w, self.canvas.h);
        let canvas = Rect::new(self.canvas.x, self.canvas.y, w, h);
        let mut cmds = vec![Command::SetCanvas { old: self.canvas, new: canvas }];
        for layer in &self.layers {
            let b = t.map_rect(layer.bounds(), self.canvas);
            cmds.push(Command::SetRaster {
                id: layer.id,
                old: layer.raster.clone(),
                new: layer.raster.transformed(t),
                old_offset: layer.props.offset,
                new_offset: (b.x, b.y),
            });
        }
        self.execute(t.label(), Command::Batch(cmds))
    }

    // ---------------------------------------------------------------- rendu

    /// Compose une région quelconque (coordonnées du monde).
    pub fn composite(&self, rect: Rect) -> Result<RgbaImage> {
        compose::composite(&self.layers, rect)
    }

    /// Image finale : le canevas, tous calques visibles composés.
    pub fn render(&self) -> Result<RgbaImage> {
        self.composite(self.canvas)
    }

    /// Fusionne tous les calques en un seul, de la taille du canevas.
    pub fn flatten(&mut self) -> Result<LayerId> {
        let img = self.render()?;
        let id = self.alloc_id();
        let layer = Layer::new(
            id,
            tr!("Flattened image", "Image aplatie"),
            Raster::from_image(&img),
            (self.canvas.x, self.canvas.y),
        );
        let mut cmds: Vec<Command> = self
            .layers
            .iter()
            .enumerate()
            .rev()
            .map(|(index, l)| Command::RemoveLayer { index, layer: l.clone() })
            .collect();
        cmds.push(Command::AddLayer { index: 0, layer });
        self.execute(tr!("Flatten image", "Aplatir l'image"), Command::Batch(cmds))?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::BlendMode;

    fn solid(w: u32, h: u32, px: [u8; 4]) -> RgbaImage {
        RgbaImage::filled(w, h, px).unwrap()
    }

    fn pattern(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                img.set_pixel(x, y, [(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x + y) % 256) as u8, 255]);
            }
        }
        img
    }

    #[test]
    fn new_document_has_a_filled_background() {
        let d = Document::new(30, 20, Some([255, 255, 255, 255])).unwrap();
        assert_eq!(d.layers().len(), 1);
        assert_eq!(d.layers()[0].props.name, "Background");
        let img = d.render().unwrap();
        assert_eq!((img.width, img.height), (30, 20));
        assert!(img.data.iter().all(|&b| b == 255));
        assert!(!d.can_undo());
    }

    #[test]
    fn invalid_sizes_are_rejected() {
        assert!(Document::new(0, 10, None).is_err());
        assert!(Document::new(40_000, 10, None).is_err());
    }

    #[test]
    fn paste_is_centered_and_undoable() {
        let mut d = Document::new(100, 100, Some([0, 0, 0, 255])).unwrap();
        let id = d.add_layer_from_image(&solid(20, 10, [255, 0, 0, 255]), "Collé", None).unwrap();
        assert_eq!(d.layer(id).unwrap().props.offset, (40, 45));
        assert_eq!(d.render().unwrap().pixel(50, 50), [255, 0, 0, 255]);
        assert_eq!(d.render().unwrap().pixel(10, 10), [0, 0, 0, 255]);
        assert!(d.undo());
        assert_eq!(d.layers().len(), 1);
        assert!(d.redo());
        assert_eq!(d.layers().len(), 2);
        assert_eq!(d.layers()[1].id, id);
    }

    #[test]
    fn ids_are_never_reused() {
        let mut d = Document::new(10, 10, None).unwrap();
        let a = d.add_empty_layer("a").unwrap();
        d.undo();
        let b = d.add_empty_layer("b").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn non_destructive_crop_keeps_hidden_pixels() {
        let mut d = Document::from_image(&pattern(100, 80), "photo").unwrap();
        let before = d.layers()[0].raster.to_image();
        d.crop(Rect::new(10, 20, 30, 40), false).unwrap();
        assert_eq!(d.canvas(), Rect::new(10, 20, 30, 40));
        assert_eq!(d.layers()[0].raster.to_image(), before);
        let out = d.render().unwrap();
        assert_eq!((out.width, out.height), (30, 40));
        assert_eq!(out.pixel(0, 0), before.pixel(10, 20));
        // On peut ré-élargir le canevas et retrouver les pixels.
        d.crop(Rect::new(0, 0, 100, 80), false).unwrap();
        assert_eq!(d.render().unwrap(), before);
        d.undo();
        d.undo();
        assert_eq!(d.canvas(), Rect::new(0, 0, 100, 80));
    }

    #[test]
    fn destructive_crop_trims_and_removes_layers_and_undoes_exactly() {
        let mut d = Document::from_image(&pattern(100, 80), "photo").unwrap();
        let far = d.add_layer_from_image(&solid(10, 10, [1, 2, 3, 255]), "loin", Some((90, 70))).unwrap();
        let inside = d.add_layer_from_image(&solid(10, 10, [9, 9, 9, 255]), "dedans", Some((15, 25))).unwrap();
        let photo_before = d.layers()[0].raster.to_image();
        d.crop(Rect::new(10, 20, 30, 40), true).unwrap();
        assert_eq!(d.layers().len(), 2, "le calque entièrement hors cadre disparaît");
        assert!(d.layer(far).is_none());
        let photo = &d.layers()[0];
        assert_eq!((photo.raster.width(), photo.raster.height()), (30, 40));
        assert_eq!(photo.props.offset, (10, 20));
        assert_eq!(photo.raster.pixel(0, 0), photo_before.pixel(10, 20));
        assert_eq!(d.layer(inside).unwrap().props.offset, (15, 25));
        assert!(d.undo());
        assert_eq!(d.layers().len(), 3);
        assert_eq!(d.layers()[0].raster.to_image(), photo_before);
        assert_eq!(d.layers()[0].props.offset, (0, 0));
        assert_eq!(d.layers()[1].id, far);
        assert_eq!(d.canvas(), Rect::new(0, 0, 100, 80));
    }

    #[test]
    fn crop_rejects_empty_rect_without_touching_the_document() {
        let mut d = Document::from_image(&pattern(10, 10), "p").unwrap();
        assert_eq!(d.crop(Rect::new(0, 0, 0, 5), false), Err(Error::EmptyRect));
        assert!(!d.can_undo());
    }

    #[test]
    fn resize_image_scales_canvas_layers_and_offsets() {
        let mut d = Document::new(100, 50, Some([10, 10, 10, 255])).unwrap();
        d.add_layer_from_image(&solid(40, 20, [200, 0, 0, 255]), "r", Some((20, 10))).unwrap();
        let before: Vec<_> = d.layers().iter().map(|l| l.raster.to_image()).collect();
        d.resize_image(50, 25).unwrap();
        assert_eq!(d.canvas(), Rect::new(0, 0, 50, 25));
        let top = &d.layers()[1];
        assert_eq!((top.raster.width(), top.raster.height()), (20, 10));
        assert_eq!(top.props.offset, (10, 5));
        let out = d.render().unwrap();
        assert_eq!(out.pixel(20, 10), [200, 0, 0, 255]);
        assert_eq!(out.pixel(2, 2), [10, 10, 10, 255]);
        d.undo();
        assert_eq!(d.canvas(), Rect::new(0, 0, 100, 50));
        assert_eq!(d.layers()[0].raster.to_image(), before[0]);
        assert_eq!(d.layers()[1].raster.to_image(), before[1]);
        assert_eq!(d.layers()[1].props.offset, (20, 10));
    }

    #[test]
    fn resize_image_refuses_absurd_sizes_before_doing_work() {
        let mut d = Document::new(100, 100, None).unwrap();
        assert!(d.resize_image(40_000, 10).is_err());
        assert!(!d.can_undo());
    }

    #[test]
    fn resize_canvas_respects_the_anchor() {
        let mut d = Document::new(100, 100, Some([5, 5, 5, 255])).unwrap();
        d.resize_canvas(60, 40, Anchor::BottomRight).unwrap();
        assert_eq!(d.canvas(), Rect::new(40, 60, 60, 40));
        d.resize_canvas(200, 200, Anchor::Center).unwrap();
        assert_eq!(d.canvas(), Rect::new(-30, -20, 200, 200));
        let out = d.render().unwrap();
        // Hors du calque d'arrière-plan : transparent.
        assert_eq!(out.pixel(0, 0), [0, 0, 0, 0]);
        d.undo();
        d.undo();
        assert_eq!(d.canvas(), Rect::new(0, 0, 100, 100));
    }

    #[test]
    fn rotating_turns_the_canvas_and_every_layer_and_undoes() {
        let mut d = Document::from_image(&pattern(60, 40), "photo").unwrap();
        // Petit calque rouge en haut à gauche, qui dépasse du canevas à gauche.
        let red = d.add_layer_from_image(&solid(10, 5, [255, 0, 0, 255]), "rouge", Some((-4, 0))).unwrap();
        let mut p = d.layer(red).unwrap().props.clone();
        p.locked = true;
        d.set_layer_props(red, p).unwrap();
        let before = d.render().unwrap();
        let layers_before: Vec<_> = d.layers().iter().map(|l| (l.raster.to_image(), l.props.offset)).collect();

        d.transform_image(Transform::RotateCw).unwrap();
        assert_eq!(d.canvas(), Rect::new(0, 0, 40, 60));
        let l = d.layer(red).unwrap();
        assert_eq!(
            (l.raster.width(), l.raster.height(), l.props.offset),
            (5, 10, (35, -4)),
            "le calque verrouillé suit"
        );
        assert_eq!(d.render().unwrap(), before.transformed(Transform::RotateCw));
        assert_eq!(d.undo_name(), Some("Rotate 90° clockwise"));

        for _ in 0..3 {
            d.transform_image(Transform::RotateCw).unwrap();
        }
        assert_eq!(d.render().unwrap(), before, "quatre quarts de tour : l'image d'origine");
        for _ in 0..4 {
            assert!(d.undo());
        }
        let layers_after: Vec<_> = d.layers().iter().map(|l| (l.raster.to_image(), l.props.offset)).collect();
        assert_eq!(layers_after, layers_before);
        assert_eq!(d.canvas(), Rect::new(0, 0, 60, 40));
    }

    #[test]
    fn every_transform_matches_the_flat_image_even_with_an_offset_canvas() {
        let mut d = Document::from_image(&pattern(50, 30), "photo").unwrap();
        d.add_layer_from_image(&solid(8, 6, [0, 200, 0, 255]), "vert", Some((30, 3))).unwrap();
        d.crop(Rect::new(7, 2, 33, 21), false).unwrap();
        for t in Transform::ALL {
            let before = d.render().unwrap();
            d.transform_image(t).unwrap();
            assert_eq!(d.render().unwrap(), before.transformed(t), "{t:?}");
            assert_eq!((d.canvas().x, d.canvas().y), (7, 2), "{t:?} : le coin du canevas reste en place");
            d.undo();
            assert_eq!(d.render().unwrap(), before, "{t:?}");
        }
        // Ce qui était caché par le recadrage revient intact.
        d.crop(Rect::new(0, 0, 50, 30), false).unwrap();
        assert_eq!(d.layers()[0].raster.to_image(), pattern(50, 30));
    }

    #[test]
    fn edit_raster_is_undoable_and_skips_no_ops() {
        let mut d = Document::from_image(&pattern(300, 300), "p").unwrap();
        let id = d.layers()[0].id;
        let orig = d.layers()[0].raster.to_image();
        d.edit_raster(id, "Point", |r| r.set_pixel(280, 5, [1, 2, 3, 255])).unwrap();
        assert_eq!(d.layers()[0].raster.pixel(280, 5), [1, 2, 3, 255]);
        assert_eq!(d.undo_name(), Some("Point"));
        // Une seule tuile touchée : l'historique ne retient presque rien.
        assert!(d.history_bytes() < 2 * TILE_BYTES);
        d.undo();
        assert_eq!(d.layers()[0].raster.to_image(), orig);
        d.redo();
        let n = d.history_bytes();
        d.edit_raster(id, "Rien", |_| {}).unwrap();
        assert_eq!(d.history_bytes(), n);
        assert_eq!(d.undo_name(), Some("Point"));
    }

    #[test]
    fn locked_layers_refuse_pixel_edits_but_can_be_unlocked() {
        let mut d = Document::from_image(&pattern(10, 10), "p").unwrap();
        let id = d.layers()[0].id;
        let mut props = d.layers()[0].props.clone();
        props.locked = true;
        d.set_layer_props(id, props.clone()).unwrap();
        assert_eq!(d.edit_raster(id, "x", |r| r.fill([0; 4])), Err(Error::LayerLocked(id)));
        assert_eq!(d.move_layer_by(id, 1, 1), Err(Error::LayerLocked(id)));
        props.locked = false;
        d.set_layer_props(id, props).unwrap();
        d.move_layer_by(id, 3, 4).unwrap();
        assert_eq!(d.layers()[0].props.offset, (3, 4));
    }

    #[test]
    fn layer_order_and_blend_affect_the_render() {
        let mut d = Document::new(4, 4, Some([100, 100, 100, 255])).unwrap();
        let red = d.add_layer_from_image(&solid(4, 4, [255, 0, 0, 255]), "rouge", Some((0, 0))).unwrap();
        let blue = d.add_layer_from_image(&solid(4, 4, [0, 0, 255, 255]), "bleu", Some((0, 0))).unwrap();
        assert_eq!(d.render().unwrap().pixel(1, 1), [0, 0, 255, 255]);
        d.move_layer(blue, 1).unwrap();
        assert_eq!(d.layers()[1].id, blue);
        assert_eq!(d.render().unwrap().pixel(1, 1), [255, 0, 0, 255]);
        let mut p = d.layer(red).unwrap().props.clone();
        p.blend = BlendMode::Multiply;
        d.set_layer_props(red, p).unwrap();
        // Rouge × bleu = noir.
        assert_eq!(d.render().unwrap().pixel(1, 1), [0, 0, 0, 255]);
        assert_eq!(d.move_layer(red, 9), Err(Error::BadIndex(9)));
    }

    #[test]
    fn opacity_is_clamped() {
        let mut d = Document::from_image(&pattern(4, 4), "p").unwrap();
        let id = d.layers()[0].id;
        let mut p = d.layers()[0].props.clone();
        p.opacity = 7.0;
        d.set_layer_props(id, p.clone()).unwrap();
        assert_eq!(d.layers()[0].props.opacity, 1.0);
        p.opacity = f32::NAN;
        d.set_layer_props(id, p).unwrap();
        assert_eq!(d.layers()[0].props.opacity, 1.0);
    }

    #[test]
    fn live_edits_collapse_into_one_history_entry() {
        let mut d = Document::from_image(&pattern(8, 8), "p").unwrap();
        let id = d.layers()[0].id;
        let original = d.layers()[0].props.clone();
        for i in 1..=20 {
            let mut p = d.layers()[0].props.clone();
            p.opacity = 1.0 - i as f32 * 0.04;
            d.set_layer_props_live(id, p).unwrap();
        }
        assert!((d.layers()[0].props.opacity - 0.2).abs() < 1e-5);
        assert!(d.undo());
        assert_eq!(d.layers()[0].props, original, "un seul pas d'annulation pour tout le glissement");
        assert!(!d.can_undo());
        assert!(d.redo());
        assert!((d.layers()[0].props.opacity - 0.2).abs() < 1e-5);
    }

    #[test]
    fn live_edits_do_not_merge_across_end_live_or_other_actions() {
        let mut d = Document::from_image(&pattern(8, 8), "p").unwrap();
        let id = d.layers()[0].id;
        let set = |d: &mut Document, o: f32| {
            let mut p = d.layers()[0].props.clone();
            p.opacity = o;
            d.set_layer_props_live(id, p).unwrap();
        };
        set(&mut d, 0.9);
        set(&mut d, 0.8);
        d.end_live();
        set(&mut d, 0.5);
        d.add_empty_layer("x").unwrap();
        set(&mut d, 0.4); // la couche ajoutée a coupé la série
        let mut steps = 0;
        while d.undo() {
            steps += 1;
        }
        assert_eq!(steps, 4);
        assert_eq!(d.layers()[0].props.opacity, 1.0);
    }

    #[test]
    fn duplicate_then_delete_round_trip() {
        let mut d = Document::from_image(&pattern(20, 20), "p").unwrap();
        let id = d.layers()[0].id;
        let copy = d.duplicate_layer(id).unwrap();
        assert_eq!(d.layers().len(), 2);
        assert_eq!(d.layers()[1].id, copy);
        assert_eq!(d.layers()[1].props.name, "p copy");
        assert_eq!(d.layers()[1].raster.to_image(), d.layers()[0].raster.to_image());
        d.delete_layer(id).unwrap();
        assert_eq!(d.layers().len(), 1);
        d.undo();
        assert_eq!(d.layers()[0].id, id);
        assert_eq!(d.layers()[1].id, copy);
    }

    #[test]
    fn flatten_keeps_the_picture_and_undoes() {
        let mut d = Document::new(30, 30, Some([50, 60, 70, 255])).unwrap();
        d.add_layer_from_image(&solid(10, 10, [255, 255, 0, 200]), "jaune", Some((5, 5))).unwrap();
        let mut p = d.layers()[1].props.clone();
        p.opacity = 0.6;
        let id = d.layers()[1].id;
        d.set_layer_props(id, p).unwrap();
        let before = d.render().unwrap();
        d.flatten().unwrap();
        assert_eq!(d.layers().len(), 1);
        assert_eq!(d.render().unwrap(), before);
        d.undo();
        assert_eq!(d.layers().len(), 2);
        assert_eq!(d.render().unwrap(), before);
    }

    #[test]
    fn new_action_after_undo_clears_redo() {
        let mut d = Document::new(10, 10, None).unwrap();
        d.add_empty_layer("a").unwrap();
        d.undo();
        assert!(d.can_redo());
        d.add_empty_layer("b").unwrap();
        assert!(!d.can_redo());
    }

    #[test]
    fn history_memory_stays_under_the_limit() {
        let mut d = Document::from_image(&pattern(1024, 1024), "p").unwrap();
        let id = d.layers()[0].id;
        d.set_history_limit(4 * TILE_BYTES);
        for i in 0..50u32 {
            d.edit_raster(id, "touche", |r| r.set_pixel(i, i, [0, 0, 0, 255])).unwrap();
        }
        assert!(d.history_bytes() <= 5 * TILE_BYTES, "{}", d.history_bytes());
        let mut n = 0;
        while d.undo() {
            n += 1;
        }
        assert!((3..=50).contains(&n), "{n} annulations possibles");
    }

    #[test]
    fn failed_batch_rolls_back() {
        let mut d = Document::new(10, 10, None).unwrap();
        let canvas = d.canvas();
        let bad = Command::Batch(vec![
            Command::SetCanvas { old: canvas, new: Rect::new(0, 0, 5, 5) },
            Command::MoveLayer { from: 0, to: 7 },
        ]);
        assert!(d.execute("x", bad).is_err());
        assert_eq!(d.canvas(), canvas);
        assert!(!d.can_undo());
    }
}
