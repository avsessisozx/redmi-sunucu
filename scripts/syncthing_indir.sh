#!/usr/bin/env bash
# Syncthing statik programını (resmi sürüm) indirir ve sha256 ile doğrular.
# Kullanım: syncthing_indir.sh <arm64|amd64> <hedef klasör>
# Sürüm sabittir; yükseltirken SURUM değişkenini değiştir.
set -euo pipefail
MIMARI="$1"; HEDEF="$2"
SURUM="v2.1.7"
AD="syncthing-linux-${MIMARI}-${SURUM}"
URL="https://github.com/syncthing/syncthing/releases/download/${SURUM}"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
curl -fsSL -o "$D/$AD.tar.gz" "$URL/$AD.tar.gz"
curl -fsSL -o "$D/sha256sum.txt.asc" "$URL/sha256sum.txt.asc"
BEKLENEN="$(grep " $AD.tar.gz\$" "$D/sha256sum.txt.asc" | cut -d' ' -f1)"
[ -n "$BEKLENEN" ] || { echo "Syncthing sha256 listesinde $AD yok"; exit 1; }
[ "$BEKLENEN" = "$(sha256sum "$D/$AD.tar.gz" | cut -d' ' -f1)" ] || { echo "Syncthing sha256 uyuşmuyor!"; exit 1; }
echo "Syncthing sha256 doğrulandı ($AD)"
tar -xzf "$D/$AD.tar.gz" -C "$D"
mkdir -p "$HEDEF"
install -m 755 "$D/$AD/syncthing" "$HEDEF/syncthing"
file "$HEDEF/syncthing" 2>/dev/null || true
