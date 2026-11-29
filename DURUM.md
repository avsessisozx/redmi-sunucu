# DURUM — Redmi Sunucu (devam notu)

Son güncelleme: 2026-11-29. Bu dosya, işi devralan oturumun (bulut ya da masaüstü) nereden devam edeceğini anlatır.

## Şu an ne çalışıyor (gerçek telefonda doğrulandı)

- **Telefon:** Redmi Note 10 Pro (`sweet`, M2101K6G), ekranı kırık. ROM: AOSP 13 (`aosp_sweet` user build), arm64. Bootloader açık (ROM "kilitli" gösteriyor ama değil). Recovery: OrangeFox R12.1_3.
- **Root:** Magisk v31.1. ADB'nin (`com.android.shell`) root izni Magisk > Süper Kullanıcı > + ile elle verildi (onay penceresi çıkmıyor).
- **Modül:** v0.1.1 kurulu. Açılışta kendiliğinden başlıyor; kablosuz ADB her açılışta 5555'te açık.
- **Ağ:** Telefon ev Wi-Fi'sinde `192.168.1.11` (sabit IP değil). Panel: `http://192.168.1.11:8080`, kullanıcı `admin`, şifre telefonda (`su -c /data/adb/modules/redmi-sunucu/redmi-sunucu sifre`).
- **Pil koruması:** `battery/input_suspend` ile çalışıyor; %97'de şarjı kesti. %40'ta yeniden açması henüz gözlenmedi.
- **API testi** (`tests/api_test.sh`) ev ağı üzerinden gerçek telefonda 22/22 geçti.
- **Dahili depolama** açılışta kilit açılmadan erişilebilir (desen yok).
- **Bilgisayardan ekran:** [telefon-ekrani](https://github.com/avsessisozx/telefon-ekrani) v1.1.0 kablosuz bağlanıyor (scrcpy).

## Kurulum/güncelleme nasıl yapılıyor (şimdilik bilgisayar gerekir)

```
adb connect 192.168.1.11:5555
adb push redmi-sunucu-vX.Y.Z.zip /data/local/tmp/
adb shell su -c "magisk --install-module /data/local/tmp/redmi-sunucu-vX.Y.Z.zip"
adb shell su -c "svc power reboot"
```

## Sıradaki işler (öncelik sırasıyla)

1. **Dış erişim (Tailscale).** Ev dışından, mobil veriyle panele erişim. Plan: `tailscaled` + `tailscale` arm64 statik Linux ikililerini modüle koy, `service.sh`'den root olarak başlat (önce TUN dene, olmazsa `--tun=userspace-networking`). Durum dosyası `/data/adb/redmi-sunucu/tailscale/`. Panelde "Uzaktan erişim" kartı: durum, Tailscale IP'si, giriş gerekiyorsa giriş linki (`tailscale up` çıktısındaki login URL'si; kullanıcı linki kendi tarayıcısında açar). Ayarla kapatılabilsin (`ayar-yok-tailscale`).
   - **Gerçek telefonda denenmedi.** Bu telefonda TUN/userspace hangisinin çalıştığı ilk ev denemesinde belli olacak.
2. **Panelden güncelleme.** Panelde "Güncelle" düğmesi: GitHub'daki son sürümü kontrol et, zip'i indir, `magisk --install-module` ile kur, yeniden başlatmayı sor. Böylece sonraki güncellemeler bilgisayarsız ve dışarıdan yapılır.
3. **Uzaktan indirme ("İndir" sekmesi).** Link yapıştır → telefon evdeki internetle indirir → `/sdcard/Sunucu/İndirilenler`. aria2 (arm64 statik) ile: http/https doğrudan link, torrent, magnet. İlerleme, hız, iptal, bitince günlüğe kayıt. Aynı anda en çok 2 indirme; boş alan %5'in altına düşerse durdur.
4. **Panelde video oynatma.** Dosya listesinde videoya tıklayınca tarayıcıda oynat (HTTP Range desteği; `api/indir` zaten dosya veriyor, Range eklenmeli).
5. **Sonra, deneme gerektirir:** YouTube/Instagram için yt-dlp (Android bionic'te çalışması belirsiz), düşük kaliteye çevirme (ffmpeg, bu işlemcide yavaş olabilir).

## Kurallar (kullanıcı tercihi)

- Kullanıcıyla Türkçe, kısa, sade konuş; o programcı değil.
- Derle, test et (CI: PC testleri + Android emülatör testi), geçince `Cargo.toml` sürümünü artır ve yayınla (main'e push → CI kendisi yayınlar). `NOTLAR.md` en üstüne sürüm notu ekle: eklenen, düzelen, **denenmeyen**.
- Gerçek telefonda denenmeyen hiçbir şeyi "çalışıyor" diye söyleme; "emülatörde geçti, telefonda denenmedi" de.
- Emülatör testinde `service.sh` çalıştırılırken kablosuz ADB kapalı tutulur (`ayar-yok-kablosuz-adb`), yoksa adbd yeniden başlar ve test kopar. Yeni açılış adımları eklersen testte de benzer şekilde kapat.
- Modemden port açma önerme; dış erişim şifreli tünelle olacak.
- Bulut oturumu telefona erişemez. Telefon gerektiren adımları sona bırak ve "evde bilgisayardan yapılacaklar" listesi olarak bu dosyaya yaz.

## Evde bilgisayardan yapılacaklar (her yeni sürümden sonra)

- [ ] Yeni sürümü telefona kur (yukarıdaki komutlar), yeniden başlat.
- [ ] Tailscale: girişi yap, cebindeki telefondan mobil veriyle panele eriş.
- [ ] İndir sekmesinde bir doğrudan link ve bir magnet dene.
