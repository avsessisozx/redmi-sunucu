#!/usr/bin/env bash
# Magisk modül zip'ini hazırlar.
# Kullanım: paketle.sh <sürüm, ör. 0.1.0> <arm64 program> <çıktı.zip> [ek programlar klasörü]
# Ek programlar klasöründeki dosyalar (tailscaled, tailscale, ...) modül köküne kopyalanır.
set -euo pipefail
SURUM="$1"; PROG="$2"; CIKTI="$(readlink -f "$(dirname "$3")")/$(basename "$3")"; EK="${4:-}"
KOK="$(cd "$(dirname "$0")/.." && pwd)"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
cp -r "$KOK/magisk/." "$D/"
cp "$PROG" "$D/redmi-sunucu"
if [ -n "$EK" ]; then cp -r "$EK/." "$D/"; fi
chmod 755 "$D/redmi-sunucu" "$D/service.sh" "$D/customize.sh" "$D/uninstall.sh"
for f in tailscaled tailscale aria2c telegram-bot-api syncthing 7zz rclone video/ld-musl video/qjs video/ffmpeg video/python/bin/python; do [ -f "$D/$f" ] && chmod 755 "$D/$f"; done
IFS=. read -r MA MI YA <<< "$SURUM"
KOD=$((MA * 10000 + MI * 100 + YA))
sed -i "s/^version=.*/version=v$SURUM/; s/^versionCode=.*/versionCode=$KOD/" "$D/module.prop"
rm -f "$CIKTI"
(cd "$D" && zip -qr9 "$CIKTI" .)
echo "Hazır: $CIKTI (v$SURUM, kod $KOD, $(du -h "$CIKTI" | cut -f1))"
