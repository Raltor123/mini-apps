# cartographer — compilation et installation.
# Appli de bureau : règles communes aux mini-apps, voir ../app.mk (`make help`).
# Appli Android : cibles apk, serve-apk, phone, logcat, preview ci-dessous.

NAME := cartographer
DOCS := README.md
SRC_DIRS := carto-core carto-ui carto-desktop

include ../app.mk

PACKAGE  := org.miniapps.cartographer
APK      := $(TARGET_DIR)/apk/cartographer.apk
ADB      ?= $(firstword $(wildcard $(ANDROID_HOME)/platform-tools/adb $(HOME)/Android/Sdk/platform-tools/adb) adb)

.PHONY: apk serve-apk phone launch logcat preview lint-android

## apk : construit l'APK (ABIS="arm64-v8a x86_64" pour l'émulateur aussi)
apk:
	carto-android/build-apk.sh

## serve-apk : construit l'APK et le sert en Wi-Fi, à installer depuis le navigateur du téléphone (PORT=8080)
serve-apk: apk
	carto-android/serve-apk.sh

## phone : construit l'APK, l'installe par adb sur le téléphone branché et la lance
phone: apk
	$(ADB) install -r $(APK)
	$(MAKE) --no-print-directory launch

launch:
	$(ADB) shell am start -n $(PACKAGE)/org.miniapps.cartographer.MainActivity

## logcat : journal de l'appli sur le téléphone (Ctrl+C pour quitter)
logcat:
	$(ADB) logcat -v time -s cartographer:V RustStdoutStderr:V AndroidRuntime:E DEBUG:V

## preview : interface du téléphone dans une fenêtre de bureau
preview:
	$(CARGO) run -p carto-android --example preview -- $(ARGS)

## lint-android : clippy sur la bibliothèque Android, pour la cible arm64
lint-android:
	$(CARGO) clippy -p carto-android --target aarch64-linux-android -- -D warnings
