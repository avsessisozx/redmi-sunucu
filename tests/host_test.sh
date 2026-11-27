#!/usr/bin/env bash
# PC (Linux) üzerinde tam test: sahte pil dosyalarıyla programı çalıştırır,
# API testini koşar, pil korumasını ve kapanışta şarjın geri açılmasını doğrular.
# Kullanım: host_test.sh <program>
set -euo pipefail
PROG="$(readlink -f "$1")"
D="$(mktemp -d)"
trap 'kill $PID 2>/dev/null || true; rm -rf "$D"' EXIT
mkdir -p "$D/sysfs/battery" "$D/dosyalar"
echo 90 > "$D/sysfs/battery/capacity"
echo 310 > "$D/sysfs/battery/temp"
echo Charging > "$D/sysfs/battery/status"
echo 0 > "$D/sysfs/battery/input_suspend"
cat > "$D/ayar.toml" <<TOML
port = 18080
sifre = ""
dosya_klasoru = "$D/dosyalar"
gunluk_dosyasi = "$D/gunluk.txt"
[pil]
aralik_sn = 1
sysfs_kok = "$D/sysfs"
[[servis]]
ad = "deneme"
komut = "/bin/sleep"
argumanlar = ["1000"]
aktif = true
TOML
"$PROG" --ayar "$D/ayar.toml" &
PID=$!
for i in $(seq 1 50); do curl -s http://127.0.0.1:18080/saglik >/dev/null && break; sleep 0.2; done
SIFRE="$("$PROG" sifre --ayar "$D/ayar.toml" | sed -n 's/^Şifre: //p')"
[ -n "$SIFRE" ] || { echo "KALDI: şifre üretilmedi"; exit 1; }
echo "  GEÇTİ: şifre üretildi"
bash "$(dirname "$0")/api_test.sh" http://127.0.0.1:18080 admin "$SIFRE"
sleep 2
[ "$(cat "$D/sysfs/battery/input_suspend")" = "1" ] && echo "  GEÇTİ: %90'da şarj kesildi" || { echo "KALDI: şarj kesilmedi"; exit 1; }
curl -s -u "admin:$SIFRE" http://127.0.0.1:18080/api/durum | grep -q '"calisiyor":true' && echo "  GEÇTİ: servis çalışıyor" || { echo "KALDI: servis çalışmıyor"; exit 1; }
echo 35 > "$D/sysfs/battery/capacity"; sleep 2
[ "$(cat "$D/sysfs/battery/input_suspend")" = "0" ] && echo "  GEÇTİ: %35'te şarj açıldı" || { echo "KALDI: şarj açılmadı"; exit 1; }
echo 85 > "$D/sysfs/battery/capacity"; sleep 2
[ "$(cat "$D/sysfs/battery/input_suspend")" = "1" ] || { echo "KALDI: ikinci kesme"; exit 1; }
kill -TERM $PID; wait $PID || true
[ "$(cat "$D/sysfs/battery/input_suspend")" = "0" ] && echo "  GEÇTİ: kapanışta şarj geri açıldı" || { echo "KALDI: kapanışta şarj açılmadı"; exit 1; }
pgrep -f "sleep 1000" >/dev/null && { echo "KALDI: servis kapanışta öldürülmedi"; exit 1; } || echo "  GEÇTİ: servis kapanışta durdu"
echo "== PC testi tamam"
