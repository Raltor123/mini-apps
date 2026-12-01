# Distantlens

La caméra du téléphone comme **webcam de l'ordinateur**, par le Wi-Fi (ou
par adb) : l'image arrive dans une caméra virtuelle (`/dev/videoN`, avec
v4l2loopback) que n'importe quelle appli voit comme une vraie webcam
(navigateur, visioconférence, OBS…).

Le téléphone s'annonce sur le réseau sous son nom, et **rien ne part sans
son accord** : il demande d'accepter chaque connexion de l'ordinateur.
Les réglages du flux se font sur le téléphone : caméra (arrière, avant),
définition, images par seconde, débit.

> État : mise en place. Fenêtre de bureau et protocole de base ; à venir :
> l'appli Android, la caméra, l'envoi du flux et la webcam virtuelle.

## Organisation

| Dossier         | Rôle                                                                  |
|-----------------|-----------------------------------------------------------------------|
| `lens-core`     | Protocole entre le téléphone et l'ordinateur, réglages du flux vidéo  |
| `lens-ui`       | Langue de l'interface et éléments egui communs (bouton ⚙)             |
| `lens-desktop`  | Appli de bureau `distantlens`                                         |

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
