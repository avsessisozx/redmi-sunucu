# DURUM — Redmi Sunucu (devam notu)

Son güncelleme: 2026-12-04. Bu dosya, işi devralan oturumun nereden devam edeceğini anlatır. Sadece `durum` dalında durur (main'de yok).

**Uyarı:** Repo herkese açık; bu dal da okunabilir. Buraya ev IP'si, internet sağlayıcısı, şifre, anahtar, hesap bilgisi gibi kişisel/güvenlik bilgisi YAZMA.

## Şu an ne çalışıyor (gerçek telefonda doğrulandı)

- **Telefon:** Redmi Note 10 Pro (`sweet`), ekranı kırık. ROM: AOSP 13 (user build), arm64. Bootloader açık. Recovery: OrangeFox.
- **Root:** Magisk v31.1. ADB'nin (`com.android.shell`) root izni Magisk > Süper Kullanıcı > + ile elle verildi (onay penceresi çıkmıyor).
- **Modül:** v0.1.1 kurulu. Açılışta kendiliğinden başlıyor; kablosuz ADB her açılışta 5555'te açık.
- **Ağ:** Telefon ev Wi-Fi'sinde (IP sabit değil). Panel: `http://TELEFON_IP:8080`, kullanıcı `admin`, şifre telefonda (`su -c /data/adb/modules/redmi-sunucu/redmi-sunucu sifre`).
- **Pil koruması:** `battery/input_suspend` ile çalışıyor; %97'de şarjı kesti. %40'ta yeniden açması henüz gözlenmedi.
- **API testi** (`tests/api_test.sh`) ev ağı üzerinden gerçek telefonda 22/22 geçti (v0.1.1).
- **Dahili depolama** açılışta kilit açılmadan erişilebilir.
- **Bilgisayardan ekran:** [telefon-ekrani](https://github.com/avsessisozx/telefon-ekrani) kablosuz bağlanıyor (scrcpy).

## Kurulum/güncelleme (bilgisayardan)

```
adb connect TELEFON_IP:5555
adb push redmi-sunucu-vX.Y.Z.zip /data/local/tmp/
adb shell su -c "magisk --install-module /data/local/tmp/redmi-sunucu-vX.Y.Z.zip"
adb shell su -c "svc power reboot"
```

## Sıradaki işler (öncelik sırasıyla)

(1-4 yapıldı: v0.2.0-v0.5.0.)
1. **Dış erişim (Tailscale).** `tailscaled` + `tailscale` arm64 statik ikilileri modülde, `service.sh`'den root olarak başlat (önce TUN, olmazsa `--tun=userspace-networking`). Durum `/data/adb/redmi-sunucu/tailscale/`. Panelde "Uzaktan erişim" kartı: durum, Tailscale IP'si, giriş linki. `ayar-yok-tailscale` ile kapatılır.
2. **Panelden güncelleme.** "Güncelle" düğmesi: GitHub son sürüm → zip indir → `magisk --install-module` → yeniden başlatmayı sor.
3. **Uzaktan indirme ("İndir" sekmesi).** aria2 (arm64 statik): http/https, torrent, magnet → `/sdcard/Sunucu/İndirilenler`. İlerleme, hız, iptal, günlük. En çok 2 aynı anda; boş alan %5 altında durdur.
4. **Panelde video oynatma.** `api/indir`'e HTTP Range desteği + panelde oynatıcı.
5. **Sonra, deneme gerektirir:** yt-dlp (Android bionic'te belirsiz), ffmpeg ile düşük kaliteye çevirme.

## Kurallar (kullanıcı tercihi)

- Kullanıcıyla Türkçe, kısa, sade konuş; o programcı değil.
- Derle, test et (CI: PC testleri + Android emülatör testi), geçince `Cargo.toml` sürümünü artır ve yayınla (main'e push → CI kendisi yayınlar). `NOTLAR.md` sadece o sürümün notu: eklenen, düzelen, **denenmeyen**.
- Gerçek telefonda denenmeyen hiçbir şeyi "çalışıyor" diye söyleme; "emülatörde geçti, telefonda denenmedi" de.
- Emülatör testinde `service.sh` çalıştırılırken kablosuz ADB kapalı tutulur (`ayar-yok-kablosuz-adb`), yoksa adbd yeniden başlar ve test kopar.
- Modemden port açma önerme; dış erişim şifreli tünelle.
- Repoya (kod, README, NOTLAR, commit mesajı, bu dal) kişisel/güvenlik bilgisi ve konuşma linki yazma.
- Bulut oturumu telefona erişemez. Telefon gerektiren adımları "Evde bilgisayardan yapılacaklar" listesine yaz.
- DURUM.md sadece `durum` dalında; main'e koyma.

## Yayın yöntemi

- Bulut oturumundan tag push 403 verebilir. CI, main'e gelen yeni Cargo.toml sürümünü testler geçince kendisi yayınlar (`NOTLAR.md` = sürüm notu).

## Evde bilgisayardan yapılacaklar (her yeni sürümden sonra)

- [ ] Yeni sürümü telefona kur (yukarıdaki komutlar), yeniden başlat.
- [ ] v0.2.0 Tailscale: panelde "Uzaktan erişim" kartındaki linkle giriş yap; cebindeki telefona Tailscale kur, mobil veriyle `http://100.x.x.x:8080` aç. Kart "Bağlı" demeli.
- [ ] v0.3.0 Güncelle: v0.3.0'ı bilgisayarla kur. Sonraki sürüm çıkınca panelde "Güncelle"ye bas, sonra "Telefonu yeniden başlat". Panel yeni sürümü göstermeli. (Gerçek Magisk kurulumu ilk kez burada denenecek.)
- [ ] v0.4.0 İndir: İndir sekmesinde bir doğrudan link (ör. küçük bir https dosyası) ve bir magnet (ör. yasal bir Linux ISO) dene. Bitince Dosyalar > İndirilenler'de görünmeli.
- [ ] v0.5.0 Video: Dosyalar'da bir .mp4 videonun yanındaki "▶ Oynat"a bas, ileri sar. Cebindeki telefonun tarayıcısında da dene (Tailscale ile).
- [ ] Sorun çıkarsa: panel > Hata raporu > Kopyala, yeni sohbete yapıştır.

## Sürümler

- v0.2.0 — 2026-11-29 — Tailscale (userspace kipi, Rust programı tailscaled'i kendisi başlatıp denetler; service.sh değişmedi). Yetim servis düzeltmesi (PR_SET_PDEATHSIG).
  - Doğrulandı (CI): PC'de ve Android x86_64 emülatörde tailscaled başlıyor, giriş linki geliyor, kill -9 sonrası tek kopya. Zip ~19 MB.
  - Doğrulanmadı (telefon): giriş, dışarıdan erişim, arm64'te tailscaled.

- v0.3.0 — 2026-11-29 — Panelden güncelleme (src/guncelleme.rs, ureq+rustls+webpki-roots; CI'da ring için CC_* ayarlı). Açılışta + 12 saatte bir kontrol.
  - Doğrulandı (CI): Android emülatörde gerçek GitHub HTTPS kontrolü; sahte GitHub + sahte magisk ile indir/doğrula/kur/yeniden başlat komutu; bozuk dosya reddi (PC).
  - Doğrulanmadı: gerçek Magisk kurulumu ve yeniden başlatma.
  - Test notu: test betiklerinde pipefail kaldırıldı ("curl | grep -q" SIGPIPE yanlış hatası).

- v0.4.0 — 2026-11-29 — İndir sekmesi (src/indirme.rs; aria2c abcfy2/aria2-static-build musl statik, sha256 CI'da doğrulanıyor; RPC 127.0.0.1:6801 rastgele gizli anahtarla; Android sertifikaları /system/etc/security/cacerts'tan birleştirilip --ca-certificate; DNS --async-dns-server 1.1.1.1,8.8.8.8; oturum dosyasıyla yeniden başlatınca devam).
  - Doğrulandı (CI emülatör + PC): http ve gerçek https indirme, 2 eşzamanlı sınırı, duraklat/devam/iptal + yarım dosya silme, magnet/.torrent ekleme, bozuk torrent reddi, yeniden başlatınca devam (PC).
  - Doğrulanmadı: gerçek torrent/magnet'in sonuna kadar inmesi, %5 boş alan koruması, telefonda.
- v0.5.0 — 2026-11-29 — Video oynatma: api/indir'e Range (206/416), ?gor=1 ile inline + içerik türü; .html vb. her zaman octet-stream. Panelde oynatıcı katmanı, "Aç" (resim/pdf/metin).
  - Doğrulandı: PC ve emülatörde Range testleri; PC'de Chromium ile video açma + sarma (webm).
  - Doğrulanmadı: telefonda, gerçek videolarla, Tailscale üzerinden.
- Modül zip'i v0.5.0'da ~25 MB (tailscale ~50 MB + aria2 ~14 MB açılmış hâli).

## Beyin modülü (2026-12-04, plan aşaması)

- Sürüm: main v0.9.8 (CI geçti, yayında) ve telefonda v0.9.8 kurulu (2026-12-04, magisk --install-module ile; syncthing/rclone/7zz izin düzeltmesi telefonda doğrulandı). Beyin modülü için kod yazılmadı; seçimler onaylandı (Syncthing + Tailscale Funnel + rmcp + Bearer), "başla" bekleniyor.
- Görev: redmi-sunucu'ya "Beyin" modülü: PC ile telefon arasında beyin klasörünün iki yönlü senkronu + telefonda MCP sunucusu (claude.ai custom connector). Ayrı sunucu yok, ayarlardan aç/kapa.
- Dokümandan doğrulanan: claude.ai connector Pro'da var; HTTPS + 443 + internetten erişim şart; Bearer anahtar başlığı Pro'da var; OAuth (DCR/CIMD) opsiyonel; Anthropic dışa çıkışı yalnız IPv4.
- Ölçülen: evde global IPv6 yok (yalnız yerel fd00::) → IPv6 doğrudan erişim elendi. Telefonda Tailscale kurulu ve bağlı; Funnel için tailnet'te HTTPS + funnel izni henüz kapalı. Syncthing PC ve telefonda çalışıyor.
- Önerilen (karar kullanıcıda): senkron = Syncthing, dış erişim = Tailscale Funnel, MCP = rmcp 3.x, giriş = Bearer anahtar.
- Bozulma riskleri: kopru.rs bekleyen klasörü receiveonly kabul ediyor ve cihaz silinince klasör siliyor → beyin klasörü istisna olmalı; köprünün 24 saat silme mantığı beyin klasörüne dokunmamalı; ayar.toml geriye uyumlu olmalı; tailscale up sonrası Funnel korunmalı.
- Doğrulanmadı: Claude Code bulut oturumunun connector'u görmesi (doküman evet diyor, Nisan 2026 hata kaydı hayır).
- Planın tamamı PC'de, repo dışında duruyor (BEYIN-PLAN.md, git'e girmez).

## Devam noktası

Beyin modülü planı hazır; kullanıcının 4 seçimi (senkron, dış erişim, MCP, giriş) ve "başla" onayı bekleniyor. Onay gelince: rmcp + axum 0.8 uyum denemesi → MCP araçları (ara/oku/yaz/düzenle/listele/sil→.cop/senkron_durumu) → kopru.rs'de beyin klasörü istisnası → Syncthing beyin klasörü (sendreceive, sürüm geçmişi) → PC ajanı (ayrı klasörde, C: değil) → panel kartı → CI testleri → telefona kurulum → kullanıcıdan Tailscale HTTPS/Funnel açma ve claude.ai connector ekleme. Bekleyen eski işler: v0.9.7'yi telefona kurmak, madde 9-11, albüm isteği, 200 GB arşiv kuralı (sıra kullanıcıda).
