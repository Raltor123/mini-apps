# Cellier

Bibliothèque de jeux pour Linux dans l'esprit de Lutris, centrée sur les
jeux Windows : chaque jeu a **son préfixe Wine**, **sa version de Proton**
(ou de Wine) et ses variables d'environnement. Les jeux s'installent depuis
leur **installateur hors ligne** (GOG…) ou un **script de lutris.net**, et
une installation **n'est jamais annulée parce qu'on ferme sa fenêtre** :
elle se reprend là où elle en était.

Pas de compte (ni Lutris, ni GOG, ni Steam) et pas de scan de
bibliothèque : seulement des installateurs hors ligne.

## Fonctionnalités

- **Bibliothèque** : bannières et jaquettes, filtre, temps de jeu, dernière
  partie ; double-clic pour jouer, ■ Arrêter (le jeu et tout son préfixe).
- **Environnement par jeu** : préfixe, version de Proton/Wine (celle par
  défaut ou une autre), **carte graphique**, arguments, dossier de travail, variables
  d'environnement (activables une à une), remplacements de DLL, pilote
  Wayland, HDR, DXVK/VKD3D ou WineD3D, NVAPI, esync, fsync, MangoHud,
  GameMode, gamescope et ses arguments. Des variables communes à tous les
  jeux se règlent dans les réglages.
- **Outils Wine** dans le préfixe d'un jeu : winecfg, winetricks, regedit,
  explorateur, gestionnaire des tâches, désinstallation de programmes,
  n'importe quel .exe (patch, DLC…), arrêt de tout ce qui tourne.
- **Installer depuis un .exe** (« + Ajouter un jeu », `cellier setup.exe`,
  ou « Ouvrir avec Cellier » sur le fichier) : un nouveau préfixe est créé,
  le programme d'installation y tourne, les outils Wine restent disponibles
  à chaque étape.
- **Installer depuis lutris.net** : recherche du jeu, choix d'un de ses
  scripts (notes, fichiers à fournir) ; les scripts Wine et Linux sont
  déroulés (préfixe, winetricks, registre, extraction, copies, fichiers de
  configuration, choix, disque…). Les fichiers déjà téléchargés par Lutris
  dans son dossier de cache sont réutilisés. Un script qui dépend d'un autre
  (`requires`, par exemple StarCraft II et Battle.net) s'installe dans le
  préfixe de ce jeu s'il est dans la bibliothèque ; sinon le script de la
  dépendance passe d'abord, dans le même dossier. Annuler une installation
  ne supprime jamais le dossier d'un jeu de la bibliothèque.
- **Installations reprenables** : l'état est enregistré après chaque étape.
  Fermer la fenêtre (ou cellier) ne l'annule pas ; une étape en échec se
  refait, se passe, ou on termine tout de suite en choisissant
  l'exécutable ; une étape interrompue par la fermeture de cellier se
  refait ou se marque comme finie. Pause entre deux étapes, arrêt de
  l'étape en cours.
- **Le bon chemin à la fin** : cellier propose l'exécutable du script s'il
  existe, puis les cibles des raccourcis `.lnk` créés par l'installateur
  (menu Démarrer, bureau), puis les `.exe` du dossier classés (nom proche
  du jeu, taille), sans désinstalleurs ni redistribuables.
- **Images** : bannière, jaquette et icône, sous Configurer → Images (ou
  « Images… » dans le menu du jeu). La recherche interroge en même temps
  **lutris.net**, la **boutique Steam** (sans compte) et **SteamGridDB**
  (images faites par ses utilisateurs, pour presque tous les jeux ; il faut
  une [clé d'API gratuite](https://www.steamgriddb.com/profile/preferences/api),
  à donner dans l'onglet ou dans les réglages). Pour chaque jeu trouvé,
  « Images ▾ » montre toutes les images proposées, à choisir une par une,
  et « Tout prendre » prend la première de chaque type ; l'année, le nom
  (si on le veut) et l'identifiant lutris.net du jeu sont repris. Une
  image peut aussi venir d'un fichier de l'ordinateur (PNG, JPEG, WebP,
  BMP, ICO) ou d'une adresse web (site officiel, Epic…), ou être retirée.
  Rien n'est écrit avant « Enregistrer ». Après une installation, les
  images de lutris.net sont reprises toutes seules.
- **Import depuis Lutris** : les jeux installés (préfixe, exécutable,
  version de Wine, variables, DLL, gamescope, temps de jeu, images et
  icônes) sont repris sans toucher à Lutris.
- Interface en anglais ou en français : langue du système par défaut, à
  changer sous le bouton ⚙ (le choix est retenu).

## Proton et umu

Les versions sont cherchées dans `~/.local/share/Steam/compatibilitytools.d`
(DW-Proton, GE-Proton…), les bibliothèques Steam (Proton officiels), les
runners de Lutris, et le Wine du système. La version par défaut est au
départ celle de Lutris (`runners/wine.yml`).

Comme Lutris, un Proton est lancé par **umu** (`umu-run`), qui fournit le
runtime Steam et les correctifs protonfixes ; c'est celui du système s'il
existe (paquet `umu-launcher`), sinon celui que Lutris a téléchargé. Le
préfixe est utilisé tel quel : ceux de Lutris restent compatibles. Sans
umu, le `wine` du Proton est lancé directement (moins fiable).

## Carte graphique

Cellier détecte les cartes graphiques de l'ordinateur (bus PCI, noms tirés
de `pci.ids`, paquet `hwdata`) et propose d'en choisir une :

- **par défaut pour tous les jeux** : ⚙ → Réglages → Carte graphique ;
- **pour un jeu** : Configurer → Système → Carte graphique (« Comme les
  réglages », « Automatique », ou une carte précise).

La carte est retenue par son **adresse PCI** (`0000:06:00.0`), qui reste la
même d'un démarrage à l'autre (`card0` et `card1`, eux, peuvent s'échanger).
Si elle a disparu, le jeu se lance quand même, en automatique.

Choisir une carte ajoute ces variables au lancement (celles des réglages et
du jeu, plus bas dans la fenêtre, passent après et peuvent les remplacer) :

| Carte | Variables |
|-------|-----------|
| AMD, Intel, nouveau (Mesa) | `DRI_PRIME=pci-0000_03_00_0`, `MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE=1`, `__GLX_VENDOR_LIBRARY_NAME=mesa` |
| NVIDIA (pilote propriétaire) | les mêmes, avec `__NV_PRIME_RENDER_OFFLOAD=1`, `__GLX_VENDOR_LIBRARY_NAME=nvidia`, `__VK_LAYER_NV_optimus=NVIDIA_only` |

`DRI_PRIME` désigne la carte en OpenGL et en Vulkan ; la deuxième variable
cache les autres cartes Vulkan, si bien que DXVK et VKD3D n'ont pas le choix.
Il faut pour cela le calque Vulkan `device_select` de Mesa (présent dès qu'un
pilote Vulkan de Mesa est installé, par exemple `vulkan-radeon`).

Le jeu est affiché par le compositeur : si la carte choisie n'est pas celle
qui pilote l'écran, ses images passent par le bus PCIe (léger surcoût). La
liste se vérifie en ligne de commande avec `cellier gpus`.

## Fichiers

| Chemin                                  | Contenu                                   |
|-----------------------------------------|-------------------------------------------|
| `~/.config/cellier/settings.json`       | réglages (Proton par défaut, carte graphique, dossier des jeux, variables communes, clé SteamGridDB) |
| `~/.local/share/cellier/games/<id>.json`| un fichier par jeu                         |
| `~/.local/share/cellier/installs/`      | installations en cours                     |
| `~/.local/share/cellier/media/`         | bannières, jaquettes et icônes             |
| `~/.cache/cellier/installs/`            | fichiers téléchargés par les installations |
| `~/.cache/cellier/logs/`                | journaux des jeux, outils et installations |

## Dépendances

Compilation : Rust (cargo). L'interface utilise egui/eframe (Wayland ou
X11) ; SQLite est compilé avec l'app (lecture de la base de Lutris).

À l'exécution : un Proton ou Wine, `umu-run` (fourni par Lutris ou le paquet
`umu-launcher`), `unzip`, `tar` et `7z` pour les archives, `innoextract`
pour les scripts qui extraient un installateur GOG, `winetricks` pour un
Wine classique (umu a le sien), `xdg-open`, et un portail
`xdg-desktop-portal` pour les boîtes de dialogue. Facultatif : `gamescope`,
`mangohud`, `gamemoderun`.

```sh
sudo pacman -S unzip p7zip innoextract   # Arch
```

## Installation

```sh
make                 # compile
make install         # installe dans ~/.local (aucun droit root)
make uninstall
```

Installation système : `make && sudo make install PREFIX=/usr/local`.
Voir `make help` pour les autres cibles et variables.

## Utilisation

```sh
cellier                    # la bibliothèque
cellier setup_jeu.exe      # installe depuis ce programme
cellier run baldurs-gate-3 # lance un jeu sans fenêtre (identifiant ou nom)
cellier list               # identifiants et noms des jeux
cellier runners            # versions de Proton/Wine trouvées, umu-run
cellier gpus               # cartes graphiques (* : celle des réglages)
cellier import-lutris      # importe les jeux de Lutris
```

## Développement

```sh
make test
make lint            # rustfmt, clippy, desktop-file-validate
make run
```

Essais réels (Lutris installé, Proton par défaut) :

```sh
cargo test scan_installed -- --ignored --nocapture        # ce que donnerait l'import
CELLIER_TEST_DIR=/tmp/x cargo test real_install -- --ignored --nocapture
```
