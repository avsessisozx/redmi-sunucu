## v0.3.0 — Panelden güncelleme

- Yeni: panelde "Güncelleme" kartı. Yeni sürüm varsa üstte "Yeni sürüm var" yazar; **Güncelle** düğmesi GitHub'dan indirir, doğrular (boyut, sha256, zip içeriği) ve `magisk --install-module` ile kurar. Ardından **Telefonu yeniden başlat** düğmesi çıkar.
- Program açılışta ve 12 saatte bir yeni sürüme bakar, sadece haber verir (kendisi kurmaz). Kapatmak için ayarda `[guncelleme] otomatik_kontrol = false`.
- Bu sürümden sonraki güncellemeler bilgisayarsız ve (Tailscale ile) dışarıdan yapılabilir.
- Emülatörde ve PC'de denendi: gerçek GitHub'dan sürüm okuma (Android'de HTTPS), indirme, doğrulama, bozuk dosyayı reddetme, kurulum komutunun çağrılması, yeniden başlatma komutu.
- **Denenmedi:** gerçek Magisk ile kurulum ve telefonun yeniden başlaması (emülatörde Magisk yok, sahte magisk ile test edildi).
