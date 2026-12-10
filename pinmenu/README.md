# pinmenu

Un lanceur d'applications pour Wayland (sway et autres compositeurs
wlroots), dans l'esprit de [wmenu](https://codeberg.org/adnano/wmenu) :
une barre qui s'ouvre **au-dessus de toutes les fenêtres**, se pilote au
clavier et se ferme dès qu'on a choisi.

**En plus : on peut épingler des applications.** Les applications
épinglées sont en tête à l'ouverture, dans l'ordre de priorité choisi.
Pendant la recherche, elles passent devant les résultats qui correspondent
aussi bien qu'elles : taper `dis` donne Discord avant Disques, mais `ste`
donne Steam avant une application épinglée qui ne commence pas par « ste ».

Réécriture en Rust de `wmenu-pin` (C).

## Fonctionnalités

- Scanne les applications installées (fichiers `.desktop` de
  `$XDG_DATA_HOME` et `$XDG_DATA_DIRS`).
- Épinglage configurable, avec ordre de priorité, et basculable depuis
  le menu (Alt+P, Alt+↑/↓ pour l'ordre).
- Recherche floue (sous-séquence), avec repli sur les mots-clés et le nom
  générique. Casse et accents ignorés : `ecran` trouve « Écran ».
- Interface en anglais ou en français : langue du système (`LANG`) par
  défaut, option `language` / `--lang`, ou **Ctrl+L** dans le menu (le
  pavé « EN » / « FR » à droite de la saisie indique la langue). Les noms
  des applications suivent (`Name[fr]=`), et une application épinglée
  sous son nom français le reste en anglais.
- Couleurs, police, nombre de lignes, largeur, marges, bordure, coins
  arrondis : tout est configurable (fichier et/ou ligne de commande).
- Suit l'échelle HiDPI de l'écran (forçable avec `scale`).
- Un seul menu ouvert à la fois : relancer pinmenu (ou un menu
  `--dmenu`) pendant qu'un menu est affiché ne fait rien.
- Mode `--dmenu` : lit des lignes sur l'entrée standard et affiche le
  choix sur la sortie standard, comme dmenu.

## Dépendances

Compilation : Rust (cargo) et les en-têtes de `wayland-client`,
`xkbcommon`, `cairo` et `pango`.

```sh
# Arch Linux
sudo pacman -S rust wayland libxkbcommon cairo pango
# Fedora
sudo dnf install rust cargo wayland-devel libxkbcommon-devel cairo-devel \
  pango-devel
# Debian/Ubuntu
sudo apt install cargo pkg-config libwayland-dev libxkbcommon-dev \
  libcairo2-dev libpango1.0-dev
```

À l'exécution, il faut un compositeur qui fournit `wlr-layer-shell`
(sway, Hyprland, river, labwc...). GNOME/Mutter ne le fournit pas.

## Installation

```sh
make                 # compile
make install         # installe dans ~/.local (aucun droit root)
make uninstall
```

Installation système : `make && sudo make install PREFIX=/usr/local`.
Voir `make help` pour les autres cibles et variables.

## Utilisation

Dans `~/.config/sway/config` :

```
bindsym $mod+d exec pinmenu
```

### Mode dmenu

```
set $menu_session "Verrouiller\nDéconnexion\nRedémarrer\nÉteindre"
bindsym $mod+shift+e exec sh -c '\
  choix=$(printf "%b" $menu_session | pinmenu --dmenu -p "Session :"); \
  case "$choix" in \
    Verrouiller) swaylock ;; \
    Déconnexion) swaymsg exit ;; \
    Redémarrer) systemctl reboot ;; \
    Éteindre) systemctl poweroff ;; \
  esac'
```

Code de sortie : 0 si une entrée a été choisie, 1 si le menu a été
annulé.

## Épingler des applications

Dans le fichier de config, `pinned` prend une liste séparée par des
virgules, **dans l'ordre de priorité** :

```
pinned = Discord, Firefox, kitty
```

Chaque nom est comparé (sans tenir compte de la casse ni des accents) au
nom affiché ou à l'identifiant `.desktop`, avec ou sans le suffixe. La
clé peut être répétée : les lignes s'additionnent. Les favoris
apparaissent dès l'ouverture, marqués d'un « ★ » et d'une couleur dédiée
(`pinned_foreground`).

En plus de la config : `pinmenu --pin Discord,Firefox`.

**Depuis le menu : Alt+P** épingle l'application sélectionnée (en
dernière priorité) ou la désépingle, et **Alt+↑ / Alt+↓** la fait monter
ou descendre d'un cran dans l'ordre de priorité. Les changements sont
enregistrés dans la ligne `pinned` du fichier de config (créé au
besoin) ; les commentaires et les autres options sont conservés.

## Fichier de config

`~/.config/pinmenu/config` (ou `$XDG_CONFIG_HOME/pinmenu/config`). Le
format est le même que celui de wmenu-pin : on peut copier son fichier.

Un exemple commenté avec toutes les options se trouve dans
[`examples/config`](examples/config) (installé dans
`~/.local/share/doc/pinmenu/config`) :

```sh
mkdir -p ~/.config/pinmenu
cp examples/config ~/.config/pinmenu/config
```

Toute option peut être surchargée en ligne de commande, voir
`pinmenu --help`.

## Raccourcis clavier

| Touche(s)                           | Action                                              |
|-------------------------------------|-----------------------------------------------------|
| Entrée                              | Lance/valide la sélection et ferme le menu          |
| Ctrl+Entrée                         | Lance/valide sans fermer (pour enchaîner)           |
| Maj+Entrée                          | Utilise le texte tapé tel quel (mode dmenu : l'affiche ; sinon : l'exécute via `sh -c`) |
| Échap, Ctrl+C, Ctrl+G               | Annule et ferme                                     |
| Tab                                 | Recopie l'entrée sélectionnée dans la saisie        |
| Alt+P                               | Épingle / désépingle l'application sélectionnée     |
| Alt+↑ / Alt+↓                       | Monte / descend l'application épinglée sélectionnée |
| Ctrl+L                              | Passe de l'anglais au français (et inversement)     |
| ↑ / ↓, Ctrl+P / Ctrl+N, Alt+H / Alt+L | Change la sélection                               |
| Page haut/bas, Alt+K / Alt+J        | Change la sélection d'une page                      |
| ← / →, Ctrl+B / Ctrl+F              | Déplace le curseur d'un caractère                   |
| Ctrl+← / Ctrl+→, Alt+B / Alt+F      | Déplace le curseur d'un mot                         |
| Origine/Fin, Ctrl+A / Ctrl+E        | Curseur en début/fin de saisie                      |
| Retour arrière, Ctrl+H              | Efface le caractère précédent                       |
| Suppr, Ctrl+D                       | Efface le caractère suivant                         |
| Ctrl+W                              | Efface le mot précédent                             |
| Ctrl+U / Ctrl+K                     | Efface jusqu'au début / jusqu'à la fin              |

## Développement

```sh
make test     # tests unitaires (sans Wayland)
make lint     # rustfmt, clippy, desktop-file-validate
make run ARGS="--dmenu -l 0"
```

## Limites connues

- Pas d'icônes dans la liste.
- Pas de collage depuis le presse-papiers.
