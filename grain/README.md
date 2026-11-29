# Grain

Retouche d'image légère : les opérations de base (recadrer, redimensionner,
calques, nouvelle image, presse-papiers) et un **débruitage pour les photos
de téléphone prises dans le noir**, faites d'une seule image et passées par
une compression JPEG (celle de Signal, par exemple). Deux moteurs : un moteur
classique rapide, et des **réseaux de neurones** (SCUNet) via ONNX Runtime,
sur le processeur ou sur la carte graphique (Vulkan).

Un seul programme, `grain` : sans argument ou avec un fichier, il ouvre la
fenêtre ; suivi d'une commande (`grain denoise …`), il travaille en ligne de
commande.

## Fonctionnalités

- Calques avec opacité, mode de fusion, visibilité et verrouillage ;
  enregistrement en OpenRaster (`.ora`), export aplati en PNG, JPEG, WebP ou
  TIFF. Le profil ICC est conservé tel quel, jamais converti.
- Recadrage non destructif (seul le cadre du canevas change), redimensionnement
  de l'image (Lanczos3 en lumière linéaire) ou du canevas (avec ancre),
  aplatissement.
- Rotation de 90° dans un sens ou dans l'autre, de 180°, symétrie horizontale
  ou verticale : toute l'image, calques compris, sans perte.
- Copier l'image, coller une image (capture d'écran comprise) comme calque ou
  comme nouvelle image.
- Débruitage du calque actif dans une tâche de fond, avec progression et bouton
  Annuler ; le résultat s'annule d'un Ctrl+Z.
- Historique limité par la mémoire (1 Gio par défaut), pas par un nombre
  d'étapes.
- Interface en anglais ou en français : langue du système par défaut, à
  changer dans les réglages (bouton ⚙ à droite de la barre d'outils ; le
  choix est retenu dans `~/.config/grain/language`, et la ligne de commande
  le suit aussi).

## Dépendances

Compilation : Rust 1.92 ou plus (édition 2024 ; la crate `ort` l'exige).
L'interface utilise egui/eframe et fonctionne sous Wayland comme sous X11.

```sh
# Arch Linux
sudo pacman -S rust wayland libxkbcommon
# Fedora
sudo dnf install rust cargo wayland-devel libxkbcommon-devel
```

À l'exécution :

- `wl-clipboard` pour le presse-papiers sous Wayland (`xclip` sous X11) ;
- `xdg-desktop-portal` et un backend (`xdg-desktop-portal-gtk` convient) pour
  les boîtes Ouvrir / Enregistrer ;
- pour les réseaux de neurones seulement : ONNX Runtime 1.22 ou plus (paquet
  `onnxruntime` sous Arch comme sous Fedora), ou `grain gpu install` (voir
  [Carte graphique](#carte-graphique-vulkan)). Sans lui, Grain démarre et le
  moteur classique marche ; seuls les réseaux signalent son absence.

## Installation

```sh
make                 # compile
make install         # installe dans ~/.local (aucun droit root)
make uninstall
```

Installation système : `make && sudo make install PREFIX=/usr/local`.
Voir `make help` pour les autres cibles et variables.

## Fenêtre

```sh
grain                # image blanche vide
grain photo.jpg      # ouvre une image ou un projet .ora
```

| Action                                                    | Raccourci                          |
|-----------------------------------------------------------|------------------------------------|
| Nouvelle image X × Y                                      | Ctrl+N                             |
| Nouvelle image depuis le presse-papiers                   | menu Fichier                       |
| Ouvrir / Enregistrer (.ora) / Enregistrer sous            | Ctrl+O / Ctrl+S / Ctrl+Maj+S       |
| Exporter l'image aplatie (PNG, JPEG, WebP, TIFF)          | menu Fichier                       |
| Annuler / Rétablir                                        | Ctrl+Z / Ctrl+Maj+Z (ou Ctrl+Y)    |
| Copier l'image / Coller comme calque                      | Ctrl+C / Ctrl+V (ou Ctrl+Inser / Maj+Inser) |
| Ajuster à la fenêtre / taille réelle                      | 0 / 1                              |
| Appliquer le recadrage / abandonner la sélection          | Entrée / Échap                     |
| Zoom, déplacement                                         | molette, Espace + glisser          |

Menu **Image** : recadrer, redimensionner l'image, redimensionner le canevas,
aplatir, tourner (90° horaire ou antihoraire, 180°), symétrie horizontale ou
verticale, **Débruiter…**. Rotations et symétries s'appliquent à tous les
calques (verrouillés compris, comme le recadrage) et à ce qui dépasse du
canevas ; chacune s'annule d'un Ctrl+Z. Menu **Calque** : nouveau, dupliquer, supprimer,
monter, descendre ; le panneau de droite règle les propriétés de chaque
calque. Dans la boîte **Débruiter…**, « Moteur » choisit entre le moteur
classique et un réseau de neurones.

**Boîtes Ouvrir / Enregistrer sous Sway.** Elles viennent du portail xdg et
reçoivent la fenêtre de Grain comme parente, pour que Sway les fasse flotter.
Si l'une d'elles s'ouvrait quand même en mosaïque (portail ou compositeur sans
xdg-foreign), cette règle suffit (`swaymsg -t get_tree` donne l'`app_id` du
portail) :

    for_window [app_id="xdg-desktop-portal-gtk"] floating enable

## Ligne de commande

```sh
grain info photo.jpg                                   # taille, profil, tables JPEG, répartition des tons
grain denoise photo.jpg -o propre.png --lift 3 --sixteen-bit
grain denoise photo.jpg -o propre.png --preset strong
grain crop photo.jpg 100 50 800 600 -o coupe.png
grain resize photo.jpg 1024 768 -o petit.jpg
grain rotate photo.jpg cw -o droite.jpg                # cw, ccw ou 180
grain flip photo.jpg horizontal -o miroir.jpg          # horizontal (h) ou vertical (v)
grain new 1920 1080 -o fond.png --bg '#202020'
grain paste -o colle.png                               # image du presse-papiers
grain lift photo.jpg -o claire.png --ev 3              # éclaircit sans débruiter, pour comparer
grain models                                           # état d'ONNX Runtime et des modèles
grain models install scunet-real                       # prépare le modèle (une fois)
grain denoise photo.jpg -o propre.png --engine scunet-real --lift 3
```

`grain --help` et `grain <commande> --help` donnent toutes les options. Un
fichier qui porterait le nom d'une commande s'ouvre dans la fenêtre avec
`grain ./info`.

## Comment le débruitage fonctionne

Un téléphone qui prend une photo de nuit fusionne plusieurs images ; ici il
n'y en a qu'une, donc on ne peut pas retrouver ce qui a été perdu, seulement
réduire proprement ce qui est parasite. La chaîne tient compte du fait que le
fichier est un JPEG recompressé :

1. **Déblocage JPEG** : on relit les tables de quantification du fichier
   (qualité 75 chez Signal, sous-échantillonnage 4:2:0) et on moyenne des
   versions décalées de l'image, chacune re-quantifiée avec ces mêmes tables
   (méthode de Nosratinia). Cela efface les marches de 8 × 8 pixels qui, une
   fois l'image éclaircie, forment un quadrillage. La chrominance est traitée
   sur sa grille native, moitié moins fine.
2. **Luminance** : Non-Local Means rapide ; le niveau de bruit est estimé sur
   l'image, ou donné avec `--noise`.
3. **Chrominance** : filtre bilatéral guidé par la luminance déjà débruitée,
   car le bruit coloré est ce qui gêne le plus dans les photos de nuit.
4. **Sortie** : calcul en virgule flottante, relevé en lumière linéaire avec
   un genou doux (`--lift`), tramage triangulaire, grain optionnel.
   `--sixteen-bit` écrit un PNG 16 bits, qu'on peut éclaircir dans un autre
   logiciel sans voir de bandes.

Les trois préréglages (`light`, `balanced`, `strong`) ne diffèrent que par la
force, la part de texture remise et la taille de la fenêtre de recherche.

Limites du moteur classique :

- Sur des paires synthétiques (voir `tools/eval`), le gain est d'environ +1 dB
  de PSNR et +0,06 de SSIM par rapport à l'image brute éclaircie, et les
  paramètres se trouvent sur un plateau. Ces chiffres viennent d'un bruit
  simulé, pas du bruit d'un vrai téléphone : le jugement à l'œil sur de vraies
  photos reste le critère. Pour un autre téléphone ou une autre compression,
  régler `--strength` et `--chroma`.
- Dans les noirs les plus profonds, il ne reste presque aucune information
  après compression : le programme les lisse en taches douces, il ne
  reconstitue rien.

## Réseaux de neurones

Deux variantes de **SCUNet** (Swin-Conv-UNet, entraîné sur des dégradations
réelles : bruit, JPEG, flou), exportées en ONNX à taille fixe de 512 px :

| Identifiant            | Rendu                                                              |
|------------------------|--------------------------------------------------------------------|
| `scunet-real` (défaut) | version « PSNR » : lisse proprement, peu d'invention               |
| `scunet-real-gan`      | entraînée avec un critère adverse : texture plus vive, peut inventer des détails |

**Préparer un modèle (une fois).** Les poids ne sont pas livrés avec Grain.
`grain models install scunet-real` télécharge les poids officiels sur GitHub
(empreinte SHA-256 vérifiée), les exporte en ONNX et vérifie que la sortie
d'ONNX Runtime colle à celle de PyTorch (écart mesuré : 4·10⁻⁷). Il faut pour
cela Python avec `pip install torch onnx onnxruntime onnxscript timm einops
numpy` ; torch ne sert **que** pour cette préparation. Le fichier (74 Mio) est
rangé dans `~/.local/share/grain/models`, ou dans `$GRAIN_MODELS` si défini ;
un fichier `.onnx` déjà prêt peut simplement y être copié.

**N'importe quel autre modèle** d'entrée `[1, 3, H, W]` (valeurs 0..1) et de
sortie de même forme s'utilise avec `--engine fichier.onnx` ; la taille de
tuile est lue dans le graphe. Seul SCUNet a été validé.

**Ce qui est fait autour du réseau :**

1. **Relevé d'exposition réversible** (`--pre-lift auto`, par défaut). Les
   réseaux ont été entraînés sur des images d'exposition normale ; une photo
   dont la médiane est à 1–8 sur 255 leur est étrangère. On éclaircit avant
   (jusqu'à +4 diaphragmes, courbe qui ne coupe jamais le blanc), puis on remet
   l'exposition d'origine après. Sans ce relevé, le réseau lisse tout en
   taches ; avec, il garde la structure.
2. **Déblocage JPEG seul avant le réseau** (`--pre-pass deblock`, par défaut).
   Dans les noirs, le réseau prend les marches de quantification et les blocs
   de 8 × 8 pour du détail et dessine des fissures noires ; le déblocage
   classique (sans lissage) les retire. Une passe classique *complète* devant
   le réseau est pire : il trouve l'image déjà propre et n'y touche presque
   plus.
3. **Tuiles de 512 px** avec recouvrement de 32 px et fondu : pas de couture
   visible.
4. `--blend 0..1` mélange l'entrée et la sortie du réseau si le résultat est
   trop lisse.

À l'œil, comparé au moteur classique, le réseau supprime le bruit et les
mottes de basse fréquence que le moteur classique laisse, avec un rendu plus
lisse, un peu « peint » ; `scunet-real-gan` ou `--blend 0.7` rendent de la
texture. Ni l'un ni l'autre ne retrouve ce que la compression a détruit dans
les noirs profonds.

### Carte graphique (Vulkan)

`--device auto` (défaut : GPU si possible, sinon processeur), `cpu` ou `gpu`
(erreur si indisponible) ; dans la fenêtre, la ligne « Calcul ». Le calcul
passe par le **plugin WebGPU d'ONNX Runtime** (Dawn, donc Vulkan : toute carte
avec un pilote Vulkan, RADV compris). Les paquets `onnxruntime` des
distributions n'ont pas de backend GPU, et ROCm ne gère pas toutes les cartes
AMD : le plugin est une bibliothèque à part, en bêta chez Microsoft.

```sh
sudo pacman -S vulkan-icd-loader vulkan-radeon python-pip   # Arch : pilote et pip, une fois
grain gpu install                                          # ~80 Mo dans ~/.local/share/grain/gpu
grain gpu                                                  # état : bibliothèque, plugin, carte vue ?
grain denoise photo.jpg -o out.png --engine scunet-real    # GPU tout seul
```

`grain gpu install` lance `python3 -m pip install --target
~/.local/share/grain/gpu onnxruntime onnxruntime-ep-webgpu` : pas de venv à
garder, rien à installer en root. Grain préfère alors cet ONNX Runtime (il
faut au moins 1.24.4 pour le plugin) à celui du système. On peut aussi pointer
à la main avec `ORT_DYLIB_PATH` (la bibliothèque `libonnxruntime.so.*`) et
`GRAIN_WEBGPU_LIB` (`libonnxruntime_providers_webgpu.so`) ; `GRAIN_GPU_DIR`
change le dossier. Si le GPU est introuvable, `auto` retombe sur le processeur
et dit pourquoi.

Le résultat est le même qu'au processeur à 10⁻⁶ près. Mesuré sur une
RX 5700 XT et un Ryzen 5 2600 avec `tools/gpu/probe_webgpu.py` : une tuile de
512 px passe de 9,0 s au processeur à 0,6 s sur la carte (× 14,7). Au
processeur, une photo de 2048 × 1536 compte 20 tuiles, et une tuile demande
jusqu'à 3,3 Gio de mémoire. L'annulation prend effet entre deux tuiles.

## Limites

- Pas de sélection libre, de pinceau ni de texte : c'est un outil de
  recadrage, de calques et de débruitage.
- GPU : un seul graphe à la fois, tuile fixe de 512 px ; les passes classiques
  (déblocage JPEG, relevé) restent sur le processeur.
- Non vérifié en conditions réelles : le chargement du plugin GPU par Grain
  lui-même (seule la sonde Python a tourné sur une vraie carte), `grain gpu
  install` sous Arch (pip `--target` y est censé échapper au verrou « externally
  managed »), le glisser-déposer d'un fichier sur la fenêtre.

## Organisation du code

| Dossier         | Rôle                                                                        |
|-----------------|-----------------------------------------------------------------------------|
| `grain-core`    | Document (calques, recadrage, historique, composition) et langue ; sans interface ni GPU |
| `grain-io`      | Formats (PNG, JPEG, WebP, TIFF, OpenRaster), tables JPEG, presse-papiers   |
| `grain-denoise` | Moteur classique                                                            |
| `grain-nn`      | Réseaux de neurones : ONNX Runtime chargé à l'exécution, tuiles, relevé d'exposition |
| `grain-app`     | Binaire `grain` : fenêtre (egui / eframe) et ligne de commande              |
| `tools/eval`    | Banc d'essai synthétique (Python)                                           |
| `tools/models`  | Export des modèles en ONNX (embarqué dans `grain models install`)           |
| `tools/gpu`     | Sonde du GPU (Python, ONNX Runtime + plugin WebGPU), sans image             |

Le cœur ne dépend d'aucune interface : le même document sert la fenêtre, la
ligne de commande et les tests.

## Développement

```sh
make test            # les tests qui ont besoin d'ONNX Runtime s'ignorent s'il est absent
make lint            # rustfmt, clippy, desktop-file-validate
make run ARGS=photo.jpg
```
