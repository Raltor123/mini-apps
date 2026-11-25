//! Configuration : valeurs par défaut, fichier `clé = valeur`, puis ligne
//! de commande (qui a toujours le dernier mot).

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::pins::PinList;

pub const NAME: &str = env!("CARGO_PKG_NAME");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Couleur RGBA, composantes dans [0, 1].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Color {
    /// `RRGGBB` ou `RRGGBBAA`, `#` initial optionnel.
    pub fn parse(s: &str) -> Option<Color> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(|v| f64::from(v) / 255.0);
        Some(Color { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: if hex.len() == 8 { byte(6)? } else { 1.0 } })
    }

    fn hex(s: &str) -> Color {
        Color::parse(s).expect("couleur par défaut invalide")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub background: Color,
    pub foreground: Color,
    pub prompt_background: Color,
    pub prompt_foreground: Color,
    pub selection_background: Color,
    pub selection_foreground: Color,
    pub border: Color,
    pub pinned: Color,
}

impl Default for Colors {
    /// Palette sombre inspirée de Catppuccin Mocha.
    fn default() -> Self {
        Colors {
            background: Color::hex("1e1e2ef2"),
            foreground: Color::hex("cdd6f4"),
            prompt_background: Color::hex("89b4fa"),
            prompt_foreground: Color::hex("1e1e2e"),
            selection_background: Color::hex("45475a"),
            selection_foreground: Color::hex("f9e2af"),
            border: Color::hex("89b4fa"),
            pinned: Color::hex("fab387"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Description de police Pango, ex. « Sans 13 ».
    pub font: String,
    pub prompt: String,

    /// Résultats visibles ; 0 = mode horizontal façon dmenu.
    pub lines: u32,
    pub bottom: bool,
    /// Nom de la sortie (écran) ; `None` = choix du compositeur.
    pub output: Option<String>,
    /// 0 = pleine largeur, sinon largeur fixe centrée.
    pub width: u32,
    pub margin: u32,
    pub padding: u32,
    pub border_width: u32,
    pub corner_radius: u32,
    /// Échelle HiDPI ; `None` = celle annoncée par le compositeur.
    pub scale: Option<u32>,

    pub case_sensitive: bool,
    pub hidden_input: bool,
    pub dmenu: bool,
    /// Terminal pour `Terminal=true`, doit accepter `-e sh -c '...'`.
    pub terminal: String,

    pub colors: Colors,
    /// Épingles effectives : celles du fichier, puis celles de `--pin`.
    pub pins: PinList,
    /// Listes passées à `--pin`, pour recalculer `pins` après un Alt+P.
    pub cli_pins: Vec<String>,
    /// Fichier de config utilisé (même s'il n'existe pas encore) : c'est
    /// lui qu'Alt+P modifie.
    pub config_path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            font: "Sans 13".into(),
            prompt: "Lancer :".into(),
            lines: 8,
            bottom: false,
            output: None,
            width: 0,
            margin: 0,
            padding: 12,
            border_width: 0,
            corner_radius: 0,
            scale: None,
            case_sensitive: false,
            hidden_input: false,
            dmenu: false,
            terminal: env::var("TERMINAL").ok().filter(|t| !t.is_empty()).unwrap_or_else(|| "foot".into()),
            colors: Colors::default(),
            pins: PinList::default(),
            cli_pins: Vec::new(),
            config_path: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Fichier de config
// ---------------------------------------------------------------------------

/// `$XDG_CONFIG_HOME/pinmenu/config` (défaut `~/.config/pinmenu/config`).
pub fn default_config_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join(NAME).join("config"))
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn parse_num(v: &str) -> Option<u32> {
    v.parse().ok()
}

impl Config {
    /// Applique une option `clé = valeur`. Sert au fichier de config ; les
    /// noms correspondent à ceux de `examples/config`.
    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let invalid = || format!("valeur invalide pour « {key} » : {value}");
        let num = || parse_num(value).ok_or_else(invalid);
        let boolean = || parse_bool(value).ok_or_else(invalid);
        let color = || Color::parse(value).ok_or_else(invalid);
        let c = &mut self.colors;
        match key {
            "font" => self.font = value.into(),
            "prompt" => self.prompt = value.into(),
            "lines" => self.lines = num()?,
            "bottom" => self.bottom = boolean()?,
            "output" => self.output = (!value.is_empty()).then(|| value.into()),
            "width" => self.width = num()?,
            "margin" => self.margin = num()?,
            "padding" => self.padding = num()?,
            "border_width" => self.border_width = num()?,
            "corner_radius" => self.corner_radius = num()?,
            "scale" => self.scale = Some(num()?).filter(|s| *s > 0),
            "case_sensitive" => self.case_sensitive = boolean()?,
            "hidden_input" => self.hidden_input = boolean()?,
            "terminal" => self.terminal = value.into(),
            "background" => c.background = color()?,
            "foreground" => c.foreground = color()?,
            "prompt_background" => c.prompt_background = color()?,
            "prompt_foreground" => c.prompt_foreground = color()?,
            "selection_background" => c.selection_background = color()?,
            "selection_foreground" => c.selection_foreground = color()?,
            "border" => c.border = color()?,
            "pinned_foreground" => c.pinned = color()?,
            "pinned" => self.pins.add_list(value),
            _ => return Err(format!("option inconnue « {key} » ignorée")),
        }
        Ok(())
    }

    /// Applique le contenu d'un fichier de config. Les lignes invalides
    /// sont signalées et ignorées ; renvoie les avertissements.
    pub fn apply_file_content(&mut self, content: &str) -> Vec<String> {
        let mut warnings = Vec::new();
        for (n, line) in content.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let lineno = n + 1;
            match line.split_once('=') {
                None => warnings.push(format!("ligne {lineno} ignorée (pas de « = »)")),
                Some((k, v)) => {
                    if let Err(e) = self.set(k.trim(), v.trim()) {
                        warnings.push(format!("ligne {lineno} : {e}"));
                    }
                }
            }
        }
        warnings
    }

    /// Charge `path`, ou le chemin par défaut. Un fichier absent n'est une
    /// erreur que s'il a été demandé explicitement.
    pub fn load_file(&mut self, path: Option<&Path>) -> Result<(), String> {
        let explicit = path.is_some();
        let Some(path) = path.map(Path::to_path_buf).or_else(default_config_path) else {
            return Ok(());
        };
        self.config_path = Some(path.clone());
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{} : {e}", path.display())),
        };
        for w in self.apply_file_content(&content) {
            eprintln!("{NAME}: {}: {w}", path.display());
        }
        Ok(())
    }

    /// Recalcule les épingles après une modification du fichier : `names`
    /// (celles du fichier), puis celles de `--pin`.
    pub fn set_file_pins(&mut self, names: &[String]) {
        let mut pins = PinList::default();
        names.iter().for_each(|n| pins.add(n));
        self.cli_pins.iter().for_each(|l| pins.add_list(l));
        self.pins = pins;
    }
}

// ---------------------------------------------------------------------------
// Ligne de commande
// ---------------------------------------------------------------------------

/// Ce que `main` doit faire après l'analyse des arguments.
#[derive(Debug, PartialEq, Eq)]
pub enum CliAction {
    Run,
    Help,
    Version,
}

/// Cherche `--config CHEMIN` avant l'analyse complète : le fichier doit
/// être chargé d'abord pour que les autres options puissent le surcharger.
pub fn find_config_arg(args: &[OsString]) -> Option<PathBuf> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            break;
        }
        if a == "--config" {
            return it.next().map(PathBuf::from);
        }
        if let Some(p) = a.to_str().and_then(|s| s.strip_prefix("--config=")) {
            return Some(PathBuf::from(p));
        }
    }
    None
}

/// Message d'erreur en français pour les erreurs de lexopt.
fn cli_error(e: lexopt::Error) -> String {
    use lexopt::Error::*;
    match e {
        MissingValue { option: Some(o) } => format!("l'option « {o} » attend une valeur"),
        MissingValue { option: None } => "valeur manquante".into(),
        UnexpectedOption(o) => format!("option inconnue « {o} »"),
        UnexpectedArgument(a) => format!("argument inattendu « {} »", a.to_string_lossy()),
        UnexpectedValue { option, .. } => format!("l'option « {option} » ne prend pas de valeur"),
        NonUnicodeValue(v) => format!("argument non UTF-8 : {}", v.to_string_lossy()),
        other => other.to_string(),
    }
}

fn str_value(parser: &mut lexopt::Parser) -> Result<String, String> {
    parser
        .value()
        .map_err(cli_error)?
        .into_string()
        .map_err(|v| format!("argument non UTF-8 : {}", v.to_string_lossy()))
}

/// Analyse les arguments (sans le nom du programme) par-dessus `cfg`.
pub fn parse_args(cfg: &mut Config, args: Vec<OsString>) -> Result<CliAction, String> {
    use lexopt::prelude::*;

    let mut parser = lexopt::Parser::from_args(args);
    while let Some(arg) = parser.next().map_err(cli_error)? {
        let num = |v: String| parse_num(&v).ok_or_else(|| format!("nombre invalide : {v}"));
        let color = |v: String| Color::parse(&v).ok_or_else(|| format!("couleur invalide : {v}"));
        let c = &mut cfg.colors;

        match arg {
            Short('h') | Long("help") => return Ok(CliAction::Help),
            Short('v') | Long("version") => return Ok(CliAction::Version),
            Long("config") => {
                str_value(&mut parser)?; // déjà traité par find_config_arg()
            }
            Long("dmenu") => cfg.dmenu = true,
            Long("pin") => {
                let list = str_value(&mut parser)?;
                cfg.pins.add_list(&list);
                cfg.cli_pins.push(list);
            }
            Short('b') | Long("bottom") => cfg.bottom = true,
            Short('i') | Long("case-insensitive") => cfg.case_sensitive = false,
            Long("case-sensitive") => cfg.case_sensitive = true,
            Short('P') | Long("hidden-input") => cfg.hidden_input = true,
            Short('l') | Long("lines") => cfg.lines = num(str_value(&mut parser)?)?,
            Short('o') | Long("output") => cfg.output = Some(str_value(&mut parser)?),
            Short('p') | Long("prompt") => cfg.prompt = str_value(&mut parser)?,
            Short('f') | Long("font") => cfg.font = str_value(&mut parser)?,
            Long("width") => cfg.width = num(str_value(&mut parser)?)?,
            Long("margin") => cfg.margin = num(str_value(&mut parser)?)?,
            Long("padding") => cfg.padding = num(str_value(&mut parser)?)?,
            Long("border-width") => cfg.border_width = num(str_value(&mut parser)?)?,
            Long("corner-radius") => cfg.corner_radius = num(str_value(&mut parser)?)?,
            Long("scale") => cfg.scale = Some(num(str_value(&mut parser)?)?).filter(|s| *s > 0),
            Long("terminal") => cfg.terminal = str_value(&mut parser)?,
            Short('N') | Long("background") => c.background = color(str_value(&mut parser)?)?,
            Short('n') | Long("foreground") => c.foreground = color(str_value(&mut parser)?)?,
            Short('M') | Long("prompt-background") => c.prompt_background = color(str_value(&mut parser)?)?,
            Short('m') | Long("prompt-foreground") => c.prompt_foreground = color(str_value(&mut parser)?)?,
            Short('S') | Long("selection-background") => c.selection_background = color(str_value(&mut parser)?)?,
            Short('s') | Long("selection-foreground") => c.selection_foreground = color(str_value(&mut parser)?)?,
            Long("border") => c.border = color(str_value(&mut parser)?)?,
            Long("pin-color") => c.pinned = color(str_value(&mut parser)?)?,
            _ => return Err(cli_error(arg.unexpected())),
        }
    }
    Ok(CliAction::Run)
}

pub fn usage() -> String {
    format!(
        "\
Usage : {NAME} [options]
        {NAME} --dmenu [options]   (lit des lignes sur l'entrée standard)

Sans --dmenu, {NAME} scanne les applications installées (.desktop) et les
propose dans un menu ancré en haut de l'écran, au-dessus de toutes les
fenêtres. Les applications épinglées passent toujours en tête.

Options générales :
  -h, --help                          affiche cette aide et quitte
  -v, --version                       affiche la version et quitte
  --config CHEMIN                     fichier de config
                                      (défaut ~/.config/{NAME}/config)
  --dmenu                             lit les entrées sur stdin, une par ligne,
                                      et affiche le choix sur stdout
  --pin NOM[,NOM...]                  épingle ces applications en plus de la config
                                      (dans le menu, Alt+P épingle / désépingle
                                      l'application sélectionnée et Alt+↑/↓
                                      change sa priorité, dans la config)

Apparence :
  -f, --font POLICE                   police Pango, ex. \"Sans 13\"
  -l, --lines N                       résultats visibles (0 = horizontal, façon dmenu)
  -p, --prompt TEXTE                  texte du prompt
  -b, --bottom                        ancre en bas plutôt qu'en haut
  -o, --output NOM                    sortie (écran) à utiliser
  --width PIXELS                      0 = pleine largeur, sinon largeur fixe centrée
  --margin / --padding PIXELS         marge externe / marge interne
  --border-width / --corner-radius N  bordure et arrondi des coins
  --scale N                           échelle HiDPI (défaut : celle de l'écran)
  -i, --case-insensitive              recherche insensible à la casse (défaut)
  --case-sensitive                    recherche sensible à la casse
  -P, --hidden-input                  masque la saisie avec des astérisques
  --terminal COMMANDE                 terminal pour les applis qui en ont besoin

Couleurs (RRGGBB ou RRGGBBAA, # optionnel) :
  -N, --background / -n, --foreground COULEUR
  -M, --prompt-background / -m, --prompt-foreground COULEUR
  -S, --selection-background / -s, --selection-foreground COULEUR
  --border / --pin-color COULEUR
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Item;

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn colors() {
        let c = Color::parse("#ff8000").unwrap();
        assert_eq!((c.r, c.b, c.a), (1.0, 0.0, 1.0));
        assert!((c.g - 128.0 / 255.0).abs() < 1e-9);
        assert_eq!(Color::parse("00000000").unwrap().a, 0.0);
        assert!(Color::parse("12345").is_none());
        assert!(Color::parse("gg0000").is_none());
        assert!(Color::parse("+12345").is_none());
    }

    #[test]
    fn file_parsing() {
        let mut cfg = Config::default();
        let warnings = cfg.apply_file_content(
            "# commentaire\n\
             font = Fira Sans 14\n\
             lines=12\n\
             bottom = yes\n\
             output =\n\
             background = #000000\n\
             pinned = Discord, Firefox\n\
             pinned = kitty\n\
             scale = 0\n\
             nimporte quoi\n\
             couleur = rouge\n\
             lines = beaucoup\n",
        );
        assert_eq!(cfg.font, "Fira Sans 14");
        assert_eq!(cfg.lines, 12);
        assert!(cfg.bottom);
        assert_eq!(cfg.output, None);
        assert_eq!(cfg.scale, None);
        assert_eq!(cfg.colors.background.r, 0.0);
        assert_eq!(cfg.pins.find(&Item::plain("kitty")), Some(2));
        assert_eq!(warnings.len(), 3, "{warnings:?}");
    }

    #[test]
    fn shipped_example_is_valid() {
        let mut cfg = Config::default();
        let warnings = cfg.apply_file_content(include_str!("../examples/config"));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg.pins.find(&Item::plain("kitty")), Some(2));
    }

    #[test]
    fn cli_overrides() {
        let mut cfg = Config::default();
        let a = args(&[
            "--config",
            "/tmp/x",
            "-bl3",
            "--prompt=Go",
            "-f",
            "Mono 9",
            "--pin",
            "a,b",
            "--dmenu",
            "--scale",
            "2",
            "-S",
            "ff0000",
        ]);
        assert_eq!(find_config_arg(&a), Some(PathBuf::from("/tmp/x")));
        assert_eq!(parse_args(&mut cfg, a), Ok(CliAction::Run));
        assert!(cfg.bottom && cfg.dmenu);
        assert_eq!((cfg.lines, cfg.prompt.as_str(), cfg.font.as_str()), (3, "Go", "Mono 9"));
        assert_eq!(cfg.scale, Some(2));
        assert_eq!(cfg.colors.selection_background.r, 1.0);
        assert_eq!(cfg.pins.find(&Item::plain("B")), Some(1));

        // Après un Alt+P, les épingles du fichier passent devant celles de --pin.
        cfg.set_file_pins(&["C".to_owned()]);
        assert_eq!(cfg.pins.find(&Item::plain("C")), Some(0));
        assert_eq!(cfg.pins.find(&Item::plain("B")), Some(2));
    }

    #[test]
    fn cli_errors_and_actions() {
        let mut cfg = Config::default();
        assert_eq!(parse_args(&mut cfg, args(&["-h"])), Ok(CliAction::Help));
        assert_eq!(parse_args(&mut cfg, args(&["--version"])), Ok(CliAction::Version));
        assert_eq!(parse_args(&mut cfg, args(&["--nope"])), Err("option inconnue « --nope »".into()));
        assert_eq!(parse_args(&mut cfg, args(&["-l"])), Err("l'option « -l » attend une valeur".into()));
        assert!(parse_args(&mut cfg, args(&["extra"])).is_err());
        assert!(parse_args(&mut cfg, args(&["--dmenu=oui"])).is_err());
        assert!(parse_args(&mut cfg, args(&["-l", "x"])).is_err());
        assert!(parse_args(&mut cfg, args(&["--border", "bleu"])).is_err());
        assert_eq!(find_config_arg(&args(&["--config=/a/b"])), Some(PathBuf::from("/a/b")));
        assert_eq!(find_config_arg(&args(&["-l", "3"])), None);
    }
}
