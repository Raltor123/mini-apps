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
