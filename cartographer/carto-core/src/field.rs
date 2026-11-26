//! Notes de terrain : prises sur le téléphone (texte, photos), rangées dans
//! un fichier à part du plan (`<plan>.cartograph.notes`) pour qu'un nouvel
//! envoi du plan depuis l'ordinateur ne les écrase pas. Les photos sont dans
//! le sous-dossier [`PHOTOS_SUBDIR`] du dossier des plans.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Note;
use crate::plan::{Error, NodeId, NoteId};

pub const PHOTOS_SUBDIR: &str = "photos";

/// `plan.cartograph` → `plan.cartograph.notes`.
pub fn notes_path_for(plan: &Path) -> PathBuf {
    let mut s = plan.as_os_str().to_owned();
    s.push(".notes");
    PathBuf::from(s)
}

/// Les notes de terrain affichées avec le plan ont des identifiants à partir
/// de celui-ci, pour ne pas se confondre avec les notes du plan.
pub const DISPLAY_ID_BASE: u32 = 1 << 30;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FieldNote {
    pub id: u32,
    pub pos: [f32; 2],
    /// Nœud auquel la note est rattachée (sinon, posée à `pos`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    #[serde(default)]
    pub text: String,
    /// Noms des photos (dans le dossier des photos).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub photos: Vec<String>,
    /// Date de création (secondes depuis 1970).
    #[serde(default)]
    pub created: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FieldNotes {
    #[serde(default)]
    pub notes: Vec<FieldNote>,
}

impl FieldNotes {
    /// Lit les notes ; un fichier absent donne une liste vide.
    pub fn load(path: &Path) -> Result<Self, Error> {
        match fs::read_to_string(path) {
            Ok(s) => Ok(serde_json::from_str(&s)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(FieldNotes::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Enregistre via un fichier temporaire renommé.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Ajoute une note posée en `pos`, ou rattachée au nœud `node`.
    pub fn add(&mut self, pos: [f32; 2], node: Option<NodeId>, created: u64) -> u32 {
        let id = self.notes.iter().map(|n| n.id + 1).max().unwrap_or(1);
        self.notes.push(FieldNote { id, pos, node, text: String::new(), photos: vec![], created });
        id
    }

    /// Notes rattachées au nœud `node`.
    pub fn for_node(&self, node: NodeId) -> impl Iterator<Item = &FieldNote> {
        self.notes.iter().filter(move |n| n.node == Some(node))
    }

    pub fn get(&self, id: u32) -> Option<&FieldNote> {
        self.notes.iter().find(|n| n.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut FieldNote> {
        self.notes.iter_mut().find(|n| n.id == id)
    }

    pub fn remove(&mut self, id: u32) {
        self.notes.retain(|n| n.id != id);
    }

    /// Notes libres (non rattachées à un nœud) à afficher avec le plan
    /// (identifiants décalés de [`DISPLAY_ID_BASE`]).
    pub fn as_plan_notes(&self) -> impl Iterator<Item = Note> + '_ {
        self.notes.iter().filter(|n| n.node.is_none()).map(|n| Note {
            id: NoteId(DISPLAY_ID_BASE + n.id),
            pos: n.pos,
            text: n.text.clone(),
            photos: n.photos.clone(),
        })
    }

    /// Note de terrain correspondant à une note affichée, s'il y en a une.
    pub fn from_display_id(id: NoteId) -> Option<u32> {
        id.0.checked_sub(DISPLAY_ID_BASE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_round_trip() {
        let dir = std::env::temp_dir().join(format!("carto-field-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let plan = dir.join("a.cartograph");
        let path = notes_path_for(&plan);
        assert_eq!(path, dir.join("a.cartograph.notes"));
        assert_eq!(FieldNotes::load(&path).unwrap(), FieldNotes::default());
        let mut notes = FieldNotes::default();
        let a = notes.add([1.0, 2.0], None, 100);
        let b = notes.add([3.0, 4.0], None, 200);
        let c = notes.add([0.0, 0.0], Some(NodeId(7)), 300);
        assert_eq!(notes.for_node(NodeId(7)).map(|n| n.id).collect::<Vec<_>>(), vec![c]);
        assert_ne!(a, b);
        notes.get_mut(b).unwrap().photos.push("photo_1.jpg".into());
        notes.save(&path).unwrap();
        assert_eq!(FieldNotes::load(&path).unwrap(), notes);
        let shown: Vec<_> = notes.as_plan_notes().collect();
        assert_eq!(shown.len(), 2, "la note rattachée n'est pas affichée à part");
        assert_eq!(FieldNotes::from_display_id(shown[1].id), Some(b));
        assert_eq!(FieldNotes::from_display_id(NoteId(3)), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
