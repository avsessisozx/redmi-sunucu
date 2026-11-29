## v0.1.1 — Kablosuz ADB, gerçek telefonda doğrulandı

- Yeni: telefon her açıldığında kablosuz ADB kendiliğinden açılır (port 5555). Kablo gerekmez: `adb connect TELEFON_IP:5555`. İstemezsen `/data/adb/redmi-sunucu/ayar-yok-kablosuz-adb` dosyasını oluştur.
- Modül kaldırılınca kablosuz ADB de kapanır.
- İlk kez gerçek Redmi Note 10 Pro'da (Android 13, Magisk 31.1) denendi:
  - Açılışta kendiliğinden başlıyor, kablosuz ADB açılıyor.
  - Pil koruması çalışıyor (`battery/input_suspend`): şarjı kesip geri açtı, %80 üstünde şarjı kesti.
  - Panel ve dosya sunucusu API testi ev ağı üzerinden geçti (yükleme, indirme, Türkçe dosya adı, klasör, silme, güvenlik kontrolleri).
- Denenmedi: pilin %40'a inince şarjı yeniden açması, dışarıdan (internet) erişim.

## v0.1.0 — İlk sürüm (iskelet)

- Ekransız telefon için arka planda çalışan Rust sunucu programı (Magisk modülü)
- Web paneli: pil, sıcaklık, disk, bellek, servisler, ağ adresleri
- Dosya sunucusu: yükleme, indirme, klasör oluşturma, silme (şifreli giriş)
- Pil koruması: %40-%80 arası şarj, 45 °C üstünde şarj kesme, kapanışta şarjı geri açma
- Çöken servisleri ve programın kendisini otomatik yeniden başlatma
- Hata raporu sekmesi (kopyala-yapıştır)
- Şimdilik sadece ev ağından erişim; dış erişim sonraki sürümde
