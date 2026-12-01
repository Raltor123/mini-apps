#!/bin/sh
# Installe la caméra virtuelle de Distantlens (v4l2loopback), à lancer une
# fois avec sudo : `make v4l2loopback`. Elle s'appelle « Distantlens »,
# /dev/video10, et n'apparaît comme caméra qu'une fois l'image envoyée
# (exclusive_caps=1 : nécessaire pour Firefox, Chrome, Teams…).
set -eu

if ! modinfo v4l2loopback >/dev/null 2>&1; then
    if command -v pacman >/dev/null; then
        pacman -S --needed v4l2loopback-dkms linux-headers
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
options v4l2loopback devices=1 video_nr=10 card_label="Distantlens" exclusive_caps=1
CONF
echo v4l2loopback > /etc/modules-load.d/distantlens.conf

# Recharge le module avec ces options (échoue si une appli l'utilise).
modprobe -r v4l2loopback 2>/dev/null || true
modprobe v4l2loopback
echo "Caméra virtuelle prête : $(grep -l Distantlens /sys/class/video4linux/*/name | sed 's,/sys/class/video4linux/,/dev/,;s,/name,,')"
