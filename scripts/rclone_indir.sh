#!/usr/bin/env bash
# rclone'un resmi statik Linux programını indirir, sha256 ile doğrular, hedefe "rclone" adıyla koyar.
# Kullanım: rclone_indir.sh <arm64|amd64> <hedef klasör>
# Sürüm ve sha256 sabittir; yükseltirken üçünü birlikte değiştir (https://downloads.rclone.org/vX/SHA256SUMS).
set -euo pipefail
MIMARI="$1"; HEDEF="$2"
SURUM="v1.76.0"
case "$MIMARI" in
  arm64) SHA="ee169016675e23a69d77240565133ff7dbc9b33d16fa8f7053d4af39f1eaeb78" ;;
  amd64) SHA="b00f00b3266c3764413afe599d3ec316f6f43b3e0ea8a0bc1d186d2133e46df7" ;;
  *) echo "mimari arm64 ya da amd64 olmalı"; exit 1 ;;
esac
AD="rclone-${SURUM}-linux-${MIMARI}"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
curl -fsSL --retry 5 --retry-delay 10 --retry-all-errors --connect-timeout 30 -o "$D/$AD.zip" "https://downloads.rclone.org/${SURUM}/${AD}.zip"
[ "$SHA" = "$(sha256sum "$D/$AD.zip" | cut -d' ' -f1)" ] || { echo "rclone sha256 uyuşmuyor!"; exit 1; }
echo "rclone sha256 doğrulandı ($AD)"
unzip -q "$D/$AD.zip" "$AD/rclone" "$AD/README.txt" -d "$D"
mkdir -p "$HEDEF"
install -m 755 "$D/$AD/rclone" "$HEDEF/rclone"
install -m 644 "$D/$AD/README.txt" "$HEDEF/rclone-beni-oku.txt"
file "$HEDEF/rclone" 2>/dev/null | grep -q 'statically linked' || { echo "rclone statik değil"; exit 1; }
