#!/usr/bin/env bash
# Construit l'APK de Distantlens, sans Gradle :
#   cargo ndk (bibliothèque native) → javac + d8 (MainActivity) → aapt2
#   (manifeste, icône) → zip
#   → zipalign → apksigner (clé de débogage).
#
# Variables :
#   ANDROID_HOME  SDK Android (défaut : ~/Android/Sdk)
#   ABIS          architectures, séparées par des espaces (défaut : arm64-v8a ;
#                 ajouter x86_64 pour l'émulateur)
#   PROFILE       release (défaut) ou debug
#   JAVA_HOME     JDK à utiliser (défaut : celui du PATH)
#
# Résultat : target/apk/distantlens.apk

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
out="$root/target/apk"

sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}
latest() { ls -1 "$1" 2>/dev/null | sort -V | tail -n 1; }
die() { echo "build-apk: $*" >&2; exit 1; }

[ -d "$sdk" ] || die "SDK Android introuvable ($sdk) : définissez ANDROID_HOME"
ndk=${ANDROID_NDK_HOME:-$sdk/ndk/$(latest "$sdk/ndk")}
[ -d "$ndk" ] && [ "$ndk" != "$sdk/ndk/" ] || die "NDK introuvable : sdkmanager \"ndk;<version>\""
bt="$sdk/build-tools/$(latest "$sdk/build-tools")"
[ -x "$bt/aapt2" ] || die "build-tools introuvables : sdkmanager \"build-tools;<version>\""
platform=$(latest "$sdk/platforms")
android_jar="$sdk/platforms/$platform/android.jar"
[ -f "$android_jar" ] || die "plateforme introuvable : sdkmanager \"platforms;android-35\""
# cargo install met cargo-ndk dans ~/.cargo/bin, pas toujours dans le PATH.
[ -d "$HOME/.cargo/bin" ] && PATH="$PATH:$HOME/.cargo/bin"
[ -n "${JAVA_HOME:-}" ] && PATH="$JAVA_HOME/bin:$PATH"
command -v cargo-ndk >/dev/null || die "cargo-ndk manquant : cargo install cargo-ndk"
command -v javac >/dev/null || die "JDK manquant (javac) : sudo pacman -S jdk-openjdk"

abis=${ABIS:-arm64-v8a}
profile=${PROFILE:-release}
min_sdk=26

echo "NDK $(basename "$ndk") · build-tools $(basename "$bt") · $platform · $abis · $profile"

# 1. Bibliothèque native, une par architecture : target/apk/lib/<abi>/liblens_android.so
rm -rf "$out/lib"
mkdir -p "$out/lib"
targets=()
for abi in $abis; do targets+=(-t "$abi"); done
release=()
[ "$profile" = release ] && release=(--release)
(cd "$root" && ANDROID_NDK_HOME="$ndk" cargo ndk "${targets[@]}" -P "$min_sdk" -o "$out/lib" \
    build -p lens-android --lib "${release[@]}")

# 2. Code Java (MainActivity) : javac, puis d8 pour le format Android (dex).
rm -rf "$out/java" "$out/dex"
mkdir -p "$out/java" "$out/dex"
javac -nowarn -source 17 -target 17 -encoding UTF-8 -classpath "$android_jar" -d "$out/java" \
    $(find "$here/android/java" -name '*.java') 2>&1 | grep -v "bootstrap class path\|^1 warning\|^warning: \[options\]" || true
[ -n "$(find "$out/java" -name '*.class' | head -n 1)" ] || die "échec de la compilation Java"
"$bt/d8" --release --min-api "$min_sdk" --lib "$android_jar" --output "$out/dex" \
    $(find "$out/java" -name '*.class')

# 3. Ressources et manifeste.
rm -f "$out/res.zip" "$out/unsigned.apk" "$out/aligned.apk"
"$bt/aapt2" compile --dir "$here/android/res" -o "$out/res.zip"
"$bt/aapt2" link -o "$out/unsigned.apk" -I "$android_jar" \
    --manifest "$here/android/AndroidManifest.xml" "$out/res.zip"

# 4. Bibliothèques non compressées (extractNativeLibs="false") : Android les
#    charge directement depuis l'APK, d'où l'alignement de zipalign -P 16.
(cd "$out" && zip -q -0 -r unsigned.apk lib && cd dex && zip -q ../unsigned.apk classes.dex)
"$bt/zipalign" -f -P 16 4 "$out/unsigned.apk" "$out/aligned.apk"

# 5. Signature avec la clé de débogage habituelle d'Android (créée au besoin).
keystore="$HOME/.android/debug.keystore"
if [ ! -f "$keystore" ]; then
    mkdir -p "$(dirname "$keystore")"
    keytool -genkeypair -keystore "$keystore" -storepass android -keypass android \
        -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
        -dname "CN=Android Debug,O=Android,C=US" >/dev/null
fi
"$bt/apksigner" sign --ks "$keystore" --ks-pass pass:android --key-pass pass:android \
    --out "$out/distantlens.apk" "$out/aligned.apk"
rm -f "$out/unsigned.apk" "$out/aligned.apk" "$out/distantlens.apk.idsig"

echo "→ $out/distantlens.apk ($(du -h "$out/distantlens.apk" | cut -f1))"
