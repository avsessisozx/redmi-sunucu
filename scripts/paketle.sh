#!/usr/bin/env bash
# Magisk modül zip'ini hazırlar. Kullanım: paketle.sh <sürüm, ör. 0.1.0> <arm64 program> <çıktı.zip>
set -euo pipefail
SURUM="$1"; PROG="$2"; CIKTI="$(readlink -f "$(dirname "$3")")/$(basename "$3")"
KOK="$(cd "$(dirname "$0")/.." && pwd)"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
cp -r "$KOK/magisk/." "$D/"
cp "$PROG" "$D/redmi-sunucu"
chmod 755 "$D/redmi-sunucu" "$D/service.sh" "$D/customize.sh" "$D/uninstall.sh"
IFS=. read -r MA MI YA <<< "$SURUM"
KOD=$((MA * 10000 + MI * 100 + YA))
sed -i "s/^version=.*/version=v$SURUM/; s/^versionCode=.*/versionCode=$KOD/" "$D/module.prop"
rm -f "$CIKTI"
(cd "$D" && zip -qr9 "$CIKTI" .)
echo "Hazır: $CIKTI (v$SURUM, kod $KOD)"
