# Distantlens

La caméra du téléphone comme **webcam de l'ordinateur**, par le Wi-Fi (ou
par adb) : l'image arrive dans une caméra virtuelle (`/dev/videoN`, avec
v4l2loopback) que n'importe quelle appli voit comme une vraie webcam
(navigateur, visioconférence, OBS…).

Le téléphone s'annonce sur le réseau sous son nom, et **rien ne part sans
son accord** : il demande d'accepter chaque connexion de l'ordinateur.
Les réglages du flux se font sur le téléphone : caméra (arrière, avant),
définition, images par seconde, débit.

> État : mise en place. Fenêtre de bureau, appli Android (réglages du
> flux) et protocole de base ; à venir : la caméra, l'envoi du flux et la
> webcam virtuelle.

## Organisation

| Dossier         | Rôle                                                                  |
|-----------------|-----------------------------------------------------------------------|
| `lens-core`     | Protocole entre le téléphone et l'ordinateur, réglages du flux vidéo  |
| `lens-ui`       | Langue de l'interface et éléments egui communs (bouton ⚙)             |
| `lens-desktop`  | Appli de bureau `distantlens`                                         |
| `lens-android`  | Appli Android (NativeActivity + egui), et un aperçu sur ordinateur    |

## Appli de bureau

```sh
make                 # compile
make run             # lance
make install         # installe dans ~/.local
```

La langue (français / anglais) se choisit dans les réglages (bouton ⚙ en
haut à droite) ; le choix est retenu dans `~/.config/distantlens/language`.

Réseau : le téléphone écoute sur le port TCP **38742** ; l'ordinateur s'y
connecte (une connexion sortante : rien à ouvrir dans son pare-feu).

## Appli Android

### Préparer la machine (une fois)

```sh
sudo pacman -S --needed jdk-openjdk android-tools qrencode   # JDK (javac, apksigner), adb
rustup target add aarch64-linux-android                      # + x86_64-linux-android pour l'émulateur
cargo install cargo-ndk
```

Pour la webcam virtuelle (à venir) : `sudo pacman -S v4l2loopback-dkms linux-headers`.

SDK Android en ligne de commande dans `~/Android/Sdk` : télécharger les
« command-line tools » sur <https://developer.android.com/studio#command-line-tools-only>,
les décompresser dans `~/Android/Sdk/cmdline-tools/latest`, puis :

```sh
~/Android/Sdk/cmdline-tools/latest/bin/sdkmanager --licenses
~/Android/Sdk/cmdline-tools/latest/bin/sdkmanager "platform-tools" \
    "platforms;android-35" "build-tools;37.0.0" "ndk;30.0.16248370"
```

Les cibles du Makefile prennent l'`adb` du SDK (`~/Android/Sdk/platform-tools`)
s'il est là, sinon celui du système.

### Téléphone : débogage sans fil

Le mode développeur ne sert qu'à `make phone` et `make logcat` : sans lui,
l'appli s'installe avec `make serve-apk` (depuis le navigateur du téléphone).

Activer les options développeur (Paramètres → À propos du téléphone →
Informations sur le logiciel → toucher 7 fois « Numéro de version »), puis,
le téléphone et l'ordinateur sur le même Wi-Fi (Android 11+) : Options de
développement → **Débogage sans fil** → « Associer l'appareil avec un code
d'association », et :

```sh
adb pair <ip>:<port d'association> <code>     # une seule fois
adb connect <ip>:<port>                       # port affiché sur l'écran « Débogage sans fil »
make devices                                  # le téléphone doit être en état « device »
```

Ensuite `adb` retrouve en général le téléphone tout seul sur le réseau. S'il
apparaît deux fois (connexion manuelle + détection automatique),
`adb disconnect <ip>:<port>` retire le doublon. Par USB : activer
**Débogage USB**, brancher le téléphone et accepter l'invite.

### Construire et lancer

```sh
make apk             # → target/apk/distantlens.apk
make serve-apk       # construit et sert l'APK en Wi-Fi (installation sans adb)
make phone           # construit, installe par adb sur le téléphone et lance
make logcat          # journal de l'appli (adb)
make preview         # interface du téléphone dans une fenêtre de bureau
make lint-android    # clippy pour la cible arm64
```

`make serve-apk` affiche une adresse (`http://<ip du PC>:8080/distantlens.apk`,
et un QR code si `qrencode` est installé) à ouvrir dans le navigateur du
téléphone ; le port doit être ouvert dans le pare-feu de l'ordinateur pour
le réseau local (`PORT=…` pour en choisir un autre).

Une mise à jour s'installe par-dessus l'appli existante en gardant ses
réglages, tant que l'APK est signé avec la même clé
(`~/.android/debug.keystore`, créée à la première construction, à
sauvegarder).

Sur le téléphone, l'engrenage ouvre les réglages : langue, caméra (arrière
ou avant), définition (480p à 4K), images par seconde, débit. Ils sont
retenus et serviront au flux vidéo. Le bouton retour ferme les réglages,
puis met l'appli en arrière-plan.

`make preview` ouvre l'interface du téléphone sur l'ordinateur
(`ARGS=<dossier>` pour y retenir les réglages, `PREVIEW_SETTINGS=1` pour
ouvrir directement les réglages, `PREVIEW_NAME=…` pour le nom du téléphone).

L'APK est construit sans Gradle (`lens-android/build-apk.sh` : cargo-ndk,
javac et d8 pour `MainActivity`, aapt2, zipalign, apksigner).
