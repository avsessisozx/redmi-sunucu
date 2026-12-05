#!/usr/bin/env bash
# Video indirme araçlarını hazırlar: yt-dlp (zipapp), musl Python, musl yükleyicisi,
# quickjs (YouTube JS doğrulaması) ve statik ffmpeg. Hepsi resmi kaynaklardan
# indirilir; özet (sha256/md5) yayınlanan yerlerde doğrulanır.
# Kullanım: video_indir.sh <aarch64|x86_64> <hedef klasör>   (hedef/video oluşturulur)
#
# Android'de /etc/resolv.conf yok; musl yükleyicisindeki "/etc/resolv.conf" yolu aynı
# uzunluktaki "/dev/resolv.conf" ile değiştirilir (dosyayı redmi-sunucu yazar).
set -euo pipefail
MIMARI="$1"; HEDEF="$2/video"
case "$MIMARI" in
  aarch64) FF=arm64 ;;
  x86_64) FF=amd64 ;;
  *) echo "bilinmeyen mimari: $MIMARI"; exit 1 ;;
esac
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT
rm -rf "$HEDEF"; mkdir -p "$HEDEF"

ozet_dogrula() { # <dosya> <beklenen sha256> <ad>
  [ -n "$2" ] || { echo "$3: özet bulunamadı"; exit 1; }
  [ "$2" = "$(sha256sum "$1" | cut -d' ' -f1)" ] || { echo "$3 sha256 uyuşmuyor!"; exit 1; }
  echo "$3 sha256 doğrulandı"
}
ghapi() { curl -fsSL ${GH_TOKEN:+-H "Authorization: Bearer $GH_TOKEN"} "https://api.github.com/$1"; }
gh_ozet() { # <depo> <etiket|latest> <dosya adı>
  local yol="releases/latest"; [ "$2" != latest ] && yol="releases/tags/$2"
  ghapi "repos/$1/$yol" | python3 -c 'import json,sys; a=[x.get("digest") or "" for x in json.load(sys.stdin)["assets"] if x["name"]==sys.argv[1]]; print(a[0].removeprefix("sha256:") if a else "")' "$3"
}

# 1) yt-dlp (saf Python zipapp; her mimaride aynı)
curl -fsSL -o "$D/yt-dlp" https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp
curl -fsSL -o "$D/SUMS" https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS
ozet_dogrula "$D/yt-dlp" "$(awk '$2=="yt-dlp"{print $1}' "$D/SUMS")" yt-dlp
install -m 755 "$D/yt-dlp" "$HEDEF/yt-dlp"

# 2) musl Python (python-build-standalone, 3.13, küçültülmüş)
ghapi repos/astral-sh/python-build-standalone/releases/latest > "$D/pbs.json"
read -r PBS_ETIKET PBS_AD < <(python3 - "$D/pbs.json" "$MIMARI" <<'PY'
import json, re, sys
j = json.load(open(sys.argv[1]))
desen = r"cpython-3\.13\.\d+\+\d+-" + sys.argv[2] + r"-unknown-linux-musl-install_only_stripped\.tar\.gz"
ad = next((a["name"] for a in j["assets"] if re.fullmatch(desen, a["name"])), "")
print(j["tag_name"], ad)
PY
)
[ -n "$PBS_AD" ] || { echo "musl Python bulunamadı ($MIMARI)"; exit 1; }
curl -fsSL -o "$D/py.tgz" "https://github.com/astral-sh/python-build-standalone/releases/download/$PBS_ETIKET/$PBS_AD"
ozet_dogrula "$D/py.tgz" "$(gh_ozet astral-sh/python-build-standalone "$PBS_ETIKET" "$PBS_AD")" "$PBS_AD"
tar -xzf "$D/py.tgz" -C "$D"
P="$D/python"
PYV="$(ls "$P/lib" | grep -m1 -E '^python3\.[0-9]+$')"
cp -L "$P/bin/$PYV" "$D/python-bin"
rm -rf "$P/bin" "$P/share" "$P/include" "$P/lib/pkgconfig" "$P/lib/"tcl* "$P/lib/"tk* "$P/lib/"itcl* "$P/lib/"thread* "$P/lib/"libtcl* "$P/lib/"libtk*
for x in test idlelib tkinter turtledemo ensurepip lib2to3 pydoc_data site-packages venv; do rm -rf "$P/lib/$PYV/$x"; done
rm -rf "$P/lib/$PYV/"config-* "$P/lib/$PYV/lib-dynload/"_tkinter* "$P/lib/$PYV/lib-dynload/"_test* "$P/lib/$PYV/lib-dynload/"xx*
mkdir -p "$P/bin"; install -m 755 "$D/python-bin" "$P/bin/python"
# Kalan sembolik bağları gerçek dosyaya çevir (zip ve Magisk için)
find "$P" -type l | while read -r l; do cp --remove-destination -L "$l" "$l.tmp" 2>/dev/null && mv "$l.tmp" "$l" || rm -f "$l"; done
# Program libpythonX.Y.so.1.0'ı yükler; diğer kopyalar gereksiz (her biri ~20 MB)
rm -f "$P/lib/libpython3.so" "$P/lib/lib$PYV.so"
cp -r "$P" "$HEDEF/python"

# 3) musl yükleyicisi (Alpine, resolv.conf yolu değiştirilmiş)
ALP=https://dl-cdn.alpinelinux.org/alpine/v3.22/main/$MIMARI
MUSL="$(curl -fsSL "$ALP/" | grep -oE 'musl-1\.[0-9.]+-r[0-9]+\.apk' | sort -V | tail -1)"
curl -fsSL -o "$D/musl.apk" "$ALP/$MUSL"
mkdir -p "$D/musl"; tar -xzf "$D/musl.apk" -C "$D/musl" 2>/dev/null || true
YUK="$(ls "$D"/musl/lib/ld-musl-*.so.1 | head -1)"
python3 - "$YUK" "$HEDEF/ld-musl" <<'PY'
import sys
d = open(sys.argv[1], 'rb').read()
assert d.count(b'/etc/resolv.conf') == 1, 'resolv.conf yolu bulunamadı'
open(sys.argv[2], 'wb').write(d.replace(b'/etc/resolv.conf', b'/dev/resolv.conf'))
PY
chmod 755 "$HEDEF/ld-musl"
echo "musl yükleyicisi: $MUSL"

# 4) quickjs-ng (statik)
curl -fsSL -o "$D/qjs" "https://github.com/quickjs-ng/quickjs/releases/latest/download/qjs-linux-$MIMARI"
ozet_dogrula "$D/qjs" "$(gh_ozet quickjs-ng/quickjs latest "qjs-linux-$MIMARI")" qjs
install -m 755 "$D/qjs" "$HEDEF/qjs"
file "$HEDEF/qjs" | grep -q 'static' || { echo "qjs statik değil"; exit 1; }

# 5) ffmpeg (johnvansickle statik derleme)
curl -fsSL --retry 5 --retry-delay 10 --retry-all-errors --connect-timeout 30 -o "$D/ff.tar.xz" "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-$FF-static.tar.xz"
curl -fsSL --retry 5 --retry-delay 10 --retry-all-errors --connect-timeout 30 -o "$D/ff.md5" "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-$FF-static.tar.xz.md5"
[ "$(cut -d' ' -f1 "$D/ff.md5")" = "$(md5sum "$D/ff.tar.xz" | cut -d' ' -f1)" ] || { echo "ffmpeg md5 uyuşmuyor!"; exit 1; }
echo "ffmpeg md5 doğrulandı"
tar -xJf "$D/ff.tar.xz" -C "$D" --wildcards '*/ffmpeg'
install -m 755 "$(ls "$D"/ffmpeg-*-static/ffmpeg)" "$HEDEF/ffmpeg"
file "$HEDEF/ffmpeg" | grep -q 'statically linked' || { echo "ffmpeg statik değil"; exit 1; }

# 6) gallery-dl (fotoğraf/albüm; saf Python paketleri, her mimaride aynı)
python3 -m pip install --quiet --disable-pip-version-check --no-compile --target "$HEDEF/gdl"   --only-binary=:all: --platform any --implementation py --python-version 3.13 gallery-dl
rm -rf "$HEDEF/gdl/bin" "$HEDEF/gdl/share" "$HEDEF/gdl/"*.dist-info
[ -d "$HEDEF/gdl/gallery_dl" ] || { echo "gallery-dl kurulamadı"; exit 1; }
[ -z "$(find "$HEDEF/gdl" -name '*.so')" ] || { echo "gallery-dl paketinde derlenmiş dosya var"; exit 1; }
echo "gallery-dl: $(PYTHONPATH="$HEDEF/gdl" python3 -m gallery_dl --version)"

echo "Video araçları hazır ($MIMARI): $(du -sh "$HEDEF" | cut -f1)"
ls -la "$HEDEF"
