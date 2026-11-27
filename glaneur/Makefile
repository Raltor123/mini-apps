# glaneur — compilation et installation.
# Appli de bureau : règles communes aux mini-apps, voir ../app.mk (`make help`).

NAME := glaneur
DOCS := README.md
SRC_DIRS := glaneur-core glaneur-ui glaneur-desktop

include ../app.mk

.PHONY: test-online

## test-online : essais réels (réseau, yt-dlp, Deezer) : téléchargement, coupe, étiquettes
test-online:
	$(CARGO) test $(CARGOFLAGS) -- --ignored

# --- Appli Android : cibles vendor, apk, serve-apk, phone, logcat ----------

PACKAGE  := org.miniapps.glaneur
APK      := $(TARGET_DIR)/apk/glaneur.apk
ADB      ?= $(firstword $(wildcard $(ANDROID_HOME)/platform-tools/adb $(HOME)/Android/Sdk/platform-tools/adb) adb)

.PHONY: vendor apk serve-apk phone launch logcat lint-android

## vendor : récupère Python, yt-dlp, QuickJS et ffmpeg pour Android (Maven Central)
vendor:
	glaneur-android/fetch-vendor.sh

## apk : construit l'APK (après `make vendor`)
apk:
	glaneur-android/build-apk.sh

## serve-apk : construit l'APK et le sert en Wi-Fi, à installer depuis le navigateur du téléphone (PORT=8080)
serve-apk: apk
	glaneur-android/serve-apk.sh

## phone : construit l'APK, l'installe par adb sur le téléphone et la lance
phone: apk
	$(ADB) install -r $(APK)
	$(MAKE) --no-print-directory launch

launch:
	$(ADB) shell am start -n $(PACKAGE)/org.miniapps.glaneur.MainActivity

## logcat : journal de l'appli sur le téléphone (Ctrl+C pour quitter)
logcat:
	$(ADB) logcat -v time -s glaneur:V RustStdoutStderr:V AndroidRuntime:E DEBUG:V

## lint-android : clippy sur la bibliothèque Android, pour la cible arm64
lint-android:
	$(CARGO) clippy -p glaneur-android --target aarch64-linux-android -- -D warnings
