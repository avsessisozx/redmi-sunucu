# DURUM — redmi-sunucu

## Son sürüm
- v0.1.0 — 2026-11-28 — ilk iskelet

## Yapılanlar (v0.1.0)
- Rust program (axum): web paneli, dosya sunucusu (yükle/indir/klasör/sil), Basic Auth, yol güvenliği
- Pil koruması: sysfs kontrol dosyası otomatik bulma (input_suspend öncelikli), %40-80, 45 °C, kapanışta şarjı açma; `pil-test [--dene]`
- Servis denetçisi ([[servis]]), artan bekleme ile yeniden başlatma
- Magisk modülü: service.sh (boot bekleme, wake_lock, deviceidle disable, oom -1000, çökme döngüsü), uninstall.sh
- Hata raporu + günlük sekmesi
- Bağlantı katmanı: src/baglanti.rs — şimdilik LAN, çift yığın (IPv4+IPv6) dinleme

## Doğrulama
- DOĞRULANDI (CI): birim testleri, PC uçtan uca test (sahte pil), Android x86_64 emülatör (API 31, root): API testi, pil okuma, service.sh ile açılış, oom, çökme sonrası yeniden başlama
- DOĞRULANMADI: gerçek Redmi Note 10 Pro (arm64) üzerinde çalışma, Magisk kurulumu, gerçek şarj kesme (sweet kernel'inde hangi dosya çalışıyor), wake_lock etkisi, ekran kapalı uzun süre çalışma

## Kalanlar
- Gerçek telefona kurulum + `pil-test --dene`
- Dış erişim: kullanıcı Superonline'da, traceroute'a göre muhtemelen CGNAT (2. atlama 10.176.0.1); IPv6 var. Seçenekler: IPv6 doğrudan / gerçek IP talebi + WireGuard / aracı VPS
- Telegram indirme botu servisi (yt-dlp gerekiyor → Python)

## Yayın yöntemi
- Bu oturumdan tag push 403 veriyor. CI, main'e gelen yeni Cargo.toml sürümünü testler geçince kendisi yayınlıyor (NOTLAR.md = sadece o sürümün notu). Yeni sürüm: Cargo.toml version + NOTLAR.md güncelle, main'e push.

## Bilinen sorunlar
- Panel HTTP (şifreleme yok) — sadece LAN için
- Saat damgaları sabit UTC+3

## Devam noktası
- v0.1.0 yayınlandı (release: redmi-sunucu-v0.1.0.zip + redmi-sunucu-arm64); sıradaki adım: telefon bağlanınca ADB ile kurulum ve pil-test
