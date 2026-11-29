#!/system/bin/sh
# Açılışta Magisk tarafından root olarak çalıştırılır.
MODDIR=${0%/*}
VERI=/data/adb/redmi-sunucu
mkdir -p "$VERI"

# Açılışın bitmesini bekle
until [ "$(getprop sys.boot_completed)" = "1" ]; do sleep 5; done
# Dahili depolamanın hazır olmasını bekle (en fazla 2 dakika)
i=0
while [ ! -d /sdcard/Android ] && [ $i -lt 24 ]; do sleep 5; i=$((i+1)); done

# Sunucu ayarları (istenmezse $VERI/ayar-yok-<ad> dosyası oluşturulabilir):
# - Uyku kilidi: ekran kapalıyken işlemci uyuyup sunucu donmasın
[ -f "$VERI/ayar-yok-uyku-kilidi" ] || echo redmi-sunucu > /sys/power/wake_lock 2>/dev/null
# - Doze kapalı: Android ekran kapalıyken ağı kısmasın
[ -f "$VERI/ayar-yok-doze" ] || dumpsys deviceidle disable >/dev/null 2>&1
# - Kablosuz ADB: her açılışta 5555 portunda açık olsun (kablo gerekmesin)
if [ ! -f "$VERI/ayar-yok-kablosuz-adb" ] && [ "$(getprop service.adb.tcp.port)" != "5555" ]; then
  setprop service.adb.tcp.port 5555
  stop adbd; start adbd
fi

(
  while true; do
    # Çıktı dosyası büyümesin
    if [ -f "$VERI/cikti.txt" ] && [ "$(wc -c < "$VERI/cikti.txt")" -gt 1048576 ]; then
      mv -f "$VERI/cikti.txt" "$VERI/cikti.eski.txt"
    fi
    echo "--- $(date) başlatılıyor" >> "$VERI/cikti.txt"
    "$MODDIR/redmi-sunucu" calistir --ayar "$VERI/ayar.toml" >> "$VERI/cikti.txt" 2>&1 &
    P=$!
    # Düşük bellekte Android'in öldürmemesi için
    echo -1000 > /proc/$P/oom_score_adj 2>/dev/null
    wait $P
    echo "--- $(date) durdu (kod $?), 5 sn sonra yeniden" >> "$VERI/cikti.txt"
    sleep 5
  done
) &
