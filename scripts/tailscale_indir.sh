#!/usr/bin/env bash
# Tailscale'in resmi statik Linux programlarını (son kararlı sürüm) indirir, doğrular, küçültür.
# Kullanım: tailscale_indir.sh <arm64|amd64> <hedef klasör> [strip programı]
set -euo pipefail
MIMARI="$1"; HEDEF="$2"; STRIP="${3:-strip}"
SURUM="$(curl -fsSL 'https://pkgs.tailscale.com/stable/?mode=json' | python3 -c 'import json,sys; print(json.load(sys.stdin)["TarballsVersion"])')"
AD="tailscale_${SURUM}_${MIMARI}"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
curl -fsSL -o "$D/$AD.tgz" "https://pkgs.tailscale.com/stable/$AD.tgz"
BEKLENEN="$(curl -fsSL "https://pkgs.tailscale.com/stable/$AD.tgz.sha256" | tr -d '[:space:]')"
GERCEK="$(sha256sum "$D/$AD.tgz" | cut -d' ' -f1)"
[ "$BEKLENEN" = "$GERCEK" ] || { echo "Tailscale sha256 uyuşmuyor!"; exit 1; }
tar -xzf "$D/$AD.tgz" -C "$D"
mkdir -p "$HEDEF"
"$STRIP" -o "$HEDEF/tailscaled" "$D/$AD/tailscaled"
"$STRIP" -o "$HEDEF/tailscale" "$D/$AD/tailscale"
chmod 755 "$HEDEF/tailscaled" "$HEDEF/tailscale"
echo "$SURUM" > "$HEDEF/tailscale-surum.txt"
echo "Tailscale $SURUM ($MIMARI) hazır: $HEDEF"; ls -la "$HEDEF"
