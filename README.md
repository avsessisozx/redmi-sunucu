# Redmi Sunucu

Ekranı çalışmayan, root'lu bir Android telefonu (Redmi Note 10 Pro) 7/24 açık kalan küçük bir ev sunucusuna çevirir. Tamamen Rust ile yazıldı, Magisk modülü olarak kurulur.

## Neler var

- **Web paneli:** pil yüzdesi, sıcaklık, şarj durumu, boş alan, bellek, ağ adresleri
- **Dosya sunucusu:** tarayıcıdan dosya yükle, indir, klasör aç, sil
- **Pil koruması:** pil %40'a inince şarj açılır, %80'e çıkınca kesilir; pil 45 °C'yi geçerse şarj durur. Program kapanırsa şarj her zaman geri açılır.
- **Servis yöneticisi:** ayarlara eklenen programları başlatır, çökerse yeniden açar
- **Kendini koruma:** program çökerse 5 sn içinde yeniden başlar; Android'in düşük bellekte öldürmesine, ekran kapalıyken uyumasına ve ağı kısmasına karşı ayarlıdır
- **Hata raporu:** panelde tek tuşla kopyalanabilir rapor
- **Kablosuz ADB:** her açılışta 5555 portunda kendiliğinden açılır; kablo gerekmez (`adb connect TELEFON_IP:5555`)

## Kurulum

1. [Sürümler](../../releases) sayfasından `redmi-sunucu-vX.Y.Z.zip` dosyasını indir.
2. Telefona at ve Magisk ile modül olarak kur (ya da PC'den: `adb push` ve `su -c magisk --install-module dosya.zip`).
3. Telefonu yeniden başlat.
4. Aynı Wi-Fi'deki bir cihazda tarayıcıyı aç: `http://TELEFONUN_IP_ADRESİ:8080`
5. Kullanıcı adı `admin`. Şifreyi görmek için: `adb shell su -c /data/adb/modules/redmi-sunucu/redmi-sunucu sifre`

## Ayarlar

Dosya: `/data/adb/redmi-sunucu/ayar.toml` (ilk açılışta kendiliğinden oluşur). Değiştirdikten sonra telefonu yeniden başlat.

```toml
port = 8080
kullanici = "admin"
sifre = "..."                       # boş bırakılırsa yeni şifre üretilir
dosya_klasoru = "/sdcard/Sunucu"
gunluk_dosyasi = "/data/adb/redmi-sunucu/gunluk.txt"

[pil]
aktif = true
alt_sinir = 40          # bunun altında şarj açılır
ust_sinir = 80          # buna ulaşınca şarj kesilir
max_sicaklik = 45.0     # °C, üstünde şarj kesilir
aralik_sn = 30
# kontrol_dosyasi = "battery/input_suspend"   # boşsa otomatik bulunur

[[servis]]              # örnek; istediğin kadar ekleyebilirsin
ad = "ornek"
komut = "/system/bin/sleep"
argumanlar = ["100000"]
aktif = false
```

İstemediğin sistem ayarı için `/data/adb/redmi-sunucu/` içine boş dosya oluştur:
- `ayar-yok-uyku-kilidi` → ekran kapalıyken işlemciyi uyanık tutma
- `ayar-yok-doze` → Doze modunu kapatma
- `ayar-yok-kablosuz-adb` → açılışta kablosuz ADB'yi açma

## Pil korumasını denemek

```
adb shell su -c /data/adb/modules/redmi-sunucu/redmi-sunucu pil-test          # dosyaları listeler
adb shell su -c /data/adb/modules/redmi-sunucu/redmi-sunucu pil-test --dene   # şarjı 10 sn kesip açar
```

## Kaldırma

Magisk'ten modülü kaldır ve yeniden başlat. Şarj, uyku ve Doze ayarları eski hâline döner. Ayar ve günlükler `/data/adb/redmi-sunucu` içinde kalır.

## Güvenlik

Şu an sadece ev ağından erişilir. Panel şifrelidir, ama bağlantı şifrelenmez (HTTP). Modemden port açarak doğrudan internete açma; dış erişim ileride WireGuard ile eklenecek.

## Yol haritası

- Dış erişim katmanı (IPv6 / gerçek IP + WireGuard / aracı sunucu)
- Telegram indirme botu servisi
