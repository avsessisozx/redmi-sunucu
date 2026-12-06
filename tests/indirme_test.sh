#!/usr/bin/env bash
# İndir sekmesi testi. Kullanım: indirme_test.sh <panel> <kullanıcı> <şifre> <yerel dosya sunucusu adresi>
# Yerel sunucuda (sahte_github.sh klasörü) dl/kucuk.bin (1 MB) ve dl/yavas1..3.bin (20 MB) olmalı.
# Program ayarında hiz_siniri_kb küçük (ör. 300) olmalı ki indirmeler iptal edilecek kadar sürsün.
# Ortam değişkenleri:
#   INDIRME_OKU  — "<komut> <dosya adı>" indirme klasöründeki dosyayı stdout'a yazar
#   DOSYA_VAR    — "<komut> <dosya adı>" dosya varsa 0 döner
#   KUCUK_SHA    — kucuk.bin'in sha256'sı
set -eu
BASE="$1"; A=(-u "$2:$3"); KAYNAK="$4"
ok() { echo "  GEÇTİ: $1"; }; fail() { echo "  KALDI: $1"; curl -s "${A[@]}" "$BASE/api/indirmeler"; echo; exit 1; }
post() { curl -s -o /tmp/yanit.json -w '%{http_code}' "${A[@]}" -H 'Content-Type: application/json' -d "$2" "$BASE$1"; }
liste() { curl -s "${A[@]}" "$BASE/api/indirmeler"; }
gid_bul() { liste | python3 -c "import json,sys; d=json.load(sys.stdin); print(next((g['gid'] for g in d['liste'] if '$1' in g['ad']), ''))"; }
durum_bul() { liste | python3 -c "import json,sys; d=json.load(sys.stdin); print(next((g['durum'] for g in d['liste'] if g['gid']=='$1'), 'yok'))"; }

echo "== İndirme testi"
for i in $(seq 1 30); do liste | grep -q '"durum":"hazir"' && break; sleep 1; done
liste | grep -q '"durum":"hazir"' && ok "aria2 hazır" || fail "aria2 hazır değil"

[ "$(post /api/indirmeler/ekle '{"link":"file:///etc/passwd"}')" = "400" ] && ok "file:// link reddedildi" || fail "file:// kabul edildi"
[ "$(post /api/indirmeler/ekle '{"link":"javascript:alert(1)"}')" = "400" ] && ok "geçersiz link reddedildi" || fail "geçersiz link"

[ "$(post /api/indirmeler/ekle "{\"link\":\"$KAYNAK/dl/kucuk.bin\"}")" = "200" ] && ok "doğrudan link eklendi" || fail "link eklenemedi"
G="$(gid_bul kucuk.bin)"
for i in $(seq 1 60); do [ "$(durum_bul "$G")" = "bitti" ] && break; sleep 1; done
[ "$(durum_bul "$G")" = "bitti" ] && ok "doğrudan link indirildi" || fail "indirme bitmedi"
[ "$($INDIRME_OKU kucuk.bin | sha256sum | cut -d' ' -f1)" = "$KUCUK_SHA" ] && ok "indirilen dosya aynı" || fail "indirilen dosya farklı"
for i in $(seq 1 10); do curl -s "${A[@]}" "$BASE/api/gunluk" | grep -q "İndirme bitti: kucuk.bin" && break; sleep 1; done
curl -s "${A[@]}" "$BASE/api/gunluk" | grep -q "İndirme bitti: kucuk.bin" && ok "bitince günlüğe yazıldı" || fail "günlükte yok"

echo "-- aynı anda en çok 2 indirme"
for n in 1 2 3; do post /api/indirmeler/ekle "{\"link\":\"$KAYNAK/dl/yavas$n.bin\"}" >/dev/null; done
sleep 4
L="$(liste)"
AKTIF="$(echo "$L" | python3 -c "import json,sys; print(sum(1 for g in json.load(sys.stdin)['liste'] if g['durum']=='aktif'))")"
SIRA="$(echo "$L" | python3 -c "import json,sys; print(sum(1 for g in json.load(sys.stdin)['liste'] if g['durum']=='sirada'))")"
[ "$AKTIF" = "2" ] && [ "$SIRA" = "1" ] && ok "2 aktif, 1 sırada" || fail "aktif $AKTIF sırada $SIRA"
echo "$L" | grep -q '"hiz":[1-9]' && ok "hız görünüyor" || fail "hız yok"

G1="$(gid_bul yavas1.bin)"
[ "$(post /api/indirmeler/duraklat "{\"gid\":\"$G1\"}")" = "200" ] && sleep 1 && [ "$(durum_bul "$G1")" = "duraklatildi" ] && ok "duraklatma" || fail "duraklatma"
[ "$(post /api/indirmeler/devam "{\"gid\":\"$G1\"}")" = "200" ] && sleep 1 && [ "$(durum_bul "$G1")" != "duraklatildi" ] && ok "devam ettirme" || fail "devam"
$DOSYA_VAR yavas1.bin && ok "yarım dosya diskte" || fail "yarım dosya yok"
[ "$(post /api/indirmeler/iptal "{\"gid\":\"$G1\"}")" = "200" ] && ok "iptal isteği" || fail "iptal isteği"
sleep 1
[ "$(durum_bul "$G1")" = "yok" ] && ok "iptal edilen listeden kalktı" || fail "iptal edilen hâlâ listede"
! $DOSYA_VAR yavas1.bin && ! $DOSYA_VAR yavas1.bin.aria2 && ok "yarım dosyalar silindi" || fail "yarım dosya kaldı"
[ "$(post /api/indirmeler/iptal '{"gid":"../../etc"}')" = "400" ] && ok "geçersiz kimlik reddedildi" || fail "geçersiz kimlik"

echo "-- magnet ve torrent"
[ "$(post /api/indirmeler/ekle '{"link":"magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel"}')" = "200" ] && ok "magnet eklendi" || fail "magnet eklenemedi"
sleep 2
liste | grep -q '"metadata":true' && ok "magnet torrent bilgisini bekliyor" || fail "magnet listede yok"
python3 - > /tmp/deneme.torrent <<'PY'
import hashlib, sys
def b(x):
    if isinstance(x, int): return b"i%de" % x
    if isinstance(x, bytes): return b"%d:%s" % (len(x), x)
    if isinstance(x, str): return b(x.encode())
    if isinstance(x, list): return b"l" + b"".join(b(i) for i in x) + b"e"
    if isinstance(x, dict): return b"d" + b"".join(b(k) + b(v) for k, v in sorted(x.items())) + b"e"
info = {"name": "deneme-torrent.bin", "piece length": 262144, "length": 524288, "pieces": hashlib.sha1(b"x").digest() * 2}
sys.stdout.buffer.write(b({"announce": "udp://127.0.0.1:1/announce", "info": info}))
PY
[ "$(curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -F "dosya=@/tmp/deneme.torrent" "$BASE/api/indirmeler/torrent")" = "200" ] && ok ".torrent dosyası eklendi" || fail ".torrent eklenemedi"
sleep 1
liste | grep -q '"ad":"deneme-torrent.bin"' && ok "torrent adıyla listede" || fail "torrent listede yok"
echo "bozuk" > /tmp/bozuk.torrent
[ "$(curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -F "dosya=@/tmp/bozuk.torrent" "$BASE/api/indirmeler/torrent")" = "400" ] && ok "bozuk .torrent reddedildi" || fail "bozuk torrent"
echo "-- torrent dosya seçme"
python3 - > /tmp/coklu.torrent <<'PY'
import hashlib, sys
def b(x):
    if isinstance(x, int): return b"i%de" % x
    if isinstance(x, bytes): return b"%d:%s" % (len(x), x)
    if isinstance(x, str): return b(x.encode())
    if isinstance(x, list): return b"l" + b"".join(b(i) for i in x) + b"e"
    if isinstance(x, dict): return b"d" + b"".join(b(k) + b(v) for k, v in sorted(x.items())) + b"e"
files = [{"length": 262144, "path": ["oku.txt"]}, {"length": 262144, "path": ["Sezon 1", "b1.mkv"]}, {"length": 262144, "path": ["Sezon 1", "b2.mkv"]}]
info = {"name": "coklu-paket", "piece length": 262144, "files": files, "pieces": hashlib.sha1(b"y").digest() * 3}
sys.stdout.buffer.write(b({"announce": "udp://127.0.0.1:1/announce", "info": info}))
PY
[ "$(curl -s -o /dev/null -w '%{http_code}' "${A[@]}" -F "dosya=@/tmp/coklu.torrent" "$BASE/api/indirmeler/torrent?secerek=1")" = "200" ] && ok "seçerek torrent eklendi" || fail "seçerek torrent eklenemedi"
sleep 1
GC="$(gid_bul coklu-paket)"
[ "$(durum_bul "$GC")" = "duraklatildi" ] && ok "seçerek eklenen duraklatılmış bekliyor" || fail "seçerek eklenen beklemiyor: $(durum_bul "$GC")"
liste | python3 -c "import json,sys; g=[g for g in json.load(sys.stdin)['liste'] if g['gid']=='$GC'][0]; sys.exit(0 if (g['dosya_sayisi'],g['secili_sayisi'])==(3,3) else 1)" && ok "listede 3/3 dosya" || fail "dosya sayısı yanlış"
curl -s "${A[@]}" "$BASE/api/indirmeler/dosyalar?gid=$GC" | python3 -c "import json,sys; d=json.load(sys.stdin)['dosyalar']; sys.exit(0 if [x['yol'] for x in d]==['oku.txt','Sezon 1/b1.mkv','Sezon 1/b2.mkv'] and all(x['secili'] for x in d) else 1)" && ok "dosya listesi ve yolları" || fail "dosya listesi yanlış"
[ "$(post /api/indirmeler/sec "{\"gid\":\"$GC\",\"dosyalar\":[]}")" = "400" ] && ok "boş seçim reddedildi" || fail "boş seçim kabul edildi"
[ "$(post /api/indirmeler/sec '{"gid":"../x","dosyalar":[1]}')" = "400" ] && ok "geçersiz kimlikle seçim reddedildi" || fail "geçersiz kimlik"
[ "$(post /api/indirmeler/sec "{\"gid\":\"$GC\",\"dosyalar\":[3,2],\"baslat\":true}")" = "200" ] && ok "seçim kaydedildi" || fail "seçim kaydedilemedi: $(cat /tmp/yanit.json)"
sleep 1
curl -s "${A[@]}" "$BASE/api/indirmeler/dosyalar?gid=$GC" | python3 -c "import json,sys; d=json.load(sys.stdin)['dosyalar']; sys.exit(0 if [x['secili'] for x in d]==[False,True,True] else 1)" && ok "yalnız seçilenler işaretli" || fail "seçim uygulanmadı"
[ "$(durum_bul "$GC")" != "duraklatildi" ] && ok "seçimden sonra başladı" || fail "seçimden sonra başlamadı"
for ad in deneme-torrent coklu-paket Torrent Getting yavas2 yavas3; do
  G="$(gid_bul $ad)"; [ -n "$G" ] && post /api/indirmeler/iptal "{\"gid\":\"$G\"}" >/dev/null
done
if [ -n "${RSS_KLASOR:-}" ]; then
  echo "-- RSS otomatik indirme"
  for a in rss-eski rss-yeni rss-haric rss-baska; do head -c 4096 /dev/urandom > "$RSS_KLASOR/$a.bin"; done
  besleme() { # besleme <öğe adı>... : dl/besleme.xml yazar
    python3 - "$RSS_KLASOR/besleme.xml" "$KAYNAK" "$@" <<'PY'
import sys
out, kaynak, *adlar = sys.argv[1:]
baslik = {"rss-haric": "Dizi rss-haric 1080p HEVC", "rss-baska": "Baska rss-baska 720p"}
items = "".join(f"<item><title>{baslik.get(a, 'Dizi ' + a + ' 1080p')}</title><link>{kaynak}/dl/{a}.bin</link><guid>{a}</guid></item>" for a in adlar)
open(out, "w").write(f'<?xml version="1.0"?><rss version="2.0"><channel><title>Deneme</title>{items}</channel></rss>')
PY
  }
  besleme rss-eski
  [ "$(post /api/rss/ekle '{"url":"file:///etc/passwd"}')" = "400" ] && ok "file:// besleme reddedildi" || fail "file:// besleme kabul edildi"
  [ "$(post /api/rss/ekle "{\"url\":\"$KAYNAK/dl/kucuk.bin\"}")" = "400" ] && ok "RSS olmayan adres reddedildi" || fail "RSS olmayan adres kabul edildi"
  [ "$(post /api/rss/onizle "{\"url\":\"$KAYNAK/dl/besleme.xml\",\"filtre\":\"dizi 1080p\",\"haric\":\"hevc\"}")" = "200" ] && python3 -c "import json; d=json.load(open('/tmp/yanit.json')); assert d['toplam']==1 and d['ogeler'][0]['eslesir'] and d['ogeler'][0]['link'].endswith('/dl/rss-eski.bin')" && ok "önizleme filtreyi uyguluyor" || fail "önizleme: $(cat /tmp/yanit.json)"
  [ "$(post /api/rss/ekle "{\"url\":\"$KAYNAK/dl/besleme.xml\",\"ad\":\"Deneme dizi\",\"filtre\":\"dizi 1080p\",\"haric\":\"hevc\"}")" = "200" ] && ok "besleme eklendi" || fail "besleme eklenemedi: $(cat /tmp/yanit.json)"
  RID="$(python3 -c "import json; print(json.load(open('/tmp/yanit.json'))['id'])")"
  sleep 2
  liste | grep -q 'rss-eski' && fail "ilk okumada eski öğe indirildi" || ok "eklenirken var olan öğe indirilmedi"
  besleme rss-yeni rss-haric rss-baska rss-eski
  post /api/rss/kontrol '{}' >/dev/null
  for i in $(seq 1 30); do [ "$(durum_bul "$(gid_bul rss-yeni)")" = "bitti" ] && break; sleep 1; done
  [ "$(durum_bul "$(gid_bul rss-yeni)")" = "bitti" ] && ok "yeni öğe kendiliğinden indirildi" || fail "yeni öğe indirilmedi"
  [ "$($INDIRME_OKU rss-yeni.bin | sha256sum | cut -d' ' -f1)" = "$(sha256sum "$RSS_KLASOR/rss-yeni.bin" | cut -d' ' -f1)" ] && ok "RSS dosyası aynı" || fail "RSS dosyası farklı"
  liste | grep -q 'rss-haric\|rss-baska\|rss-eski' && fail "filtre dışı öğe indirildi" || ok "hariç tutulan ve filtreye uymayan indirilmedi"
  curl -s "${A[@]}" "$BASE/api/rss" | python3 -c "import json,sys; b=json.load(sys.stdin)['beslemeler'][0]; sys.exit(0 if b['eklenen']==1 and b['son_hata'] is None and b['gorulen']==4 and 'rss-yeni' in b['son_eklenenler'][0] else 1)" && ok "besleme sayaçları doğru" || fail "besleme sayaçları: $(curl -s "${A[@]}" "$BASE/api/rss")"
  post /api/rss/kontrol '{}' >/dev/null; sleep 3
  [ "$(liste | python3 -c "import json,sys; print(sum(1 for g in json.load(sys.stdin)['liste'] if 'rss-' in g['ad']))")" = "1" ] && ok "ikinci okumada aynı öğe yeniden eklenmedi" || fail "öğe iki kez eklendi"
  [ "$(post /api/rss/ayar '{"aralik_dk":1}')" = "400" ] && ok "çok kısa aralık reddedildi" || fail "aralık"
  [ "$(post /api/rss/duzenle "{\"id\":\"$RID\",\"aktif\":false}")" = "200" ] && ok "besleme durduruldu" || fail "düzenle"
  [ "$(post /api/rss/sil "{\"id\":\"$RID\"}")" = "200" ] && [ "$(curl -s "${A[@]}" "$BASE/api/rss" | python3 -c "import json,sys; print(len(json.load(sys.stdin)['beslemeler']))")" = "0" ] && ok "besleme silindi" || fail "besleme silinemedi"
fi
[ "$(post /api/indirmeler/temizle '{}')" = "200" ] && ok "biten listesi temizlendi" || fail "temizle"
[ "$(liste | python3 -c "import json,sys; print(len(json.load(sys.stdin)['liste']))")" = "0" ] && ok "liste boş" || fail "liste boş değil"
echo "== İndirme testi tamam"
