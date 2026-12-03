#!/usr/bin/env bash
# Dosya işlemleri testi (arşiv aç/sıkıştır, video dönüştür) — yalnız panel API'siyle; bilgisayarda ve emülatörde çalışır.
# Kullanım: islem_test.sh <panel> <kullanıcı> <şifre>
# Ortam: FFMPEG — test videosu üretmek için bilgisayardaki ffmpeg (yoksa dönüştürme adımı atlanır).
set -eu
BASE="$1"; A=(-u "$2:$3")
T="$(mktemp -d)"
ok() { echo "  GEÇTİ: $1"; }
fail() { echo "  KALDI: $1"; curl -s "${A[@]}" "$BASE/api/islemler"; echo; exit 1; }
post() { curl -s -o "$T/yanit.json" -w '%{http_code}' "${A[@]}" -H 'Content-Type: application/json' -d "$2" "$BASE$1"; }
yanit() { python3 -c "import json; print(json.load(open('$T/yanit.json'))$1)"; }
yukle() { curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -F "dosya=@$2;filename=$3" "$BASE/api/yukle?yol=$1"; }
indir() { curl -s "${A[@]}" -G --data-urlencode "yol=$1" "$BASE/api/indir"; }
var_mi() { curl -s "${A[@]}" -G --data-urlencode "yol=$1" "$BASE/api/dosyalar" | python3 -c "import json,sys; sys.exit(0 if any(g['ad']=='$2' for g in json.load(sys.stdin)['girdiler']) else 1)" 2>/dev/null; }
# bekle_is <id> : iş bitene kadar bekler, son durumu yazar
bekle_is() {
  local d=""
  for _ in $(seq 1 240); do
    d="$(curl -s "${A[@]}" "$BASE/api/islemler" | python3 -c "import json,sys; l=[i for i in json.load(sys.stdin)['liste'] if i['id']=='$1']; print(l[0]['durum'] if l else 'yok')")"
    case "$d" in bitti|hata|iptal|yok) break ;; esac
    sleep 1
  done
  echo "$d"
}
is_alani() { curl -s "${A[@]}" "$BASE/api/islemler" | python3 -c "import json,sys; l=[i for i in json.load(sys.stdin)['liste'] if i['id']=='$1']; print(l[0]$2)"; }

echo "== Dosya işlemleri testi"
curl -s "${A[@]}" "$BASE/api/islemler" | grep -q '"yedizip":true' && ok "7-Zip programı bulundu" || fail "7-Zip yok"
post /api/klasor '{"yol":"","ad":"Islem"}' >/dev/null
mkdir -p "$T/kaynak/alt klasör"
head -c 300000 /dev/urandom > "$T/kaynak/büyük veri.bin"
echo "merhaba dünya" > "$T/kaynak/alt klasör/şiir.txt"
python3 - "$T" <<'PY'
import sys, os, zipfile, tarfile
t = sys.argv[1]
with zipfile.ZipFile(f"{t}/deneme.zip", "w", zipfile.ZIP_DEFLATED) as z:
    for kok, _, dosyalar in os.walk(f"{t}/kaynak"):
        for d in dosyalar:
            p = os.path.join(kok, d); z.write(p, os.path.relpath(p, f"{t}/kaynak"))
with zipfile.ZipFile(f"{t}/kacak.zip", "w") as z:
    z.writestr("../kacak.txt", "dışarı çıkmamalı")
    z.writestr("icerde.txt", "içeride")
with tarfile.open(f"{t}/paket.tar.gz", "w:gz") as tf:
    tf.add(f"{t}/kaynak", arcname="paket")
PY
echo "arşiv değil" > "$T/sahte.zip"
for f in deneme.zip kacak.zip paket.tar.gz sahte.zip; do [ "$(yukle Islem "$T/$f" "$f")" = "200" ] || fail "$f yüklenemedi"; done
ok "test dosyaları yüklendi"

echo "-- Arşiv açma"
[ "$(post /api/islem/ac '{"yol":"Islem/deneme.zip"}')" = "200" ] || fail "aç isteği: $(cat "$T/yanit.json")"
I="$(yanit "['id']")"; [ "$(bekle_is "$I")" = "bitti" ] && ok "zip açıldı" || fail "zip açılamadı"
[ "$(is_alani "$I" "['cikti']")" = "Islem/deneme" ] && ok "çıktı klasörü: Islem/deneme" || fail "çıktı yolu $(is_alani "$I" "['cikti']")"
cmp -s <(indir "Islem/deneme/büyük veri.bin") "$T/kaynak/büyük veri.bin" && ok "açılan dosya aslıyla aynı" || fail "içerik farklı"
[ "$(indir "Islem/deneme/alt klasör/şiir.txt")" = "merhaba dünya" ] && ok "Türkçe adlı alt klasör ve dosya" || fail "Türkçe ad"
post /api/islem/ac '{"yol":"Islem/deneme.zip"}' >/dev/null; I="$(yanit "['id']")"; bekle_is "$I" >/dev/null
var_mi Islem "deneme (2)" && ok "ikinci açış üstüne yazmadı: 'deneme (2)'" || fail "ikinci açış"
post /api/islem/ac '{"yol":"Islem/paket.tar.gz"}' >/dev/null; I="$(yanit "['id']")"
[ "$(bekle_is "$I")" = "bitti" ] && var_mi "Islem/paket/paket" "büyük veri.bin" && ! var_mi "Islem/paket" "paket.tar" && ok ".tar.gz tek adımda açıldı (ara .tar silindi)" || fail ".tar.gz"
post /api/islem/ac '{"yol":"Islem/kacak.zip"}' >/dev/null; I="$(yanit "['id']")"; bekle_is "$I" >/dev/null
! var_mi Islem "kacak.txt" && ! var_mi "" "kacak.txt" && ok "'../' ile klasör dışına yazılamadı" || fail "zip-slip: dosya dışarı çıktı!"
post /api/islem/ac '{"yol":"Islem/sahte.zip"}' >/dev/null; I="$(yanit "['id']")"
[ "$(bekle_is "$I")" = "hata" ] && is_alani "$I" "['hata']" | grep -q "arşiv değil" && ok "arşiv olmayan dosya anlaşılır hatayla reddedildi" || fail "sahte arşiv: $(is_alani "$I" "['hata']")"
! var_mi Islem "sahte" && ok "başarısız açılışta boş klasör kalmadı" || fail "boş klasör kaldı"
[ "$(post /api/islem/ac '{"yol":"../../etc/passwd"}')" = "400" ] && ok "kök dışı yol reddedildi" || fail "kök dışı yol"
[ "$(post /api/islem/ac '{"yol":""}')" = "400" ] && ok "boş yol reddedildi" || fail "boş yol"

echo "-- Sıkıştırma"
[ "$(post /api/islem/sikistir '{"yollar":["Islem/deneme"],"tur":"7z"}')" = "200" ] || fail "sıkıştır isteği: $(cat "$T/yanit.json")"
I="$(yanit "['id']")"; [ "$(bekle_is "$I")" = "bitti" ] && var_mi Islem "deneme.7z" && ok "klasör 7z yapıldı" || fail "7z"
post /api/islem/ac '{"yol":"Islem/deneme.7z"}' >/dev/null; I="$(yanit "['id']")"; bekle_is "$I" >/dev/null
cmp -s <(indir "Islem/deneme (3)/deneme/büyük veri.bin") "$T/kaynak/büyük veri.bin" && ok "7z geri açılınca aynı" || fail "7z içeriği"
[ "$(post /api/islem/sikistir '{"yollar":["Islem/deneme.zip","Islem/paket.tar.gz"],"ad":"ikisi","tur":"zip"}')" = "200" ] || fail "çoklu sıkıştırma"
I="$(yanit "['id']")"; [ "$(bekle_is "$I")" = "bitti" ] && var_mi Islem "ikisi.zip" && ok "iki dosya tek zip" || fail "çoklu zip"
[ "$(post /api/islem/sikistir '{"yollar":["Islem/deneme.zip","Islem/deneme/alt klasör"],"tur":"zip"}')" = "400" ] && ok "farklı klasörlerden seçim reddedildi" || fail "farklı klasör"
[ "$(post /api/islem/sikistir '{"yollar":["Islem/deneme.zip"],"tur":"exe"}')" = "400" ] && ok "bilinmeyen tür reddedildi" || fail "tür"

if [ -n "${FFMPEG:-}" ]; then
  echo "-- Video dönüştürme"
  "$FFMPEG" -loglevel error -f lavfi -i testsrc=duration=4:size=1280x960:rate=25 -f lavfi -i sine=duration=4 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -shortest -f matroska "$T/klip.mkv"
  "$FFMPEG" -loglevel error -f lavfi -i testsrc=duration=300:size=1280x720:rate=30 -c:v libx264 -preset ultrafast -crf 40 -pix_fmt yuv420p "$T/uzun.mp4"
  "$FFMPEG" -loglevel error -f lavfi -i testsrc=duration=2:size=320x240:rate=25 -c:v libx264 -pix_fmt yuv420p "$T/sessiz.mp4"
  for f in klip.mkv uzun.mp4 sessiz.mp4; do [ "$(yukle Islem "$T/$f" "$f")" = "200" ] || fail "$f yüklenemedi"; done
  [ "$(post /api/islem/donustur '{"yol":"Islem/klip.mkv","tur":"720p"}')" = "200" ] || fail "dönüştür isteği: $(cat "$T/yanit.json")"
  I="$(yanit "['id']")"; [ "$(bekle_is "$I")" = "bitti" ] && ok "MKV → 720p MP4" || fail "720p: $(is_alani "$I" "['hata']")"
  indir "Islem/klip (720p).mp4" > "$T/c.mp4"
  "$FFMPEG" -hide_banner -i "$T/c.mp4" 2>&1 | grep -q "960x720" && ok "çözünürlük 960x720 (oran korundu)" || fail "çözünürlük: $("$FFMPEG" -hide_banner -i "$T/c.mp4" 2>&1 | grep Video)"
  [ "$(is_alani "$I" "['yuzde']")" = "100" ] && ok "ilerleme %100" || fail "yüzde"
  post /api/islem/donustur '{"yol":"Islem/klip.mkv","tur":"mp3"}' >/dev/null; I="$(yanit "['id']")"
  [ "$(bekle_is "$I")" = "bitti" ] && indir "Islem/klip.mp3" > "$T/c.mp3" && "$FFMPEG" -hide_banner -i "$T/c.mp3" 2>&1 | grep -q "Audio: mp3" && ok "videodan MP3 ses" || fail "mp3: $(is_alani "$I" "['hata']")"
  post /api/islem/donustur '{"yol":"Islem/sessiz.mp4","tur":"mp3"}' >/dev/null; I="$(yanit "['id']")"
  [ "$(bekle_is "$I")" = "hata" ] && is_alani "$I" "['hata']" | grep -q "ses yok" && ! var_mi Islem "sessiz.mp3" && ok "sessiz videoda anlaşılır hata, yarım dosya yok" || fail "sessiz: $(is_alani "$I" "['hata']")"
  [ "$(post /api/islem/donustur '{"yol":"Islem/klip.mkv","tur":"exe"}')" = "400" ] && ok "bilinmeyen dönüşüm reddedildi" || fail "dönüşüm türü"
  post /api/islem/donustur '{"yol":"Islem/uzun.mp4","tur":"mp4"}' >/dev/null; I="$(yanit "['id']")"
  for _ in $(seq 1 30); do [ "$(is_alani "$I" "['durum']")" = "calisiyor" ] && break; sleep 0.5; done
  sleep 2
  [ "$(post /api/islem/iptal "{\"id\":\"$I\"}")" = "200" ] || fail "iptal isteği"
  [ "$(bekle_is "$I")" = "iptal" ] && ok "süren dönüştürme iptal edildi" || fail "iptal olmadı"
  sleep 1; ! var_mi Islem "uzun (uyumlu).mp4" && ok "iptal edilen işin yarım dosyası silindi" || fail "yarım dosya kaldı"
fi
[ "$(post /api/islem/temizle '{}')" = "200" ] && curl -s "${A[@]}" "$BASE/api/islemler" | python3 -c "import json,sys; sys.exit(0 if not json.load(sys.stdin)['liste'] else 1)" && ok "biten işler temizlendi" || fail "temizle"
post /api/sil '{"yol":"Islem"}' >/dev/null
rm -rf "$T"
echo "== Dosya işlemleri testi tamam"
