# Cartographer

Des plans hors ligne pour les lieux où le GPS ne capte pas (bâtiments,
souterrains) : on prépare sur l'ordinateur le **graphe** des passages
(carrefours, salles, couloirs), avec des notes et l'orientation du nord
magnétique, puis on l'envoie au téléphone pour le consulter sur le terrain.

Pas de GPS ni de coordonnées géographiques : les positions sont en
« unités de plan » (à terme, les pixels de l'image de la carte).

> État : premier jalon. Éditeur de graphe sur ordinateur, consultation sur
> Android, envoi par Wi-Fi (ou adb). À venir : cartes images très lourdes (tuiles et
> niveaux de détail), boussole, photos, localisation par les angles des
> couloirs.

## Organisation

| Dossier          | Rôle                                                                     |
|------------------|--------------------------------------------------------------------------|
| `carto-core`     | Modèle : plan, nœuds, passages, notes, caps magnétiques, fichier `.cartograph` |
| `carto-tiles`    | Tuiles à plusieurs niveaux de détail pour les très grandes cartes (`.cartotiles`) |
| `carto-ui`       | Vue du plan (egui) et langue, communes au bureau et au téléphone         |
| `carto-desktop`  | Appli de bureau `cartographer` : éditeur et envoi au téléphone           |
| `carto-android`  | Appli Android (NativeActivity + egui), et un aperçu sur ordinateur       |

Un plan est un petit fichier JSON `*.cartograph`. Sur le téléphone, l'appli
lit ceux du dossier `/sdcard/Android/data/org.miniapps.cartographer/files/plans`,
où elle reçoit les envois de l'ordinateur (et où `adb` peut aussi écrire).

## Appli de bureau

```sh
make                 # compile
make run             # lance (ARGS=fichier.cartograph pour ouvrir un plan)
make install         # installe dans ~/.local
```

Outils : **Sélection** (S), **Nœud** (N), **Passage** (P : cliquer les nœuds
ou le vide l'un après l'autre trace un chemin ; Échap ou clic droit pour
s'arrêter), **Note** (T). Le panneau de droite règle le nom du plan, la
direction du nord, et l'élément sélectionné ; pour un nœud, il liste le cap
magnétique de chaque sortie.

**Sélection multiple** (outil Sélection) : Ctrl+clic ajoute ou retire un
élément, Maj+glisser trace un rectangle de sélection, un double-clic sur un
passage sélectionne **tout le chemin** jusqu'aux carrefours. On peut alors
changer le type de tous les passages d'un coup, tout déplacer en glissant
l'un des éléments, ou tout supprimer. Échap défait une chose à la fois : le
tracé en cours, puis la sélection, puis revient à l'outil Sélection.

**Relier des chemins** : avec l'outil Passage (ou Nœud), cliquer sur un
passage existant le coupe par un nouveau nœud, auquel le tracé se raccorde.

**Types de passages** : galerie (trait plein), passage bas (tirets), chatière
(pointillés), escalier (barres transversales), puits / échelle (échelle),
inondé (ondulation bleue), muré / condamné (tirets rouges et croix). Avec
l'outil Passage, le type choisi dans la barre d'outils s'applique aux
passages tracés ; celui d'un passage existant se change dans son panneau.

**Salles** : un nœud peut être un simple croisement, une **salle ronde**
(rayon réglable, ou poignée à glisser sur la carte) ou une **salle à
contour** : « Retracer le contour », puis cliquer les points autour de la
salle ; Entrée ou un clic sur le premier point referme le contour, Échap
annule. La salle sélectionnée, ses points se déplacent à la souris ; un clic
sur un côté du contour ajoute un point, un clic droit sur un point le
retire. Cliquer dans la salle la sélectionne.

**Entrées** : un passage part du centre de la salle, ou d'un point de son
contour (son entrée, marquée d'un petit carré) : passage sélectionné, glisser
son extrémité ronde sur un point du contour (ailleurs : retour au centre). Avec
l'outil Passage, cliquer directement sur un point du contour y fait entrer le
passage ; cliquer ailleurs sur le mur y crée un point qui devient l'entrée
(de même en lâchant l'extrémité d'un passage sur le mur). Les caps des
sorties partent de l'entrée. Le nom d'une salle s'affiche en son milieu, et
son nœud y est placé quand on termine le contour.

**Image de fond** : « Choisir une image… » (PNG, JPEG) place la carte sous le
graphe ; les coordonnées du plan sont ses pixels. Position et échelle
permettent de caler une image sur un graphe déjà dessiné. Le plan garde le
nom de l'image si elle est dans le même dossier que lui, sinon son chemin.

**Très grandes cartes** : l'image est automatiquement découpée en tuiles à
plusieurs niveaux de détail, dans `<image>.cartotiles` à côté d'elle (barre
de progression dans le panneau, refait si l'image change). L'image est lue en
flux, sans jamais être entière en mémoire : une carte PNG de 34 000 × 24 000 px
(816 Mpx) se découpe en 4 s environ avec 140 Mo de mémoire. À l'affichage,
seules les tuiles visibles sont chargées, au niveau adapté au zoom. Sans
interface : `cartographer --tile carte.png`. Les PNG entrelacés ne sont pas
pris en charge pour le découpage (les ré-enregistrer sans entrelacement).

| Touche(s)                  | Action                                  |
|----------------------------|-----------------------------------------|
| Ctrl+O / Ctrl+S / Ctrl+Maj+S | Ouvrir / enregistrer / enregistrer sous |
| Ctrl+E                     | Envoyer au téléphone                    |
| Ctrl+Z / Ctrl+Maj+Z        | Annuler / rétablir                      |
| Suppr                      | Supprimer la sélection                  |
| Origine                    | Recadrer sur tout le plan               |
| Molette, clic milieu/droit | Zoomer, déplacer la vue                 |

**Envoyer au téléphone** (Ctrl+E) cherche les téléphones joignables et
les liste par leur nom ; on choisit celui qui reçoit le plan :

- **par le Wi-Fi**, sans adb ni mode développeur, les téléphones dont
  l'appli est ouverte et **« Visible sur le réseau »** (dans ses réglages,
  qui donnent aussi leur nom). L'ordinateur les cherche parmi ses voisins
  (même /24, port TCP 38741 : une connexion sortante, rien à ouvrir dans
  son pare-feu), ainsi qu'aux adresses de `~/.config/cartographer/phone`
  (une par ligne : celles des téléphones déjà servis, ou à écrire à la main
  si le téléphone n'est pas trouvé, réseau plus large par exemple). Le
  téléphone **demande d'accepter** le plan ; s'il en a déjà un du même nom,
  on choisit de le **remplacer** (ses notes de terrain sont gardées) ou de
  **garder les deux** (la copie est numérotée : « Plan 2 », avec sa carte
  si une carte du même nom est déjà là). L'avancement s'affiche dans la
  barre d'état des deux côtés ;
- **par `adb`**, les téléphones connectés (USB ou débogage sans fil) : copie
  directe, sans demande.

La case **« avec la carte »** envoie aussi la carte : ses tuiles (ou
l'image elle-même si elle est petite et pas encore découpée) ; décochée,
seul le graphe (quelques Ko) part, sans référence à la carte. Sans
interface : `cartographer --send plan.cartograph [--no-image] [--to <téléphone>]`
(`--to` : nom, adresse ou numéro de série adb ; facultatif s'il n'y a
qu'un téléphone).

La langue (français / anglais) se choisit dans les réglages (bouton ⚙ en
haut à droite) ; le choix est retenu dans `~/.config/cartographer/language`.

## Appli Android

### Préparer la machine (une fois)

```sh
sudo dnf install android-tools java-25-openjdk-devel   # adb, JDK (pour apksigner)
rustup target add aarch64-linux-android                # + x86_64-linux-android pour l'émulateur
cargo install cargo-ndk
```

SDK Android en ligne de commande dans `~/Android/Sdk` : télécharger les
« command-line tools » sur <https://developer.android.com/studio#command-line-tools-only>,
les décompresser dans `~/Android/Sdk/cmdline-tools/latest`, puis :

```sh
~/Android/Sdk/cmdline-tools/latest/bin/sdkmanager --licenses
~/Android/Sdk/cmdline-tools/latest/bin/sdkmanager "platform-tools" \
    "platforms;android-35" "build-tools;37.0.0" "ndk;30.0.16248370"
```

### Téléphone

Le mode développeur ne sert qu'à `make phone` et `make logcat` : sans lui,
l'appli s'installe avec `make serve-apk` et reçoit les plans par le Wi-Fi
(réglage « Visible sur le réseau »).

Pour adb : activer les options développeur (Paramètres → À propos du téléphone →
Informations sur le logiciel → toucher 7 fois « Numéro de version »).

**Sans fil** (Android 11+, même réseau Wi-Fi ; conseillé si la liaison USB
est instable) : Options de développement → **Débogage sans fil** → « Associer
l'appareil avec un code d'association », puis :

```sh
adb pair <ip>:<port d'association> <code>     # une seule fois
adb connect <ip>:<port>                       # port affiché sur l'écran « Débogage sans fil »
```

Ensuite `adb` retrouve en général le téléphone tout seul sur le réseau. S'il
apparaît deux fois dans `adb devices` (connexion manuelle + détection
automatique), `adb disconnect <ip>:<port>` retire le doublon.

**Par USB** : activer **Débogage USB**, brancher le téléphone (directement sur
le PC de préférence, sans hub) et accepter l'invite d'autorisation.

Dans les deux cas, `adb devices` doit montrer le téléphone en état `device`.

### Construire et lancer

```sh
make apk             # → target/apk/cartographer.apk
make serve-apk       # construit et sert l'APK en Wi-Fi (installation sans adb)
make phone           # construit, installe par adb sur le téléphone et lance
make logcat          # journal de l'appli (adb)
make preview         # interface du téléphone dans une fenêtre de bureau
```

**Installer sans adb ni mode développeur** : `make serve-apk` affiche une
adresse (`http://<ip du PC>:8080/cartographer.apk`, et un QR code si
`qrencode` est installé). L'ouvrir dans le navigateur du téléphone, sur le
même Wi-Fi, télécharger puis ouvrir le fichier ; la première fois, Android
demande d'autoriser le navigateur à installer des applis (et Play Protect
peut avertir d'une appli inconnue : « Installer quand même »). Le port doit
être ouvert dans le pare-feu de l'ordinateur pour le réseau local
(`PORT=…` pour en choisir un autre). Ctrl+C arrête le serveur.

Une mise à jour s'installe par-dessus l'appli existante en gardant ses
plans et notes, tant que l'APK est signé avec la même clé
(`~/.android/debug.keystore`, à sauvegarder) : avec une autre clé, il faut
désinstaller l'appli, ce qui efface ses fichiers.

Sur le téléphone :

- la liste en haut choisit le plan, « Recadrer » montre tout le plan,
  l'engrenage ouvre les réglages : langue, animations (déplacements et
  rotations, ou immédiats), rotation aimantée ou libre, carte affichée ou
  non à l'ouverture d'un plan, réception par Wi-Fi (« Visible sur le
  réseau », désactivé par défaut ; nom du téléphone vu par l'ordinateur,
  par défaut celui donné dans les paramètres d'Android), liste des plans,
  légende des passages, état de la boussole ;
- **supprimer un plan** : la corbeille à côté de son nom, dans les
  réglages, après confirmation. Ses notes de terrain et leurs photos
  partent avec lui, ainsi que sa carte si aucun autre plan ne s'en sert ;
- **ouvrir une carte sans l'ordinateur** : « Ouvrir une image de carte… »
  (en bas de la liste des plans) choisit une image rangée sur le téléphone
  (stockage, carte SD, clé USB). Un PNG est lu en flux, même immense
  (50 000 × 50 000 px) : il est découpé en tuiles une fois pour toutes dans
  le dossier des plans, puis un plan vide est créé avec cette carte en fond
  (on peut y poser des notes). La mémoire utilisée est bornée selon celle
  du téléphone (1/32, entre 48 et 192 Mo : les tuiles sont plus petites
  s'il le faut) et un cœur reste libre pour l'interface. Un bandeau montre
  l'avancement et le temps restant, avec « Annuler » ; l'écran reste
  allumé pendant le découpage. Si l'appli est fermée en cours de route, le
  fichier entamé est supprimé au lancement suivant. Les autres formats
  (JPEG...) sont décodés en entier : ils sont refusés au-delà de ce que la
  mémoire permet (convertir en PNG) ;
- un doigt déplace la carte, deux doigts zooment et la **tournent** (avec
  des crans : le nord s'aimante sur les huit directions, tous les 45° ;
  désactivable dans les réglages) ;
- toucher un nœud (ou l'intérieur d'une salle) affiche sa description et le
  cap de chaque sortie ;
- en haut à gauche de la carte, des petits boutons affichent ou masquent :
  la carte (si le plan a son image), le graphe (nœuds, passages et salles ;
  masqué, il ne se touche plus, mais les résultats d'une recherche restent
  surlignés), les textes (« T » :
  noms des nœuds et des passages) et les annotations (bulle : notes et
  leurs pastilles ; masquées, elles ne se touchent plus) ;
- la **rose des vents** (en haut à droite) suit la boussole du téléphone :
  l'aiguille rouge montre le vrai nord magnétique, le repère bleu sur son
  bord le nord du plan, et le nombre dessous est le cap vers lequel pointe
  le haut du téléphone (ou l'appareil photo s'il est tenu droit). Un **appui long**
  dessus **oriente la carte selon la boussole** (cercle bleu), en continu ;
  un simple appui **remet le nord du plan en haut**, ou, si la carte suit la
  boussole, arrête de la suivre (la carte garde son orientation). Tourner la
  carte à la main arrête aussi le suivi ;
- **choisir un endroit** : toucher la carte dans le vide y pose une épingle
  (toucher ailleurs la déplace, la toucher l'annule) ; toucher un nœud le
  sélectionne (le retoucher annule). Quand quelque chose est sélectionné,
  toucher le vide défait seulement la sélection, sans poser d'épingle ;
- **notes de terrain** : une fois un endroit ou un nœud choisi, le bouton
  rond « + » crée une note à l'épingle, ou **rattachée au nœud** (pastille
  sur le nœud, notes listées dans son détail). On saisit son texte au
  clavier Android et on y joint des **photos** (appareil photo ou galerie).
  Les notes sont rangées à part du plan (`<plan>.cartograph.notes`, photos
  dans `photos/`) : un nouvel envoi du plan depuis l'ordinateur ne les
  efface pas ;
- **recherche** (loupe en haut), dans un panneau en bas, la carte restant
  visible :
  - **Mot** : cherche dans les noms, descriptions et notes, sans tenir
    compte des majuscules, accents, ponctuation ni des fautes de frappe
    (« apero » trouve « Salle de l'apéro ») ; la carte va au premier
    résultat, les autres sont listés ;
  - **Graphe** : ajoutez chaque couloir du carrefour où vous êtes, en
    visant avec le téléphone (« + cap ») ou en saisissant l'angle lu sur
    une boussole. Les endroits du plan qui correspondent sont numérotés en
    direct sur la carte. Tant que le carrefour n'est pas validé, les
    endroits qui ont plus de couloirs restent proposés (on ne les a peut-être
    pas tous vus) ; « Tous les couloirs sont là » exige le nombre exact. Toucher un couloir du schéma propose **Y aller**
    ou **Supprimer** : en y allant, le schéma se recentre sur le carrefour
    suivant, qui contient déjà le couloir par lequel on arrive (le toucher
    propose de **revenir**). Le couloir d'arrivée doit être le passage
    réellement emprunté, même s'il tourne en chemin ; le chemin parcouru
    par le résultat choisi est surligné sur la carte. Mode « Relatif » si
    la boussole n'est pas fiable : seule compte la disposition des couloirs
    entre eux, orientée par le couloir d'arrivée ;
- si la boussole est imprécise, l'appli propose de décrire un 8 avec le
  téléphone. En souterrain ou près de structures métalliques, le champ
  magnétique peut être faussé : à garder en tête avant de se fier au cap ;
- le bouton retour ferme les réglages, puis la sélection, puis met l'appli
  en arrière-plan (la boussole se coupe alors d'elle-même).

L'appli reste en portrait : le cap est celui du haut de l'écran.

`make preview` ouvre l'interface du téléphone sur l'ordinateur, avec une
boussole simulée (← / →, Maj pour aller plus vite). Sans Java, le texte des
notes se saisit directement et les photos ne sont pas disponibles.
`PREVIEW_VISIBLE="Nom" make preview` le rend visible sur le réseau sous ce
nom, pour essayer l'envoi depuis l'appli de bureau.

L'APK contient un peu de Java (`carto-android/android/java`, compilé par
`javac` et `d8`) : `MainActivity` étend la `NativeActivity` pour les boîtes
de saisie (clavier Android, accents, dictée) et les photos. Les photos sont
ré-encodées en JPEG (3000 px au plus, orientation appliquée), ce qui règle
aussi le format HEIC des appareils Samsung.

L'APK est construit sans Gradle (`carto-android/build-apk.sh` : cargo-ndk,
aapt2, zipalign, apksigner) et signé avec la clé de débogage
`~/.android/debug.keystore`.
