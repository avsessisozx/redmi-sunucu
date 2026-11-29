#!/usr/bin/env bash
# aria2c statik programını (abcfy2/aria2-static-build, son kararlı sürüm) indirir ve doğrular.
# Kullanım: aria2_indir.sh <aarch64|x86_64> <hedef klasör>   (GH_TOKEN varsa sha256 GitHub'dan doğrulanır)
set -euo pipefail
MIMARI="$1"; HEDEF="$2"
AD="aria2-${MIMARI}-linux-musl_static.zip"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
curl -fsSL -o "$D/$AD" "https://github.com/abcfy2/aria2-static-build/releases/latest/download/$AD"
if [ -n "${GH_TOKEN:-}" ]; then
  BEKLENEN="$(gh api repos/abcfy2/aria2-static-build/releases/latest --jq ".assets[] | select(.name==\"$AD\") | .digest" | sed 's/^sha256://')"
  if [ -n "$BEKLENEN" ]; then
    [ "$BEKLENEN" = "$(sha256sum "$D/$AD" | cut -d' ' -f1)" ] || { echo "aria2 sha256 uyuşmuyor!"; exit 1; }
    echo "aria2 sha256 doğrulandı"
  fi
fi
unzip -q -o "$D/$AD" -d "$D/ac"
mkdir -p "$HEDEF"
install -m 755 "$D/ac/aria2c" "$HEDEF/aria2c"
"$HEDEF/aria2c" --version 2>/dev/null | head -1 || file "$HEDEF/aria2c"
