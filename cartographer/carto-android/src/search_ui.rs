//! Écran « Où suis-je ? » : relever les angles des couloirs (boussole ou
//! saisie), enchaîner les carrefours, voir les endroits du plan qui
//! correspondent (voir `carto_core::search`).

use carto_core::search::{self, Candidate, Mode, Observation};
use carto_core::{NodeId, Plan, geom};
use carto_ui::{tr, trf};
use eframe::egui;

use crate::heading::Heading;

/// Nombre de résultats montrés.
const RESULTS: usize = 5;

pub enum SearchAction {
    None,
    Back,
    /// Montrer cet endroit sur la carte.
    ShowOnMap(NodeId),
    /// Demander un angle au clavier (boîte de saisie Android).
    AskAngle,
}

pub struct SearchState {
    pub mode: Mode,
    /// Les carrefours décrits ; le dernier est celui où l'on est.
    pub observations: Vec<Observation>,
    pub results: Vec<Candidate>,
    dirty: bool,
    /// Saisie d'un angle sans boîte Android (aperçu sur ordinateur).
    manual_angle: f32,
    /// Message (ex. « touchez d'abord le couloir pris »).
    hint: Option<String>,
}

impl Default for SearchState {
    fn default() -> Self {
        SearchState {
            mode: Mode::Absolute,
            observations: vec![Observation::default()],
            results: vec![],
            dirty: false,
            manual_angle: 0.0,
            hint: None,
        }
    }
}

impl SearchState {
    /// Y a-t-il quelque chose de décrit ?
    pub fn is_active(&self) -> bool {
        self.observations.iter().any(|o| !o.bearings.is_empty())
    }

    pub fn clear(&mut self) {
        *self = SearchState { mode: self.mode, ..SearchState::default() };
    }

    pub fn add_bearing(&mut self, deg: f32) {
        if let Some(last) = self.observations.last_mut() {
            last.bearings.push(geom::normalize_deg(deg));
            self.dirty = true;
            self.hint = None;
        }
    }

    /// Recalcule les résultats si la description a changé.
    pub fn update(&mut self, plan: &Plan) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        // Les carrefours en fin de liste encore vides ne comptent pas.
        let n = self.observations.iter().rposition(|o| !o.bearings.is_empty()).map_or(0, |i| i + 1);
        self.results = if n == 0 { vec![] } else { search::search(plan, &self.observations[..n], self.mode, RESULTS) };
    }

    /// Repères à poser sur la carte : le rang de chaque résultat.
    pub fn marks(&self) -> Vec<(NodeId, String)> {
        self.results.iter().enumerate().map(|(i, c)| (c.here(), format!("{}", i + 1))).collect()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plan: &Plan, heading: Option<Heading>, native: bool) -> SearchAction {
        let mut action = SearchAction::None;
        let wide = egui::vec2(ui.available_width(), 44.0);

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Back", "Retour")).clicked() {
                action = SearchAction::Back;
            }
            ui.heading(tr!("Where am I?", "Où suis-je ?"));
        });
        ui.add_space(8.0);

        // Mode : caps magnétiques ou seulement les angles entre couloirs.
        ui.horizontal(|ui| {
            for (mode, label) in [
                (Mode::Absolute, tr!("Compass bearings", "Caps boussole")),
                (Mode::Relative, tr!("Relative angles", "Angles relatifs")),
            ] {
                if ui.add(egui::Button::selectable(self.mode == mode, label).min_size(egui::vec2(0.0, 36.0))).clicked()
                    && self.mode != mode
                {
                    self.mode = mode;
                    self.dirty = true;
                }
            }
        });
        ui.weak(match self.mode {
            Mode::Absolute => tr!(
                "The bearings are compared as they are: the compass must be reliable here.",
                "Les caps sont comparés tels quels : la boussole doit être fiable ici."
            ),
            Mode::Relative => tr!(
                "Only the angles between corridors count (disturbed or absent compass).",
                "Seuls comptent les angles entre les couloirs (boussole perturbée ou absente)."
            ),
        });
        ui.add_space(8.0);

        // Les carrefours décrits.
        let count = self.observations.len();
        let mut remove: Option<(usize, usize)> = None;
        for (i, obs) in self.observations.iter_mut().enumerate() {
            let last = i + 1 == count;
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = if count == 1 {
                    tr!("Corridors here", "Couloirs ici").to_owned()
                } else if last {
                    trf!("Crossing {} (here)", "Carrefour {} (ici)", i + 1)
                } else {
                    trf!("Crossing {}", "Carrefour {}", i + 1)
                };
                ui.label(egui::RichText::new(title).strong());
                if obs.bearings.is_empty() {
                    ui.weak(tr!("No corridor yet.", "Aucun couloir pour l'instant."));
                }
                ui.horizontal_wrapped(|ui| {
                    for (j, b) in obs.bearings.iter().enumerate() {
                        let taken = obs.taken == Some(j);
                        let label =
                            if taken { trf!("{:.0}° (taken)", "{:.0}° (pris)", b) } else { format!("{b:.0}°") };
                        let chip = ui.add(egui::Button::selectable(taken, label).min_size(egui::vec2(64.0, 40.0)));
                        if chip.clicked() {
                            obs.taken = if taken { None } else { Some(j) };
                            self.dirty = true;
                        }
                        if ui.add(egui::Button::new("×").min_size(egui::vec2(32.0, 40.0))).clicked() {
                            remove = Some((i, j));
                        }
                    }
                });
                if !last && obs.taken.is_none() {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        tr!("Tap the corridor you took.", "Touchez le couloir que vous avez pris."),
                    );
                }
            });
        }
        if let Some((i, j)) = remove {
            let obs = &mut self.observations[i];
            obs.bearings.remove(j);
            obs.taken = match obs.taken {
                Some(t) if t == j => None,
                Some(t) if t > j => Some(t - 1),
                t => t,
            };
            self.dirty = true;
        }

        // Ajouter un couloir au carrefour courant.
        ui.add_space(6.0);
        match heading {
            Some(h) => {
                let label = trf!("Aim along a corridor: add {:.0}°", "Visez un couloir : ajouter {:.0}°", h.deg);
                if ui.add(egui::Button::new(egui::RichText::new(label).strong()).min_size(wide)).clicked() {
                    self.add_bearing(h.deg);
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
            None => {
                ui.weak(tr!("No compass: enter the angles.", "Pas de boussole : saisissez les angles."));
            }
        }
        if native {
            if ui.add(egui::Button::new(tr!("Enter an angle…", "Saisir un angle…")).min_size(wide)).clicked() {
                action = SearchAction::AskAngle;
            }
        } else {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.manual_angle).range(0.0..=359.0).suffix("°"));
                if ui.button(tr!("Add", "Ajouter")).clicked() {
                    self.add_bearing(self.manual_angle);
                }
            });
        }
        let last = self.observations.last().cloned().unwrap_or_default();
        if !last.bearings.is_empty()
            && ui.add(egui::Button::new(tr!("Next crossing", "Carrefour suivant")).min_size(wide)).clicked()
        {
            if last.taken.is_some() {
                self.observations.push(Observation::default());
                self.hint = Some(
                    tr!("At the next crossing, add its corridors.", "Au carrefour suivant, ajoutez ses couloirs.")
                        .to_owned(),
                );
            } else {
                self.hint = Some(
                    tr!("First tap the corridor you are taking.", "Touchez d'abord le couloir que vous prenez.")
                        .to_owned(),
                );
            }
        }
        if let Some(h) = &self.hint {
            ui.colored_label(ui.visuals().warn_fg_color, h);
        }

        // Résultats.
        self.update(plan);
        ui.add_space(10.0);
        ui.label(egui::RichText::new(tr!("Possible places", "Endroits possibles")).strong());
        if !self.is_active() {
            ui.weak(tr!(
                "Add the direction of each corridor you see around you.",
                "Ajoutez la direction de chaque couloir que vous voyez autour de vous."
            ));
        } else if self.results.is_empty() {
            ui.weak(tr!(
                "No place of the plan matches. Check the angles or the corridor taken.",
                "Aucun endroit du plan ne correspond. Vérifiez les angles ou le couloir pris."
            ));
        }
        for (i, c) in self.results.iter().enumerate() {
            let node = plan.node(c.here());
            let name =
                node.map(|n| n.name.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("#{}", c.here().0));
            let label = trf!(
                "{}. {name} — off by {:.0}° on average",
                "{}. {name} — écart moyen {:.0}°",
                i + 1,
                c.mean_error_deg
            );
            if ui.add(egui::Button::new(label).min_size(egui::vec2(ui.available_width(), 40.0))).clicked() {
                action = SearchAction::ShowOnMap(c.here());
            }
        }
        ui.add_space(10.0);
        if self.is_active() && ui.button(tr!("Start over", "Tout effacer")).clicked() {
            self.clear();
        }
        action
    }
}
