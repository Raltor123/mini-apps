//! Registre des modèles, emplacement des fichiers.
//!
//! Les poids ne sont pas livrés avec Grain (licences propres, 70 Mo et plus) : ils sont
//! préparés une fois par `grain models install <id>` (voir `tools/models/export_onnx.py`) et
//! rangés dans `$GRAIN_MODELS`, sinon `$XDG_DATA_HOME/grain/models`, sinon
//! `~/.local/share/grain/models`. N'importe quel fichier ONNX d'entrée `[1, 3, H, W]` en 0..1
//! et de sortie de même forme convient aussi (`grain denoise --model fichier.onnx`).

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug)]
pub struct ModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Nom du fichier ONNX dans le dossier des modèles.
    pub file: &'static str,
    /// Côté de la tuile pour laquelle le graphe a été exporté.
    pub tile: usize,
    pub notes: &'static str,
}

pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "scunet-real",
        label: "SCUNet — photos réelles (fidèle)",
        file: "scunet_color_real_psnr_t512.onnx",
        tile: 512,
        notes: "Swin-Conv-UNet entraîné sur des dégradations réelles (bruit, JPEG, flou). \
                Version « PSNR » : lisse proprement, peu d'invention.",
    },
    ModelSpec {
        id: "scunet-real-gan",
        label: "SCUNet — photos réelles (texture)",
        file: "scunet_color_real_gan_t512.onnx",
        tile: 512,
        notes: "Même réseau, entraîné avec un critère adverse : texture plus vive, mais peut \
                inventer des détails.",
    },
];

pub fn spec(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.id == id)
}

/// Dossier des modèles (il n'est pas créé ici).
pub fn models_dir() -> PathBuf {
    models_dir_from(
        std::env::var_os("GRAIN_MODELS").map(PathBuf::from),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn models_dir_from(grain: Option<PathBuf>, xdg: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    if let Some(d) = grain.filter(|d| !d.as_os_str().is_empty()) {
        return d;
    }
    if let Some(d) = xdg.filter(|d| d.is_absolute()) {
        return d.join("grain").join("models");
    }
    home.unwrap_or_else(|| PathBuf::from("."))
        .join(".local/share/grain/models")
}

/// Chemin du fichier d'un modèle connu, s'il est installé.
pub fn installed_path(spec: &ModelSpec) -> Option<PathBuf> {
    let p = models_dir().join(spec.file);
    p.is_file().then_some(p)
}

/// Ce que l'on trouve dans le dossier : (modèle connu, chemin si installé).
pub fn status() -> Vec<(&'static ModelSpec, Option<PathBuf>)> {
    MODELS.iter().map(|m| (m, installed_path(m))).collect()
}

/// Modèle désigné par un identifiant connu ou par un chemin de fichier `.onnx`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelRef {
    Known(&'static str),
    File(PathBuf),
}

impl ModelRef {
    /// « scunet-real » → modèle connu ; tout ce qui ressemble à un chemin → fichier.
    pub fn parse(s: &str) -> Self {
        match spec(s) {
            Some(m) => ModelRef::Known(m.id),
            None => ModelRef::File(Path::new(s).to_path_buf()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_directory_follows_the_documented_order() {
        let h = Some(PathBuf::from("/home/u"));
        assert_eq!(
            models_dir_from(Some("/m".into()), Some("/x".into()), h.clone()),
            PathBuf::from("/m")
        );
        assert_eq!(
            models_dir_from(None, Some("/x".into()), h.clone()),
            PathBuf::from("/x/grain/models")
        );
        // XDG_DATA_HOME relatif : ignoré, comme le veut la spécification.
        assert_eq!(
            models_dir_from(None, Some("x".into()), h.clone()),
            PathBuf::from("/home/u/.local/share/grain/models")
        );
        assert_eq!(
            models_dir_from(Some("".into()), None, h),
            PathBuf::from("/home/u/.local/share/grain/models")
        );
    }

    #[test]
    fn identifiers_and_paths_are_told_apart() {
        assert_eq!(ModelRef::parse("scunet-real"), ModelRef::Known("scunet-real"));
        assert_eq!(
            ModelRef::parse("/tmp/mon_modele.onnx"),
            ModelRef::File("/tmp/mon_modele.onnx".into())
        );
        assert!(MODELS.iter().all(|m| m.tile % 64 == 0 && m.file.ends_with(".onnx")));
    }
}
