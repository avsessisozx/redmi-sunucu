#!/usr/bin/env bash
# scrcpy'nin resmi sunucu dosyasını (scrcpy-server, Genymobile, Apache 2.0) indirir, sha256 ile doğrular.
# Kullanım: scrcpy_indir.sh <hedef klasör>
# Sürüm src/ekran.rs'deki SCRCPY_SURUM ile aynı olmalı; yükseltirken sürüm ve sha256'yı birlikte değiştir
# (GitHub sürüm sayfasındaki "digest").
set -euo pipefail
HEDEF="$1"
SURUM="5.0.1"
SHA="764eb6f79811d5211fe9df341120882ba9994c7a61b897d7bf3fb662e53bc536"
grep -q "SCRCPY_SURUM: &str = \"$SURUM\"" "$(dirname "$0")/../src/ekran.rs" || { echo "ekran.rs sürümü $SURUM değil"; exit 1; }
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
curl -fsSL --retry 5 --retry-delay 10 --retry-all-errors --connect-timeout 30 -o "$D/scrcpy-server" "https://github.com/Genymobile/scrcpy/releases/download/v${SURUM}/scrcpy-server-v${SURUM}"
[ "$SHA" = "$(sha256sum "$D/scrcpy-server" | cut -d' ' -f1)" ] || { echo "scrcpy-server sha256 uyuşmuyor!"; exit 1; }
echo "scrcpy-server sha256 doğrulandı (v$SURUM)"
mkdir -p "$HEDEF"
install -m 644 "$D/scrcpy-server" "$HEDEF/scrcpy-server"
