#!/usr/bin/env bash
# Arama, küçük resim (önizleme) ve paylaşım linki testi — yalnız panel API'siyle; bilgisayarda ve emülatörde çalışır.
# Kullanım: paylas_test.sh <panel> <kullanıcı> <şifre>
# Ortam: FFMPEG — test fotoğrafı/videosu üretmek için bilgisayardaki ffmpeg (yoksa küçük resim adımı atlanır).
set -eu
BASE="$1"; A=(-u "$2:$3")
T="$(mktemp -d)"
ok() { echo "  GEÇTİ: $1"; }
fail() { echo "  KALDI: $1"; cat "$T/yanit.json" 2>/dev/null; echo; exit 1; }
post() { curl -s -o "$T/yanit.json" -w '%{http_code}' "${A[@]}" -H 'Content-Type: application/json' -d "$2" "$BASE$1"; }
yanit() { python3 -c "import json; print(json.load(open('$T/yanit.json'))$1)"; }
kodla() { python3 -c 'import sys,urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$1"; }
yukle() { curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -F "dosya=@$2;filename=$3" "$BASE/api/yukle?yol=$(kodla "$1")"; }
ara() { curl -s -o "$T/yanit.json" -w '%{http_code}' "${A[@]}" -G --data-urlencode "q=$1" --data-urlencode "yol=${2:-}" "$BASE/api/ara"; }
bulunanlar() { python3 -c "import json; print('|'.join(sorted(b['yol'] for b in json.load(open('$T/yanit.json'))['sonuc'])))"; }

echo "== Arama, önizleme, paylaşım testi"
post /api/klasor '{"yol":"","ad":"Ara"}' >/dev/null
post /api/klasor '{"yol":"Ara","ad":"Tatil Fotoğrafları"}' >/dev/null
printf 'paylaşılan metin 123\n' > "$T/not.txt"
[ "$(yukle "Ara/Tatil Fotoğrafları" "$T/not.txt" "Deniz Kenarı.txt")" = 200 ] || fail "dosya yüklenemedi"
[ "$(yukle Ara "$T/not.txt" "not.txt")" = 200 ] || fail "dosya yüklenemedi"

echo "-- Arama"
[ "$(ara FOTOGRAF)" = 200 ] && [ "$(bulunanlar)" = "Ara/Tatil Fotoğrafları" ] && ok "Türkçe harf ve büyük/küçük farkı olmadan klasör bulundu" || fail "arama: $(bulunanlar)"
[ "$(ara "deniz kenari")" = 200 ] && [ "$(bulunanlar)" = "Ara/Tatil Fotoğrafları/Deniz Kenarı.txt" ] && ok "iki kelimeyle alt klasördeki dosya bulundu" || fail "arama 2: $(bulunanlar)"
[ "$(ara not "Ara/Tatil Fotoğrafları")" = 200 ] && [ -z "$(bulunanlar)" ] && ok "arama yalnız seçili klasörün altına bakıyor" || fail "arama kapsamı: $(bulunanlar)"
[ "$(ara x)" = 400 ] && ok "tek harf reddedildi" || fail "tek harf"
[ "$(ara not "../")" = 400 ] && ok "kök dışı arama reddedildi" || fail "kök dışı arama"

if [ -n "${FFMPEG:-}" ]; then
  echo "-- Küçük resim"
  "$FFMPEG" -loglevel error -f lavfi -i testsrc=size=1600x900 -frames:v 1 "$T/deniz.jpg"
  "$FFMPEG" -loglevel error -f lavfi -i testsrc=duration=4:size=640x360:rate=25 -c:v libx264 -preset ultrafast -pix_fmt yuv420p "$T/klip.mp4"
  "$FFMPEG" -loglevel error -f lavfi -i testsrc=duration=1:size=320x240:rate=10 -c:v libx264 -preset ultrafast -pix_fmt yuv420p "$T/kisa.mp4"
  [ "$(yukle "Ara/Tatil Fotoğrafları" "$T/deniz.jpg" "deniz.jpg")" = 200 ] || fail "fotoğraf yüklenemedi"
  [ "$(yukle Ara "$T/klip.mp4" "klip.mp4")" = 200 ] || fail "video yüklenemedi"
  [ "$(yukle Ara "$T/kisa.mp4" "kısa.mp4")" = 200 ] || fail "video yüklenemedi"
  for y in "Ara/Tatil Fotoğrafları/deniz.jpg" "Ara/klip.mp4" "Ara/kısa.mp4"; do
    K="$(curl -s -o "$T/k.jpg" -w '%{http_code} %{content_type}' "${A[@]}" "$BASE/api/kucuk?yol=$(kodla "$y")")"
    [ "$K" = "200 image/jpeg" ] || fail "küçük resim: $y → $K"
    O="$("$FFMPEG" -hide_banner -i "$T/k.jpg" 2>&1 | grep -o '160x160' | head -1 || true)"
    [ "$O" = 160x160 ] && ok "küçük resim 160x160: $y ($(wc -c < "$T/k.jpg") bayt)" || fail "küçük resim boyutu: $y"
  done
  S=$(date +%s%N)
  curl -s -o /dev/null "${A[@]}" "$BASE/api/kucuk?yol=$(kodla "Ara/klip.mp4")"
  [ $(( ($(date +%s%N) - S) / 1000000 )) -lt 1500 ] && ok "ikinci istek önbellekten" || fail "önbellek yavaş"
  [ "$(curl -s -o /dev/null -w '%{http_code}' "${A[@]}" "$BASE/api/kucuk?yol=Ara/not.txt")" = 404 ] && ok "metin dosyasında önizleme yok (404)" || fail "metinde önizleme"
fi

echo "-- Paylaşım linki"
[ "$(post /api/paylas '{"yol":"Ara/Tatil Fotoğrafları/Deniz Kenarı.txt","saat":1}')" = 200 ] || fail "paylaşım oluşmadı"
K="$(yanit "['anahtar']")"
[ "${#K}" -ge 22 ] && ok "paylaşım anahtarı ${#K} karakter" || fail "kısa anahtar"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/api/indir?yol=Ara/not.txt")" = 401 ] || fail "şifresiz /api/indir açık!"
[ "$(curl -s "$BASE/p/$K")" = "paylaşılan metin 123" ] && ok "link şifresiz açıldı, içerik doğru" || fail "link içeriği"
H="$(curl -s -D - -o /dev/null "$BASE/p/$K?indir=1" | tr -d '\r')"
echo "$H" | grep -qi '^content-disposition: attachment' && echo "$H" | grep -qi 'x-robots-tag: noindex' && ok "indir=1 ile ek olarak iniyor, arama motoruna kapalı" || { echo "$H"; fail "başlıklar"; }
[ "$(curl -s -H 'Range: bytes=13-17' "$BASE/p/$K")" = "metin" ] && ok "parça parça indirme (Range)" || fail "Range"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/p/yanlisanahtar1234567890")" = 404 ] && ok "yanlış anahtar 404" || fail "yanlış anahtar"
curl -s "${A[@]}" "$BASE/api/paylasimlar" | python3 -c "import json,sys; l=json.load(sys.stdin)['liste']; p=[x for x in l if x['anahtar']=='$K'][0]; sys.exit(0 if p['indirme']==2 and p['var'] else 1)" && ok "listede 2 açılış sayıldı (Range sayılmadı)" || { curl -s "${A[@]}" "$BASE/api/paylasimlar"; fail "sayaç"; }
[ "$(post /api/paylas '{"yol":"Ara","saat":1}')" = 400 ] && ok "klasör paylaşımı reddedildi" || fail "klasör paylaşıldı"
[ "$(post /api/paylas '{"yol":"Ara/not.txt","saat":9999}')" = 400 ] && ok "çok uzun süre reddedildi" || fail "süre sınırı"
[ "$(post /api/paylas '{"yol":"../x","saat":1}')" = 400 ] && ok "kök dışı paylaşım reddedildi" || fail "kök dışı paylaşım"
[ "$(post /api/paylas/sil "{\"anahtar\":\"$K\"}")" = 200 ] || fail "paylaşım silinemedi"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/p/$K")" = 404 ] && ok "kapatılan link 404" || fail "kapatılan link açık"

post /api/sil '{"yol":"Ara"}' >/dev/null
rm -rf "$T"
echo "== Arama, önizleme, paylaşım testi tamam"
