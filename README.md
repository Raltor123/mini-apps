# mini-apps

Petites applications de bureau pour Linux, écrites en Rust, pensées pour
un environnement Wayland (sway en particulier) mais utilisables ailleurs.

| Application                     | Description                                                                 | Interface          |
|---------------------------------|-----------------------------------------------------------------------------|--------------------|
| [cartoctet](cartoctet/)         | Analyseur d'espace disque : arborescence triable et carte (treemap)        | egui (Wayland/X11) |
| [cartographer](cartographer/)   | Plans hors ligne (graphe, notes, nord) préparés sur PC, consultés sur Android | egui (bureau + Android) |
| [cellier](cellier/)             | Jeux Windows sous Proton/Wine : un préfixe par jeu, scripts Lutris, installations reprenables | egui (Wayland/X11) |
| [distantlens](distantlens/)     | La caméra du téléphone comme webcam de l'ordinateur, par le Wi-Fi ou adb    | egui (bureau + Android) |
| [glaneur](glaneur/)             | Chercher sur YouTube, télécharger vidéos ou MP3 (coupés, avec métadonnées Deezer), playlists | egui (bureau + Android) |
| [grain](grain/)                 | Retouche d'image légère et débruitage des photos sombres (classique ou réseau de neurones) | egui (Wayland/X11) |
| [pinmenu](pinmenu/)             | Lanceur d'applications façon dmenu/wmenu, avec applications épinglées      | layer-shell Wayland |
| [task_manager](task_manager/)   | Gestionnaire des tâches : processus, performances, volume audio / PipeWire | egui (Wayland/X11) |

Chaque dossier est un projet cargo indépendant, avec son propre README
(dépendances, utilisation, raccourcis).

Toutes les apps sont en anglais et en français : elles démarrent dans la
langue du système (français pour une locale `fr*`, anglais sinon) et
proposent de changer de langue (dans les réglages, sous le bouton ⚙, ou
Ctrl+L dans pinmenu) ; le choix est retenu.

## Compilation et installation

Il faut Rust (cargo) ainsi que les bibliothèques système propres à chaque
app (voir leur README). Pour tout compiler :

```sh
# Arch Linux
sudo pacman -S rust wayland libxkbcommon cairo pango libpulse
# Fedora
sudo dnf install rust cargo wayland-devel libxkbcommon-devel cairo-devel \
  pango-devel pulseaudio-libs-devel
```

Depuis la racine du dépôt, les cibles s'appliquent à toutes les apps :

```sh
make                          # compile tout en release
make install                  # installe tout dans ~/.local (aucun droit root)
make uninstall
make install APPS=pinmenu     # une seule app (ou plusieurs : APPS="pinmenu cartoctet")
```

Installation système : `make && sudo make install PREFIX=/usr/local`.
Empaquetage : `make install DESTDIR=pkg PREFIX=/usr`.

On peut aussi travailler dans le dossier d'une app : `make -C pinmenu
install`, ou `cd pinmenu && make help`.

`make install` met en place, pour chaque app : le binaire dans
`$PREFIX/bin`, l'entrée de menu `.desktop`, l'icône SVG et la
documentation dans `$PREFIX/share/doc/<app>`.

## Développement

```sh
make test       # tests unitaires de toutes les apps
make lint       # rustfmt --check, clippy -D warnings, desktop-file-validate
make fmt        # formate le code
```

## Organisation du dépôt

```
.
├── Makefile          # lance une cible sur chaque app
├── app.mk            # règles make communes (build, install, lint...)
├── rustfmt.toml      # style de code commun
└── <app>/
    ├── Makefile      # NAME, DOCS, puis include ../app.mk
    ├── Cargo.toml
    ├── README.md
    ├── packaging/    # <app>.desktop.in (@BINDIR@ remplacé à l'installation) et <app>.svg
    └── src/
```

Pour ajouter une app, reproduire cette structure et l'ajouter à `APPS`
dans le `Makefile` racine.
