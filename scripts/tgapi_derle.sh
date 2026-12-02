#!/bin/sh
# Telegram'ın resmi yerel Bot API sunucusunu (tdlib/telegram-bot-api) statik musl
# programı olarak derler. Alpine kabında çalıştırılır (mimari = kabın mimarisi).
# Kullanım: tgapi_derle.sh <çıktı klasörü>
# Android'de /etc/resolv.conf yok: programdaki yol aynı uzunluktaki /dev/resolv.conf
# ile değiştirilir (dosyayı redmi-sunucu yazar).
set -eu
CIKTI="$1"
apk add --no-cache alpine-sdk linux-headers git zlib-dev zlib-static openssl-dev openssl-libs-static gperf cmake python3 file >/dev/null
git clone --recursive --depth 1 https://github.com/tdlib/telegram-bot-api.git /src
cd /src
KAYIT="$(git rev-parse HEAD)"
mkdir build && cd build
cmake -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_EXE_LINKER_FLAGS="-static" \
  -DOPENSSL_USE_STATIC_LIBS=TRUE -DZLIB_USE_STATIC_LIBS=ON \
  .. >/dev/null
cmake --build . --target telegram-bot-api -j"$(nproc)"
mkdir -p "$CIKTI"
strip -o "$CIKTI/telegram-bot-api" telegram-bot-api
python3 - "$CIKTI/telegram-bot-api" <<'PY'
import sys
y = sys.argv[1]; d = open(y, 'rb').read()
n = d.count(b'/etc/resolv.conf')
print('resolv.conf geçişi:', n)
open(y, 'wb').write(d.replace(b'/etc/resolv.conf', b'/dev/resolv.conf'))
PY
chmod 755 "$CIKTI/telegram-bot-api"
file "$CIKTI/telegram-bot-api" | tee /dev/stderr | grep -q 'statically linked'
"$CIKTI/telegram-bot-api" --version || true
echo "$KAYIT" > "$CIKTI/KAYIT"
ls -la "$CIKTI"
