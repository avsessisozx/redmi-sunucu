#!/usr/bin/env bash
# İngilizce arayüz: bot mesajları, panel dili ve API hataları (dil = "en"), sahte Bot API ile.
# Kullanım: telegram_en_test.sh <redmi-sunucu programı> <ek klasörü: aria2c ve video/>
set -euo pipefail
PROG="$(readlink -f "$1")"; EK="$(readlink -f "$2")"
KOK="${KOK:-$(cd "$(dirname "$0")/.." && pwd)}"
T="$(mktemp -d)"
P="$T/prog"; mkdir -p "$P" "$T/veri" "$T/www"
ln -s "$EK/aria2c" "$P/aria2c"; ln -s "$EK/video" "$P/video"
printf '#!/bin/sh\nexec python3 "%s/tests/sahte_telegram.py" "$@"\n' "$KOK" > "$P/telegram-bot-api"
chmod +x "$P/telegram-bot-api" "$EK/aria2c" 2>/dev/null || true
cat > "$T/veri/ayar.toml" <<EOF
port = 18090
kullanici = "admin"
sifre = "deneme123"
dosya_klasoru = "$T/Sunucu"
gunluk_dosyasi = "$T/veri/gunluk.txt"
dil = "en"
[pil]
aktif = false
[tailscale]
aktif = false
[guncelleme]
otomatik_kontrol = false
[indirme]
program_klasoru = "$P"
durum_klasoru = "$T/veri/indirme"
EOF
A="-s -u admin:deneme123"
API=http://127.0.0.1:18090
TG=http://127.0.0.1:8081
temizle() { kill $(jobs -p) 2>/dev/null || true; pkill -9 -f "$T" 2>/dev/null || true; }
trap temizle EXIT
kaldi() { echo "KALDI: $1"; tail -30 "$T/veri/gunluk.txt" || true; exit 1; }
kayit() { curl -s $TG/_kayit; }
ekle() { curl -s -X POST -H 'Content-Type: application/json' -d "$1" $TG/_ekle >/dev/null; }
bekle() {
  local sure="$1" ifade="$2"
  for _ in $(seq 1 "$sure"); do
    kayit | python3 -c "import json,sys; k=json.load(sys.stdin); sys.exit(0 if ($ifade) else 1)" 2>/dev/null && return 0
    sleep 1
  done
  return 1
}
python3 "$KOK/tests/sahte_telegram.py" --http-port=18082 &
export RS_TELEGRAM_BULUT=http://127.0.0.1:18082
head -c 1048576 /dev/urandom > "$T/www/deneme.zip"
(cd "$T/www" && exec python3 -m http.server 8766 --bind 127.0.0.1 >/dev/null 2>&1) &

"$PROG" --ayar "$T/veri/ayar.toml" > "$T/cikti.txt" 2>&1 &
for _ in $(seq 1 30); do curl -s $API/saglik | grep -q tamam && break; sleep 1; done
curl -s $API/saglik | grep -q tamam || { cat "$T/cikti.txt"; kaldi "sunucu açılmadı"; }

echo "-- Panel ve API İngilizce"
curl $A $API/ | grep '<html lang="en">' >/dev/null && echo "  GEÇTİ: panel lang=en" || kaldi "panel dili"
curl $A $API/api/durum | grep -q '"dil":"en"' && echo "  GEÇTİ: durum dil=en" || kaldi "durum dili"
curl $A -X POST -H 'Content-Type: application/json' -d '{"yol":"../..","ad":"x"}' "$API/api/klasor" | grep -q 'invalid path\|outside the root' && echo "  GEÇTİ: API hatası İngilizce" || kaldi "API hatası"

echo "-- Bot İngilizce"
curl $A -X POST -H 'Content-Type: application/json' -d '{"aktif":true,"bot_anahtari":"123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw1","api_id":"12345","api_hash":"0123456789abcdef0123456789abcdef"}' $API/api/telegram/ayar | grep -q tamam || kaldi "ayar kaydı"
for _ in $(seq 1 30); do curl $A $API/api/telegram | grep -q '"durum":"bagli"' && break; sleep 1; done
curl $A $API/api/telegram | grep -q '"durum":"bagli"' || kaldi "bağlanmadı"
bekle 10 "any(c['yontem']=='setMyCommands' and any(x['command']=='status' for x in c['govde']['commands']) for c in k)" && echo "  GEÇTİ: komut menüsü İngilizce" || { kayit; kaldi "setMyCommands"; }
ekle '{"message":{"message_id":1,"from":{"id":111,"first_name":"Ann"},"chat":{"id":111,"type":"private"},"text":"/start"}}'
bekle 10 "any(c['yontem']=='sendMessage' and 'You are now the owner' in c['govde'].get('text','') for c in k)" && echo "  GEÇTİ: /start İngilizce" || { kayit; kaldi "/start"; }
ekle '{"message":{"message_id":2,"from":{"id":111},"chat":{"id":111,"type":"private"},"text":"/status"}}'
bekle 10 "any(c['yontem']=='sendMessage' and 'Free space' in c['govde'].get('text','') for c in k)" && echo "  GEÇTİ: /status İngilizce" || { kayit; kaldi "/status"; }
ekle '{"message":{"message_id":3,"from":{"id":111},"chat":{"id":111,"type":"private"},"text":"/jobs"}}'
bekle 10 "any(c['yontem']=='sendMessage' and 'No running jobs' in c['govde'].get('text','') for c in k)" && echo "  GEÇTİ: /jobs İngilizce" || { kayit; kaldi "/jobs"; }
ekle '{"message":{"message_id":4,"from":{"id":111},"chat":{"id":111,"type":"private"},"text":"/clearcookies"}}'
bekle 10 "any(c['yontem']=='sendMessage' and 'No saved cookies' in c['govde'].get('text','') for c in k)" && echo "  GEÇTİ: /clearcookies" || { kayit; kaldi "/clearcookies"; }
ekle '{"my_chat_member":{"chat":{"id":-100,"title":"Test Group","type":"supergroup"},"from":{"id":111},"new_chat_member":{"status":"member"}}}'
bekle 10 "any(c['yontem']=='sendMessage' and c['govde'].get('chat_id')==-100 and 'Ready.' in c['govde'].get('text','') for c in k)" && echo "  GEÇTİ: gruba İngilizce selam" || { kayit; kaldi "grup selamı"; }
ekle '{"message":{"message_id":10,"from":{"id":111},"chat":{"id":-100,"type":"supergroup","title":"Test Group"},"text":"get http://127.0.0.1:8766/deneme.zip"}}'
bekle 60 "any(c['yontem']=='sendDocument' and c['govde'].get('chat_id')==-100 for c in k)" && echo "  GEÇTİ: dosya gruba yüklendi" || { kayit; kaldi "yükleme"; }
bekle 5 "not any('İndiriliyor' in c['govde'].get('text','') or 'yükleniyor' in c['govde'].get('text','') for c in k)" && echo "  GEÇTİ: Türkçe ilerleme mesajı yok" || { kayit; kaldi "Türkçe mesaj kaldı"; }
echo "TAMAM: İngilizce testleri geçti"
