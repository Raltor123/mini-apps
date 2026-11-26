# Règles communes aux mini-apps — inclus par le Makefile de chaque app.
#
# Chaque app définit avant l'include :
#   NAME := nom-du-binaire        (= nom du paquet cargo et des fichiers packaging/)
#   DOCS := README.md ...         (fichiers installés dans DOCDIR)
#   SRC_DIRS := ...               (facultatif : dossiers des sources, `src` par défaut)
#
# Suit les conventions GNU (PREFIX, DESTDIR, BINDIR, DATADIR...) pour que
# les mêmes commandes servent à l'installation perso comme à l'empaquetage.
#
#   make                                 compile en release
#   make install                         installe dans ~/.local (pas de root)
#   make uninstall                       désinstalle
#   sudo make install PREFIX=/usr/local  installation système (après `make`)
#   make install DESTDIR=pkg PREFIX=/usr empaquetage (PKGBUILD, etc.)
#   make help                            liste des cibles

ifndef NAME
$(error NAME doit être défini avant d'inclure app.mk)
endif

DOCS ?= README.md

# --- Emplacements -----------------------------------------------------------

PREFIX      ?= $(HOME)/.local
EXEC_PREFIX ?= $(PREFIX)
BINDIR      ?= $(EXEC_PREFIX)/bin
DATAROOTDIR ?= $(PREFIX)/share
DATADIR     ?= $(DATAROOTDIR)
APPDIR      ?= $(DATADIR)/applications
ICONDIR     ?= $(DATADIR)/icons/hicolor/scalable/apps
DOCDIR      ?= $(DATAROOTDIR)/doc/$(NAME)

# --- Outils -----------------------------------------------------------------

CARGO           ?= cargo
CARGOFLAGS      ?=
INSTALL         ?= install
INSTALL_PROGRAM ?= $(INSTALL) -m755
INSTALL_DATA    ?= $(INSTALL) -m644

# --- Fichiers ---------------------------------------------------------------

TARGET_DIR ?= target
BIN        := $(TARGET_DIR)/release/$(NAME)
SRC_DIRS   ?= src $(wildcard examples)
SOURCES    := Cargo.toml $(wildcard Cargo.lock build.rs) $(shell find $(SRC_DIRS) -type f)
DESKTOP_IN := packaging/$(NAME).desktop.in
ICON       := packaging/$(NAME).svg

# Rafraîchit le cache des .desktop, sauf en empaquetage (DESTDIR) où c'est
# le gestionnaire de paquets qui s'en charge.
ifeq ($(DESTDIR),)
UPDATE_DESKTOP_DB = -@command -v update-desktop-database >/dev/null && \
	update-desktop-database -q $(APPDIR) 2>/dev/null || true
else
UPDATE_DESKTOP_DB = @:
endif

.PHONY: all build run test check lint fmt install uninstall clean help

all: build

build:
	$(CARGO) build --release $(CARGOFLAGS)

# Cible fichier : `sudo make install` après `make` ne relance pas cargo
# en root tant que les sources n'ont pas changé.
$(BIN): $(SOURCES)
	$(CARGO) build --release $(CARGOFLAGS)

run:
	$(CARGO) run $(CARGOFLAGS) -- $(ARGS)

test check:
	$(CARGO) test $(CARGOFLAGS)

lint:
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets $(CARGOFLAGS) -- -D warnings
	@mkdir -p $(TARGET_DIR)
	sed 's|@BINDIR@|$(BINDIR)|g' $(DESKTOP_IN) > $(TARGET_DIR)/$(NAME).desktop
	-desktop-file-validate $(TARGET_DIR)/$(NAME).desktop

fmt:
	$(CARGO) fmt

install: $(BIN)
	$(INSTALL) -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(APPDIR) $(DESTDIR)$(ICONDIR) $(DESTDIR)$(DOCDIR)
	$(INSTALL_PROGRAM) $(BIN) $(DESTDIR)$(BINDIR)/$(NAME)
	$(INSTALL_DATA) $(ICON) $(DESTDIR)$(ICONDIR)/$(NAME).svg
	$(INSTALL_DATA) $(DOCS) $(DESTDIR)$(DOCDIR)/
	sed 's|@BINDIR@|$(BINDIR)|g' $(DESKTOP_IN) > $(DESTDIR)$(APPDIR)/$(NAME).desktop
	chmod 644 $(DESTDIR)$(APPDIR)/$(NAME).desktop
	$(UPDATE_DESKTOP_DB)
	@echo "Installé : $(BINDIR)/$(NAME)"

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/$(NAME)
	rm -f $(DESTDIR)$(APPDIR)/$(NAME).desktop
	rm -f $(DESTDIR)$(ICONDIR)/$(NAME).svg
	rm -f $(addprefix $(DESTDIR)$(DOCDIR)/,$(notdir $(DOCS)))
	-rmdir $(DESTDIR)$(DOCDIR) 2>/dev/null
	$(UPDATE_DESKTOP_DB)
	@echo "Désinstallé."

clean:
	$(CARGO) clean

help:
	@echo "$(NAME) — cibles :"
	@echo "  all / build   compile en release (par défaut)"
	@echo "  run ARGS=...  lance en mode debug"
	@echo "  test / check  lance les tests"
	@echo "  lint          rustfmt --check, clippy, desktop-file-validate"
	@echo "  fmt           formate le code"
	@echo "  install       installe dans PREFIX (actuel : $(PREFIX))"
	@echo "  uninstall     désinstalle de PREFIX"
	@echo "  clean         supprime target/"
	@echo "Variables : PREFIX BINDIR DATADIR DOCDIR DESTDIR CARGO CARGOFLAGS"
