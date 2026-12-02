#!/usr/bin/env bash
# Telegram Bot API sunucusunu (tgapi sürümündeki hazır derleme) indirir ve doğrular.
# Derleme .github/workflows/tgapi.yml ile tdlib/telegram-bot-api kaynağından yapılır.
# Kullanım: tgapi_indir.sh <aarch64|x86_64> <hedef klasör>
set -euo pipefail
MIMARI="$1"; HEDEF="$2"
DEPO="${GITHUB_REPOSITORY:-avsessisozx/redmi-sunucu}"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
URL="https://github.com/$DEPO/releases/download/tgapi"
curl -fsSL -o "$D/telegram-bot-api-$MIMARI" "$URL/telegram-bot-api-$MIMARI"
curl -fsSL -o "$D/SHA256SUMS" "$URL/SHA256SUMS"
(cd "$D" && grep " telegram-bot-api-$MIMARI\$" SHA256SUMS | sha256sum -c -)
mkdir -p "$HEDEF"
install -m 755 "$D/telegram-bot-api-$MIMARI" "$HEDEF/telegram-bot-api"
echo "telegram-bot-api ($MIMARI): $(du -h "$HEDEF/telegram-bot-api" | cut -f1)"
