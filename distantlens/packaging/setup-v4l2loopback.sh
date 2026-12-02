#!/bin/sh
# Installe la caméra virtuelle de Distantlens (v4l2loopback), à lancer une
# fois avec sudo : `make v4l2loopback`. Elle s'appelle « Distantlens »,
# /dev/video10, et n'apparaît comme caméra qu'une fois l'image envoyée
# (exclusive_caps=1 : nécessaire pour Firefox, Chrome, Teams…).
# Une deuxième, « OBS Virtual Camera » (/dev/video11), reste libre pour
# la caméra virtuelle d'OBS (sa scène, Distantlens comprise, vers Teams…).
set -eu

if ! modinfo v4l2loopback >/dev/null 2>&1; then
    if command -v pacman >/dev/null; then
        # En-têtes du noyau installé (linux, linux-lts, linux-zen…). Mise à
        # jour complète (-Syu) : Arch ne garde pas les anciennes versions,
        # des en-têtes à la version d'un noyau pas à jour n'existent plus.
        kernel=$(pacman -Qoq "/usr/lib/modules/$(uname -r)/vmlinuz" 2>/dev/null || echo linux)
        pacman -Syu --needed v4l2loopback-dkms "$kernel-headers"
    elif command -v apt-get >/dev/null; then
        apt-get install -y v4l2loopback-dkms
    elif command -v dnf >/dev/null; then
        dnf install -y v4l2loopback
    else
        echo "Installez v4l2loopback avec le gestionnaire de paquets, puis relancez." >&2
        exit 1
    fi
fi

cat > /etc/modprobe.d/distantlens.conf <<'CONF'
options v4l2loopback devices=2 video_nr=10,11 card_label="Distantlens","OBS Virtual Camera" exclusive_caps=1,1
CONF
echo v4l2loopback > /etc/modules-load.d/distantlens.conf

# Recharge le module avec ces options (impossible si une appli l'utilise).
if lsmod | grep -q '^v4l2loopback ' && ! modprobe -r v4l2loopback 2>/dev/null; then
    echo "La caméra virtuelle est utilisée : quittez Distantlens (icône → Quitter)," >&2
    echo "OBS et les applis qui la lisent, puis relancez make v4l2loopback." >&2
    exit 1
fi
if ! modprobe v4l2loopback; then
    echo "Le module n'est pas encore construit pour le noyau en cours ($(uname -r))," >&2
    echo "sans doute mis à jour à l'instant : redémarrez, la caméra sera là." >&2
    exit 0
fi
for d in /sys/class/video4linux/*; do
    case "$(cat "$d/name")" in
    Distantlens | "OBS Virtual Camera") echo "Prête : /dev/${d##*/} « $(cat "$d/name") »" ;;
    esac
done
