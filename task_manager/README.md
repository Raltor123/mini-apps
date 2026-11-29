# Gestionnaire des tâches (task_manager)

Un gestionnaire des tâches pour Linux inspiré de celui de Windows :
processus regroupés par application, graphiques de performances et
réglages audio (PulseAudio / PipeWire), dans une seule fenêtre.

## Fonctionnalités

- **Processus** : regroupement « à la Windows » en Applications /
  Processus en arrière-plan / Processus système, avec de jolis noms tirés
  des fichiers `.desktop` et des fenêtres sway. CPU, mémoire, GPU par
  groupe. Fin de tâche (SIGTERM, Suppr) ou arrêt forcé (SIGKILL,
  Maj+Suppr) ; si les droits manquent, nouvel essai en administrateur via
  `pkexec`.
- **Performances** : graphiques sur 60 secondes pour le CPU (global ou
  par cœur, fréquences, températures, consommation RAPL), la mémoire, les
  disques, le réseau et le GPU (AMD/Intel via sysfs, NVIDIA via
  `nvidia-smi`).
- **Volume** : façon pavucontrol — sorties, entrées, flux par
  application, ports et profils. Réglage des paramètres d'horloge
  PipeWire (quantum, fréquences) écrits dans
  `~/.config/pipewire/pipewire.conf.d/`, avec redémarrage des démons.
- **Détails** : liste brute de tous les processus.
- Sous sway, la fenêtre s'ouvre en flottant.
- Réglages sous le bouton ⚙ en haut à droite.
- Interface en anglais ou en français : langue du système par défaut, à
  changer dans les réglages (le choix est retenu dans
  `~/.config/task_manager/language`).

## Dépendances

Compilation : Rust (cargo) et les en-têtes de `libpulse`.

```sh
# Arch Linux
sudo pacman -S rust libpulse
# Fedora
sudo dnf install rust cargo pulseaudio-libs-devel
# Debian/Ubuntu
sudo apt install cargo pkg-config libpulse-dev
```

À l'exécution (facultatif selon les fonctions utilisées) : un serveur son
PulseAudio ou `pipewire-pulse`, `pw-metadata` (onglet Volume / PipeWire),
`pkexec` (polkit), `nvidia-smi` pour les GPU NVIDIA.

## Installation

```sh
make                 # compile
make install         # installe dans ~/.local (aucun droit root)
make uninstall
```

Installation système : `make && sudo make install PREFIX=/usr/local`.
Voir `make help` pour les autres cibles et variables.

L'entrée de menu « Gestionnaire des tâches » (« Task Manager » en anglais) propose aussi les actions
rapides « Performances » et « Volume ».

## Utilisation

```sh
task_manager                 # onglet Processus
task_manager --tab perf      # onglet Performances
task_manager --tab volume    # onglet Volume
task_manager --tab details   # onglet Détails
task_manager --dump          # affiche le regroupement des processus dans le terminal
```

Exemple de raccourci sway :

```
bindsym ctrl+shift+Escape exec task_manager
```

## Développement

```sh
make test
make lint            # rustfmt, clippy, desktop-file-validate
make run ARGS="--tab perf"
```
