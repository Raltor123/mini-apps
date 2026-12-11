# mini-apps — pilote les Makefiles de chaque application.
#
#   make                          compile toutes les apps
#   make install                  installe toutes les apps dans ~/.local
#   make install APPS=pinmenu     n'installe que pinmenu
#   make lint                     vérifie toutes les apps
#
# Les variables (PREFIX, DESTDIR, CARGOFLAGS...) sont transmises aux apps.
# Les règles communes sont dans app.mk.

APPS ?= cartoctet cartographer cellier distantlens glaneur grain pinmenu task_manager

TARGETS := all build test check lint fmt install uninstall clean

.PHONY: $(TARGETS) help

$(TARGETS):
	@set -e; for app in $(APPS); do \
		echo "==> $$app : make $@"; \
		$(MAKE) --no-print-directory -C $$app $@; \
	done

help:
	@echo "Cibles (appliquées à chaque app de APPS) :"
	@echo "  $(TARGETS)"
	@echo "APPS = $(APPS)"
	@echo "Exemple : make install APPS=\"pinmenu cartoctet\" PREFIX=/usr/local"
	@echo "Détail des cibles d'une app : make -C pinmenu help"
