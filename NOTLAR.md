## v0.7.0 — Telegram botu

- Yeni: **Telegram botu.** Botu bir gruba ekle, gruba link at: telefon indirir, bot dosyayı aynı gruba yükler, telefondaki kopya silinir.
  - YouTube, Instagram, X, TikTok linkinde bot kalite düğmeleri gösterir (boyutlarıyla). Doğrudan dosya linki, magnet ve .torrent dosyası da olur.
  - İndirme ilerlemesi mesajda canlı görünür, "İptal" düğmesi var. Videolar oynatılabilir video olarak (süre, boyut, küçük resimle), müzikler müzik olarak, diğerleri belge olarak gider.
  - En büyük dosya **2 GB**. Bunun için Telegram'ın resmi yerel Bot API sunucusu (telegram-bot-api, kaynak koddan derlenip modüle eklendi) telefonda çalışır; dosya kopyalanmadan yüklenir.
  - Güvenlik: bota özelden ilk yazan kişi sahibi olur; bot yalnız sahibinin mesajlarını ve düğmelerini dinler, sahibinin eklemediği gruplardan kendiliğinden çıkar.
  - Komutlar: /durum (pil, sıcaklık, disk, uzaktan erişim), /isler, /yardim.
- Yeni panel sekmesi **Telegram**: kurulum adımları, bot anahtarı / api_id / api_hash, bağlantı durumu, gruplar, işler. Bilgisayardan seçilen dosyayı istenen gruba gönderme (telefona geçici alınır, yüklenince silinir). Dosyalar sekmesinde her dosyanın yanında "Telegram'a gönder" düğmesi (telefondaki dosya yerinde kalır).
- Testler: sahte Bot API sunucusuyla uçtan uca bot testi (sahiplik, yabancı engeli, zip ve video yükleme, silme, panelden gönderme); emülatörde telegram-bot-api'nin Android'de çalışması.
- **Denenmedi:** gerçek Telegram hesabıyla (kullanıcının botu ve api_id'siyle) telefonda deneme.

## v0.6.1 — Altyazı notu düzeltmesi

- Düzeldi: Altyazı istenip inmediğinde artık her durumda indirme kartında "Türkçe altyazı bulunamadı / alınamadı (YouTube sınırladı)" notu çıkıyor (önceden bazen hiç not yoktu).
- Altyazı seçeneğine "YouTube bazen engelliyor" uyarısı eklendi. Sebep: YouTube otomatik çeviri altyazılarında sık "429 Too Many Requests" veriyor.
- v0.6.0 telefonda denendi: panelden güncelleme ile kuruldu; gerçek YouTube videosu 240p (H.264 + AAC) ve MP3 olarak panel API'siyle indi.
- **Denenmedi:** Instagram/X/TikTok linkleri, yt-dlp güncelle düğmesi, telefonda 1080p panelden indirme (elle denemede çalışmıştı).
