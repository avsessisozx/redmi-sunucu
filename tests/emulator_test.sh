#!/usr/bin/env bash
# Android emülatöründe (root) gerçek test.
# Kullanım: emulator_test.sh <x86_64 android programı> [ek programlar klasörü (tailscaled, tailscale)]
set -euo pipefail
PROG="$1"
EK="${2:-}"
KOK="$(cd "$(dirname "$0")/.." && pwd)"
adb wait-for-device
adb root >/dev/null; sleep 3; adb wait-for-device
adb shell id
adb shell getprop ro.build.version.release

R=/data/local/tmp/rs
adb shell "rm -rf $R; mkdir -p $R/dosyalar"
adb push "$PROG" $R/redmi-sunucu >/dev/null
adb shell chmod 755 $R/redmi-sunucu
adb shell $R/redmi-sunucu surum

cat > /tmp/ayar.toml <<TOML
port = 8080
sifre = ""
dosya_klasoru = "$R/dosyalar"
gunluk_dosyasi = "$R/gunluk.txt"
[pil]
aralik_sn = 2
[tailscale]
aktif = false
TOML
adb push /tmp/ayar.toml $R/ayar.toml >/dev/null

echo "== pil-test çıktısı (bilgi amaçlı)"
adb shell $R/redmi-sunucu pil-test --ayar $R/ayar.toml || true

echo "== 1) Doğrudan çalıştırma"
adb shell "setsid nohup $R/redmi-sunucu calistir --ayar $R/ayar.toml > $R/cikti.txt 2>&1 < /dev/null &"
adb forward tcp:18080 tcp:8080
for i in $(seq 1 60); do curl -s http://127.0.0.1:18080/saglik | grep -q tamam && break; sleep 1; done
curl -s http://127.0.0.1:18080/saglik | grep -q tamam || { adb shell cat $R/cikti.txt; echo "KALDI: sunucu açılmadı"; exit 1; }
SIFRE="$(adb shell $R/redmi-sunucu sifre --ayar $R/ayar.toml | tr -d '\r' | sed -n 's/^Şifre: //p')"
bash "$KOK/tests/api_test.sh" http://127.0.0.1:18080 admin "$SIFRE"
sleep 3
DURUM="$(curl -s -u "admin:$SIFRE" http://127.0.0.1:18080/api/durum)"
echo "$DURUM"
echo "$DURUM" | grep -q '"yuzde":[0-9]' && echo "  GEÇTİ: pil yüzdesi okundu" || { echo "KALDI: pil okunamadı"; exit 1; }
echo "$DURUM" | grep -q '"adresler":\[{' && echo "  GEÇTİ: ağ adresleri listelendi" || { echo "KALDI: adres yok"; exit 1; }
PID="$(adb shell pidof redmi-sunucu | tr -d '\r')"
adb shell kill -TERM "$PID"
sleep 3
adb shell cat $R/gunluk.txt | grep -q "Kapandı" && echo "  GEÇTİ: düzgün kapandı" || { adb shell cat $R/gunluk.txt; echo "KALDI: kapanış"; exit 1; }

echo "== 2) Magisk açılış betiği (service.sh) ile çalıştırma"
M=/data/local/tmp/rsmod
adb shell "rm -rf $M; mkdir -p $M"
adb push "$KOK/magisk/service.sh" $M/service.sh >/dev/null
adb push "$PROG" $M/redmi-sunucu >/dev/null
adb shell chmod 755 $M/service.sh $M/redmi-sunucu
if [ -n "$EK" ]; then
  for f in "$EK"/*; do adb push "$f" $M/ >/dev/null; done
  adb shell "chmod 755 $M/tailscaled $M/tailscale 2>/dev/null; ls -la $M"
fi
adb shell "rm -rf /data/adb/redmi-sunucu"
# Kablosuz ADB adbd'yi yeniden başlatır ve testin bağlantısını koparır; testte kapalı tut
adb shell "mkdir -p /data/adb/redmi-sunucu && touch /data/adb/redmi-sunucu/ayar-yok-kablosuz-adb"
adb shell "setsid sh $M/service.sh > /dev/null 2>&1 < /dev/null &"
for i in $(seq 1 90); do curl -s http://127.0.0.1:18080/saglik | grep -q tamam && break; sleep 1; done
curl -s http://127.0.0.1:18080/saglik | grep -q tamam && echo "  GEÇTİ: açılış betiği sunucuyu başlattı" || { adb shell cat /data/adb/redmi-sunucu/cikti.txt; echo "KALDI: betik"; exit 1; }
adb shell "test -f /data/adb/redmi-sunucu/ayar.toml" && echo "  GEÇTİ: varsayılan ayar oluştu" || { echo "KALDI: ayar yok"; exit 1; }
adb shell "test -d /sdcard/Sunucu" && echo "  GEÇTİ: /sdcard/Sunucu oluştu" || { echo "KALDI: klasör"; exit 1; }
PID="$(adb shell pidof redmi-sunucu | tr -d '\r')"
[ "$(adb shell cat /proc/$PID/oom_score_adj | tr -d '\r')" = "-1000" ] && echo "  GEÇTİ: oom koruması" || { echo "KALDI: oom"; exit 1; }
adb shell cat /sys/power/wake_lock | grep -q redmi-sunucu && echo "  GEÇTİ: uyku kilidi alındı" || echo "  UYARI: uyku kilidi bu emülatörde yok (gerçek telefonda kontrol edilecek)"
SIFRE2="$(adb shell /data/local/tmp/rsmod/redmi-sunucu sifre | tr -d '\r' | sed -n 's/^Şifre: //p')"
bash "$KOK/tests/api_test.sh" http://127.0.0.1:18080 admin "$SIFRE2"
if [ -n "$EK" ] && [ -f "$EK/tailscaled" ]; then
  echo "-- Tailscale (uzaktan erişim)"
  for i in $(seq 1 90); do curl -s -u "admin:$SIFRE2" http://127.0.0.1:18080/api/uzak | grep -q '"giris_linki":"https://login.tailscale.com/' && break; sleep 1; done
  U="$(curl -s -u "admin:$SIFRE2" http://127.0.0.1:18080/api/uzak)"; echo "  $U"
  echo "$U" | grep -q '"giris_linki":"https://login.tailscale.com/' && echo "  GEÇTİ: Android'de tailscaled çalıştı, giriş linki alındı" || { adb shell tail -30 /data/adb/redmi-sunucu/tailscale/tailscaled.txt; echo "KALDI: Tailscale"; exit 1; }
fi
echo "-- çökme simülasyonu: süreç öldürülüyor"
adb shell kill -9 "$PID"
sleep 2
for i in $(seq 1 30); do curl -s http://127.0.0.1:18080/saglik | grep -q tamam && break; sleep 1; done
YENI="$(adb shell pidof redmi-sunucu | tr -d '\r')"
[ -n "$YENI" ] && [ "$YENI" != "$PID" ] && echo "  GEÇTİ: çöken program otomatik yeniden başladı" || { echo "KALDI: yeniden başlamadı"; exit 1; }
if [ -n "$EK" ] && [ -f "$EK/tailscaled" ]; then
  sleep 8
  N="$(adb shell pidof tailscaled | tr -d '\r' | wc -w)"
  [ "$N" = "1" ] && echo "  GEÇTİ: çökmeden sonra tek tailscaled çalışıyor" || { echo "KALDI: $N tailscaled var"; exit 1; }
  for i in $(seq 1 60); do curl -s -u "admin:$SIFRE2" http://127.0.0.1:18080/api/uzak | grep -q '"giris_linki":"https://' && break; sleep 1; done
  curl -s -u "admin:$SIFRE2" http://127.0.0.1:18080/api/uzak | grep -q '"giris_linki":"https://' && echo "  GEÇTİ: yeniden başlamadan sonra giriş linki tekrar geldi" || { echo "KALDI: yeniden başlama sonrası Tailscale"; exit 1; }
fi
echo "== Emülatör testi tamam"
