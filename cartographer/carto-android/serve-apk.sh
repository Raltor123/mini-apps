#!/usr/bin/env bash
# Sert l'APK sur le réseau local pour l'installer depuis le navigateur du
# téléphone, sans adb ni mode développeur : ouvrir l'adresse affichée (ou
# scanner le QR code), télécharger, installer. Ctrl+C pour arrêter.
#
# Variables :
#   PORT  port HTTP (défaut : 8080 ; il doit être ouvert dans le pare-feu)
#
# Le téléphone doit être sur le même Wi-Fi que l'ordinateur.

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
apk="$(cd "$here/.." && pwd)/target/apk/cartographer.apk"
port=${PORT:-8080}

[ -f "$apk" ] || { echo "serve-apk: $apk introuvable : make apk" >&2; exit 1; }

# Adresse de l'ordinateur sur le réseau local : celle de la route par défaut.
ip=$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "src") print $(i + 1)}')
[ -n "$ip" ] || { echo "serve-apk: pas d'adresse réseau (Wi-Fi connecté ?)" >&2; exit 1; }
url="http://$ip:$port/cartographer.apk"

echo "Sur le téléphone, ouvrir : $url"
if command -v qrencode >/dev/null; then
    qrencode -t ansiutf8 "$url"
else
    echo "(QR code : sudo dnf install qrencode)"
fi
echo "Ctrl+C pour arrêter."

exec python3 -I - "$apk" "$port" <<'EOF'
import http.server, os, sys

apk, port = sys.argv[1], int(sys.argv[2])

class Handler(http.server.BaseHTTPRequestHandler):
    def do_HEAD(self):
        self.do_GET(body=False)

    def do_GET(self, body=True):
        if self.path not in ("/", "/cartographer.apk"):
            self.send_error(404)
            return
        size = os.path.getsize(apk)
        self.send_response(200)
        self.send_header("Content-Type", "application/vnd.android.package-archive")
        self.send_header("Content-Disposition", 'attachment; filename="cartographer.apk"')
        self.send_header("Content-Length", str(size))
        self.end_headers()
        if not body:
            return
        with open(apk, "rb") as f:
            while chunk := f.read(1 << 16):
                self.wfile.write(chunk)
        print(f"envoyé à {self.client_address[0]} ({size / 1e6:.0f} Mo)", flush=True)

    def log_message(self, *args):
        pass

try:
    http.server.ThreadingHTTPServer(("0.0.0.0", port), Handler).serve_forever()
except KeyboardInterrupt:
    pass
EOF
