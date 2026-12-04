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
export RS_KOPRU_ARALIK=2 # yüklenmesi beklenen dosya varken kontrol 2 sn'de bir
"$PROG" --ayar "$T/veri/ayar.toml" > "$T/cikti.txt" 2>&1 &
bekle 30 "curl -s $API/saglik | grep -q tamam" || { cat "$T/cikti.txt"; kaldi "sunucu açılmadı"; }

echo "-- Açılış"
panel | grep -q '"durum":"kapali"' && echo "  GEÇTİ: başta kapalı" || kaldi "başlangıç durumu"
panel | grep -q '"program_var":true' && echo "  GEÇTİ: syncthing bulundu" || kaldi "program yok"
post /api/kopru/ayar '{"aktif":true,"sil_saat":2,"uyari_gb":0,"yedek_gb":1}' | grep -q tamam || kaldi "ayar kaydı"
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
head -c 5000 /dev/urandom > "$T/pcfoto/kaynaktan.jpg"
mkdir -p "$T/pcfoto/.gizli"; echo x > "$T/pcfoto/.gizli/kayit.jpg"; echo x > "$T/pcfoto/not.txt"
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
panel | jal "(d['klasorler'][0]['yer_siniri']['value'], d['klasorler'][0]['yer_siniri']['unit'], d['klasorler'][0]['sira'])" | grep -qxF "(1, 'GB', 'alphabetic')" && echo "  GEÇTİ: boş yer sınırı (1 GB) ve sıralı alma" || { panel | jal "d['klasorler'][0]"; kaldi "klasör yer/sıra ayarı"; }
cmp -s "$T/pcfoto/tatil.jpg" "$H/tatil.jpg" && echo "  GEÇTİ: içerik aynı" || kaldi "içerik farklı"
[ "$(stat -c %Y "$H/tatil.jpg")" = "$(stat -c %Y "$T/pcfoto/tatil.jpg")" ] && echo "  GEÇTİ: çekim tarihi korundu" || kaldi "tarih korunmadı"
bekle 30 "test -f '$T/tarandi'" && echo "  GEÇTİ: medya taraması çalıştı" || kaldi "tarama yok"
bekle 10 "panel | grep -q 'tatil.jpg'" && echo "  GEÇTİ: son gelenlerde görünüyor" || kaldi "son gelenler"
gec() { panel | jal "{g['ad']: g for g in d['gecmis']}$1"; }
gec "['tatil.jpg']['klasor']" | grep -qx "Bilgisayar - Fotolar" && echo "  GEÇTİ: geçmişte klasörüyle" || { panel | jal "d['gecmis']"; kaldi "geçmiş kaydı"; }
gec "['alt/klip.mp4']['boyut']" | grep -qx 1000 && echo "  GEÇTİ: alt klasör ve boyut" || kaldi "alt klasör kaydı"
panel | jal "sorted(g['ad'] for g in d['gecmis'])" | grep -qxF "['alt/klip.mp4', 'kaynaktan.jpg', 'tatil.jpg', 'yuklenmemis.jpg']" && echo "  GEÇTİ: gizli ve medya olmayan dosyalar izlenmiyor" || { panel | jal "[g['ad'] for g in d['gecmis']]"; kaldi "izlenen dosyalar"; }
gec "['tatil.jpg']['yuklendi']" | grep -qx None && echo "  GEÇTİ: henüz yüklenmedi" || kaldi "erken yüklendi"

echo "-- Google'a yüklenenlerin silinmesi"
YT=$(( ($(date +%s) + 3) * 1000 ))
sqlite3 "$T/gp/gphotos3.db" "CREATE TABLE local_media(filepath TEXT, dedup_key TEXT);
  CREATE TABLE remote_media(dedup_key TEXT, remote_media_key TEXT, server_creation_timestamp INTEGER, filename TEXT, size_bytes INTEGER, quota_charged_bytes INTEGER);
  INSERT INTO local_media VALUES('$H/tatil.jpg','k1'),('$H/yuklenmemis.jpg','k2'),('$H/alt/klip.mp4','k3'),('$T/Sunucu/dis.jpg','k4');
  INSERT INTO remote_media VALUES('k1','AF1',$YT,'tatil.jpg',300000,0),('k3','AF3',$YT,'klip.mp4',1000,0),('k4','AF4',$YT,'dis.jpg',1,1),('k2','',NULL,'yuklenmemis.jpg',200000,0);"
# Sınırsız yedekleme bekçisi: bir yükleme kotadan düşülmüş (dis.jpg); hesap kotası ayar dosyasından.
mkdir -p "$T/shared_prefs"
cat > "$T/shared_prefs/accounts.xml" <<'XML'
<map><string name="3.account_name">gizli@ornek</string>
<long name="3.com.google.android.apps.photos.cloudstorage.quota.photos_storage_quota_usage" value="1" />
<long name="3.com.google.android.apps.photos.cloudstorage.quota.storage_quota_usage" value="5000" />
<long name="3.com.google.android.apps.photos.cloudstorage.quota.storage_quota_limit" value="16106127360" /></map>
XML
# Google Fotoğraflar "Alanı boşalt" ile yüklenmiş videoyu telefondan sildi.
rm -f "$H/alt/klip.mp4"
# Eşik 2 sn: gelişin üzerinden daha geçmediyse silinmemeli (eski çekim tarihine rağmen).
post /api/kopru/ayar '{"aktif":true,"sil_saat":3600,"uyari_gb":0}' >/dev/null
rm -f "$T/tarandi"; post /api/kopru/kontrol '{}' >/dev/null
bekle 20 "panel | jal \"d['durum']['son_kontrol']\" | grep -qv None" || kaldi "kontrol çalışmadı"
sleep 2
test -f "$H/tatil.jpg" && echo "  GEÇTİ: eşik dolmadan silinmedi" || kaldi "erken silindi"
panel | jal "(d['durum']['yuklenen'], d['durum']['bekleyen'])" | grep -qx '(2, 1)' && echo "  GEÇTİ: 2 yüklenmiş, 1 bekleyen" || { panel | jal "d['durum']"; kaldi "sayım"; }
gec "['tatil.jpg']['yuklendi']" | grep -qx $((YT / 1000)) && echo "  GEÇTİ: yükleme anı Google'dan" || { gec "['tatil.jpg']"; kaldi "yükleme anı"; }
gec "['tatil.jpg']['gordu'] is not None" | grep -qx True && echo "  GEÇTİ: Google gördü anı" || kaldi "gördü"
gec "['tatil.jpg']['sil_zamani'] > 0" | grep -qx True && echo "  GEÇTİ: silinme zamanı gösteriliyor" || kaldi "silinme zamanı"
gec "['yuklenmemis.jpg']['yuklendi']" | grep -qx None && echo "  GEÇTİ: remote_media_key boş olan yüklenmiş sayılmadı" || kaldi "boş anahtar yüklendi sayıldı"
panel | jal "(d['durum']['kota']['yuklenen_7g'], d['durum']['kota']['ucretli_7g'], d['durum']['kota']['hesap_limit'])" | grep -qx '(3, 1, 16106127360)' && echo "  GEÇTİ: bekçi kotadan düşüleni ve hesap kotasını gördü" || { panel | jal "d['durum'].get('kota')"; kaldi "kota bekçisi"; }
bekle 10 "grep -q kota_uyari_ms.*[1-9] '$T/veri/kopru/ayar.json'" && echo "  GEÇTİ: kota uyarısı verildi ve bir daha verilmemek üzere kaydedildi" || kaldi "kota uyarısı"
bekle 10 "gec \"['alt/klip.mp4']['neden']\" | grep -qx alan" && echo "  GEÇTİ: Alanı boşalt ile silinen tanındı" || { gec "['alt/klip.mp4']"; kaldi "silinme nedeni (alan)"; }
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0}' >/dev/null
sleep 2
post /api/kopru/kontrol '{}' >/dev/null
bekle 20 "test ! -e '$H/tatil.jpg'" && echo "  GEÇTİ: yüklenen fotoğraf silindi" || kaldi "silinmedi"
bekle 10 "gec \"['tatil.jpg']['neden']\" | grep -qx kopru" && echo "  GEÇTİ: köprünün sildiği tanındı" || { gec "['tatil.jpg']"; kaldi "silinme nedeni (kopru)"; }
test -f "$H/yuklenmemis.jpg" && echo "  GEÇTİ: yüklenmemiş dosya duruyor" || kaldi "yüklenmemiş silindi"
bekle 10 "panel | jal \"d['durum']['silinen_toplam']\" | grep -qx 1" && echo "  GEÇTİ: sayaç 1" || kaldi "sayaç"
test -f "$T/tarandi" && echo "  GEÇTİ: silmeden sonra tarama" || kaldi "silme sonrası tarama yok"
sleep 5
test -f "$T/pcfoto/tatil.jpg" -a -f "$T/pcfoto/alt/klip.mp4" && echo "  GEÇTİ: PC'deki asıllar duruyor" || kaldi "silme PC'ye yayıldı!"
bekle 10 "grep -q kaynaktan.jpg '$T/veri/kopru/gecmis.json'" && echo "  GEÇTİ: geçmiş diske yazıldı" || kaldi "gecmis.json"

echo "-- Gönderen cihazda silinen"
rm -f "$T/pcfoto/kaynaktan.jpg"; pc POST "/rest/db/scan?folder=kopru-pc" >/dev/null
bekle 60 "test ! -e '$H/kaynaktan.jpg'" && echo "  GEÇTİ: telefondan da silindi" || kaldi "kaynak silmesi gelmedi"
bekle 10 "gec \"['kaynaktan.jpg']['neden']\" | grep -qx kaynak" && echo "  GEÇTİ: gönderende silindiği tanındı" || { gec "['kaynaktan.jpg']"; kaldi "silinme nedeni (kaynak)"; }
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0,"bildir_yuklendi":false,"takilma_dk":45}' >/dev/null
panel | jal "(d['secenek']['bildir_yuklendi'], d['secenek']['takilma_dk'])" | grep -qx '(False, 45)' && echo "  GEÇTİ: bildirim ayarları kaydedildi" || kaldi "bildirim ayarları"
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0}' >/dev/null
panel | jal "d['secenek']['takilma_dk']" | grep -qx 45 && echo "  GEÇTİ: eski istemci ayarı bozmadı" || kaldi "eksik alan ayarı sıfırladı"

echo "-- İkinci kopya: ikinci telefonun fotoğrafı PC'ye de gitmeden silinmez"
mkdir -p "$T/t2ev" "$T/t2foto" "$T/pckopya"
"$EK/syncthing" generate --home="$T/t2ev" >/dev/null
sed -i 's#<listenAddress>default</listenAddress>#<listenAddress>tcp://127.0.0.1:22002</listenAddress>#' "$T/t2ev/config.xml"
STGUIAPIKEY=t2-test-anahtari STNODEFAULTFOLDER=1 STNOUPGRADE=1 HOME="$T/t2ev" \
  "$EK/syncthing" serve --home="$T/t2ev" --gui-address=127.0.0.1:18386 --no-browser --no-upgrade > "$T/t2.log" 2>&1 &
t2() { local y="$1" g="$2" v="${3:-}"; if [ -n "$v" ]; then curl -s -H "X-API-Key: t2-test-anahtari" -X "$y" -H 'Content-Type: application/json' -d "$v" "http://127.0.0.1:18386$g"; else curl -s -H "X-API-Key: t2-test-anahtari" -X "$y" "http://127.0.0.1:18386$g"; fi; }
bekle 60 "t2 GET /rest/system/status | grep -q myID" || { tail "$T/t2.log"; kaldi "Telefon2 Syncthing açılmadı"; }
T2ID="$(t2 GET /rest/system/status | jal "d['myID']")"
t2 PATCH /rest/config/options '{"globalAnnounceEnabled":false,"localAnnounceEnabled":false,"relaysEnabled":false,"natEnabled":false,"urAccepted":-1}' >/dev/null
t2 POST /rest/config/devices "{\"deviceID\":\"$REDMI\",\"name\":\"Redmi\",\"addresses\":[\"tcp://127.0.0.1:22000\"]}" >/dev/null
bekle 60 "panel | grep -q '$T2ID'" || kaldi "Telefon2 isteği gelmedi"
post /api/kopru/cihaz "{\"id\":\"$T2ID\",\"ad\":\"Telefon2\"}" | grep -q tamam || kaldi "Telefon2 onayı"
head -c 4000 /dev/urandom > "$T/t2foto/kopyalik.jpg"
t2 POST /rest/config/folders "{\"id\":\"t2-kamera\",\"label\":\"Kamera\",\"path\":\"$T/t2foto\",\"type\":\"sendonly\",\"devices\":[{\"deviceID\":\"$REDMI\"}]}" >/dev/null
H2="$T/Kopru/Telefon2 - Kamera"
bekle 90 "test -f '$H2/kopyalik.jpg'" && echo "  GEÇTİ: Telefon2'nin fotoğrafı geldi" || { ls -R "$T/Kopru"; kaldi "Telefon2 dosyası gelmedi"; }
YT2=$(( $(date +%s) * 1000 ))
sqlite3 "$T/gp/gphotos3.db" "INSERT INTO local_media VALUES('$H2/kopyalik.jpg','k9'); INSERT INTO remote_media VALUES('k9','AF9',$YT2,'kopyalik.jpg',4000,0);"
post /api/kopru/ayar "{\"aktif\":true,\"sil_saat\":1,\"uyari_gb\":0,\"kopya_cihaz\":\"$PCID\"}" | grep -q tamam || kaldi "kopya ayarı"
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0,"kopya_cihaz":"YANLIS"}' | grep -q hata && echo "  GEÇTİ: hatalı kopya cihazı reddedildi" || kaldi "hatalı kopya cihazı kabul edildi"
panel | jal "d['secenek']['kopya_cihaz']" | grep -qx "$PCID" && echo "  GEÇTİ: kopya cihazı kaydedildi" || kaldi "kopya cihazı kaydı"
bekle 60 "pc GET /rest/cluster/pending/folders | grep -q t2-kamera" && echo "  GEÇTİ: klasör PC'ye önerildi" || { pc GET /rest/cluster/pending/folders; kaldi "klasör PC'ye önerilmedi"; }
sleep 3; post /api/kopru/kontrol '{}' >/dev/null
bekle 20 "panel | jal \"d['durum']['kopya']['bekleyen']\" | grep -qx 1" && echo "  GEÇTİ: 1 dosya kopyayı bekliyor" || { panel | jal "d['durum'].get('kopya')"; kaldi "kopya bekleyen sayısı"; }
test -f "$H2/kopyalik.jpg" && echo "  GEÇTİ: PC almadan silinmedi (Google'a yüklü olsa da)" || kaldi "kopya olmadan silindi!"
pc POST /rest/config/folders "{\"id\":\"t2-kamera\",\"label\":\"Kamera\",\"path\":\"$T/pckopya\",\"type\":\"receiveonly\",\"ignoreDelete\":true,\"devices\":[{\"deviceID\":\"$REDMI\"}]}" >/dev/null
bekle 90 "test -f '$T/pckopya/kopyalik.jpg'" && echo "  GEÇTİ: ikinci kopya PC'ye geldi" || { pc GET "/rest/db/status?folder=t2-kamera"; kaldi "PC'ye kopya gelmedi"; }
cmp -s "$T/t2foto/kopyalik.jpg" "$T/pckopya/kopyalik.jpg" || kaldi "kopya içeriği farklı"
for _ in $(seq 1 15); do post /api/kopru/kontrol '{}' >/dev/null; sleep 2; test -e "$H2/kopyalik.jpg" || break; done
test ! -e "$H2/kopyalik.jpg" && echo "  GEÇTİ: kopya alındıktan sonra telefondan silindi" || { panel | jal "d['durum'].get('kopya')"; kaldi "kopyadan sonra silinmedi"; }
sleep 5
test -f "$T/pckopya/kopyalik.jpg" -a -f "$T/t2foto/kopyalik.jpg" && echo "  GEÇTİ: PC kopyası ve Telefon2'deki asıl duruyor" || kaldi "silme kopyaya/asla yayıldı!"
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0,"kopya_cihaz":""}' >/dev/null
panel | jal "d['secenek']['kopya_cihaz']" | grep -qx "" && echo "  GEÇTİ: ikinci kopya kapatıldı" || kaldi "kopya kapatma"
post /api/kopru/cihaz-sil "{\"id\":\"$T2ID\"}" | grep -q tamam || kaldi "Telefon2 silme"

echo "-- Büyük arşiv, küçük telefon: dolunca dur, yüklenmişi beklemeden sil, kaldığı yerden devam"
post /api/kopru/ayar '{"aktif":true,"sil_saat":3600,"uyari_gb":0,"yedek_gb":1}' >/dev/null
mkdir -p "$T/pcfoto/arsiv"; head -c 50000 /dev/urandom > "$T/pcfoto/arsiv/a1.jpg"
pc POST "/rest/db/scan?folder=kopru-pc" >/dev/null
bekle 90 "test -f '$H/arsiv/a1.jpg'" && echo "  GEÇTİ: arşivin ilk dosyası geldi" || kaldi "a1 gelmedi"
sqlite3 "$T/gp/gphotos3.db" "INSERT INTO local_media VALUES('$H/arsiv/a1.jpg','k9'); INSERT INTO remote_media VALUES('k9','AF9',$(( $(date +%s) * 1000 )),'a1.jpg',50000,0);"
post /api/kopru/kontrol '{}' >/dev/null; sleep 6
test -f "$H/arsiv/a1.jpg" && echo "  GEÇTİ: yer yeterken süre dolmadan silinmedi" || kaldi "yer varken erken silindi"
# Telefonda bırakılacak yeri diskteki boş yerden büyük yap: telefon "dolu" sayılır (Syncthing GB = 10^9 bayt).
DOLU=$(( $(df -B1000000000 --output=avail "$H" | tail -1 | tr -d ' ') + 20 ))
post /api/kopru/ayar "{\"aktif\":true,\"sil_saat\":3600,\"uyari_gb\":0,\"yedek_gb\":$DOLU}" >/dev/null
bekle 20 "panel | jal \"d['klasorler'][0]['yer_siniri']['value']\" | grep -qx $DOLU" && echo "  GEÇTİ: yeni sınır var olan klasöre uygulandı" || kaldi "sınır uygulanmadı"
post /api/kopru/kontrol '{}' >/dev/null
bekle 20 "test ! -e '$H/arsiv/a1.jpg'" && echo "  GEÇTİ: yer azken yüklenmiş dosya beklemeden silindi" || kaldi "yer azken silinmedi"
grep -q "yer az, Google'a yüklenmiş" "$T/veri/gunluk.txt" && echo "  GEÇTİ: günlükte nedeni yazıyor" || kaldi "günlük"
head -c 50000 /dev/urandom > "$T/pcfoto/arsiv/a2.jpg"
pc POST "/rest/db/scan?folder=kopru-pc" >/dev/null
sleep 25
test ! -e "$H/arsiv/a2.jpg" && echo "  GEÇTİ: telefon dolu sayılınca yeni dosya alınmadı" || kaldi "sınıra rağmen dosya geldi"
bekle 30 "panel | jal \"d['klasorler'][0]['yer_bekliyor']\" | grep -qx True" && echo "  GEÇTİ: panelde 'yer bekleniyor' görünüyor" || { panel | jal "d['klasorler']"; kaldi "yer bekleniyor görünmedi"; }
post /api/kopru/ayar '{"aktif":true,"sil_saat":1,"uyari_gb":0,"yedek_gb":1}' >/dev/null
bekle 90 "test -f '$H/arsiv/a2.jpg'" && echo "  GEÇTİ: yer açılınca kaldığı yerden devam etti" || { panel | jal "d['klasorler']"; kaldi "devam etmedi"; }
sleep 5
test ! -e "$H/arsiv/a1.jpg" && echo "  GEÇTİ: silinen dosya yeniden indirilmedi" || kaldi "silinen geri geldi"
panel | jal "d['klasorler'][0]['toplam_bayt'] > 0" | grep -qx True && echo "  GEÇTİ: panelde toplam boyut (ilerleme için)" || kaldi "toplam_bayt"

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
