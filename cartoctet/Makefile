# Installation dans le dossier de l'utilisateur (aucun droit root nécessaire).
# Pour un autre emplacement : make install PREFIX=/usr/local

PREFIX  ?= $(HOME)/.local
BINDIR  := $(PREFIX)/bin
DATADIR := $(PREFIX)/share
APPDIR  := $(DATADIR)/applications
ICONDIR := $(DATADIR)/icons/hicolor/scalable/apps

NAME    := size_visualizer
BIN     := target/release/$(NAME)

.PHONY: all build install uninstall clean

all: build

build:
	cargo build --release

install: build
	install -Dm755 $(BIN) $(DESTDIR)$(BINDIR)/$(NAME)
	install -Dm644 packaging/$(NAME).svg $(DESTDIR)$(ICONDIR)/$(NAME).svg
	install -d $(DESTDIR)$(APPDIR)
	sed 's|@BINDIR@|$(BINDIR)|g' packaging/$(NAME).desktop.in > $(DESTDIR)$(APPDIR)/$(NAME).desktop
	chmod 644 $(DESTDIR)$(APPDIR)/$(NAME).desktop
	-update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null
	@echo "Installé : $(BINDIR)/$(NAME)"

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/$(NAME)
	rm -f $(DESTDIR)$(APPDIR)/$(NAME).desktop
	rm -f $(DESTDIR)$(ICONDIR)/$(NAME).svg
	-update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null
	@echo "Désinstallé."

clean:
	cargo clean
