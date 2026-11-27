# Grain

Retouche d'image légère pour Linux (pensée pour Arch + Sway), écrite en Rust : les opérations de base
(recadrer, redimensionner, calques, nouvelle image, presse-papiers) et un **débruitage pour les photos de
téléphone prises dans le noir**, faites d'une seule image et passées par la compression JPEG de Signal, avec
deux moteurs : un moteur classique rapide et des **réseaux de neurones** (SCUNet) via ONNX Runtime.

État : version 0.3. Les réseaux de neurones tournent sur le processeur, ou sur **la carte graphique par Vulkan**
(plugin WebGPU d'ONNX Runtime : toute carte avec un pilote Vulkan, RADV compris). Mesuré sur la RX 5700 XT et le Ryzen 5 2600 de
l'utilisateur avec `tools/gpu/probe_webgpu.py` : une tuile de 512 px passe de 9,0 s à 0,6 s (× 14,7).

## Compiler et lancer

    cargo build --release          # produit target/release/grain (ligne de commande) et grain-app (fenêtre)
    cargo test --workspace         # 180 tests
    target/release/grain-app photo.jpg

Dépendances système, sous Arch : `wl-clipboard` (presse-papiers sous Wayland ; `xclip` sous X11),
`xdg-desktop-portal` plus un backend (`xdg-desktop-portal-gtk` convient) pour les boîtes Ouvrir / Enregistrer,
`libxkbcommon`, `wayland`, `libglvnd`. Rust 1.92 ou plus (la crate `ort` l'exige ; édition 2024).
Pour les réseaux de neurones : `onnxruntime` (version 1.22 ou plus ; `sudo pacman -S onnxruntime`) **ou**
`grain gpu install` (voir « Carte graphique »). Sans eux Grain démarre et le moteur classique marche ; seuls
les réseaux le signalent.

Le dossier `vendor/egui-winit` est une copie d'egui-winit 0.32.3 avec **un seul changement** (voir
`vendor/egui-winit/PATCHES.md`) : sans lui, Ctrl+V est avalé quand le presse-papiers contient une image
sans texte, et on ne peut pas coller une capture d'écran.

## Fenêtre

| Action | Raccourci |
|---|---|
| Nouvelle image X × Y | Ctrl+N |
| Nouvelle image depuis le presse-papiers | menu Fichier |
| Ouvrir / Enregistrer (.ora, calques conservés) / Enregistrer sous | Ctrl+O / Ctrl+S / Ctrl+Maj+S |
| Exporter l'image aplatie (PNG, JPEG, WebP, TIFF) | menu Fichier |
| Annuler / Rétablir | Ctrl+Z / Ctrl+Maj+Z (ou Ctrl+Y) |
| Copier l'image / Coller comme calque | Ctrl+C / Ctrl+V (ou Ctrl+Inser / Maj+Inser) |
| Ajuster à la fenêtre / taille réelle | 0 / 1 |
| Appliquer le recadrage / abandonner la sélection | Entrée / Échap |
| Zoom, déplacement | molette, Espace + glisser |

Menu **Image** : recadrer (non destructif : seul le cadre du canevas change, on peut annuler ou agrandir
ensuite), redimensionner l'image (Lanczos3 en lumière linéaire), redimensionner le canevas (avec ancre),
aplatir, **Débruiter…**. Menu **Calque** : nouveau, dupliquer, supprimer, monter, descendre ; le panneau de
droite règle l'opacité, le mode de fusion, la visibilité et le verrouillage de chaque calque.

L'historique est limité par la mémoire (1 Gio par défaut) et non par un nombre d'étapes. Le débruitage
tourne dans un fil à part, avec indicateur de progression et bouton Annuler ; le résultat remplace les pixels
du calque actif et s'annule d'un Ctrl+Z. Dans la boîte **Débruiter…**, le sélecteur « Moteur » choisit
entre le moteur classique et un réseau de neurones.

**Boîtes Ouvrir / Enregistrer sous Sway.** Elles viennent du portail xdg et reçoivent la fenêtre de Grain
comme parente, pour que Sway les fasse flotter comme celles des autres applications. Si l'une d'elles
s'ouvrait quand même en mosaïque (portail ou compositeur sans xdg-foreign), cette règle Sway suffit
(à adapter à ton portail : `swaymsg -t get_tree` donne l'`app_id`) :

    for_window [app_id="xdg-desktop-portal-gtk"] floating enable

## Ligne de commande

    grain info photo.jpg                                   # taille, profil, tables JPEG, répartition des tons
    grain denoise photo.jpg -o propre.png --lift 3 --sixteen-bit
    grain denoise photo.jpg -o propre.png --preset strong
    grain crop photo.jpg 100 50 800 600 -o coupe.png
    grain resize photo.jpg 1024 768 -o petit.jpg
    grain new 1920 1080 -o fond.png --bg '#202020'
    grain paste -o colle.png                               # image du presse-papiers
    grain lift photo.jpg -o claire.png --ev 3              # éclaircit sans débruiter, pour comparer
    grain models                                           # état d'ONNX Runtime et des modèles
    grain models install scunet-real                       # prépare le modèle (une fois)
    grain denoise photo.jpg -o propre.png --engine scunet-real --lift 3

`grain <commande> --help` donne toutes les options.

## Comment le débruitage fonctionne

Un téléphone qui prend une photo de nuit fusionne plusieurs images ; ici il n'y en a qu'une, donc on ne peut
pas retrouver ce qui a été perdu, seulement réduire proprement ce qui est parasite. La chaîne tient compte
du fait que le fichier est un JPEG recompressé :

1. **Déblocage JPEG** : on relit les tables de quantification du fichier (qualité 75 chez Signal, sous-échantillonnage
   4:2:0) et on moyenne des versions décalées de l'image, chacune re-quantifiée avec ces mêmes tables
   (méthode de Nosratinia). Cela efface les marches de 8 × 8 pixels qui, une fois l'image éclaircie, forment
   un quadrillage. La chrominance est traitée sur sa grille native, moitié moins fine.
2. **Luminance** : Non-Local Means rapide ; le niveau de bruit est estimé sur l'image, ou donné avec `--noise`.
3. **Chrominance** : filtre bilatéral guidé par la luminance déjà débruitée, car le bruit coloré est ce qui
   gêne le plus dans les photos de nuit.
4. **Sortie** : calcul en virgule flottante, relevé en lumière linéaire avec un genou doux (`--lift`),
   tramage triangulaire, grain optionnel. `--sixteen-bit` écrit un PNG 16 bits : on peut ensuite éclaircir
   dans un autre logiciel sans voir de bandes.

Les trois préréglages (`light`, `balanced`, `strong`) ne diffèrent que par la force, la part de texture
remise et la taille de la fenêtre de recherche.

### Ce que ça donne, et ses limites (moteur classique)

- Sur des paires synthétiques (voir `tools/eval`), le gain est d'environ +1 dB de PSNR et +0,06 de SSIM par
  rapport à l'image brute éclaircie, et les paramètres se trouvent sur un plateau. **Ces chiffres viennent
  d'un bruit simulé, pas du bruit d'un vrai téléphone** ; le jugement à l'œil sur de vraies photos reste le
  critère. Si ton ami change de téléphone, ou si Signal change sa compression, règle `--strength` et `--chroma`.
- Dans les noirs les plus profonds, il ne reste presque aucune information après compression : le
  programme les lisse en taches douces, il ne reconstitue rien.
- On ne convertit jamais le profil ICC : il est conservé tel quel dans l'export.

## Réseaux de neurones

Deux variantes de **SCUNet** (Swin-Conv-UNet, entraîné sur des dégradations réelles : bruit, JPEG, flou),
exportées en ONNX à taille fixe de 512 px :

| Identifiant | Rendu |
|---|---|
| `scunet-real` (défaut) | version « PSNR » : lisse proprement, peu d'invention |
| `scunet-real-gan` | même réseau entraîné avec un critère adverse : texture plus vive, peut inventer des détails |

**Préparer un modèle (une fois).** Les poids ne sont pas livrés avec Grain. `grain models install scunet-real`
télécharge les poids officiels sur GitHub (leur empreinte SHA-256 est vérifiée), les exporte en ONNX et vérifie
que la sortie d'ONNX Runtime colle à celle de PyTorch (écart mesuré : 4·10⁻⁷). Il faut pour cela Python avec
`pip install torch onnx onnxruntime onnxscript timm einops numpy` ; torch (lourd) ne sert **que** pour cette
préparation. Le fichier (74 Mio) est rangé dans `~/.local/share/grain/models`, ou dans `$GRAIN_MODELS` si défini.
Si tu as déjà le fichier `.onnx`, copie-le simplement dans ce dossier.

**N'importe quel autre modèle** d'entrée `[1, 3, H, W]` (valeurs 0..1) et de sortie de même forme s'utilise avec
`--engine fichier.onnx` ; la taille de tuile est lue dans le graphe. Les poids de NAFNet sont distribués par
Google Drive : je n'ai pas pu les récupérer ni les exporter ici, donc NAFNet n'est pas fourni.

### Carte graphique (Vulkan)

Les réseaux peuvent tourner sur le GPU : `--device auto` (défaut : GPU si possible, sinon processeur), `cpu` ou
`gpu` (erreur si indisponible) ; dans la fenêtre, la ligne « Calcul ». Le calcul passe par le **plugin WebGPU
d'ONNX Runtime** (Dawn, donc Vulkan). Ce n'est pas le paquet `onnxruntime` d'Arch, qui n'a pas de backend GPU, et
ROCm ne gère pas la RX 5700 XT : le plugin est une bibliothèque à part, en bêta chez Microsoft.

    sudo pacman -S vulkan-icd-loader vulkan-radeon python-pip     # pilote et pip, une fois
    grain gpu install                                            # ~80 Mo dans ~/.local/share/grain/gpu
    grain gpu                                                    # état : bibliothèque, plugin, carte vue ?
    grain denoise photo.jpg -o out.png --engine scunet-real      # GPU tout seul

`grain gpu install` lance `python3 -m pip install --target ~/.local/share/grain/gpu onnxruntime
onnxruntime-ep-webgpu` : pas de venv à garder, rien à installer en root. Grain préfère alors cet ONNX Runtime
(1.31, il faut au moins 1.24.4 pour le plugin) à celui du système. On peut aussi pointer à la main avec
`ORT_DYLIB_PATH` (la bibliothèque `libonnxruntime.so.*`) et `GRAIN_WEBGPU_LIB` (`libonnxruntime_providers_webgpu.so`).
`GRAIN_GPU_DIR` change le dossier. Si le GPU est introuvable, `auto` retombe sur le processeur et dit pourquoi.

Le résultat est le même qu'au processeur à 10⁻⁶ près (écart mesuré sur la RX 5700 XT : 3,4·10⁻⁷ sur une tuile). Le
graphe SCUNet simplifié compte 18 types d'opérateurs, tous pris en charge par le plugin ; chaque tuile est
alors presque instantanée, et l'annulation prend effet presque tout de suite.

**Ce qui est fait autour du réseau**, et pourquoi (réglé en regardant les résultats sur tes photos, pas sur
des chiffres) :

1. **Relevé d'exposition réversible** (`--pre-lift auto`, par défaut). Les réseaux ont été entraînés sur des images
   d'exposition normale ; une photo dont la médiane est à 1–8 sur 255 leur est étrangère. On éclaircit avant
   (jusqu'à +4 diaphragmes, courbe qui ne coupe jamais le blanc), puis on remet l'exposition d'origine après.
   Sans ce relevé, le réseau lisse tout en taches ; avec, il garde la structure.
2. **Déblocage JPEG seul avant le réseau** (`--pre-pass deblock`, par défaut). Dans les noirs, le réseau prend les
   marches de quantification et les blocs de 8 × 8 pour du détail et dessine des fissures noires. Le déblocage
   classique (sans lissage) les retire. Une passe classique *complète* devant le réseau est pire : le réseau
   trouve l'image déjà propre et n'y touche presque plus.
3. **Tuiles de 512 px** avec recouvrement de 32 px et fondu : pas de couture visible (testé).
4. `--blend 0..1` mélange entre l'entrée et la sortie du réseau si le résultat est trop lisse.

**Ce que ça donne sur tes photos**, vu à l'œil, comparé au moteur classique : le réseau supprime le bruit
et les mottes de basse fréquence que le moteur classique laisse ; il fait un rendu plus lisse, un peu
« peint ». `scunet-real-gan` ou `--blend 0.7` rendent de la texture. Ni l'un ni l'autre ne peut retrouver
ce que la compression a détruit dans les noirs profonds. À juger sur tes propres photos, pas sur les miennes.

**Coût mesuré** (conteneur de développement, 2 cœurs, pas ton Ryzen) : environ 16 s par tuile de 512 px, soit
285 s pour une photo de 2048 × 1536 (20 tuiles), et 3,3 Gio de mémoire au plus par tuile. Sur 6 cœurs ce sera
plus rapide, mais je ne l'ai pas mesuré. L'annulation prend effet entre deux tuiles.

## Organisation du code

    crates/grain-core      modèle de document (calques, recadrage, historique, composition) — sans interface ni GPU
    crates/grain-io        formats (PNG, JPEG, WebP, TIFF, OpenRaster), tables JPEG, presse-papiers
    crates/grain-denoise   le moteur classique
    crates/grain-nn        réseaux de neurones : ONNX Runtime chargé à l'exécution, tuiles, relevé d'exposition
    crates/grain-cli       binaire `grain`
    crates/grain-app       fenêtre (egui / eframe, Wayland et X11)
    tools/eval             banc d'essai synthétique (Python)
    tools/models           export des modèles en ONNX (embarqué dans `grain models install`)
    tools/gpu              sonde du GPU (Python, ONNX Runtime + plugin WebGPU), sans image
    vendor/egui-winit      egui-winit 0.32.3 corrigé pour Ctrl+V (voir plus haut)
    packaging/             .desktop, icône, PKGBUILD

Le cœur ne dépend d'aucune interface : le même document sert la fenêtre, la ligne de commande et les tests.

## Ce qui a été vérifié, et ce qui ne l'a pas été

Vérifié : 174 tests automatiques, `clippy` sans avertissement, et des parcours de la vraie fenêtre sous
Xvfb (affichage, boîte de débruitage classique et réseau avec le vrai SCUNet, tâche de fond, annuler /
rétablir, outil de recadrage, Ctrl+N, **Ctrl+V et Ctrl+C** avec un faux `xclip` : sans la correction d'egui-winit,
ni l'un ni l'autre n'atteignait le programme). ONNX Runtime 1.29 (pip) avec le crate `ort` 2.0.0-rc.10.
Les tests qui ont besoin d'ONNX Runtime s'ignorent s'il est absent.

**Non vérifié** (l'environnement de développement n'avait ni Sway ni carte graphique) :

- une vraie session Wayland / Sway : focus, mosaïque, redimensionnement de la fenêtre ;
- le presse-papiers sur un vrai compositeur (le code appelle `wl-paste` / `wl-copy`, testés avec des faux ;
  et la touche Ctrl+V a été vérifiée sous X11, pas sous Wayland) ;
- les boîtes Ouvrir / Enregistrer via le portail, et en particulier **qu'elles flottent sous Sway** : la fenêtre
  parente est bien transmise (fonctionnalité `wayland` de `rfd` activée), mais le rattachement par xdg-foreign
  n'a pas pu être observé ici ;
- le GPU **dans Grain** : la sonde Python a tourné sur la RX 5700 XT (× 14,7, écart 3,4·10⁻⁷), mais le code de
  Grain qui charge le plugin a seulement été testé ici sans carte (installation, enregistrement du plugin,
  repli sur le processeur, messages) ; la première exécution sur une vraie carte reste à faire ;
- `grain gpu install` sous Arch (pip `--target` y est censé échapper au verrou « externally managed », non vérifié) ;
- l'export des modèles sur ta machine (il a été fait ici avec torch 2.15) et l'ONNX Runtime d'Arch (testé avec
  celui de pip, 1.29 et 1.31) ;
- le glisser-déposer d'un fichier sur la fenêtre ;
- le `PKGBUILD` (écrit sans `makepkg`) ;
- les temps complets sur un Ryzen 5 2600 : seule une tuile a été mesurée sur ta machine (9,0 s au processeur,
  0,6 s au GPU) ; les autres chiffres de ce document viennent d'un conteneur à 2 cœurs.

## Ce qui manque

- GPU : un seul graphe à la fois, tuile fixe de 512 px ; pas de passe classique (déblocage JPEG, relevé) sur le GPU,
  elles restent sur le processeur.
- NAFNet, FBCNN et d'autres modèles : le chargeur est générique (`--engine fichier.onnx`), mais je n'ai
  validé que SCUNet.
- Packaging : seul un `PKGBUILD` brouillon existe ; la licence n'est pas choisie.
- Pas de sélection libre, de pinceau ni de texte : c'est un outil de recadrage, de calques et de débruitage.
