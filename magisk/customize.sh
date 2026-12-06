#!/system/bin/sh
# Magisk kurulum betiği
# Dil: panelde seçilen (dil.txt) ya da telefonun dili; Türkçe değilse İngilizce.
DIL=$(cat /data/adb/redmi-sunucu/dil.txt 2>/dev/null)
case "$DIL" in
  tr|en) ;;
  *) case "$(getprop persist.sys.locale)$(getprop ro.product.locale)" in tr*) DIL=tr ;; *) DIL=en ;; esac ;;
esac
yaz() { if [ "$DIL" = tr ]; then ui_print "$1"; else ui_print "$2"; fi; }
if [ "$ARCH" != "arm64" ]; then
  if [ "$DIL" = tr ]; then abort "! Bu modül sadece arm64 telefonlar içindir (bu cihaz: $ARCH)"; else abort "! This module is for arm64 phones only (this device: $ARCH)"; fi
fi
set_perm "$MODPATH/redmi-sunucu" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755
for f in tailscaled tailscale aria2c telegram-bot-api syncthing 7zz rclone video/ld-musl video/qjs video/ffmpeg video/python/bin/python; do
  [ -f "$MODPATH/$f" ] && set_perm "$MODPATH/$f" 0 0 0755
done
mkdir -p /data/adb/redmi-sunucu
chmod 700 /data/adb/redmi-sunucu
yaz "- Redmi Sunucu kuruldu." "- Redmi Sunucu installed."
yaz "- Ayarlar: /data/adb/redmi-sunucu/ayar.toml" "- Settings: /data/adb/redmi-sunucu/ayar.toml"
yaz "- Telefonu yeniden başlatın. Panel: http://TELEFON_IP:8080" "- Restart the phone. Panel: http://PHONE_IP:8080"
yaz "- Şifre: su -c /data/adb/modules/redmi-sunucu/redmi-sunucu sifre" "- Password: su -c /data/adb/modules/redmi-sunucu/redmi-sunucu sifre"
