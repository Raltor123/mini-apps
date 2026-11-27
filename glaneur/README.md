# Glaneur

Chercher sur YouTube et télécharger une vidéo, ou **seulement son son en
MP3** (seul le flux audio est téléchargé : bien moins de données), en
gardant au besoin un seul passage. Pour une musique, les métadonnées (titre,
artiste, album, date, piste, genre, pochette) sont cherchées sur Deezer et
proposées de la plus probable à la moins probable, le choix restant libre.

Sur ordinateur (Linux) et sur téléphone Android, avec la même interface :
en deux colonnes sur un grand écran, en onglets sur un petit.

## Dépendances

Glaneur télécharge avec [yt-dlp](https://github.com/yt-dlp/yt-dlp), le seul
outil qui suit de près les changements de YouTube, et ffmpeg (conversion en
MP3, coupe, assemblage de la vidéo). YouTube cache aussi certains flux
derrière des défis en JavaScript : yt-dlp les résout avec un moteur
JavaScript (deno, ou node, bun, QuickJS) et un script, `yt-dlp-ejs`.

| Outil         | Rôle                                         | Obligatoire |
|---------------|----------------------------------------------|-------------|
| `yt-dlp`      | recherche, informations, téléchargement      | oui         |
| `ffmpeg`      | MP3, vidéo + son, coupes (fournit `ffplay`)  | oui         |
| deno ou node  | moteur JavaScript pour les défis de YouTube  | recommandé  |
| `yt-dlp-ejs`  | le script qui résout ces défis               | recommandé  |
| `ffplay`      | écouter / regarder pour choisir la coupe     | non         |
| `xdg-desktop-portal` (+ un backend, `-gtk` convient) | choisir un dossier | non |

Glaneur prend deno s'il est là (yt-dlp l'active d'office), sinon node, bun
ou QuickJS (`qjs`). Si `yt-dlp-ejs` n'est pas installé, le réglage « Laisser
yt-dlp récupérer sur GitHub son solveur » le lui fait télécharger (option
`--remote-components ejs:github` de yt-dlp, désactivée par défaut) ; sans
l'un ni l'autre, les téléchargements marchent souvent quand même, mais
certains formats peuvent manquer.

yt-dlp doit être **récent** : YouTube change souvent, une version de plus de
quelques mois finit par ne plus marcher.

```sh
# Arch Linux : tout est dans les dépôts
sudo pacman -S yt-dlp yt-dlp-ejs ffmpeg deno

# Fedora : pas de paquet yt-dlp-ejs (activer le réglage ci-dessus au besoin)
sudo dnf install yt-dlp ffmpeg nodejs

# Debian 13 / Ubuntu : le yt-dlp des dépôts est trop ancien et
# yt-dlp-ejs n'y est pas ; pipx installe les deux, à jour
sudo apt install pipx ffmpeg nodejs
pipx install 'yt-dlp[default]'      # se met à jour : pipx upgrade yt-dlp
# (ou, sous Debian 13 : sudo apt install -t trixie-backports yt-dlp)
```

Sous Fedora, le `ffmpeg-free` des dépôts suffit. Il n'a pas libx264 : une
vidéo coupée exactement est alors réencodée avec libopenh264, moins
efficace (fichier plus lourd à qualité égale). Le `ffmpeg` de
[RPM Fusion](https://rpmfusion.org) a libx264 :
`sudo dnf swap ffmpeg-free ffmpeg --allowerasing`.

Pour compiler : Rust 1.88 ou plus (celui de Debian 13 est trop ancien :
prendre [rustup](https://rustup.rs)), et pour egui :

```sh
sudo pacman -S rust wayland libxkbcommon                       # Arch
sudo dnf install rust cargo wayland-devel libxkbcommon-devel    # Fedora
sudo apt install libwayland-dev libxkbcommon-dev               # Debian, Rust par rustup.rs
```

## Installation

```sh
make                 # compile
make run             # lance (ARGS="recherche ou lien")
make install         # installe dans ~/.local (aucun droit root)
make uninstall
```

## Utilisation

```sh
glaneur                                   # fenêtre vide
glaneur stromae alors on danse            # lance la recherche
glaneur 'https://youtu.be/VHoT4N43jK8'    # ouvre la vidéo
glaneur --mp3 'https://youtu.be/VHoT4N43jK8'   # télécharge son MP3
glaneur --mp3 'https://www.youtube.com/playlist?list=…'   # tous les MP3
glaneur 'https://www.youtube.com/playlist?list=…'
```

**La barre** prend des mots à chercher, ou un lien : vidéo (`watch`,
`youtu.be`, `shorts`, YouTube Music), playlist, chaîne, et même d'autres
sites que yt-dlp connaît. Un lien de vidéo vu dans une playlist
(`watch?v=…&list=…`) ouvre la vidéo et propose d'ouvrir toute la playlist.

**La liste** montre les vidéos avec leur miniature, durée, chaîne et vues.
« Plus de résultats » en bas en demande d'autres. Sur chaque ligne, **MP3**
télécharge le son tout de suite ; **Vidéo** (ou un clic sur la ligne) ouvre
le panneau de la vidéo, où l'on choisit la qualité avant de télécharger.

**Playlists** : toutes les vidéos arrivent cochées ; « ⬇ N MP3 » ou
« ⬇ N vidéos » (avec la qualité choisie à côté) les met toutes dans la
file. Les cases servent aussi pour une recherche.

On télécharge d'abord le **fichier entier**, dans un dossier de travail
(`~/.local/share/glaneur/staging`, privé sur le téléphone) ; la coupe et
les métadonnées se règlent ensuite, dans le panneau du téléchargement (un
clic sur une ligne des téléchargements le rouvre), puis **Valider** range
le fichier dans son dossier (Musique…) :

- **Passage à garder** : une barre avec la forme d'onde du son (calculée
  par ffmpeg une fois le fichier là), la tête de lecture et deux poignées
  (début et fin), plus, quand YouTube les connaît, les « moments les plus
  revus » en fond et les chapitres. Le bouton **Plus revus** (en bas à
  droite de la barre, seulement s'ils existent) les passe devant, le son
  restant en fond ; un second clic revient au son. Un seul bouton ▶ / ⏸ (ou la barre d'espace) joue le fichier
  jusqu'à la fin du passage gardé (`ffplay` : sans fenêtre pour un MP3,
  dans une fenêtre pour une vidéo) ; ⏮ (ou Origine) ramène la tête de
  lecture au début du passage gardé. Un clic sur la barre (ou la glisser hors
  des poignées) déplace la tête de lecture ; glisser une poignée ne déplace
  qu'elle. Les temps de début et de fin se règlent en les glissant à gauche ou à
  droite (Maj : plus finement), ou se tapent après un clic (`1:23`, `83`,
  `1:02:03.5`) ; ⇤ / ⇥
  mettent le début ou la fin à la tête de lecture, et un chapitre se prend d'un coup.
- **Métadonnées** (MP3) : Glaneur devine l'artiste et le titre (d'après le
  titre de la vidéo, sans les « (Official Video) », « [Clip officiel] »…,
  et la chaîne), interroge Deezer de plusieurs façons et classe les morceaux
  trouvés : ressemblance du titre et de l'artiste, durée, popularité, et une
  pénalité pour une autre version (live, remix, reprise…) ou un invité
  absent de la vidéo. Au téléchargement, le plus probable est pris s'il est
  assez sûr (sinon le titre de la vidéo) ; on peut en prendre un autre,
  chercher autrement, ou s'en tenir à la vidéo, puis tout modifier à la main.
  Une musique reconnue est signalée (« ♫ Reconnue : … »).
- **Fondus** d'entrée et de sortie : leur durée se glisse ou se tape (0 :
  aucun), au plus la moitié du passage chacun. Ils se voient en direct sur
  la barre (rampes, forme d'onde atténuée) et s'entendent à l'écoute dans
  le passage gardé, même modifiés en pleine lecture. Un fondu
  réencode le son (MP3 en VBR ~190 kb/s, AAC pour une vidéo, l'image
  restant copiée).
- **Valider** (ou **Valider et suivant**, Ctrl+Entrée) coupe le fichier,
  applique les fondus, réécrit ses étiquettes, le renomme et le range ;
  **Tout valider** range tels quels tous ceux qui attendent. Un fichier
  rangé se modifie encore (**Enregistrer**), sur place. Le réglage
  « Ranger les téléchargements tout de suite » saute la validation.
  Un MP3 se coupe sans être réencodé (aucune perte, à 26 ms près) ; une vidéo est réencodée en H.264
  pour une coupe exacte (plus lent ; un réglage permet de couper sans
  réencoder, sur l'image clé précédente). Le fichier entier est gardé de
  côté (dans `~/.cache/glaneur`) tant que le téléchargement est dans la
  liste : on peut recouper autrement, ou tout garder à nouveau.

**Nom du fichier** : modifiable dans le panneau (enregistré avec le reste).
Pour un MP3, il suit « Artiste - Titre » tant qu'on ne le change pas ; ↺
l'y ramène.

Le MP3 est nommé `Artiste - Titre.mp3` (sans écraser un fichier existant)
et étiqueté en ID3v2.3 avec la pochette (1000 × 1000 de Deezer, sinon la
miniature YouTube) et le lien de la vidéo.

**Téléchargements** (en bas) : avancement, débit et temps restant ; annuler,
réessayer, ouvrir le fichier ou son dossier ; « à valider » marque ceux qui
ne sont pas encore rangés (✕ les supprime). La liste est gardée
(`~/.local/share/glaneur/downloads.json`) : après une fermeture, on
retrouve ses téléchargements, pour changer leurs métadonnées ou leur
coupe ; ceux qui n'étaient pas finis reprennent.

**Toute une série** (une playlist…) se règle un morceau après l'autre :
◀ / ▶ en haut du panneau (ou Page préc. / Page suiv.) passent au
téléchargement précédent ou suivant, et **Enregistrer et suivant**
(Ctrl+Entrée) enregistre puis ouvre le suivant (**Suivant** s'il n'y a rien
à changer). Les MP3 dont le morceau n'a pas été reconnu avec certitude sont
marqués « ⚠ à vérifier » : **⚠ Vérifier** les ouvre l'un après l'autre.

**Réglages** (⚙) : dossiers des MP3 et des vidéos (par défaut ceux de
`~/.config/user-dirs.dirs`, sinon `~/Music` et `~/Videos` ; à taper, ou à
choisir avec « … »), qualité vidéo, téléchargements simultanés, coupes exactes, métadonnées
automatiques, solveur de yt-dlp, langue. Ils sont dans
`~/.config/glaneur/settings.json`.

Sur un écran étroit (fenêtre réduite, puis téléphone), l'interface passe en
onglets : Liste, Vidéo, Téléchargements.

## Téléphone Android

L'appli embarque tout ce qu'il faut : Python, yt-dlp, QuickJS (pour les
défis de YouTube) et ffmpeg, précompilés pour Android par
[youtubedl-android](https://github.com/yausername/youtubedl-android) (le
projet derrière l'appli Seal) et récupérés sur Maven Central. L'APK pèse
environ 55 Mo (arm64).

Pour la construire, il faut le SDK et le NDK Android (comme pour
cartographer : `sdkmanager "platforms;android-35" "build-tools;37.0.0"
"ndk;<version>"`), Java 17 et `cargo install cargo-ndk`, plus `rustup
target add aarch64-linux-android`.

```sh
make vendor          # Python, yt-dlp, QuickJS et ffmpeg (Maven Central, SHA-1 vérifiés)
make apk             # → target/apk/glaneur.apk
make phone           # installe par adb sur le téléphone branché, et lance
make serve-apk       # ou : à installer depuis le navigateur du téléphone (Wi-Fi)
make logcat          # journal de l'appli
```

Les binaires récupérés vont dans `glaneur-android/vendor/`, jamais dans le
dépôt.

Sur le téléphone :

- **Partager** un lien depuis l'appli YouTube (ou ailleurs) vers Glaneur
  l'ouvre directement ; on peut aussi le coller dans la barre (un toucher
  sur un champ ouvre la saisie d'Android : clavier, accents, dictée,
  coller).
- Les MP3 vont dans `Music/Glaneur`, les vidéos dans `Movies/Glaneur`
  (stockage interne), visibles des applis de musique, de VLC… Les réglages
  en choisissent d'autres avec le sélecteur de dossier d'Android : un
  dossier du stockage interne où Android laisse l'appli écrire (Music,
  Download, Movies… et leurs sous-dossiers ; pas une carte SD ni le
  cloud, yt-dlp et ffmpeg ayant besoin d'un vrai chemin).
- Au premier lancement, Python et ffmpeg sont décompressés (moins d'une
  seconde). yt-dlp **se met à jour depuis l'appli** (« Mettre à jour
  yt-dlp », dans un bandeau quand il a plus de 60 jours, et dans les
  réglages) : YouTube refuse vite les versions anciennes (erreur 403).
- L'écoute passe par le lecteur d'Android (le son seul, même pour une
  vidéo) ; les fondus s'y entendent aussi.
- Les téléchargements continuent l'appli en arrière-plan (écran éteint,
  autre appli) : un service Android, avec sa notification « Glaneur : N
  téléchargements », l'empêche d'être suspendue. Fermer l'appli depuis
  les applis récentes les arrête : ils reprennent au lancement suivant.

## Organisation

| Dossier           | Rôle                                                                   |
|-------------------|------------------------------------------------------------------------|
| `glaneur-core`    | Sans interface : liens, yt-dlp, Deezer et classement, étiquettes ID3   |
| `glaneur-ui`      | L'interface egui, commune au bureau et au téléphone                    |
| `glaneur-desktop` | Le programme `glaneur` : chemins, dossiers, `ffplay`, `xdg-open`        |
| `glaneur-android` | L'appli Android : moteur embarqué, Java (saisie, lecture, partage), APK |

```sh
make test            # tests unitaires
make test-online     # essais réels (réseau) : téléchargement, Deezer, coupe, étiquettes
cargo run -p glaneur-core --example probe -- meta 'https://youtu.be/VHoT4N43jK8'
```

`examples/probe.rs` essaie le cœur en ligne de commande (`search`,
`resolve`, `meta`, `mp3`, `deezer`). `GLANEUR_SCREENSHOT=capture.png glaneur …`
enregistre une capture de la fenêtre au bout de quelques secondes
(`GLANEUR_SCREENSHOT_AFTER`), puis quitte.
