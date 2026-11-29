# Cartoctet

Un analyseur d'espace disque graphique, dans l'esprit de WizTree /
WinDirStat : on choisit un dossier (ou un point de montage), Cartoctet le
parcourt et montre **quels dossiers et fichiers occupent de la place**,
sous forme d'arborescence triable et de carte proportionnelle (treemap).

## Fonctionnalités

- Analyse rapide et parallèle ; l'arborescence et la carte se remplissent
  au fur et à mesure du scan (bouton « Arrêter » à tout moment).
- Deux mesures au choix : taille des fichiers (comme `ls`) ou espace
  réellement occupé sur le disque (blocs alloués).
- Vue « Arborescence » triable (taille, éléments, fichiers, dossiers,
  date de modification) et vue « Plus gros fichiers ».
- Carte proportionnelle avec étiquettes, colorée par extension ; tableau
  des extensions à côté pour repérer ce qui prend de la place.
- Espace total / utilisé / libre du disque analysé.
- Sélection multiple (Ctrl, Maj, Ctrl+A) et suppression groupée : vers la
  corbeille (`gio trash`) ou définitive.
- Ouvrir un fichier ou le dossier qui le contient (`xdg-open`).
- Interface en anglais ou en français : langue du système par défaut, à
  changer dans les réglages (bouton ⚙ en haut à droite ; le choix est
  retenu dans `~/.config/cartoctet/language`).

## Dépendances

Compilation : Rust (cargo). L'interface utilise egui/eframe et fonctionne
sous Wayland comme sous X11.

À l'exécution : `gio` (paquet `glib2`) pour la corbeille, `xdg-open`
(`xdg-utils`) pour ouvrir les fichiers, et un portail
`xdg-desktop-portal` pour la boîte de dialogue « Parcourir… ».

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
cartoctet            # analyse le dossier personnel
cartoctet /chemin    # analyse un dossier précis
sudo cartoctet /     # pour inclure les dossiers protégés
```

## Raccourcis clavier

| Touche(s)      | Action                                        |
|----------------|-----------------------------------------------|
| ↑ / ↓          | Change la sélection (Maj pour l'étendre)      |
| → / ←          | Déplie / replie le dossier, ou va au parent   |
| Entrée         | Centre la carte sur l'élément sélectionné     |
| Retour arrière | Remonte la carte d'un niveau                  |
| Ctrl+A         | Sélectionne tout                              |
| Échap          | Vide la sélection                             |
| Suppr          | Supprime la sélection (corbeille ou définitif)|

## Développement

```sh
make test
make lint            # rustfmt, clippy, desktop-file-validate
make run ARGS=/tmp
```
