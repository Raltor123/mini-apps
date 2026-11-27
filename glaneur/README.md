# Glaneur

Chercher sur YouTube et télécharger une vidéo, ou **seulement son son en
MP3** (seul le flux audio est téléchargé : bien moins de données), en
gardant au besoin un seul passage. Pour une musique, les métadonnées (titre,
artiste, album, date, piste, genre, pochette) sont cherchées sur Deezer et
proposées de la plus probable à la moins probable, le choix restant libre.

> État : appli de bureau (Linux). L'appli Android viendra ensuite, avec la
> même interface (`glaneur-ui` s'adapte déjà aux écrans étroits).

## Dépendances

Glaneur télécharge avec [yt-dlp](https://github.com/yt-dlp/yt-dlp), le seul
outil qui suit de près les changements de YouTube, et ffmpeg (conversion en
MP3, coupe, assemblage de la vidéo). YouTube cache aussi certains flux
derrière des défis en JavaScript : yt-dlp les résout avec un moteur
JavaScript (deno, ou node, bun, QuickJS) et un script, `yt-dlp-ejs`.

| Outil         | Rôle                                         | Obligatoire |
|---------------|----------------------------------------------|-------------|
| `yt-dlp`      | recherche, informations, téléchargement      | oui         |
| `ffmpeg`      | MP3, coupes, vidéo + son (fournit `ffplay`)  | oui         |
| deno ou node  | moteur JavaScript pour les défis de YouTube  | recommandé  |
| `yt-dlp-ejs`  | le script qui résout ces défis               | recommandé  |
| `ffplay`      | écouter le passage avant de couper           | non         |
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

Sous Fedora, le `ffmpeg-free` des dépôts suffit pour les MP3 et les vidéos
entières ; mais sans encodeur libx264, une vidéo **coupée exactement** est
réencodée en MPEG-4 part 2 (moins bon, moins bien lu). Le `ffmpeg` de
[RPM Fusion](https://rpmfusion.org) l'a :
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
glaneur 'https://www.youtube.com/playlist?list=…'
```

**La barre** prend des mots à chercher, ou un lien : vidéo (`watch`,
`youtu.be`, `shorts`, YouTube Music), playlist, chaîne, et même d'autres
sites que yt-dlp connaît. Un lien de vidéo vu dans une playlist
(`watch?v=…&list=…`) ouvre la vidéo et propose d'ouvrir toute la playlist.

**La liste** montre les vidéos avec leur miniature, durée, chaîne et vues.
« Plus de résultats » en bas en demande d'autres. Sur chaque ligne, **MP3**
et **Vidéo** téléchargent tout de suite ; un clic ouvre la **fiche**.

**Playlists** : toutes les vidéos arrivent cochées ; « ⬇ N MP3 » ou
« ⬇ N vidéos » les met toutes dans la file. Les cases servent aussi pour
une recherche.

**La fiche** d'une vidéo :

- **Format** : MP3 (son seul) ou vidéo MP4 (H.264 et AAC à résolution
  égale, lisible partout), avec sa qualité maximale.
- **Ne garder qu'un passage** : glisser les poignées de la barre (ou tout le
  passage par son milieu), taper les temps (`1:23`, `83`, `1:02:03.5`), ou
  prendre un chapitre. En fond, les « moments les plus revus » de YouTube.
  ▶ écoute quelques secondes au début ou à la fin du passage (avec
  `ffplay`). Seul le passage est téléchargé, coupé exactement (pour la
  vidéo, la coupe exacte réencode : c'est plus lent ; un réglage permet de
  couper au plus près sans réencoder).
- **Métadonnées** (MP3) : Glaneur devine l'artiste et le titre (d'après le
  titre de la vidéo, sans les « (Official Video) », « [Clip officiel] »…,
  et la chaîne), interroge Deezer de plusieurs façons et classe les morceaux
  trouvés : ressemblance du titre et de l'artiste, durée (de la vidéo ou du
  passage gardé), popularité, et une pénalité pour une autre version
  (live, remix, reprise…) ou un invité absent de la vidéo. Le plus probable
  est choisi s'il l'est assez, avec sa note ; on peut en prendre un autre,
  chercher autrement, ou s'en tenir à la vidéo, puis tout modifier à la main.
  Une musique reconnue est signalée (« ♫ Reconnue : … »).

Le MP3 est nommé `Artiste - Titre.mp3` (sans écraser un fichier existant)
et étiqueté en ID3v2.3 avec la pochette (1000 × 1000 de Deezer, sinon la
miniature YouTube) et le lien de la vidéo.

**Téléchargements** (en bas) : avancement, débit et temps restant ; annuler,
réessayer, ouvrir le fichier ou son dossier. Les téléchargements rapides
(boutons d'une ligne, playlists) prennent le morceau Deezer le plus
probable s'il est assez sûr, sinon le titre de la vidéo ; **Métadonnées…**
permet après coup d'en choisir un autre : les étiquettes sont réécrites et
le fichier renommé.

**Réglages** (⚙) : dossiers des MP3 et des vidéos (par défaut ceux de
`~/.config/user-dirs.dirs`, sinon `~/Music` et `~/Videos`), format proposé,
qualité vidéo, téléchargements simultanés, coupes exactes, métadonnées
automatiques, solveur de yt-dlp, langue. Ils sont dans
`~/.config/glaneur/settings.json`.

Sur un écran étroit (fenêtre réduite, puis téléphone), l'interface passe en
onglets : Liste, Vidéo, Téléchargements.

## Organisation

| Dossier           | Rôle                                                                   |
|-------------------|------------------------------------------------------------------------|
| `glaneur-core`    | Sans interface : liens, yt-dlp, Deezer et classement, étiquettes ID3   |
| `glaneur-ui`      | L'interface egui, commune au bureau et au futur téléphone              |
| `glaneur-desktop` | Le programme `glaneur` : chemins, dossiers, `ffplay`, `xdg-open`        |

```sh
make test            # tests unitaires
make test-online     # essais réels (réseau) : téléchargement coupé, Deezer, étiquettes
cargo run -p glaneur-core --example probe -- meta 'https://youtu.be/VHoT4N43jK8'
```

`examples/probe.rs` essaie le cœur en ligne de commande (`search`,
`resolve`, `meta`, `mp3`). `GLANEUR_SCREENSHOT=capture.png glaneur …`
enregistre une capture de la fenêtre au bout de quelques secondes
(`GLANEUR_SCREENSHOT_AFTER`), puis quitte.
