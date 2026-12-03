#!/usr/bin/env bash
# 7-Zip'in resmi statik Linux programını (7zzs) indirir, sha256 ile doğrular, hedefe "7zz" adıyla koyar.
# Kullanım: yedizip_indir.sh <arm64|x64> <hedef klasör>
# Sürüm ve sha256 sabittir; yükseltirken üçünü birlikte değiştir (GitHub sürüm sayfasındaki "digest").
set -euo pipefail
MIMARI="$1"; HEDEF="$2"
SURUM="26.06"; KISA="2606"
case "$MIMARI" in
  arm64) SHA="edcc408aacce77da5223728f2eceb5e9f6dc713b8a9df934ad21e2a7f7560627" ;;
  x64) SHA="2b539cf067b2ad48e1baa5093dbaa8818b73542d1222a0ffde9dc5f2922ea62e" ;;
  *) echo "mimari arm64 ya da x64 olmalı"; exit 1 ;;
esac
AD="7z${KISA}-linux-${MIMARI}.tar.xz"
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
curl -fsSL --retry 5 --retry-delay 10 --retry-all-errors --connect-timeout 30 -o "$D/$AD" "https://github.com/ip7z/7zip/releases/download/${SURUM}/${AD}"
[ "$SHA" = "$(sha256sum "$D/$AD" | cut -d' ' -f1)" ] || { echo "7-Zip sha256 uyuşmuyor!"; exit 1; }
echo "7-Zip sha256 doğrulandı ($AD)"
tar -xJf "$D/$AD" -C "$D" 7zzs License.txt
mkdir -p "$HEDEF"
install -m 755 "$D/7zzs" "$HEDEF/7zz"
install -m 644 "$D/License.txt" "$HEDEF/7zz-lisans.txt"
file "$HEDEF/7zz" 2>/dev/null | grep -q 'statically linked' || { echo "7zz statik değil"; exit 1; }
