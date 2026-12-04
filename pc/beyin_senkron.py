"""Beyin senkronu: bu bilgisayarın Syncthing'inde 'beyin' klasörünü telefona (Redmi Sunucu) bağlar.

Kullanım:
  py -3 beyin_senkron.py kur    [--kasa YOL] [--telefon CIHAZ_KIMLIGI] [--syncthing CONFIG_XML]
  py -3 beyin_senkron.py durum  [...]

Telefon tarafını Redmi Sunucu panelindeki "Beyin" sekmesi kurar. İki taraf da iki yönlüdür
(gönder + al), 30 gün sürüm geçmişi tutar. Aynı not iki yerde birden değişirse Syncthing
iki kopyayı da saklar (.sync-conflict-...); 'durum' bunları listeler.
"""
import argparse
import json
import os
import sys
import urllib.request
import xml.etree.ElementTree as ET

KLASOR = "beyin"
VARSAYILAN_KASA = os.environ.get("BEYIN_KASA", "")
VARSAYILAN_CONFIG = os.environ.get(
    "SYNCTHING_CONFIG", os.path.join(os.environ.get("LOCALAPPDATA", ""), "Syncthing", "config.xml"))
# Telefondaki redmi-sunucu (src/beyin.rs STIGNORE) ile aynı olmalı.
STIGNORE = "// Beyin: senkrona girmeyenler (redmi-sunucu yazdı)\n!/.cop\n/.*\n*.tmp\n"


def ayar_oku(config):
    k = ET.parse(config).getroot()
    gui = k.find("gui")
    adres = gui.findtext("address") or "127.0.0.1:8384"
    anahtar = gui.findtext("apikey")
    if not anahtar:
        sys.exit(f"Syncthing API anahtarı bulunamadı: {config}")
    tls = gui.get("tls") == "true"
    return ("https://" if tls else "http://") + adres, anahtar


class Syncthing:
    def __init__(self, config):
        self.taban, self.anahtar = ayar_oku(config)

    def istek(self, yontem, yol, govde=None):
        veri = json.dumps(govde).encode() if govde is not None else None
        r = urllib.request.Request(self.taban + yol, data=veri, method=yontem,
                                   headers={"X-API-Key": self.anahtar, "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(r, timeout=20) as c:
                metin = c.read().decode()
        except urllib.error.HTTPError as h:
            if h.code == 404:
                return None
            raise SystemExit(f"Syncthing hatası {h.code} {yol}: {h.read().decode()[:300]}")
        except OSError as h:
            raise SystemExit(f"Syncthing'e ulaşılamadı ({self.taban}). Çalışıyor mu? -> {h}")
        return json.loads(metin) if metin.strip() else {}


def telefonu_bul(st, verilen):
    cihazlar = st.istek("GET", "/rest/config/devices") or []
    if verilen:
        v = verilen.strip().upper()
        for c in cihazlar:
            if c["deviceID"].upper().startswith(v[:7]):
                return c
        sys.exit(f"Bu kimlikte cihaz Syncthing'de yok: {verilen}")
    # Telefonun önerdiği 'beyin' klasörü varsa onu öneren cihaz.
    bekleyen = st.istek("GET", "/rest/cluster/pending/folders") or {}
    oneren = list((bekleyen.get(KLASOR) or {}).get("offeredBy", {}).keys())
    for c in cihazlar:
        if c["deviceID"] in oneren:
            return c
    adaylar = [c for c in cihazlar if "redmi" in (c.get("name") or "").lower()]
    if len(adaylar) == 1:
        return adaylar[0]
    ad = ", ".join(f"{c.get('name')} ({c['deviceID'][:7]})" for c in cihazlar)
    sys.exit("Telefon bulunamadı. Önce panelde Beyin'i aç (telefon klasörü önerir) ya da --telefon ile kimliği ver.\n"
             f"Syncthing'deki cihazlar: {ad}")


def kur(a):
    st = Syncthing(a.syncthing)
    if not a.kasa:
        sys.exit('Kasa klasörünü ver: --kasa "C:\\...\\Beyin" (ya da BEYIN_KASA ortam değişkeni).')
    kasa = os.path.abspath(a.kasa)
    if not os.path.isdir(kasa):
        sys.exit(f"Kasa klasörü yok: {kasa}")
    tel = telefonu_bul(st, a.telefon)
    ig = os.path.join(kasa, ".stignore")
    if not os.path.exists(ig):
        with open(ig, "w", encoding="utf-8", newline="\n") as f:
            f.write(STIGNORE)
        print(f".stignore yazıldı: {ig}")
    istenen = {
        "id": KLASOR, "label": "Beyin", "path": kasa, "type": "sendreceive",
        "devices": [{"deviceID": tel["deviceID"]}], "fsWatcherEnabled": True, "fsWatcherDelayS": 5,
        "rescanIntervalS": 3600, "maxConflicts": 10,
        "versioning": {"type": "staggered", "params": {"maxAge": "2592000", "cleanInterval": "3600"}, "cleanupIntervalS": 3600},
    }
    mevcut = st.istek("GET", f"/rest/config/folders/{KLASOR}")
    if mevcut:
        if os.path.normcase(os.path.abspath(mevcut["path"])) != os.path.normcase(kasa):
            sys.exit(f"Syncthing'de 'beyin' klasörü başka yolda: {mevcut['path']}. Önce onu kaldır ya da --kasa ile aynı yolu ver.")
        cihazlar = mevcut.get("devices", [])
        if not any(d["deviceID"] == tel["deviceID"] for d in cihazlar):
            cihazlar.append({"deviceID": tel["deviceID"]})
        yama = dict(istenen, devices=cihazlar)
        st.istek("PATCH", f"/rest/config/folders/{KLASOR}", yama)
        print("Var olan 'beyin' klasörünün ayarı güncellendi.")
    else:
        st.istek("POST", "/rest/config/folders", istenen)
        print(f"'beyin' klasörü kuruldu: {kasa} <-> {tel.get('name')} ({tel['deviceID'][:7]})")
    durum(a, st)


def cakismalar(kasa):
    l = []
    for kok, dizinler, dosyalar in os.walk(kasa):
        dizinler[:] = [d for d in dizinler if not d.startswith(".")]
        l += [os.path.relpath(os.path.join(kok, d), kasa) for d in dosyalar if ".sync-conflict-" in d]
    return sorted(l)


def durum(a, st=None):
    st = st or Syncthing(a.syncthing)
    k = st.istek("GET", f"/rest/config/folders/{KLASOR}")
    if not k:
        sys.exit("Bu bilgisayarda 'beyin' klasörü kurulu değil. 'kur' komutunu çalıştır.")
    d = st.istek("GET", f"/rest/db/status?folder={KLASOR}") or {}
    bag = (st.istek("GET", "/rest/system/connections") or {}).get("connections", {})
    print(f"Klasör: {k['path']}  ({d.get('state')}, {d.get('globalFiles')} dosya, eksik {d.get('needFiles')})")
    for c in k.get("devices", []):
        tamam = st.istek("GET", f"/rest/db/completion?folder={KLASOR}&device={c['deviceID']}") or {}
        b = bag.get(c["deviceID"], {})
        if c["deviceID"] in bag:
            print(f"  Telefon {c['deviceID'][:7]}: {'bağlı' if b.get('connected') else 'bağlı değil'}, telefonda tamamlanma %{tamam.get('completion', 0):.0f}")
    c = cakismalar(k["path"])
    if c:
        print(f"Çakışma dosyaları ({len(c)}): aynı not iki yerde değişmiş, birleştirip çakışma dosyasını sil:")
        for x in c:
            print("  " + x)
    else:
        print("Çakışma yok.")


def main():
    p = argparse.ArgumentParser(description="Beyin kasasını telefondaki Redmi Sunucu ile eşler (Syncthing).")
    p.add_argument("komut", choices=["kur", "durum"])
    p.add_argument("--kasa", default=VARSAYILAN_KASA)
    p.add_argument("--telefon", default="")
    p.add_argument("--syncthing", default=VARSAYILAN_CONFIG, help="Syncthing config.xml yolu")
    a = p.parse_args()
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    kur(a) if a.komut == "kur" else durum(a)


if __name__ == "__main__":
    main()
