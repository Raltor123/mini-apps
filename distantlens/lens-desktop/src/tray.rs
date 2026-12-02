//! Icône du service dans la zone de notification (StatusNotifierItem :
//! waybar, KDE, GNOME avec l'extension AppIndicator…). Clic : ouvrir la
//! fenêtre ; clic droit : état, connecter ou déconnecter, quitter.

use std::path::PathBuf;
use std::sync::Arc;

use ksni::menu::StandardItem;
use ksni::{Icon, MenuItem, ToolTip};
use lens_ui::i18n;
use lens_ui::tr;

use crate::service::{Phase, State};

/// Ce que l'icône demande au service.
#[derive(Clone, Copy, Debug)]
pub enum Action {
    Open,
    Connect,
    Disconnect,
    Quit,
}

pub struct Tray {
    /// État du service (sans les mesures, qui changent sans cesse).
    pub state: State,
    pub lang_file: Option<PathBuf>,
    /// Exécute une action, dans un fil à part : les rappels de l'icône ne
    /// doivent pas bloquer.
    pub act: Arc<dyn Fn(Action) + Send + Sync>,
}

impl Tray {
    fn run(&self, action: Action) {
        let act = self.act.clone();
        std::thread::spawn(move || act(action));
    }

    fn item(&self, label: &str, action: Action) -> MenuItem<Tray> {
        StandardItem {
            label: label.into(),
            activate: Box::new(move |t: &mut Tray| t.run(action)),
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "distantlens".into()
    }

    fn title(&self) -> String {
        "Distantlens".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let on = self.state.phase == Phase::Streaming;
        [22, 32, 48, 64].into_iter().map(|size| icon(size, on)).collect()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: "Distantlens".into(), description: self.state.status_text(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.run(Action::Open);
    }

    /// La langue a pu changer dans la fenêtre.
    fn menu_about_to_show(&mut self) {
        if let Some(lang) = self.lang_file.as_deref().and_then(i18n::load) {
            i18n::set(lang);
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = &self.state;
        let mut items = vec![
            StandardItem { label: s.status_text(), enabled: false, ..Default::default() }.into(),
            MenuItem::Separator,
            self.item(tr!("Open Distantlens", "Ouvrir Distantlens"), Action::Open),
        ];
        match s.phase {
            Phase::Idle if !s.target.is_empty() => {
                let label = lens_ui::trf!("Connect to {}", "Connecter à {}", s.phone);
                items.push(self.item(&label, Action::Connect));
            }
            Phase::Idle => {}
            _ => items.push(self.item(tr!("Disconnect", "Déconnecter"), Action::Disconnect)),
        }
        items.push(MenuItem::Separator);
        items.push(self.item(tr!("Quit (stops the webcam)", "Quitter (coupe la webcam)"), Action::Quit));
        items
    }
}

/// Icône `size`×`size` (ARGB, octets dans l'ordre du réseau) : un objectif
/// sur fond sombre, bleu quand l'image du téléphone arrive, gris sinon.
fn icon(size: i32, on: bool) -> Icon {
    let n = size as f32;
    let (c, r_bg) = (n / 2.0, n / 2.0);
    let ring = if on { [0x3F, 0xA7, 0xD6] } else { [0x8A, 0x94, 0x9E] };
    let bg = [0x1E, 0x2B, 0x38];
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let d = (dx * dx + dy * dy).sqrt();
            // Couverture lissée d'un disque de rayon `r` (anticrénelage).
            let disc = |r: f32| (r - d + 0.5).clamp(0.0, 1.0);
            let alpha = disc(r_bg);
            let ring_cov = (disc(n * 0.36) - disc(n * 0.25)).max(0.0);
            let pupil = disc(n * 0.14);
            let mix = |i: usize| {
                let v = bg[i] as f32 * (1.0 - ring_cov - pupil) + ring[i] as f32 * (ring_cov + pupil);
                v.round().clamp(0.0, 255.0) as u8
            };
            data.extend([(alpha * 255.0).round() as u8, mix(0), mix(1), mix(2)]);
        }
    }
    Icon { width: size, height: size, data }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_the_right_size_and_transparent_corners() {
        let i = icon(32, true);
        assert_eq!(i.data.len(), 32 * 32 * 4);
        assert_eq!(i.data[0], 0); // coin : transparent
        let centre = ((16 * 32 + 16) * 4) as usize;
        assert_eq!(i.data[centre], 255);
        assert_eq!(&i.data[centre + 1..centre + 4], &[0x3F, 0xA7, 0xD6]); // pupille
    }
}
