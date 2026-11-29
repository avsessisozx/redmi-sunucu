## v0.4.0 — İndir sekmesi

- Yeni: panelde "İndir" sekmesi. Doğrudan link (http, https, ftp), magnet ya da .torrent dosyası ver; telefon evdeki internetle `Sunucu/İndirilenler` klasörüne indirir. İlerleme, hız, kalan süre, duraklat, devam, iptal (iptalde yarım dosya silinir).
- Aynı anda en çok 2 indirme, gerisi sırada bekler. Boş alan %5'in altına düşerse tüm indirmeler duraklar, yer açılınca devam eder. Biten ve başarısız indirmeler günlüğe yazılır.
- Telefon ya da program yeniden başlarsa yarım indirmeler kaldığı yerden sürer.
- Hızlı indirme için aria2 modüle eklendi. Ayarlar `[indirme]` bölümünde (hız sınırı, aynı anda indirme sayısı, torrent paylaşım süresi).
- Emülatörde ve PC'de denendi: doğrudan link (http ve gerçek https), aynı anda 2 sınırı, duraklat/devam/iptal, yarım dosya silme, magnet ve .torrent ekleme, bozuk torrent reddi, yeniden başlatınca devam.
- **Denenmedi:** gerçek bir torrent/magnet'in sonuna kadar inmesi (testte eş yok), boş alan %5 koruması, gerçek telefonda indirme.
