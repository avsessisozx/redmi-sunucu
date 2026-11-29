#!/usr/bin/env bash
# Güncelleme akışı testi: sahte GitHub (yerel HTTP) + sahte magisk.
# Kullanım: guncelleme_test.sh <panel adresi> <kullanıcı> <şifre> <işaret dosyası komutu>
# Çağıran, programın ayarında api_adresi'ni sahte sunucuya, magisk'i sahte betiğe,
# yeniden_baslat'ı bir işaret dosyası oluşturan komuta yönlendirmiş olmalı.
# $KONTROL_MAGISK: sahte magisk'in çağrıldığını doğrulayan komut (ör. "test -f /yol/magisk.log").
# $KONTROL_YENIDEN: yeniden başlatma işaretini doğrulayan komut.
set -eu  # pipefail yok: "curl | grep -q" büyük yanıtlarda SIGPIPE ile yanlış hata verir
BASE="$1"; A=(-u "$2:$3")
ok() { echo "  GEÇTİ: $1"; }; fail() { echo "  KALDI: $1"; exit 1; }
echo "== Güncelleme testi"
J="$(curl -s "${A[@]}" -X POST "$BASE/api/guncelleme/kontrol")"; echo "  $J"
echo "$J" | grep -q '"yeni_var":true' && echo "$J" | grep -q '"son":"9.9.9"' && ok "yeni sürüm bulundu" || fail "yeni sürüm bulunamadı"
curl -s "${A[@]}" "$BASE/api/durum" | grep -q '"yeni_var":true' && ok "durumda yeni sürüm bilgisi" || fail "durumda yok"
[ "$(curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -X POST "$BASE/api/guncelleme/kur")" = "200" ] && ok "kurulum başladı" || fail "kurulum başlamadı"
for i in $(seq 1 60); do curl -s "${A[@]}" "$BASE/api/guncelleme" | grep -q '"asama":"\(kuruldu\|hata\)"' && break; sleep 1; done
G="$(curl -s "${A[@]}" "$BASE/api/guncelleme")"; echo "  $G"
echo "$G" | grep -q '"asama":"kuruldu"' && ok "indirildi, doğrulandı, magisk ile kuruldu" || fail "kurulum bitmedi"
eval "$KONTROL_MAGISK" && ok "magisk --install-module doğru zip ile çağrıldı" || fail "magisk çağrısı"
[ "$(curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -X POST "$BASE/api/yeniden-baslat")" = "200" ] && ok "yeniden başlat isteği" || fail "yeniden başlat isteği"
for i in $(seq 1 10); do eval "$KONTROL_YENIDEN" && break; sleep 1; done
eval "$KONTROL_YENIDEN" && ok "yeniden başlatma komutu çalıştı" || fail "yeniden başlatma komutu"
echo "== Güncelleme testi tamam"
