#!/usr/bin/env bash
# Panel API uçtan uca testi. Kullanım: api_test.sh http://127.0.0.1:8080 kullanici sifre
set -eu  # pipefail yok: "curl | grep -q" büyük yanıtlarda SIGPIPE ile yanlış hata verir
BASE="$1"; KUL="$2"; SIF="$3"
GECICI="$(mktemp -d)"
trap 'rm -rf "$GECICI"' EXIT
GECTI=0; KALDI=0
ok()   { echo "  GEÇTİ: $1"; GECTI=$((GECTI+1)); }
fail() { echo "  KALDI: $1"; KALDI=$((KALDI+1)); }
kod()  { curl -s -o /dev/null -w '%{http_code}' "$@"; }
A=(-u "$KUL:$SIF")

echo "== API testi: $BASE"
[ "$(curl -s "$BASE/saglik")" = "tamam" ] && ok "sağlık ucu" || fail "sağlık ucu"
[ "$(kod "$BASE/")" = "401" ] && ok "girişsiz 401" || fail "girişsiz 401"
[ "$(kod -u "$KUL:yanlis" "$BASE/api/durum")" = "401" ] && ok "yanlış şifre 401" || fail "yanlış şifre 401"
# Not: "curl | grep -q" pipefail ile büyük yanıtlarda SIGPIPE verir; önce değişkene al.
PANEL="$(curl -s "${A[@]}" "$BASE/")"
grep -q "Redmi Sunucu" <<< "$PANEL" && ok "panel sayfası" || fail "panel sayfası"
curl -s "${A[@]}" "$BASE/api/durum" | grep -q '"surum"' && ok "durum JSON" || fail "durum JSON"

head -c 3145728 /dev/urandom > "$GECICI/buyuk.bin"
[ "$(kod "${A[@]}" -F "dosya=@$GECICI/buyuk.bin" "$BASE/api/yukle?yol=")" = "200" ] && ok "3 MB yükleme" || fail "3 MB yükleme"
curl -s "${A[@]}" "$BASE/api/dosyalar?yol=" | grep -q '"buyuk.bin"' && ok "listede görünüyor" || fail "listede görünüyor"
curl -s "${A[@]}" -o "$GECICI/geri.bin" "$BASE/api/indir?yol=buyuk.bin"
cmp -s "$GECICI/buyuk.bin" "$GECICI/geri.bin" && ok "indirilen dosya aynı" || fail "indirilen dosya aynı"

echo "merhaba" > "$GECICI/ğüş dosya.txt"
[ "$(kod "${A[@]}" -F "dosya=@$GECICI/ğüş dosya.txt" "$BASE/api/yukle?yol=")" = "200" ] && ok "Türkçe adlı yükleme" || fail "Türkçe adlı yükleme"
[ "$(curl -s "${A[@]}" "$BASE/api/indir?yol=%C4%9F%C3%BC%C5%9F%20dosya.txt")" = "merhaba" ] && ok "Türkçe adlı indirme" || fail "Türkçe adlı indirme"

[ "$(kod "${A[@]}" -H 'Content-Type: application/json' -d '{"yol":"","ad":"klasor1"}' "$BASE/api/klasor")" = "200" ] && ok "klasör oluşturma" || fail "klasör oluşturma"
[ "$(kod "${A[@]}" -F "dosya=@$GECICI/buyuk.bin" "$BASE/api/yukle?yol=klasor1")" = "200" ] && ok "alt klasöre yükleme" || fail "alt klasöre yükleme"
curl -s "${A[@]}" "$BASE/api/dosyalar?yol=klasor1" | grep -q '"buyuk.bin"' && ok "alt klasör listesi" || fail "alt klasör listesi"

[ "$(kod "${A[@]}" "$BASE/api/dosyalar?yol=..")" = "400" ] && ok "klasör dışına çıkış engelli" || fail "klasör dışına çıkış engelli"
[ "$(kod "${A[@]}" "$BASE/api/indir?yol=../../../../etc/passwd")" = "400" ] && ok "passwd okuma engelli" || fail "passwd okuma engelli"
[ "$(kod "${A[@]}" -F "dosya=@$GECICI/buyuk.bin" "$BASE/api/yukle?yol=../")" = "400" ] && ok "dışarı yükleme engelli" || fail "dışarı yükleme engelli"

[ "$(kod "${A[@]}" -H 'Content-Type: application/json' -d '{"yol":""}' "$BASE/api/sil")" = "400" ] && ok "kök silme engelli" || fail "kök silme engelli"
[ "$(kod "${A[@]}" -H 'Content-Type: application/json' -d '{"yol":"klasor1"}' "$BASE/api/sil")" = "200" ] && ok "klasör silme" || fail "klasör silme"
[ "$(kod "${A[@]}" -H 'Content-Type: application/json' -d '{"yol":"buyuk.bin"}' "$BASE/api/sil")" = "200" ] && ok "dosya silme" || fail "dosya silme"
curl -s "${A[@]}" "$BASE/api/dosyalar?yol=" | grep -q '"buyuk.bin"' && fail "silinen dosya hâlâ listede" || ok "silinen dosya listede yok"

RAPOR="$(curl -s "${A[@]}" "$BASE/api/hata-raporu")"
grep -q "HATA RAPORU" <<< "$RAPOR" && ok "hata raporu" || fail "hata raporu"
curl -s "${A[@]}" "$BASE/api/gunluk" | grep -q "Yüklendi" && ok "günlük kayıtları" || fail "günlük kayıtları"

echo "== Sonuç: $GECTI geçti, $KALDI kaldı"
[ "$KALDI" -eq 0 ]
