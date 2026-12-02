## v0.6.0 — YouTube ve video sitelerinden indirme, yeni panel

- Yeni: **İndir** sekmesine YouTube (ya da Instagram, X, TikTok, .m3u8 akışı...) linki yapıştırınca kalite seçenekleri çıkar: 4K, 1440p, 1080p60, 720p... ve sadece ses (M4A / MP3), her birinin yaklaşık boyutuyla. Seç, indir; görüntü ve ses otomatik birleşir, bitince ▶ Oynat.
- 1080p ve altı H.264 + AAC seçilir (her cihazda, tarayıcıda oynar). Kalite dosya adında yazar.
- İsteğe bağlı Türkçe altyazı (YouTube'un otomatik çevirisi dahil); oynatıcıda altyazı olarak görünür. Alınamazsa video yine iner, not düşülür.
- Aynı anda tek video iner, diğerleri sırada bekler; iptal edilince yarım parçalar silinir.
- "yt-dlp'yi güncelle" düğmesi (YouTube değiştikçe gerekir; modül güncellemesi beklenmez).
- Yeni panel tasarımı: yan menü (telefonda alt menü), simgeler, pil ve depolama halkaları, kart görünümlü indirmeler, kopyalanabilir uzaktan erişim adresleri, sürükle-bırak dosya yükleme, renkli günlük, açık/koyu tema.
- Modül büyüdü (~65 MB): yt-dlp, musl Python, quickjs ve statik ffmpeg eklendi.
- Denendi: Redmi'de (gerçek telefon) 10 dk'lık 1080p60 video elle indirildi ve birleştirildi (1 dk 38 sn). Bilgisayarda (Docker) panelden: seçenek listesi, 360p/240p/144p video, MP3, 4K başlat + iptal, tarayıcıda oynatma.
- **Denenmedi:** paneldeki YouTube indirmenin telefonda uçtan uca çalışması (bu sürüm kurulunca denenecek), altyazının iniş (bilgisayardan denerken YouTube 429 sınırı verdi), Instagram/X/TikTok linkleri, yt-dlp güncelle düğmesi.
