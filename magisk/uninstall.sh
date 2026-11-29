#!/system/bin/sh
# Modül kaldırılınca: şarjı geri aç, uyku kilidini bırak, doze'u aç.
# Ayar ve günlükler /data/adb/redmi-sunucu içinde kalır (elle silinebilir).
PS=/sys/class/power_supply
[ -f $PS/battery/input_suspend ] && echo 0 > $PS/battery/input_suspend
[ -f $PS/battery/battery_charging_enabled ] && echo 1 > $PS/battery/battery_charging_enabled
[ -f $PS/battery/charging_enabled ] && echo 1 > $PS/battery/charging_enabled
[ -f $PS/battery/charge_disable ] && echo 0 > $PS/battery/charge_disable
[ -f $PS/battery/store_mode ] && echo 0 > $PS/battery/store_mode
[ -f $PS/main/charge_enabled ] && echo 1 > $PS/main/charge_enabled
echo redmi-sunucu > /sys/power/wake_unlock 2>/dev/null
dumpsys deviceidle enable >/dev/null 2>&1
setprop service.adb.tcp.port -1
