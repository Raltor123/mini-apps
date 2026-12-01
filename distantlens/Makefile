# distantlens — compilation et installation.
# Appli de bureau : règles communes aux mini-apps, voir ../app.mk (`make help`).
# Appli Android : cibles apk, serve-apk, phone, logcat, preview ci-dessous.

NAME := distantlens
DOCS := README.md
SRC_DIRS := lens-core lens-ui lens-desktop

include ../app.mk

PACKAGE  := org.miniapps.distantlens
APK      := $(TARGET_DIR)/apk/distantlens.apk
ADB      ?= $(firstword $(wildcard $(ANDROID_HOME)/platform-tools/adb $(HOME)/Android/Sdk/platform-tools/adb) adb)

.PHONY: apk serve-apk phone launch logcat devices preview lint-android v4l2loopback

## apk : construit l'APK (ABIS="arm64-v8a x86_64" pour l'émulateur aussi)
apk:
	lens-android/build-apk.sh

## serve-apk : construit l'APK et le sert en Wi-Fi, à installer depuis le navigateur du téléphone (PORT=8080)
serve-apk: apk
	lens-android/serve-apk.sh

## phone : construit l'APK, l'installe par adb (USB ou sans fil) et la lance
phone: apk
	$(ADB) install -r $(APK)
	$(MAKE) --no-print-directory launch

launch:
	$(ADB) shell am start -n $(PACKAGE)/$(PACKAGE).MainActivity

## logcat : journal de l'appli sur le téléphone (Ctrl+C pour quitter)
logcat:
	$(ADB) logcat -v time -s distantlens:V RustStdoutStderr:V AndroidRuntime:E DEBUG:V

## devices : téléphones vus par adb
devices:
	$(ADB) devices -l

## preview : interface du téléphone dans une fenêtre de bureau
preview:
	$(CARGO) run -p lens-android --example preview -- $(ARGS)

## lint-android : clippy sur la bibliothèque Android, pour la cible arm64
lint-android:
	$(CARGO) clippy -p lens-android --target aarch64-linux-android -- -D warnings

# Caméra virtuelle (v4l2loopback), une fois pour toutes : demande sudo.
v4l2loopback:
	sudo sh packaging/setup-v4l2loopback.sh
