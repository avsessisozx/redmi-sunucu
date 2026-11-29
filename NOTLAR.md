## v0.2.0 — Uzaktan erişim (Tailscale)

- Yeni: Tailscale modüle eklendi. Panelde "Uzaktan erişim" kartı: durum, Tailscale adresi, giriş linki. Girişten sonra evin dışından (mobil veriyle) panele erişilebilir; modemden port açmak gerekmez.
- Tailscale "userspace" kipinde çalışır: telefonun ağ ayarlarına dokunmaz. Kapatmak için `/data/adb/redmi-sunucu/ayar-yok-tailscale` dosyası ya da ayarda `[tailscale] aktif = false`.
- Düzeldi: program çökünce (kill -9) başlattığı servisler arkada yetim kalıyordu; artık programla birlikte kapanıyorlar.
- Hata raporuna uzaktan erişim durumu eklendi (giriş linki rapora yazılmaz).
- Emülatörde ve PC'de denendi: Tailscale başlıyor, giriş linki geliyor, çökmeden sonra tek kopya çalışıyor.
- **Gerçek telefonda denenmedi:** Tailscale girişi, dışarıdan (mobil veri) panele erişim.
