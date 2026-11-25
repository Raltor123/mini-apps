//! Dessin de l'interface avec cairo et pango.

use std::f64::consts::{FRAC_PI_2, PI};

use cairo::{Context, Operator};
use pango::FontDescription;

use crate::config::{Color, Config};
use crate::desktop::Item;
use crate::i18n;
use crate::ui::Ui;

type Result<T = ()> = std::result::Result<T, cairo::Error>;

/// Préfixe des entrées épinglées, en plus de leur couleur dédiée.
const PIN_MARK: &str = "★ ";

fn set_color(cr: &Context, c: &Color) {
    cr.set_source_rgba(c.r, c.g, c.b, c.a);
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// Mise en page de texte réutilisable pour une frame.
struct Text<'a> {
    cr: &'a Context,
    font: FontDescription,
}

impl<'a> Text<'a> {
    fn new(cr: &'a Context, cfg: &Config) -> Self {
        Text { cr, font: FontDescription::from_string(&cfg.font) }
    }

    fn layout(&self, text: &str) -> pango::Layout {
        let layout = pangocairo::functions::create_layout(self.cr);
        layout.set_font_description(Some(&self.font));
        layout.set_text(text);
        layout
    }

    /// Hauteur d'une ligne : hauteur de la police plus la marge intérieure.
    fn row_height(&self, padding: u32) -> f64 {
        let layout = self.layout("");
        let metrics = layout.context().metrics(Some(&self.font), None);
        let font_h = (metrics.ascent() + metrics.descent()) / pango::SCALE;
        f64::from((font_h + padding as i32).max(1))
    }

    /// Dessine `layout` à `x`, centré verticalement dans la ligne `y..y+h`.
    fn show(&self, layout: &pango::Layout, x: f64, y: f64, row_h: f64) {
        let (_, th) = layout.pixel_size();
        self.cr.move_to(x, y + (row_h - f64::from(th)) / 2.0);
        pangocairo::functions::show_layout(self.cr, layout);
    }
}

/// Hauteur logique de la fenêtre : la ligne de saisie, plus `lines` lignes
/// de résultats en mode vertical.
pub fn window_height(cfg: &Config) -> Result<u32> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1)?;
    let cr = Context::new(&surface)?;
    let row_h = Text::new(&cr, cfg).row_height(cfg.padding);
    Ok(row_h as u32 * (1 + cfg.lines))
}

/// Dessine toute l'interface dans `cr`, pour une taille logique
/// `width` × `height`.
pub fn draw(cr: &Context, cfg: &Config, items: &[Item], ui: &Ui, width: f64, height: f64) -> Result {
    let colors = &cfg.colors;

    let outline = |cr: &Context| {
        if cfg.corner_radius > 0 {
            rounded_rect(cr, 0.0, 0.0, width, height, f64::from(cfg.corner_radius));
        } else {
            cr.rectangle(0.0, 0.0, width, height);
        }
    };

    // Fond : on remplace les pixels (Operator::Source) pour que les coins
    // arrondis restent transparents.
    cr.save()?;
    cr.set_operator(Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    cr.paint()?;
    outline(cr);
    set_color(cr, &colors.background);
    cr.fill()?;
    cr.restore()?;

    // Le contenu (pavé du prompt, sélection) ne déborde pas des coins.
    cr.save()?;
    outline(cr);
    cr.clip();
    let text = Text::new(cr, cfg);
    let row_h = text.row_height(cfg.padding);
    let lang_w = draw_language(&text, cfg, width, row_h)?;
    let prompt_w = draw_input(&text, cfg, ui, width - lang_w, row_h)?;
    if cfg.lines > 0 {
        draw_vertical(&text, cfg, items, ui, width, row_h)?;
    } else {
        draw_horizontal(&text, cfg, items, ui, width - lang_w, row_h, prompt_w)?;
    }
    cr.restore()?;

    if cfg.border_width > 0 {
        let bw = f64::from(cfg.border_width);
        let (x, w, h) = (bw / 2.0, width - bw, height - bw);
        if cfg.corner_radius > 0 {
            rounded_rect(cr, x, x, w, h, f64::from(cfg.corner_radius));
        } else {
            cr.rectangle(x, x, w, h);
        }
        set_color(cr, &colors.border);
        cr.set_line_width(bw);
        cr.stroke()?;
    }
    Ok(())
}

/// Pavé « EN » / « FR » au bout de la ligne de saisie (Ctrl+L change de
/// langue) ; renvoie sa largeur. Absent en mode dmenu.
fn draw_language(text: &Text, cfg: &Config, width: f64, row_h: f64) -> Result<f64> {
    if cfg.dmenu {
        return Ok(0.0);
    }
    let cr = text.cr;
    let pad = f64::from(cfg.padding);
    let layout = text.layout(&i18n::current().code().to_uppercase());
    let w = f64::from(layout.pixel_size().0) + pad * 2.0;
    cr.rectangle(width - w, 0.0, w, row_h);
    set_color(cr, &cfg.colors.selection_background);
    cr.fill()?;
    set_color(cr, &cfg.colors.foreground);
    text.show(&layout, width - w + pad, 0.0, row_h);
    Ok(w)
}

/// Prompt et champ de saisie, sur la largeur `width` ; renvoie la largeur
/// du pavé du prompt.
fn draw_input(text: &Text, cfg: &Config, ui: &Ui, width: f64, row_h: f64) -> Result<f64> {
    let cr = text.cr;
    let pad = f64::from(cfg.padding);
    let colors = &cfg.colors;

    let mut prompt_w = 0.0;
    let prompt = cfg.prompt();
    if !prompt.is_empty() {
        let layout = text.layout(prompt);
        prompt_w = f64::from(layout.pixel_size().0) + pad * 2.0;
        cr.rectangle(0.0, 0.0, prompt_w, row_h);
        set_color(cr, &colors.prompt_background);
        cr.fill()?;
        set_color(cr, &colors.prompt_foreground);
        text.show(&layout, pad, 0.0, row_h);
    }

    let shown = if cfg.hidden_input { "*".repeat(ui.query.chars().count()) } else { ui.query.clone() };
    let layout = text.layout(&shown);
    let (tw, th) = layout.pixel_size();
    let cursor_x = if cfg.hidden_input {
        f64::from(tw)
    } else {
        let (strong, _) = layout.cursor_pos(ui.cursor as i32);
        f64::from(strong.x()) / f64::from(pango::SCALE)
    };

    // Fait défiler le texte vers la gauche si le curseur sortirait du champ.
    let text_x = prompt_w + pad;
    let avail = (width - text_x - pad).max(1.0);
    let offset = if f64::from(tw) > avail && cursor_x > avail { avail - cursor_x } else { 0.0 };

    cr.save()?;
    cr.rectangle(prompt_w, 0.0, width - prompt_w, row_h);
    cr.clip();
    set_color(cr, &colors.foreground);
    text.show(&layout, text_x + offset, 0.0, row_h);
    if !cfg.hidden_input {
        let x = (text_x + offset + cursor_x).round() + 0.5;
        let y = (row_h - f64::from(th)) / 2.0;
        cr.set_line_width(1.0);
        cr.move_to(x, y);
        cr.line_to(x, y + f64::from(th));
        cr.stroke()?;
    }
    cr.restore()?;
    Ok(prompt_w)
}

fn label(item: &Item) -> String {
    if item.pinned.is_some() { format!("{PIN_MARK}{}", item.display) } else { item.display.clone() }
}

fn item_color<'a>(cfg: &'a Config, item: &Item, selected: bool) -> &'a Color {
    if selected {
        &cfg.colors.selection_foreground
    } else if item.pinned.is_some() {
        &cfg.colors.pinned
    } else {
        &cfg.colors.foreground
    }
}

fn draw_vertical(text: &Text, cfg: &Config, items: &[Item], ui: &Ui, width: f64, row_h: f64) -> Result {
    let cr = text.cr;
    let visible = ui.matches.iter().enumerate().skip(ui.scroll).take(cfg.lines as usize);
    for (row, (idx, &item_idx)) in visible.enumerate() {
        let y = row_h * (row + 1) as f64;
        let item = &items[item_idx];
        let selected = idx == ui.selected;
        if selected {
            cr.rectangle(0.0, y, width, row_h);
            set_color(cr, &cfg.colors.selection_background);
            cr.fill()?;
        }
        cr.save()?;
        cr.rectangle(0.0, y, width, row_h);
        cr.clip();
        set_color(cr, item_color(cfg, item, selected));
        text.show(&text.layout(&label(item)), f64::from(cfg.padding), y, row_h);
        cr.restore()?;
    }
    Ok(())
}

/// Mode horizontal façon dmenu classique : les résultats s'enchaînent sur
/// la ligne de saisie, à partir d'une position fixe.
fn draw_horizontal(
    text: &Text,
    cfg: &Config,
    items: &[Item],
    ui: &Ui,
    width: f64,
    row_h: f64,
    prompt_w: f64,
) -> Result {
    let cr = text.cr;
    let pad = f64::from(cfg.padding);
    let start_x = prompt_w + pad * 12.0;
    let limit = width - pad;
    let item_w = |layout: &pango::Layout| f64::from(layout.pixel_size().0) + pad * 2.0;

    // Découpe en pages qui tiennent sur la ligne, et affiche celle qui
    // contient la sélection.
    let mut page_start = 0;
    let mut x = start_x;
    for (idx, &item_idx) in ui.matches.iter().enumerate().take(ui.selected + 1) {
        let w = item_w(&text.layout(&label(&items[item_idx])));
        if x + w > limit && idx > page_start {
            page_start = idx;
            x = start_x;
        }
        x += w;
    }

    let mut x = start_x;
    for (idx, &item_idx) in ui.matches.iter().enumerate().skip(page_start) {
        let item = &items[item_idx];
        let layout = text.layout(&label(item));
        let w = item_w(&layout);
        if x + w > limit && idx > page_start {
            break;
        }
        let selected = idx == ui.selected;
        if selected {
            cr.rectangle(x, 0.0, w, row_h);
            set_color(cr, &cfg.colors.selection_background);
            cr.fill()?;
        }
        set_color(cr, item_color(cfg, item, selected));
        text.show(&layout, x + pad, 0.0, row_h);
        x += w;
    }
    Ok(())
}
