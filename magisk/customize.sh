#!/system/bin/sh
# Magisk kurulum betiği
if [ "$ARCH" != "arm64" ]; then
  abort "! Bu modül sadece arm64 telefonlar içindir (bu cihaz: $ARCH)"
fi
set_perm "$MODPATH/redmi-sunucu" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755
for f in tailscaled tailscale aria2c telegram-bot-api syncthing 7zz rclone video/ld-musl video/qjs video/ffmpeg video/python/bin/python; do
  [ -f "$MODPATH/$f" ] && set_perm "$MODPATH/$f" 0 0 0755
done
mkdir -p /data/adb/redmi-sunucu
chmod 700 /data/adb/redmi-sunucu
ui_print "- Redmi Sunucu kuruldu."
ui_print "- Ayarlar: /data/adb/redmi-sunucu/ayar.toml"
ui_print "- Telefonu yeniden başlatın. Panel: http://TELEFON_IP:8080"
ui_print "- Şifre: su -c /data/adb/modules/redmi-sunucu/redmi-sunucu sifre"
