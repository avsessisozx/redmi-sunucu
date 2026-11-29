## v0.5.0 — Panelde video oynatma

- Yeni: Dosyalar sekmesinde video ve müzik dosyalarının yanında **▶ Oynat** düğmesi. Tarayıcıda oynar, ileri-geri sarılabilir (HTTP Range desteği). Resim, PDF ve metin dosyaları **Aç** ile yeni sekmede görünür.
- Dosya indirme artık kaldığı yerden devam edebilir (Range); büyük dosyalar yarıda kesilirse tarayıcı/indirme programı devam ettirebilir.
- Güvenlik: .html gibi dosyalar tarayıcıda sayfa olarak açılmaz, her zaman indirilir.
- Düzeldi: pil kartında "Koruma pasif: koruma pasif" tekrarı.
- PC'de gerçek tarayıcıda (Chromium) denendi: video açıldı, 8. saniyeye sarıldı, hata yok. PC ve emülatörde Range testleri geçti.
- **Denenmedi:** gerçek telefondaki videolarla, cebindeki telefonun tarayıcısında oynatma. Not: tarayıcının desteklemediği kodekler (bazı MKV, H.265, AVI) oynamayabilir; o zaman indirip VLC ile aç.
