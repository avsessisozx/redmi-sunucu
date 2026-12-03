#!/usr/bin/env bash
# Fotoğraf köprüsünü uçtan uca dener (Linux'ta): sunucunun Syncthing'i + "PC" rolünde ikinci bir Syncthing.
# Google Fotoğraflar yerine sahte bir gphotos veritabanı, medya taraması yerine touch kullanılır.
# Kullanım: kopru_test.sh <redmi-sunucu programı> <ek klasörü: syncthing>
set -euo pipefail
PROG="$(readlink -f "$1")"; EK="$(readlink -f "$2")"
command -v sqlite3 >/dev/null || { echo "sqlite3 gerekli"; exit 1; }
T="$(mktemp -d)"
P="$T/prog"; mkdir -p "$P" "$T/veri" "$T/gp" "$T/pcfoto" "$T/pcev"
ln -s "$EK/syncthing" "$P/syncthing"
cat > "$T/veri/ayar.toml" <<EOF
port = 18090
kullanici = "admin"
sifre = "deneme123"
dosya_klasoru = "$T/Sunucu"
gunluk_dosyasi = "$T/veri/gunluk.txt"
[pil]
aktif = false
[tailscale]
aktif = false
[guncelleme]
otomatik_kontrol = false
[kopru]
hedef = "$T/Kopru"
gphotos_klasoru = "$T/gp"
sqlite = "sqlite3"
tarama_komutu = ["touch", "$T/tarandi"]
gui_portu = 18384
dns_adresleri = []
program_klasoru = "$P"
EOF
A="-s -u admin:deneme123"
API=http://127.0.0.1:18090
PCA="X-API-Key: pc-test-anahtari"
PC=http://127.0.0.1:18385
temizle() { kill $(jobs -p) 2>/dev/null || true; sleep 1; }
trap temizle EXIT
kaldi() { echo "KALDI: $1"; tail -40 "$T/veri/gunluk.txt" || true; tail -20 "$T/veri/kopru/syncthing.log" 2>/dev/null || true; exit 1; }
# json alanı oku: jal '<python ifadesi, d: json>'
jal() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
panel() { curl $A $API/api/kopru; }
post() { curl $A -X POST -H 'Content-Type: application/json' -d "$2" "$API$1"; }
pc() { local y="$1" g="$2" v="${3:-}"; if [ -n "$v" ]; then curl -s -H "$PCA" -X "$y" -H 'Content-Type: application/json' -d "$v" "$PC$g"; else curl -s -H "$PCA" -X "$y" "$PC$g"; fi; }
bekle() { # bekle <saniye> <komut>
  local sure="$1"; shift
  for _ in $(seq 1 "$sure"); do eval "$@" >/dev/null 2>&1 && return 0; sleep 1; done
  return 1
}

export RS_KOPRU_SAAT=1   # silme eşiğinde 1 "saat" = 1 saniye
"$PROG" --ayar "$T/veri/ayar.toml" > "$T/cikti.txt" 2>&1 &
bekle 30 "curl -s $API/saglik | grep -q tamam" || { cat "$T/cikti.txt"; kaldi "sunucu açılmadı"; }

echo "-- Açılış"
panel | grep -q '"durum":"kapali"' && echo "  GEÇTİ: başta kapalı" || kaldi "başlangıç durumu"
panel | grep -q '"program_var":true' && echo "  GEÇTİ: syncthing bulundu" || kaldi "program yok"
post /api/kopru/ayar '{"aktif":true,"sil_saat":2,"uyari_gb":0}' | grep -q tamam || kaldi "ayar kaydı"
bekle 90 "panel | grep -q '\"durum\":\"calisiyor\"'" && echo "  GEÇTİ: Syncthing çalışıyor" || { panel; kaldi "çalışmadı"; }
REDMI="$(panel | jal "d['durum']['cihaz_id']")"
[ ${#REDMI} -eq 63 ] && echo "  GEÇTİ: cihaz kimliği $REDMI" || kaldi "kimlik yok"
curl -s -m 3 http://127.0.0.1:18384/rest/system/status | grep -q deviceID && kaldi "Syncthing anahtarsız yanıt verdi" || echo "  GEÇTİ: Syncthing anahtar istiyor"

echo "-- PC tarafı"
"$EK/syncthing" generate --home="$T/pcev" >/dev/null
sed -i 's#<listenAddress>default</listenAddress>#<listenAddress>tcp://127.0.0.1:22001</listenAddress>#' "$T/pcev/config.xml"
STGUIAPIKEY=pc-test-anahtari STNODEFAULTFOLDER=1 STNOUPGRADE=1 HOME="$T/pcev" \
  "$EK/syncthing" serve --home="$T/pcev" --gui-address=127.0.0.1:18385 --no-browser --no-upgrade > "$T/pc.log" 2>&1 &
bekle 60 "pc GET /rest/system/status | grep -q myID" || { tail "$T/pc.log"; kaldi "PC Syncthing açılmadı"; }
PCID="$(pc GET /rest/system/status | jal "d['myID']")"
pc PATCH /rest/config/options '{"globalAnnounceEnabled":false,"localAnnounceEnabled":false,"relaysEnabled":false,"natEnabled":false,"urAccepted":-1}' >/dev/null
pc PATCH "/rest/config/devices/$PCID" '{"name":"Deneme PC"}' >/dev/null
# Fotoğraflar: biri eski tarihli (Syncthing tarihi korur; yine de hemen silinmemeli).
head -c 300000 /dev/urandom > "$T/pcfoto/tatil.jpg"
head -c 200000 /dev/urandom > "$T/pcfoto/yuklenmemis.jpg"
mkdir -p "$T/pcfoto/alt"; head -c 1000 /dev/urandom > "$T/pcfoto/alt/klip.mp4"
touch -d '2024-06-15 14:30' "$T/pcfoto/tatil.jpg"
pc POST /rest/config/devices "{\"deviceID\":\"$REDMI\",\"name\":\"Redmi\",\"addresses\":[\"tcp://127.0.0.1:22000\"]}" >/dev/null

echo "-- Eşleşme"
bekle 60 "panel | grep -q '$PCID'" && echo "  GEÇTİ: bağlantı isteği panelde" || { panel; kaldi "istek gelmedi"; }
panel | jal "d['bekleyen_cihazlar'][0]['ad']" | grep -q 'Deneme PC' && echo "  GEÇTİ: istek adı doğru" || kaldi "istek adı"
post /api/kopru/cihaz "{\"id\":\"$PCID\",\"ad\":\"Bilgisayar\"}" | grep -q tamam || kaldi "onay"
panel | jal "len(d['bekleyen_cihazlar'])" | grep -qx 0 && echo "  GEÇTİ: onaydan sonra istek listeden çıktı" || kaldi "istek kaldı"
post /api/kopru/cihaz '{"id":"KOTU-KIMLIK","ad":"x"}' | grep -q hata && echo "  GEÇTİ: geçersiz kimlik reddedildi" || kaldi "geçersiz kimlik kabul edildi"
bekle 60 "panel | jal \"d['cihazlar'][0]['bagli']\" | grep -q True" && echo "  GEÇTİ: cihazlar bağlandı" || { panel; kaldi "bağlanmadı"; }

echo "-- Klasör paylaşımı"
pc POST /rest/config/folders "{\"id\":\"kopru-pc\",\"label\":\"Fotolar\",\"path\":\"$T/pcfoto\",\"type\":\"sendonly\",\"devices\":[{\"deviceID\":\"$REDMI\"}]}" >/dev/null
H="$T/Kopru/Bilgisayar - Fotolar"
bekle 90 "test -f '$H/tatil.jpg' -a -f '$H/yuklenmemis.jpg' -a -f '$H/alt/klip.mp4'" && echo "  GEÇTİ: dosyalar telefona geldi" || { ls -R "$T/Kopru" || true; panel; kaldi "dosyalar gelmedi"; }
panel | jal "d['klasorler'][0]['tur']" | grep -qx receiveonly && echo "  GEÇTİ: klasör yalnızca-al olarak eklendi" || kaldi "klasör türü"
cmp -s "$T/pcfoto/tatil.jpg" "$H/tatil.jpg" && echo "  GEÇTİ: içerik aynı" || kaldi "içerik farklı"
[ "$(stat -c %Y "$H/tatil.jpg")" = "$(stat -c %Y "$T/pcfoto/tatil.jpg")" ] && echo "  GEÇTİ: çekim tarihi korundu" || kaldi "tarih korunmadı"
bekle 30 "test -f '$T/tarandi'" && echo "  GEÇTİ: medya taraması çalıştı" || kaldi "tarama yok"
bekle 10 "panel | grep -q 'tatil.jpg'" && echo "  GEÇTİ: son gelenlerde görünüyor" || kaldi "son gelenler"

echo "-- Google'a yüklenenlerin silinmesi"
sqlite3 "$T/gp/gphotos3.db" "CREATE TABLE local_media(filepath TEXT, dedup_key TEXT); CREATE TABLE remote_media(dedup_key TEXT);
  INSERT INTO local_media VALUES('$H/tatil.jpg','k1'),('$H/yuklenmemis.jpg','k2'),('$H/alt/klip.mp4','k3'),('$T/Sunucu/dis.jpg','k4');
  INSERT INTO remote_media VALUES('k1'),('k3'),('k4');"
# Eşik 2 sn: gelişin üzerinden daha geçmediyse silinmemeli (eski çekim tarihine rağmen).
post /api/kopru/ayar '{"aktif":true,"sil_saat":3600,"uyari_gb":0}' >/dev/null
rm -f "$T/tarandi"; post /api/kopru/kontrol '{}' >/dev/null
bekle 20 "panel | jal \"d['durum']['son_kontrol']\" | grep -qv None" || kaldi "kontrol çalışmadı"
sleep 2
test -f "$H/tatil.jpg" && echo "  GEÇTİ: eşik dolmadan silinmedi" || kaldi "erken silindi"
panel | jal "(d['durum']['yuklenen'], d['durum']['bekleyen'])" | grep -qx '(2, 1)' && echo "  GEÇTİ: 2 yüklenmiş, 1 bekleyen" || { panel | jal "d['durum']"; kaldi "sayım"; }
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0}' >/dev/null
sleep 2
post /api/kopru/kontrol '{}' >/dev/null
bekle 20 "test ! -e '$H/tatil.jpg'" && echo "  GEÇTİ: yüklenen fotoğraf silindi" || kaldi "silinmedi"
bekle 10 "test ! -e '$H/alt/klip.mp4'" && echo "  GEÇTİ: yüklenen video silindi" || kaldi "video silinmedi"
test -f "$H/yuklenmemis.jpg" && echo "  GEÇTİ: yüklenmemiş dosya duruyor" || kaldi "yüklenmemiş silindi"
bekle 10 "panel | jal \"d['durum']['silinen_toplam']\" | grep -qx 2" && echo "  GEÇTİ: sayaç 2" || kaldi "sayaç"
test -f "$T/tarandi" && echo "  GEÇTİ: silmeden sonra tarama" || kaldi "silme sonrası tarama yok"
sleep 5
test -f "$T/pcfoto/tatil.jpg" -a -f "$T/pcfoto/alt/klip.mp4" && echo "  GEÇTİ: PC'deki asıllar duruyor" || kaldi "silme PC'ye yayıldı!"

echo "-- Bozuk veritabanı: hiçbir şey silinmez"
rm -f "$T/gp/gphotos3.db"; echo bozuk > "$T/gp/gphotos9.db"
post /api/kopru/kontrol '{}' >/dev/null
bekle 15 "panel | jal \"d['durum']['kontrol_hatasi']\" | grep -qv None" && echo "  GEÇTİ: hata panelde" || kaldi "hata görünmedi"
test -f "$H/yuklenmemis.jpg" && echo "  GEÇTİ: dosya duruyor" || kaldi "bozuk veritabanında silindi"

echo "-- Cihaz kaldırma ve kapatma"
post /api/kopru/cihaz-sil "{\"id\":\"$PCID\"}" | grep -q tamam || kaldi "cihaz silme"
panel | jal "(len(d['cihazlar']), len(d['klasorler']))" | grep -qx '(0, 0)' && echo "  GEÇTİ: cihaz ve klasörü kaldırıldı" || kaldi "kaldırılmadı"
test -f "$H/yuklenmemis.jpg" && echo "  GEÇTİ: gelen dosyalar yerinde" || kaldi "dosyalar silindi"
post /api/kopru/ayar '{"aktif":false,"sil_saat":24,"uyari_gb":5}' >/dev/null
bekle 20 "panel | grep -q '\"durum\":\"kapali\"'" && echo "  GEÇTİ: kapandı" || kaldi "kapanmadı"
bekle 10 "! curl -s -m 2 http://127.0.0.1:18384/ >/dev/null" && echo "  GEÇTİ: Syncthing durdu" || kaldi "Syncthing hâlâ açık"
echo "Köprü testi tamam."
