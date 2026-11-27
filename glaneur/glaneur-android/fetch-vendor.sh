#!/usr/bin/env bash
# Récupère le moteur embarqué de l'appli Android : Python, yt-dlp, QuickJS et
# ffmpeg, précompilés pour Android par youtubedl-android (le projet derrière
# l'appli Seal), depuis Maven Central. Les sommes SHA-1 publiées sont
# vérifiées.
#
#   VERSION  version de youtubedl-android (défaut : 0.18.1)
#   ABIS     architectures (défaut : arm64-v8a)
#
# Résultat : vendor/lib/<abi>/lib*.so, mis dans l'APK par build-apk.sh.

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
version=${VERSION:-0.18.1}
abis=${ABIS:-arm64-v8a}
repo=https://repo1.maven.org/maven2/io/github/junkfood02/youtubedl-android
aar="$here/vendor/aar"
lib="$here/vendor/lib"
mkdir -p "$aar"

for module in library ffmpeg; do
    file="$aar/$module-$version.aar"
    url="$repo/$module/$version/$module-$version.aar"
    if [ ! -f "$file" ]; then
        echo "→ $url"
        curl -fSL --progress-bar -o "$file.part" "$url"
        mv "$file.part" "$file"
    fi
    want=$(curl -fsSL "$url.sha1" | awk '{print $1}')
    got=$(sha1sum "$file" | awk '{print $1}')
    [ "$want" = "$got" ] || { rm -f "$file"; echo "fetch-vendor: $module : somme SHA-1 fausse" >&2; exit 1; }
done

rm -rf "$lib"
for abi in $abis; do
    mkdir -p "$lib/$abi"
    unzip -q -o -j "$aar/library-$version.aar" "jni/$abi/*" -d "$lib/$abi"
    unzip -q -o -j "$aar/ffmpeg-$version.aar" "jni/$abi/*" -d "$lib/$abi"
    # yt-dlp (une archive Python) : rangé avec les bibliothèques, comme
    # les archives de Python et de ffmpeg.
    unzip -q -o -p "$aar/library-$version.aar" res/raw/ytdlp > "$lib/$abi/libytdlp.zip.so"
done
echo "youtubedl-android $version :"
ls -la "$lib"/*
