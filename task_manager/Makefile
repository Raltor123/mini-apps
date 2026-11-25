# Installation locale simple (comme `ninja install`) :
#   make install      -> ~/.local/bin + menu des applications
#   make uninstall
#   make install PREFIX=/usr/local   (système, avec sudo)

PREFIX  ?= $(HOME)/.local
BINDIR  := $(PREFIX)/bin
APPDIR  := $(PREFIX)/share/applications
ICONDIR := $(PREFIX)/share/icons/hicolor/scalable/apps
NAME    := task_manager

.PHONY: all build install uninstall

all: build

build:
	cargo build --release

install: build
	install -Dm755 target/release/$(NAME) $(DESTDIR)$(BINDIR)/$(NAME)
	install -Dm644 packaging/$(NAME).svg $(DESTDIR)$(ICONDIR)/$(NAME).svg
	install -d $(DESTDIR)$(APPDIR)
	sed 's|@BIN@|$(BINDIR)/$(NAME)|g' packaging/$(NAME).desktop.in > $(DESTDIR)$(APPDIR)/$(NAME).desktop
	chmod 644 $(DESTDIR)$(APPDIR)/$(NAME).desktop
	-update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null
	@echo "Installé : $(BINDIR)/$(NAME) (+ entrée « Gestionnaire des tâches » dans le menu)"

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/$(NAME)
	rm -f $(DESTDIR)$(APPDIR)/$(NAME).desktop
	rm -f $(DESTDIR)$(ICONDIR)/$(NAME).svg
	-update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null
	@echo "Désinstallé."
