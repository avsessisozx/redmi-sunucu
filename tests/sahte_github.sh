#!/usr/bin/env bash
# Sahte GitHub sürüm sunucusu hazırlar ve başlatır.
# Kullanım: sahte_github.sh <klasör> <port> <adres (ör. http://127.0.0.1:PORT)> <zip>
# Bozuk zip testi için ikinci bir sürüm gerekmez; sha256 ve boyut gerçek zip'ten hesaplanır.
set -euo pipefail
K="$1"; PORT="$2"; ADRES="$3"; ZIP="$4"
mkdir -p "$K/repos/avsessisozx/redmi-sunucu/releases" "$K/dl"
cp "$ZIP" "$K/dl/redmi-sunucu-v9.9.9.zip"
BOYUT="$(stat -c %s "$ZIP")"; SHA="$(sha256sum "$ZIP" | cut -d' ' -f1)"
cat > "$K/repos/avsessisozx/redmi-sunucu/releases/latest" <<JSON
{"tag_name":"v9.9.9","body":"Deneme sürümü","assets":[
 {"name":"redmi-sunucu-v9.9.9.zip","browser_download_url":"$ADRES/dl/redmi-sunucu-v9.9.9.zip","size":$BOYUT,"digest":"sha256:$SHA"}]}
JSON
python3 -I "$(cd "$(dirname "$0")" && pwd)/aralikli_sunucu.py" "$PORT" "$K" >/dev/null 2>&1 &
echo $! > "$K/pid"
for i in $(seq 1 30); do curl -s "http://127.0.0.1:$PORT/repos/avsessisozx/redmi-sunucu/releases/latest" | grep -q v9.9.9 && break; sleep 0.2; done
echo "Sahte GitHub hazır: port $PORT"
