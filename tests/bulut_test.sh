#!/usr/bin/env bash
# Bulut (rclone) testi — yalnız panel API'siyle; bilgisayarda ve emülatörde çalışır.
# Gerçek Google hesabı kullanılmaz: "bulut" olarak sunucunun gördüğü bir klasör (rclone alias) bağlanır.
# Google bağlama akışı da denenir: bağlantı adresi alınır, yanlış dönüş adresi reddedilmeli.
# Kullanım: bulut_test.sh <panel> <kullanıcı> <şifre> <bulut klasörü (sunucunun gördüğü yol)>
# Ortam: KONTROL — bulut klasörüne bakmak için komut öneki (bilgisayarda boş, emülatörde "adb shell").
set -eu
BASE="$1"; A=(-u "$2:$3"); BD="$4"; KONTROL="${KONTROL:-}"
T="$(mktemp -d)"
ok() { echo "  GEÇTİ: $1"; }
fail() { echo "  KALDI: $1"; cat "$T/yanit.json" 2>/dev/null; echo; curl -s "${A[@]}" "$BASE/api/islemler"; echo; exit 1; }
post() { curl -s -o "$T/yanit.json" -w '%{http_code}' "${A[@]}" -H 'Content-Type: application/json' -d "$2" "$BASE$1"; }
jpost() { python3 -c "import json,sys; print(json.dumps(sys.argv[1]))" "$1"; }
yanit() { python3 -c "import json; print(json.load(open('$T/yanit.json'))$1)"; }
yukle() { curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -F "dosya=@$2;filename=$3" "$BASE/api/yukle?yol=$(python3 -c 'import sys,urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$1")"; }
var_mi() { curl -s "${A[@]}" -G --data-urlencode "yol=$1" "$BASE/api/dosyalar" | python3 -c "import json,sys; sys.exit(0 if any(g['ad']=='$2' for g in json.load(sys.stdin)['girdiler']) else 1)" 2>/dev/null; }
uzak() { if [ -n "$KONTROL" ]; then $KONTROL "$1" | tr -d '\r'; else sh -c "$1"; fi; }
bekle_is() {
  local d=""
  for _ in $(seq 1 120); do
    d="$(curl -s "${A[@]}" "$BASE/api/islemler" | python3 -c "import json,sys; l=[i for i in json.load(sys.stdin)['liste'] if i['id']=='$1']; print(l[0]['durum'] if l else 'yok')")"
    case "$d" in bitti|hata|iptal|yok) break ;; esac
    sleep 1
  done
  echo "$d"
}

echo "== Bulut (rclone) testi"
B="$(curl -s "${A[@]}" "$BASE/api/bulut")"
echo "$B" | grep -q '"program":true' && echo "$B" | grep -q '"bagli":false' && ok "rclone var, bulut bağlı değil" || { echo "$B"; fail "/api/bulut"; }
post /api/klasor '{"yol":"","ad":"Bulut"}' >/dev/null
printf 'merhaba bulut\n' > "$T/ç.txt"
[ "$(yukle Bulut "$T/ç.txt" "çiçek.txt")" = 200 ] || fail "test dosyası yüklenemedi"
[ "$(post /api/islem/yukle '{"yol":"Bulut/çiçek.txt"}')" = 400 ] && ok "bağlı değilken yükleme reddedildi ($(yanit "['hata']"))" || fail "bağlı değilken yükleme kabul edildi"

echo "-- Google bağlama akışı"
[ "$(post /api/bulut/google '{}')" = 200 ] || fail "Google bağlantısı alınamadı"
G="$(yanit "['adres']")"
case "$G" in https://accounts.google.com/*redirect_uri=http%3A%2F%2F127.0.0.1%3A53682*) ok "Google giriş adresi alındı" ;; *) fail "beklenmeyen adres: $G" ;; esac
curl -s "${A[@]}" "$BASE/api/bulut" | grep -q '"bekliyor":true' && ok "bağlama bekliyor" || fail "bekliyor değil"
S=$(date +%s)
K="$(post /api/bulut/bagla '{"metin":"http://127.0.0.1:53682/?state=yanlis&code=sahte&scope=x"}')"
[ "$K" = 400 ] && [ $(( $(date +%s) - S )) -lt 40 ] && ok "yanlış dönüş adresi reddedildi ($(yanit "['hata']" | cut -c1-90))" || fail "yanlış dönüş adresi: HTTP $K"
curl -s "${A[@]}" "$BASE/api/bulut" | grep -q '"bagli":false' || fail "yanlış adresle bağlandı"
[ "$(post /api/bulut/bagla '{"metin":"merhaba"}')" = 400 ] && ok "anlamsız metin reddedildi" || fail "anlamsız metin kabul edildi"
[ "$(post /api/bulut/bagla '{"metin":"http://127.0.0.1:53682/?error=access_denied&state=x"}')" = 400 ] && yanit "['hata']" | grep -q "izin verilmedi" && ok "izin verilmeyince anlaşılır hata" || fail "access_denied"

echo "-- Klasöre bağlı sahte bulut"
uzak "rm -rf '$BD'; mkdir -p '$BD'"
M="$(jpost "[benim bulutum]
type = alias
remote = $BD
")"
[ "$(post /api/bulut/bagla "{\"metin\":$M}")" = 200 ] && [ "$(yanit "['tur']")" = alias ] && ok "rclone ayarı yapıştırılarak bağlandı" || fail "ayar yapıştırma"
curl -s "${A[@]}" "$BASE/api/bulut" | grep -q '"bagli":true' || fail "bağlı görünmüyor"
curl -s "${A[@]}" "$BASE/api/islemler" | grep -q '"bulut":true' || fail "/api/islemler bulut:true değil"
[ "$(post /api/bulut/klasor '{"klasor":" /../Telefon/ "}')" = 200 ] && [ "$(yanit "['klasor']")" = Telefon ] && ok "klasör adı temizlendi (Telefon)" || fail "klasör ayarı"

echo "-- Yükleme"
[ "$(post /api/islem/yukle '{"yol":"Bulut/çiçek.txt"}')" = 200 ] || fail "yükleme başlamadı"
[ "$(bekle_is "$(yanit "['id']")")" = bitti ] || fail "yükleme bitmedi"
[ "$(uzak "cat '$BD/Telefon/çiçek.txt'")" = "merhaba bulut" ] && ok "dosya buluta birebir gitti (Türkçe ad)" || fail "buluttaki dosya yanlış"
var_mi Bulut çiçek.txt && ok "kopyalamada telefondaki dosya duruyor" || fail "kopyalama dosyayı sildi"

post /api/klasor '{"yol":"Bulut","ad":"Tatil Fotoğrafları"}' >/dev/null
head -c 3000000 /dev/urandom > "$T/b.bin"; S1="$(md5sum < "$T/b.bin" | cut -d' ' -f1)"
[ "$(yukle "Bulut/Tatil Fotoğrafları" "$T/b.bin" "büyük.bin")" = 200 ] || fail "klasöre dosya yüklenemedi"
[ "$(yukle "Bulut/Tatil Fotoğrafları" "$T/ç.txt" "not.txt")" = 200 ] || fail "klasöre dosya yüklenemedi"
[ "$(post /api/islem/yukle '{"yol":"Bulut/Tatil Fotoğrafları","tasi":true}')" = 200 ] || fail "taşıma başlamadı"
[ "$(bekle_is "$(yanit "['id']")")" = bitti ] || fail "taşıma bitmedi"
S2="$(uzak "md5sum '$BD/Telefon/Tatil Fotoğrafları/büyük.bin'" | cut -d' ' -f1)"
[ "$S1" = "$S2" ] && [ "$(uzak "cat '$BD/Telefon/Tatil Fotoğrafları/not.txt'")" = "merhaba bulut" ] && ok "klasör buluta taşındı, içerik aynı" || fail "taşınan klasör yanlış ($S1 / $S2)"
var_mi Bulut "Tatil Fotoğrafları" && fail "taşınan klasör telefonda kaldı" || ok "taşınan klasör telefondan silindi"

echo "-- Hata"
uzak "rm -rf '$BD'; echo engel > '$BD'"
[ "$(post /api/islem/yukle '{"yol":"Bulut/çiçek.txt"}')" = 200 ] || fail "yükleme başlamadı"
I="$(yanit "['id']")"
[ "$(bekle_is "$I")" = hata ] && ok "bulut yazılamayınca iş hata verdi ($(curl -s "${A[@]}" "$BASE/api/islemler" | python3 -c "import json,sys; print([i for i in json.load(sys.stdin)['liste'] if i['id']=='$I'][0]['hata'][:80])"))" || fail "hata durumu yok"
var_mi Bulut çiçek.txt || fail "hatalı yüklemede dosya silindi"
uzak "rm -f '$BD'"

post /api/bulut/kopar '{}' >/dev/null
curl -s "${A[@]}" "$BASE/api/bulut" | grep -q '"bagli":false' && ok "bağlantı kaldırıldı" || fail "bağlantı kaldırılamadı"
post /api/islem/temizle '{}' >/dev/null
rm -rf "$T"
echo "== Bulut testi tamam"
