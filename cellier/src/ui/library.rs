//! La grille des jeux et le panneau du jeu choisi.

use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Ui, vec2};

use super::{Action, App, Tool, widgets};
use crate::game::{Game, Media, Platform};
use crate::i18n::{tr, trf};
use crate::paths;
use crate::util::{format_date, format_playtime};

/// Taille d'une bannière dans la grille (celles de lutris.net font 184×69).
const BANNER: egui::Vec2 = vec2(276.0, 103.5);

pub fn media_uri(game: &Game, kind: Media) -> Option<String> {
    game.has_media(kind).then(|| format!("file://{}", game.media_path(kind).display()))
}

/// Icône du jeu à la taille `side`, s'il en a une.
fn icon(ui: &mut Ui, game: &Game, side: f32) {
    if let Some(uri) = media_uri(game, Media::Icon) {
        ui.add(egui::Image::new(uri).fit_to_exact_size(vec2(side, side)));
    }
}

/// Bannière du jeu, ou une vignette avec son icône ou ses initiales.
fn banner(ui: &mut Ui, game: &Game, size: egui::Vec2) -> egui::Response {
    if let Some(uri) = media_uri(game, Media::Banner) {
        return ui.add(
            egui::Image::new(uri).fit_to_exact_size(size).corner_radius(CornerRadius::same(4)).sense(Sense::click()),
        );
    }
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hue = game.name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) % 360;
    let color = egui::ecolor::Hsva::new(hue as f32 / 360.0, 0.45, 0.35, 1.0);
    ui.painter().rect_filled(rect, 4.0, Color32::from(color));
    if let Some(uri) = media_uri(game, Media::Icon) {
        let side = size.y * 0.7;
        let icon_rect = egui::Rect::from_center_size(rect.center(), vec2(side, side));
        egui::Image::new(uri).paint_at(ui, icon_rect);
        return response;
    }
    let initials: String =
        game.name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(3).collect();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initials,
        egui::FontId::proportional(size.y * 0.4),
        Color32::from_white_alpha(200),
    );
    response
}

impl App {
    pub(super) fn library(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        self.installs_strip(ui, actions);
        let filter = self.filter.trim().to_lowercase();
        let shown: Vec<&Game> =
            self.games.iter().filter(|g| filter.is_empty() || g.name.to_lowercase().contains(&filter)).collect();
        if self.games.is_empty() && self.sessions.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading(tr!("Your library is empty", "Votre bibliothèque est vide"));
                ui.add_space(8.0);
                ui.label(tr!(
                    "Install a game, add one already installed, or import your Lutris games with “+ Add a game”.",
                    "Installez un jeu, ajoutez-en un déjà installé ou importez vos jeux Lutris avec « + Ajouter un jeu »."
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr!("Install from lutris.net…", "Installer depuis lutris.net…")).clicked() {
                        actions.push(Action::InstallSearch);
                    }
                    if ui.button(tr!("Install from a setup .exe…", "Installer depuis un .exe d'installation…")).clicked() {
                        actions.push(Action::InstallSetup);
                    }
                    if ui.button(tr!("Import games from Lutris…", "Importer les jeux de Lutris…")).clicked() {
                        actions.push(Action::ImportLutris);
                    }
                });
            });
            return;
        }
        let spacing = 14.0;
        let cell = vec2(BANNER.x, BANNER.y + 30.0);
        let columns = (((ui.available_width() + spacing) / (cell.x + spacing)).floor() as usize).max(1);
        let moved = self.keyboard(ui, &shown, columns, actions);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(6.0);
            for row in shown.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing;
                    for g in row {
                        let scroll = moved.as_deref() == Some(&g.id);
                        self.card(ui, g, cell, scroll, actions);
                    }
                });
                ui.add_space(spacing);
            }
            if shown.is_empty() {
                ui.weak(tr!("No game matches the filter.", "Aucun jeu ne correspond au filtre."));
            }
        });
    }

    /// Installations en cours ou en attente, au-dessus de la grille.
    fn installs_strip(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.sessions.is_empty() {
            return;
        }
        ui.label(RichText::new(tr!("Installs", "Installations")).strong());
        for s in &self.sessions {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if s.busy() {
                        ui.spinner();
                    }
                    ui.strong(&s.inst.game.name);
                    ui.weak(s.inst.status());
                    if let Some((Some(f), _)) = &s.progress {
                        ui.add(egui::ProgressBar::new(*f).desired_width(160.0).show_percentage());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr!("Open", "Ouvrir")).clicked() {
                            actions.push(Action::OpenInstall(s.inst.id.clone()));
                        }
                    });
                });
            });
        }
        ui.add_space(8.0);
    }

    /// Clavier dans la grille : les flèches choisissent le jeu voisin (haut et bas changent de ligne),
    /// Entrée ou Espace lance le jeu choisi.
    /// Sans effet quand on écrit dans un champ ou qu'un menu ou une boîte de dialogue est ouvert.
    /// Rend le jeu choisi par les flèches, pour faire défiler la grille jusqu'à lui.
    fn keyboard(&self, ui: &Ui, shown: &[&Game], columns: usize, actions: &mut Vec<Action>) -> Option<String> {
        let ctx = ui.ctx();
        if shown.is_empty()
            || ctx.memory(|m| m.focused().is_some() || m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ctx)
        {
            return None;
        }
        // Seulement un jeu visible dans la grille, et pas déjà lancé.
        if let Some(g) = shown.iter().find(|g| self.selected.as_deref() == Some(&g.id))
            && !self.running.is_running(&g.id)
            && ctx.input_mut(|i| {
                use egui::{Key, Modifiers};
                // Les deux touches sont consommées, pour ne pas lancer deux fois.
                i.consume_key(Modifiers::NONE, Key::Enter) | i.consume_key(Modifiers::NONE, Key::Space)
            })
        {
            actions.push(Action::Play(g.id.clone()));
        }
        let step = ctx.input_mut(|i| {
            use egui::{Key, Modifiers};
            let steps = [
                (Key::ArrowLeft, -1),
                (Key::ArrowRight, 1),
                (Key::ArrowUp, -(columns as isize)),
                (Key::ArrowDown, columns as isize),
            ];
            steps.into_iter().find(|&(key, _)| i.consume_key(Modifiers::NONE, key)).map(|(_, step)| step)
        })?;
        let target = match shown.iter().position(|g| self.selected.as_deref() == Some(&g.id)) {
            Some(i) => {
                let last = shown.len() - 1;
                match i.checked_add_signed(step) {
                    Some(t) if t <= last => t,
                    // Vers une dernière ligne incomplète : son dernier jeu. Sinon, au bord, on reste.
                    _ if step > 0 && i / columns < last / columns => last,
                    _ => i,
                }
            }
            // Le jeu choisi est masqué par le filtre : on part du premier.
            None => 0,
        };
        let id = shown[target].id.clone();
        actions.push(Action::Select(id.clone()));
        Some(id)
    }

    fn card(&self, ui: &mut Ui, g: &Game, cell: egui::Vec2, scroll: bool, actions: &mut Vec<Action>) {
        let selected = self.selected.as_deref() == Some(&g.id);
        let running = self.running.is_running(&g.id);
        ui.allocate_ui(cell, |ui| {
            ui.vertical(|ui| {
                let response = banner(ui, g, BANNER);
                if scroll {
                    response.scroll_to_me(None);
                }
                if selected || running {
                    let color =
                        if running { Color32::from_rgb(90, 200, 120) } else { ui.visuals().selection.stroke.color };
                    ui.painter().rect_stroke(
                        response.rect.expand(2.0),
                        5.0,
                        egui::Stroke::new(2.0, color),
                        egui::StrokeKind::Outside,
                    );
                }
                let name = if running { format!("▶ {}", g.name) } else { g.name.clone() };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    icon(ui, g, 20.0);
                    ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                });
                if response.double_clicked() {
                    actions.push(if running { Action::Select(g.id.clone()) } else { Action::Play(g.id.clone()) });
                } else if response.clicked() {
                    actions.push(Action::Select(g.id.clone()));
                }
                response.on_hover_text(&g.name).context_menu(|ui| self.game_menu(ui, g, actions));
            });
        });
    }

    /// Menu du jeu (clic droit sur la bannière, bouton « … » du panneau).
    fn game_menu(&self, ui: &mut Ui, g: &Game, actions: &mut Vec<Action>) {
        let id = || g.id.clone();
        if self.running.is_running(&g.id) {
            if ui.button(tr!("■ Stop", "■ Arrêter")).clicked() {
                actions.push(Action::Stop(id()));
                ui.close();
            }
        } else if ui.button(tr!("▶ Play", "▶ Jouer")).clicked() {
            actions.push(Action::Play(id()));
            ui.close();
        }
        if ui.button(tr!("Configure…", "Configurer…")).clicked() {
            actions.push(Action::Configure(id()));
            ui.close();
        }
        if ui.button(tr!("Browse files", "Parcourir les fichiers")).clicked() {
            actions.push(Action::Open(g.browse_dir()));
            ui.close();
        }
        if ui.button(tr!("Show the log", "Voir le journal")).clicked() {
            actions.push(Action::ShowLog(id()));
            ui.close();
        }
        if ui.button(tr!("Images (banner, cover, icon)…", "Images (bannière, jaquette, icône)…")).clicked() {
            actions.push(Action::Images(id()));
            ui.close();
        }
        if g.platform == Platform::Windows {
            ui.menu_button("Wine", |ui| self.wine_menu(ui, g, actions));
        }
        ui.separator();
        if ui.button(tr!("Remove…", "Supprimer…")).clicked() {
            actions.push(Action::AskForget(id()));
            ui.close();
        }
    }

    fn wine_menu(&self, ui: &mut Ui, g: &Game, actions: &mut Vec<Action>) {
        for tool in Tool::MENU {
            if ui.button(tool.label()).clicked() {
                actions.push(Action::Tool(g.id.clone(), tool));
                ui.close();
            }
        }
        if ui.button(tr!("Run an .exe in this prefix…", "Lancer un .exe dans ce préfixe…")).clicked() {
            actions.push(Action::RunExe(g.id.clone()));
            ui.close();
        }
        if ui.button(tr!("Open the prefix folder", "Ouvrir le dossier du préfixe")).clicked() {
            actions.push(Action::Open(g.prefix.clone()));
            ui.close();
        }
        ui.separator();
        if ui.button(Tool::Kill.label()).clicked() {
            actions.push(Action::Tool(g.id.clone(), Tool::Kill));
            ui.close();
        }
    }

    pub(super) fn details(&self, ui: &mut Ui, g: &Game, actions: &mut Vec<Action>) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(8.0);
            let w = ui.available_width();
            if let Some(uri) = media_uri(g, Media::Cover) {
                let h = (w * 4.0 / 3.0).min(380.0);
                ui.vertical_centered(|ui| {
                    ui.add(
                        egui::Image::new(uri).fit_to_exact_size(vec2(h * 0.75, h)).corner_radius(CornerRadius::same(4)),
                    );
                });
            } else {
                banner(ui, g, vec2(w, w * 69.0 / 184.0));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                icon(ui, g, 32.0);
                ui.add(egui::Label::new(RichText::new(&g.name).heading()).wrap());
            });
            let mut sub = Vec::new();
            if let Some(y) = g.year {
                sub.push(y.to_string());
            }
            sub.push(match g.platform {
                Platform::Windows => "Windows".to_string(),
                Platform::Linux => "Linux".to_string(),
            });
            if !g.service.is_empty() {
                sub.push(g.service.to_uppercase());
            }
            ui.weak(sub.join(" · "));
            ui.add_space(8.0);

            let running = self.running.is_running(&g.id);
            ui.horizontal(|ui| {
                let size = vec2(140.0, 34.0);
                if running {
                    let b = egui::Button::new(RichText::new(tr!("■ Stop", "■ Arrêter")).size(18.0)).min_size(size);
                    if ui.add(b).clicked() {
                        actions.push(Action::Stop(g.id.clone()));
                    }
                } else {
                    let b = egui::Button::new(RichText::new(tr!("▶ Play", "▶ Jouer")).size(18.0).color(Color32::WHITE))
                        .fill(Color32::from_rgb(40, 130, 70))
                        .min_size(size);
                    if ui.add(b).clicked() {
                        actions.push(Action::Play(g.id.clone()));
                    }
                }
                ui.menu_button(RichText::new("…").size(18.0), |ui| self.game_menu(ui, g, actions));
            });
            ui.add_space(8.0);

            let mut playtime = g.playtime_secs;
            if let Some((_, _, started)) = self.running.games.get(&g.id) {
                playtime += started.elapsed().as_secs_f64();
            }
            egui::Grid::new("details_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.weak(tr!("Played", "Temps de jeu"));
                ui.label(format_playtime(playtime));
                ui.end_row();
                if g.last_played > 0 {
                    ui.weak(tr!("Last played", "Dernière partie"));
                    ui.label(format_date(g.last_played));
                    ui.end_row();
                }
                if g.platform == Platform::Windows {
                    ui.weak("Proton / Wine");
                    let label = match crate::launch::runner_for(&g.runner, &self.settings, &self.runners) {
                        Ok(r) if g.runner.is_empty() => trf!("{} (default)", "{} (par défaut)", r.name),
                        Ok(r) => r.name.clone(),
                        Err(e) => e,
                    };
                    ui.label(label);
                    ui.end_row();
                    ui.weak(tr!("Prefix", "Préfixe"));
                    ui.add(egui::Label::new(paths::display(&g.prefix)).wrap());
                    ui.end_row();
                }
                ui.weak(tr!("Executable", "Exécutable"));
                let exe = g.exe_path();
                let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let label = ui.label(name).on_hover_text(exe.display().to_string());
                if !exe.exists() {
                    label.on_hover_text(tr!("Not found", "Introuvable"));
                    ui.end_row();
                    ui.label("");
                    ui.label(
                        RichText::new(tr!("⚠ Executable not found", "⚠ Exécutable introuvable"))
                            .color(widgets::warn_color()),
                    );
                }
                ui.end_row();
            });
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr!("Configure…", "Configurer…")).clicked() {
                    actions.push(Action::Configure(g.id.clone()));
                }
                if g.platform == Platform::Windows {
                    ui.menu_button("Wine ▾", |ui| self.wine_menu(ui, g, actions));
                }
                if ui.button(tr!("Files", "Fichiers")).clicked() {
                    actions.push(Action::Open(g.browse_dir()));
                }
            });
        });
    }
}
