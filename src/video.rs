//! Video sitelerinden indirme (YouTube, Instagram, X, ... ve .m3u8 akışları).
//! Modülle gelen yt-dlp, yine modülle gelen musl Python ile çalıştırılır; YouTube'un
//! JavaScript doğrulaması quickjs ile, görüntü+ses birleştirme ffmpeg ile yapılır.
//! Önce seçenekler (kalite, sadece ses) listelenir, sonra seçilen biçim indirilir.
//! Aynı anda tek video indirilir (işlemci yükü), diğerleri sırada bekler.
//!
//! Android'de /etc/resolv.conf olmadığı için modüldeki musl yükleyicisi DNS ayarını
//! /dev/resolv.conf'tan okuyacak şekilde paketlenir (scripts/video_indir.sh); dosyayı
//! bu program yazar.

use crate::ayar::IndirmeAyar;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, Notify, Semaphore};

const RESOLV: &str = "/dev/resolv.conf";
const BILGI_SURESI: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, Default)]
pub struct VideoDurum {
    pub hazir: bool,
    pub aciklama: String,
    pub ytdlp_surum: Option<String>,
    pub guncelleniyor: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Secenek {
    pub id: String,
    pub ad: String,
    pub ayrinti: String,
    pub boyut: Option<u64>,
    /// video | ses
    pub tur: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoIs {
    pub id: String,
    pub ad: String,
    pub kucuk_resim: Option<String>,
    pub site: String,
    pub secenek: String,
    /// sirada | aktif | isleniyor | bitti | hata | iptal
    pub durum: String,
    pub asama: String,
    pub inen: u64,
    pub toplam: u64,
    pub hiz: u64,
    pub kalan_sn: Option<u64>,
    /// Dosya klasörüne göre yol (panelde oynatmak için).
    pub dosya: Option<String>,
    pub hata: Option<String>,
    #[serde(skip)]
    video_kimligi: String,
}

struct Onbellek {
    anahtar: String,
    link: String,
    video_kimligi: String,
    baslik: String,
    kucuk_resim: Option<String>,
    site: String,
    json_yolu: PathBuf,
    secenekler: Vec<Secenek>,
    altyazi_dili: Option<String>,
}

type Durdurucu = (String, Arc<Notify>);

#[derive(Clone)]
pub struct Video {
    pub durum: Arc<Mutex<VideoDurum>>,
    isler: Arc<Mutex<Vec<VideoIs>>>,
    durdurucular: Arc<Mutex<Vec<Durdurucu>>>,
    onbellek: Arc<Mutex<VecDeque<Onbellek>>>,
    sira: Arc<Semaphore>,
    bilgi_sira: Arc<Semaphore>,
    prog: PathBuf,
    veri: PathBuf,
    klasor: PathBuf,
    kok: PathBuf,
    sertifika: PathBuf,
    dns: Vec<String>,
    aktif: bool,
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Video {
    pub fn yeni(a: &IndirmeAyar, dosya_klasoru: &Path) -> Self {
        let prog = a
            .program_klasoru
            .clone()
            .or_else(|| std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("video");
        let veri = a.durum_klasoru.parent().map(|p| p.join("video")).unwrap_or_else(|| PathBuf::from("video"));
        Video {
            durum: Arc::new(Mutex::new(VideoDurum { aciklama: "Hazırlanıyor...".into(), ..Default::default() })),
            isler: Default::default(),
            durdurucular: Default::default(),
            onbellek: Default::default(),
            sira: Arc::new(Semaphore::new(1)),
            bilgi_sira: Arc::new(Semaphore::new(2)),
            prog,
            veri,
            klasor: a.klasor.clone(),
            kok: dosya_klasoru.to_path_buf(),
            sertifika: a.durum_klasoru.join("sertifikalar.pem"),
            dns: a.dns_sunuculari.clone(),
            aktif: a.aktif,
        }
    }

    pub fn hazir(&self) -> bool {
        kilit(&self.durum).hazir
    }

    pub fn ffmpeg(&self) -> PathBuf {
        self.prog.join("ffmpeg")
    }

    /// Modülle gelen aria2c (video klasörünün bir üstünde).
    fn aria2(&self) -> Option<PathBuf> {
        self.prog.parent().map(|p| p.join("aria2c")).filter(|p| p.is_file())
    }

    /// yt-dlp'nin http(s) indirmelerini aria2 ile 16 bağlantıdan yapar (yt-dlp varsayılanı -x16 -s16 -k1M).
    fn aria2_argumanlari(&self, k: &mut Command, aria2: &Path) {
        let mut ek = vec![
            "--auto-save-interval=1".to_string(),
            "--console-log-level=error".to_string(),
            "--show-console-readout=false".to_string(),
            format!("--ca-certificate='{}'", self.sertifika.display()),
        ];
        if !self.dns.is_empty() {
            ek.push(format!("--async-dns-server={}", self.dns.join(",")));
        }
        k.arg("--downloader")
            .arg(format!("http:{}", aria2.display()))
            .arg("--downloader-args")
            .arg(format!("aria2c:{}", ek.join(" ")));
    }

    pub fn liste(&self) -> Vec<VideoIs> {
        kilit(&self.isler).clone()
    }

    fn ytdlp(&self) -> PathBuf {
        let guncel = self.veri.join("yt-dlp");
        if guncel.is_file() {
            guncel
        } else {
            self.prog.join("yt-dlp")
        }
    }

    fn eksik_dosya(&self) -> Option<PathBuf> {
        ["ld-musl", "python/bin/python", "yt-dlp", "qjs", "ffmpeg"]
            .iter()
            .map(|d| self.prog.join(d))
            .find(|p| !p.is_file())
    }

    /// yt-dlp'yi çalıştıracak komut (ortak ayarlarla).
    fn komut(&self, ytdlp: &Path) -> Command {
        let p = &self.prog;
        let mut k = Command::new(p.join("ld-musl"));
        k.arg("--library-path")
            .arg(p.join("python/lib"))
            .arg(p.join("python/bin/python"))
            .arg("-X")
            .arg("utf8")
            .arg(ytdlp)
            .arg("--color")
            .arg("never")
            .arg("--js-runtimes")
            .arg(format!("quickjs:{}", p.join("qjs").display()))
            .arg("--ffmpeg-location")
            .arg(p.join("ffmpeg"))
            .arg("--cache-dir")
            .arg(self.veri.join("onbellek"))
            .env("HOME", &self.veri)
            .env("TMPDIR", self.veri.join("tmp"))
            .env("PYTHONHOME", p.join("python"))
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .env("LANG", "C.UTF-8")
            .env("SSL_CERT_FILE", &self.sertifika)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        k.process_group(0);
        k
    }

    fn dns_yaz(&self) {
        let metin: String = self.dns.iter().map(|d| format!("nameserver {d}\n")).collect();
        if metin.is_empty() || std::fs::read_to_string(RESOLV).ok().as_deref() == Some(metin.as_str()) {
            return;
        }
        if let Err(e) = std::fs::write(RESOLV, &metin) {
            uyari!("Video: {RESOLV} yazılamadı: {e}");
        }
    }

    async fn surum(&self, ytdlp: &Path) -> Option<String> {
        let mut k = self.komut(ytdlp);
        k.arg("--version").stdout(Stdio::piped()).stderr(Stdio::null());
        let c = tokio::time::timeout(Duration::from_secs(60), k.output()).await.ok()?.ok()?;
        let s = String::from_utf8_lossy(&c.stdout).trim().to_string();
        (c.status.success() && !s.is_empty()).then_some(s)
    }

    /// Açılışta: dosyaları kontrol et, güncellenebilir yt-dlp kopyasını hazırla, sürümü oku.
    pub async fn hazirla(&self) {
        let ayarla = |hazir: bool, m: String, s: Option<String>| {
            let mut d = kilit(&self.durum);
            d.hazir = hazir;
            d.aciklama = m;
            d.ytdlp_surum = s;
        };
        if !self.aktif {
            ayarla(false, "İndirme ayarlarda kapalı.".into(), None);
            return;
        }
        if let Some(e) = self.eksik_dosya() {
            ayarla(false, format!("Video indirme araçları eksik ({})", e.display()), None);
            uyari!("Video indirme kapalı: {} yok.", e.display());
            return;
        }
        #[cfg(unix)]
        for d in ["ld-musl", "python/bin/python", "qjs", "ffmpeg"] {
            use std::os::unix::fs::PermissionsExt;
            let p = self.prog.join(d);
            if std::fs::metadata(&p).map(|m| m.permissions().mode() & 0o111 == 0).unwrap_or(false) {
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755));
            }
        }
        for k in [self.veri.clone(), self.veri.join("tmp"), self.veri.join("bilgi"), self.klasor.clone()] {
            let _ = std::fs::create_dir_all(k);
        }
        self.dns_yaz();
        // HTTPS için sertifika dosyasını indirme bölümü hazırlar; açılışta biraz bekle.
        for _ in 0..30 {
            if self.sertifika.is_file() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let modul = self.prog.join("yt-dlp");
        let kopya = self.veri.join("yt-dlp");
        let modul_s = self.surum(&modul).await;
        let kopya_s = if kopya.is_file() { self.surum(&kopya).await } else { None };
        // Modüldeki daha yeniyse (ya da kopya bozuksa) kopyayı yenile.
        if kopya_s.is_none() || modul_s.as_deref().unwrap_or("") > kopya_s.as_deref().unwrap_or("") {
            if let Err(e) = std::fs::copy(&modul, &kopya) {
                uyari!("Video: yt-dlp kopyalanamadı: {e}");
            }
        }
        let s = self.surum(&self.ytdlp()).await;
        match s {
            Some(s) => {
                bilgi!("Video indirme hazır (yt-dlp {s}).");
                ayarla(true, "Hazır.".into(), Some(s));
            }
            None => {
                hata!("Video: yt-dlp çalışmadı.");
                ayarla(false, "yt-dlp çalışmadı (hata raporuna bak).".into(), None);
            }
        }
    }

    /// yt-dlp'yi GitHub'daki son sürüme günceller.
    pub async fn guncelle(&self) -> Result<String, String> {
        {
            let mut d = kilit(&self.durum);
            if d.guncelleniyor {
                return Err("güncelleme zaten sürüyor".into());
            }
            d.guncelleniyor = true;
        }
        self.dns_yaz();
        let kopya = self.veri.join("yt-dlp");
        if !kopya.is_file() {
            let _ = std::fs::copy(self.prog.join("yt-dlp"), &kopya);
        }
        let mut k = self.komut(&kopya);
        k.arg("-U").stdout(Stdio::piped()).stderr(Stdio::piped());
        let sonuc = tokio::time::timeout(Duration::from_secs(180), k.output()).await;
        let s = self.surum(&kopya).await;
        let mut d = kilit(&self.durum);
        d.guncelleniyor = false;
        let cikti = match sonuc {
            Ok(Ok(c)) => format!("{}{}", String::from_utf8_lossy(&c.stdout), String::from_utf8_lossy(&c.stderr)),
            Ok(Err(e)) => return Err(format!("çalıştırılamadı: {e}")),
            Err(_) => return Err("zaman aşımı".into()),
        };
        if let Some(s) = &s {
            d.ytdlp_surum = Some(s.clone());
        }
        let son = cikti.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        if cikti.contains("ERROR") {
            uyari!("yt-dlp güncellenemedi: {son}");
            return Err(son);
        }
        bilgi!("yt-dlp güncelleme: {son}");
        Ok(s.map(|s| format!("yt-dlp {s}")).unwrap_or(son))
    }

    /// Linkteki videonun bilgilerini ve indirme seçeneklerini getirir.
    pub async fn bilgi(&self, link: &str) -> Result<Value, String> {
        if !self.hazir() {
            return Err(kilit(&self.durum).aciklama.clone());
        }
        let _izin = self.bilgi_sira.acquire().await.map_err(|e| e.to_string())?;
        self.dns_yaz();
        let mut k = self.komut(&self.ytdlp());
        k.args(["-J", "--no-playlist", "--flat-playlist", "--no-warnings", "--"])
            .arg(link)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let c = tokio::time::timeout(BILGI_SURESI, k.output())
            .await
            .map_err(|_| "zaman aşımı: site yanıt vermedi".to_string())?
            .map_err(|e| format!("yt-dlp çalıştırılamadı: {e}"))?;
        if !c.status.success() {
            let hata = String::from_utf8_lossy(&c.stderr).to_string();
            return Err(hata_turkce(&hata));
        }
        let v: Value = serde_json::from_slice(&c.stdout).map_err(|e| format!("yanıt okunamadı: {e}"))?;
        if v.get("_type").and_then(|t| t.as_str()) == Some("playlist") {
            return Err("Bu bir oynatma listesi. Tek bir videonun linkini yapıştır.".into());
        }
        let secenekler = secenekleri_cikar(&v);
        if secenekler.is_empty() {
            return Err("Bu linkte indirilebilir video ya da ses bulunamadı.".into());
        }
        let anahtar = anahtar_uret(link);
        let json_yolu = self.veri.join("bilgi").join(format!("{anahtar}.json"));
        let _ = std::fs::create_dir_all(self.veri.join("bilgi"));
        std::fs::write(&json_yolu, &c.stdout).map_err(|e| format!("bilgi kaydedilemedi: {e}"))?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let baslik = s("title").unwrap_or_else(|| "video".into());
        let kucuk_resim = s("thumbnail").filter(|t| t.starts_with("https://"));
        let site = s("extractor_key").or_else(|| s("extractor")).unwrap_or_default();
        let altyazi_dili = altyazi_dili(&v);
        let altyazi_var = altyazi_dili.is_some()
            || ["subtitles", "automatic_captions"].iter().any(|k| v.get(*k).and_then(|x| x.as_object()).map(|o| !o.is_empty()).unwrap_or(false));
        let yanit = json!({
            "anahtar": anahtar,
            "baslik": baslik,
            "kanal": s("uploader").or_else(|| s("channel")),
            "sure": v.get("duration").and_then(|d| d.as_f64()).map(|d| d.round() as u64),
            "kucuk_resim": kucuk_resim,
            "site": site,
            "altyazi_var": altyazi_var,
            "secenekler": secenekler,
        });
        let mut o = kilit(&self.onbellek);
        o.retain(|x| x.anahtar != anahtar);
        o.push_back(Onbellek {
            anahtar,
            link: link.to_string(),
            video_kimligi: s("id").unwrap_or_default(),
            baslik,
            kucuk_resim,
            site,
            json_yolu,
            secenekler,
            altyazi_dili,
        });
        while o.len() > 30 {
            if let Some(eski) = o.pop_front() {
                let _ = std::fs::remove_file(eski.json_yolu);
            }
        }
        Ok(yanit)
    }

    /// Seçilen biçimi sıraya ekler.
    pub fn indir(&self, anahtar: &str, secenek: &str, altyazi: bool) -> Result<String, String> {
        if !self.hazir() {
            return Err(kilit(&self.durum).aciklama.clone());
        }
        let (link, video_kimligi, baslik, kucuk_resim, site, json_yolu, sec, altyazi_dili) = {
            let o = kilit(&self.onbellek);
            let b = o
                .iter()
                .find(|x| x.anahtar == anahtar)
                .ok_or("Seçeneklerin süresi doldu; linki yeniden yapıştır.")?;
            let sec = b.secenekler.iter().find(|x| x.id == secenek).ok_or("geçersiz seçenek")?.clone();
            // YouTube her istekte aynı çeviri listesini vermiyor; bulunamazsa yaygın kodları dene.
            let a = altyazi.then(|| b.altyazi_dili.clone().unwrap_or_else(|| "tr,tr-orig,tr-en".into()));
            (b.link.clone(), b.video_kimligi.clone(), b.baslik.clone(), b.kucuk_resim.clone(), b.site.clone(), b.json_yolu.clone(), sec, a)
        };
        let id = format!("v{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let is = VideoIs {
            id: id.clone(),
            ad: baslik,
            kucuk_resim,
            site,
            secenek: format!("{} {}", sec.ad, sec.ayrinti).trim().to_string(),
            durum: "sirada".into(),
            asama: "Sırada".into(),
            inen: 0,
            toplam: sec.boyut.unwrap_or(0),
            hiz: 0,
            kalan_sn: None,
            dosya: None,
            hata: None,
            video_kimligi,
        };
        kilit(&self.isler).push(is);
        let durdur = Arc::new(Notify::new());
        kilit(&self.durdurucular).push((id.clone(), durdur.clone()));
        let ben = self.clone();
        let id2 = id.clone();
        tokio::spawn(async move {
            ben.calistir(&id2, &link, &json_yolu, &sec, altyazi_dili, durdur).await;
            kilit(&ben.durdurucular).retain(|(x, _)| x != &id2);
        });
        bilgi!("Video sıraya eklendi: {}", kilit(&self.isler).iter().find(|x| x.id == id).map(|x| x.ad.clone()).unwrap_or_default());
        Ok(id)
    }

    fn is_guncelle(&self, id: &str, f: impl FnOnce(&mut VideoIs)) {
        if let Some(x) = kilit(&self.isler).iter_mut().find(|x| x.id == id) {
            f(x);
        }
    }

    fn is_durumu(&self, id: &str) -> Option<String> {
        kilit(&self.isler).iter().find(|x| x.id == id).map(|x| x.durum.clone())
    }

    async fn calistir(&self, id: &str, link: &str, json_yolu: &Path, sec: &Secenek, altyazi: Option<String>, durdur: Arc<Notify>) {
        let izin = tokio::select! {
            i = self.sira.acquire() => i,
            _ = durdur.notified() => return,
        };
        let Ok(_izin) = izin else { return };
        if self.is_durumu(id).as_deref() != Some("sirada") {
            return;
        }
        self.dns_yaz();
        self.is_guncelle(id, |x| {
            x.durum = "aktif".into();
            x.asama = "Başlıyor...".into();
        });
        // Kalite dosya adında olsun; yoksa aynı videonun başka kalitesi "zaten indirilmiş" sayılır.
        let etiket: String = if sec.tur == "ses" { "ses".to_string() } else { sec.ad.chars().filter(|c| c.is_ascii_alphanumeric()).collect() };
        let sablon = self.klasor.join(format!("%(title).110B [%(id)s] {etiket}.%(ext)s"));
        let altyazi_istendi = altyazi.filter(|_| sec.tur == "video");
        // Önce aria2 ile çoklu bağlantı (YouTube tek bağlantıyı kısıyor); olmazsa tek bağlantı.
        let aria2 = self.aria2();
        let mut hizli = aria2.is_some();
        let (durum, dosya, son_hata) = loop {
            let mut k = self.komut(&self.ytdlp());
            k.args(["--newline", "--progress", "--no-simulate", "--no-mtime", "--windows-filenames", "--no-playlist"])
                .arg("--progress-template")
                .arg("download:RSI %(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s")
                .arg("--print")
                .arg("after_move:RSD %(filepath)s")
                .arg("-o")
                .arg(&sablon);
            let parca = secenek_argumanlari(&sec.id, &mut k);
            if let Some(dil) = altyazi_istendi.clone() {
                // Altyazı alınamazsa (YouTube sık 429 veriyor) video yine insin.
                k.arg("--ignore-errors");
                k.args(["--write-subs", "--write-auto-subs", "--sub-format", "vtt/best", "--convert-subs", "vtt", "--sub-langs"]).arg(dil);
            }
            // Altyazıda kayıtlı bilgi yerine yeniden sor (çeviri listesi isteğe göre değişebiliyor).
            if json_yolu.is_file() && altyazi_istendi.is_none() {
                k.arg("--load-info-json").arg(json_yolu);
            } else {
                k.arg("--").arg(link);
            }
            if hizli {
                if let Some(a) = &aria2 {
                    self.aria2_argumanlari(&mut k, a);
                }
            }
            k.stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut cocuk = match k.spawn() {
                Ok(c) => c,
                Err(e) => {
                    self.is_guncelle(id, |x| {
                        x.durum = "hata".into();
                        x.hata = Some(format!("yt-dlp başlatılamadı: {e}"));
                    });
                    return;
                }
            };
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            if let Some(o) = cocuk.stdout.take() {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let mut s = BufReader::new(o).lines();
                    while let Ok(Some(l)) = s.next_line().await {
                        let _ = tx.send(l);
                    }
                });
            }
            if let Some(e) = cocuk.stderr.take() {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let mut s = BufReader::new(e).lines();
                    while let Ok(Some(l)) = s.next_line().await {
                        let _ = tx.send(l);
                    }
                });
            }
            drop(tx);
            let mut biten = 0u32;
            let mut son_hata: Option<String> = None;
            let mut dosya: Option<PathBuf> = None;
            let mut iptal = false;
            // aria2 ile inerken yt-dlp ara ilerleme vermiyor; aria2'nin denetim dosyasından okunur.
            let mut hedef: Option<PathBuf> = None;
            let mut onceki: Option<(std::time::Instant, u64)> = None;
            let mut hiz_ort = 0f64;
            let mut tik = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = tik.tick(), if hizli => {
                        // --print yt-dlp'yi sessizleştirdiği için hedef adı gelmiyor; klasörde aranır
                        // (aynı anda tek video iner).
                        if !hedef.as_ref().map(|h| h.is_file()).unwrap_or(false) {
                            let bulunan = self.aria2_dosyasi(id);
                            if bulunan != hedef {
                                onceki = None;
                                hiz_ort = 0.0;
                            }
                            hedef = bulunan;
                        }
                        let Some(h) = hedef.as_ref() else { continue };
                        let Some((inen, toplam)) = std::fs::read(h).ok().and_then(|b| aria2_ilerleme(&b)) else { continue };
                        let simdi = std::time::Instant::now();
                        if let Some((t, i)) = onceki {
                            let sn = simdi.duration_since(t).as_secs_f64();
                            if sn > 0.2 && inen >= i {
                                let anlik = (inen - i) as f64 / sn;
                                hiz_ort = if hiz_ort == 0.0 { anlik } else { hiz_ort * 0.6 + anlik * 0.4 };
                            }
                        }
                        onceki = Some((simdi, inen));
                        let asama = if parca > 1 {
                            format!("{} indiriliyor ({}/{parca})", if biten == 0 { "Görüntü" } else { "Ses" }, (biten + 1).min(parca))
                        } else {
                            "İndiriliyor".to_string()
                        };
                        let hiz = hiz_ort as u64;
                        self.is_guncelle(id, |x| {
                            x.asama = asama;
                            x.durum = "aktif".into();
                            x.inen = inen;
                            x.toplam = toplam;
                            x.hiz = hiz;
                            x.kalan_sn = (hiz > 0).then(|| toplam.saturating_sub(inen) / hiz);
                        });
                    }
                    satir = rx.recv() => {
                        let Some(l) = satir else { break };
                        if let Some(p) = l.strip_prefix("RSI ") {
                            let a: Vec<&str> = p.split('|').collect();
                            let sayi = |i: usize| a.get(i).and_then(|s| s.parse::<f64>().ok()).map(|f| f.max(0.0) as u64);
                            let bitti = a.first() == Some(&"finished");
                            if bitti {
                                biten += 1;
                            }
                            let asama = if bitti && biten >= parca {
                                if sec.tur == "ses" { "Dönüştürülüyor..." } else { "Birleştiriliyor..." }.to_string()
                            } else if parca > 1 {
                                format!("{} indiriliyor ({}/{parca})", if biten == 0 { "Görüntü" } else { "Ses" }, (biten + 1).min(parca))
                            } else {
                                "İndiriliyor".to_string()
                            };
                            let (inen, toplam, tahmin, hiz, kalan) = (sayi(1), sayi(2), sayi(3), sayi(4), sayi(5));
                            self.is_guncelle(id, |x| {
                                x.asama = asama;
                                x.durum = if bitti && biten >= parca { "isleniyor" } else { "aktif" }.into();
                                if bitti && biten >= parca { x.hiz = 0; x.kalan_sn = None; }
                                if let Some(i) = inen { x.inen = i; }
                                if let Some(t) = toplam.or(tahmin) { x.toplam = t; }
                                if !bitti { x.hiz = hiz.unwrap_or(0); x.kalan_sn = kalan; }
                            });
                        } else if let Some(d) = l.strip_prefix("RSD ") {
                            dosya = Some(PathBuf::from(d.trim()));
                        } else if l.starts_with("ERROR:") {
                            son_hata = Some(hata_turkce(&l));
                        }
                    }
                    _ = durdur.notified() => {
                        iptal = true;
                        break;
                    }
                }
            }
            if iptal {
                #[cfg(unix)]
                if let Some(pid) = cocuk.id() {
                    // ffmpeg de dahil bütün süreç grubunu durdur.
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGKILL);
                    }
                }
                let _ = cocuk.kill().await;
                let _ = cocuk.wait().await;
                self.yarim_dosyalari_sil(id);
                self.is_guncelle(id, |x| {
                    x.durum = "iptal".into();
                    x.asama = "İptal edildi".into();
                    x.hiz = 0;
                    x.kalan_sn = None;
                });
                bilgi!("Video indirmesi iptal edildi: {id}");
                return;
            }
            let basarili = cocuk.wait().await.map(|s| s.success()).unwrap_or(false);
            let dosya_var = dosya.as_ref().map(|d| d.is_file()).unwrap_or(false);
            if hizli && !basarili && !dosya_var {
                uyari!("Video: çoklu bağlantıyla inmedi ({}); tek bağlantıyla yeniden deneniyor.", son_hata.as_deref().unwrap_or("bilinmeyen hata"));
                self.yarim_dosyalari_sil(id);
                self.is_guncelle(id, |x| {
                    x.asama = "Yeniden deneniyor...".into();
                    x.inen = 0;
                    x.hiz = 0;
                    x.kalan_sn = None;
                });
                hizli = false;
                continue;
            }
            break (basarili || altyazi_istendi.is_some(), dosya, son_hata);
        };
        let goreli = dosya.as_ref().and_then(|d| d.strip_prefix(&self.kok).ok()).map(|p| p.to_string_lossy().to_string());
        let boyut = dosya.as_ref().and_then(|d| std::fs::metadata(d).ok()).map(|m| m.len());
        if durum && dosya.as_ref().map(|d| d.is_file()).unwrap_or(false) {
            let ad = dosya.as_ref().and_then(|d| d.file_name()).map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            bilgi!("Video indirildi: {ad} ({} bayt)", boyut.unwrap_or(0));
            // Altyazı istendiyse gerçekten indi mi, dosyaya bakarak karar ver.
            let not = if altyazi_istendi.is_some() && !dosya.as_deref().map(altyazi_dosyasi_var).unwrap_or(false) {
                let sinir = son_hata.as_deref().map(|h| h.contains("429")).unwrap_or(false);
                uyari!("Altyazı alınamadı: {}", son_hata.as_deref().unwrap_or("istenen dilde altyazı yok"));
                Some(if sinir { "Türkçe altyazı alınamadı (YouTube sınırladı)" } else { "Türkçe altyazı bulunamadı" }.to_string())
            } else {
                None
            };
            self.is_guncelle(id, |x| {
                x.hata = not;
                x.durum = "bitti".into();
                x.asama = "Bitti".into();
                x.dosya = goreli;
                if let Some(b) = boyut {
                    x.inen = b;
                    x.toplam = b;
                }
                x.hiz = 0;
                x.kalan_sn = None;
            });
        } else {
            let h = son_hata.unwrap_or_else(|| "indirme başarısız oldu".into());
            uyari!("Video indirilemedi: {h}");
            self.yarim_dosyalari_sil(id);
            self.is_guncelle(id, |x| {
                x.durum = "hata".into();
                x.asama = "Hata".into();
                x.hata = Some(h);
                x.hiz = 0;
                x.kalan_sn = None;
            });
        }
    }

    /// Bu işin aria2 denetim dosyası ("... [kimlik] ....part.aria2"), en yenisi.
    fn aria2_dosyasi(&self, id: &str) -> Option<PathBuf> {
        let kimlik = kilit(&self.isler).iter().find(|x| x.id == id).map(|x| x.video_kimligi.clone())?;
        if kimlik.is_empty() {
            return None;
        }
        let etiket = format!("[{kimlik}]");
        std::fs::read_dir(&self.klasor)
            .ok()?
            .flatten()
            .filter(|g| {
                let ad = g.file_name().to_string_lossy().to_string();
                ad.contains(&etiket) && ad.ends_with(".aria2")
            })
            .filter_map(|g| Some((g.metadata().ok()?.modified().ok()?, g.path())))
            .max_by_key(|(z, _)| *z)
            .map(|(_, p)| p)
    }

    /// İptal/hata sonrası yarım kalan parçaları (.part, .ytdl, .fNNN.*) siler.
    fn yarim_dosyalari_sil(&self, id: &str) {
        let kimlik = kilit(&self.isler).iter().find(|x| x.id == id).map(|x| x.video_kimligi.clone()).unwrap_or_default();
        if kimlik.is_empty() {
            return;
        }
        let etiket = format!("[{kimlik}]");
        if let Ok(oku) = std::fs::read_dir(&self.klasor) {
            for g in oku.flatten() {
                let ad = g.file_name().to_string_lossy().to_string();
                if ad.contains(&etiket) && yarim_dosya_mi(&ad) && g.path().is_file() {
                    let _ = std::fs::remove_file(g.path());
                }
            }
        }
    }

    /// Sıradaki ya da süren işi iptal eder; bitmiş işi listeden kaldırır.
    pub fn iptal(&self, id: &str) -> Result<(), String> {
        let durum = self.is_durumu(id).ok_or("indirme bulunamadı")?;
        match durum.as_str() {
            "sirada" | "aktif" | "isleniyor" => {
                if durum == "sirada" {
                    self.is_guncelle(id, |x| {
                        x.durum = "iptal".into();
                        x.asama = "İptal edildi".into();
                    });
                }
                if let Some((_, n)) = kilit(&self.durdurucular).iter().find(|(x, _)| x == id) {
                    n.notify_one();
                }
            }
            _ => kilit(&self.isler).retain(|x| x.id != id),
        }
        Ok(())
    }

    pub fn temizle(&self) {
        kilit(&self.isler).retain(|x| matches!(x.durum.as_str(), "sirada" | "aktif" | "isleniyor"));
    }
}

/// "Başlık [id] 1080p.mp4" için yanında "Başlık [id] 1080p.<dil>.vtt" var mı?
fn altyazi_dosyasi_var(video: &Path) -> bool {
    let (Some(klasor), Some(kok)) = (video.parent(), video.file_stem().map(|s| s.to_string_lossy().to_string())) else {
        return false;
    };
    std::fs::read_dir(klasor)
        .map(|o| {
            o.flatten().any(|g| {
                let ad = g.file_name().to_string_lossy().to_string();
                ad.starts_with(&format!("{kok}.")) && ad.ends_with(".vtt")
            })
        })
        .unwrap_or(false)
}

/// aria2 denetim dosyasından (sürüm 1, büyük sonlu) inen ve toplam baytı hesaplar.
/// Biçim: sürüm(2) uzantı(4) hash_boyu(4) hash parça_boyu(4) toplam(8) yüklenen(8)
/// bit_alanı_boyu(4) bit_alanı yarım_parça_sayısı(4) [sıra(4) boy(4) blok_alanı_boyu(4) blok_alanı]...
fn aria2_ilerleme(b: &[u8]) -> Option<(u64, u64)> {
    let mut i = 0usize;
    fn al<'a>(b: &'a [u8], i: &mut usize, n: usize) -> Option<&'a [u8]> {
        let p = b.get(*i..*i + n)?;
        *i += n;
        Some(p)
    }
    let u32b = |p: &[u8]| u32::from_be_bytes([p[0], p[1], p[2], p[3]]) as u64;
    if al(b, &mut i, 2)? != [0u8, 1] {
        return None;
    }
    al(b, &mut i, 4)?;
    let hash = u32b(al(b, &mut i, 4)?) as usize;
    al(b, &mut i, hash)?;
    let parca = u32b(al(b, &mut i, 4)?);
    let t = al(b, &mut i, 8)?;
    let toplam = u64::from_be_bytes(t.try_into().ok()?);
    al(b, &mut i, 8)?;
    let alan_boyu = u32b(al(b, &mut i, 4)?) as usize;
    let alan = al(b, &mut i, alan_boyu)?.to_vec();
    if parca == 0 || toplam == 0 {
        return None;
    }
    let parca_boyu = |s: u64| parca.min(toplam.saturating_sub(s * parca));
    let mut inen = 0u64;
    for (bi, bayt) in alan.iter().enumerate() {
        for bit in 0..8 {
            if bayt & (0x80 >> bit) != 0 {
                inen += parca_boyu((bi * 8 + bit) as u64);
            }
        }
    }
    // Yarım parçalar: 16 KiB'lık bloklar
    if let Some(n) = al(b, &mut i, 4).map(u32b) {
        for _ in 0..n {
            let Some(sira) = al(b, &mut i, 4).map(u32b) else { break };
            if al(b, &mut i, 4).is_none() {
                break;
            }
            let Some(bb) = al(b, &mut i, 4).map(|p| u32b(p) as usize) else { break };
            let Some(bloklar) = al(b, &mut i, bb) else { break };
            let dolu: u64 = bloklar.iter().map(|x| x.count_ones() as u64).sum();
            inen += (dolu * 16 * 1024).min(parca_boyu(sira));
        }
    }
    Some((inen.min(toplam), toplam))
}

fn yarim_dosya_mi(ad: &str) -> bool {
    if ad.ends_with(".part") || ad.ends_with(".aria2") || ad.ends_with(".ytdl") || ad.contains(".part-Frag") || ad.ends_with(".temp") {
        return true;
    }
    // "Başlık [id].f137.mp4" gibi birleştirilmemiş parçalar
    ad.split('.').any(|p| p.len() >= 2 && p.starts_with('f') && p[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && p[1..].chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false))
}

/// En uygun Türkçe altyazı: videonun kendi Türkçe altyazısı, yoksa YouTube'un videonun
/// asıl dilinden otomatik çevirisi ("tr-en" = İngilizceden Türkçe).
pub fn altyazi_dili(v: &Value) -> Option<String> {
    let anahtarlar = |k: &str| -> Vec<String> { v.get(k).and_then(|x| x.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default() };
    let elle = anahtarlar("subtitles");
    if let Some(t) = elle.iter().find(|k| *k == "tr" || k.starts_with("tr-")) {
        return Some(t.clone());
    }
    let oto = anahtarlar("automatic_captions");
    if oto.iter().any(|k| k == "tr-orig") {
        return Some("tr-orig".into());
    }
    let asil = oto
        .iter()
        .find_map(|k| k.strip_suffix("-orig").map(str::to_string))
        .or_else(|| v.get("language").and_then(|l| l.as_str()).map(|l| l.split('-').next().unwrap_or(l).to_string()))
        .or_else(|| elle.first().cloned());
    if let Some(a) = asil {
        let hedef = format!("tr-{a}");
        if oto.contains(&hedef) {
            return Some(hedef);
        }
    }
    if oto.iter().any(|k| k == "tr") {
        return Some("tr".into());
    }
    oto.into_iter().find(|k| k.starts_with("tr-"))
}

fn anahtar_uret(link: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(link.as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Seçenek kimliğine göre yt-dlp argümanlarını ekler; kaç parça (görüntü+ses) indirileceğini döndürür.
fn secenek_argumanlari(id: &str, k: &mut Command) -> u32 {
    if id == "ses_mp3" {
        k.args(["-f", "ba/b", "-x", "--audio-format", "mp3", "--audio-quality", "192K"]);
        return 1;
    }
    if id == "ses_m4a" {
        k.args(["-f", "ba[acodec^=mp4a]/ba/b", "-x", "--audio-format", "m4a"]);
        return 1;
    }
    if let Some(h) = id.strip_prefix('v').and_then(|h| h.parse::<u32>().ok()) {
        let f = format!(
            "bv*[height<={h}][vcodec^=avc1]+ba[acodec^=mp4a]/bv*[height<={h}]+ba[acodec^=mp4a]/bv*[height<={h}]+ba/b[height<={h}]/b"
        );
        k.args(["-f", &f, "--merge-output-format", "mp4"]);
        return 2;
    }
    // en_iyi: tek parça ya da birleşik
    k.args(["-f", "bv*+ba[acodec^=mp4a]/bv*+ba/b", "--merge-output-format", "mp4"]);
    1
}

fn kodek_adi(v: &str) -> &'static str {
    let v = v.to_ascii_lowercase();
    if v.starts_with("avc1") || v.starts_with("h264") {
        "H.264"
    } else if v.starts_with("vp09") || v.starts_with("vp9") {
        "VP9"
    } else if v.starts_with("av01") {
        "AV1"
    } else if v.starts_with("hev") || v.starts_with("hvc") || v.starts_with("h265") {
        "H.265"
    } else {
        ""
    }
}

fn kodek_var(v: Option<&str>) -> bool {
    matches!(v, Some(c) if c != "none")
}

/// yt-dlp'nin -J çıktısından panelde gösterilecek seçenekleri çıkarır.
pub fn secenekleri_cikar(v: &Value) -> Vec<Secenek> {
    let bos = Vec::new();
    let bicimler = v.get("formats").and_then(|f| f.as_array()).unwrap_or(&bos);
    let sure = v.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0);
    let boyut = |f: &Value| -> Option<u64> {
        f.get("filesize")
            .and_then(|x| x.as_f64())
            .or_else(|| f.get("filesize_approx").and_then(|x| x.as_f64()))
            .or_else(|| f.get("tbr").and_then(|t| t.as_f64()).filter(|_| sure > 0.0).map(|t| t * 125.0 * sure))
            .map(|b| b as u64)
    };
    let s = |f: &Value, k: &str| f.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let tbr = |f: &Value| f.get("tbr").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let m3u8 = |f: &Value| s(f, "protocol").map(|p| p.contains("m3u8")).unwrap_or(false);

    // En iyi ses (AAC öncelikli; "m4a" uzantılı IAMF gibi tarayıcının çalamadığı biçimler değil)
    let sesler: Vec<&Value> = bicimler
        .iter()
        .filter(|f| kodek_var(f.get("acodec").and_then(|x| x.as_str())) && !kodek_var(f.get("vcodec").and_then(|x| x.as_str())))
        .collect();
    let en_iyi_ses = sesler
        .iter()
        .filter(|f| s(f, "acodec").map(|c| c.starts_with("mp4a")).unwrap_or(false))
        .max_by(|a, b| tbr(a).total_cmp(&tbr(b)))
        .or_else(|| sesler.iter().max_by(|a, b| tbr(a).total_cmp(&tbr(b))))
        .copied();
    let ses_boyut = en_iyi_ses.and_then(boyut);

    // Görüntülü biçimler (yalnız görüntü ya da birleşik)
    let goruntuler: Vec<&Value> = bicimler
        .iter()
        .filter(|f| kodek_var(f.get("vcodec").and_then(|x| x.as_str())) || (f.get("height").and_then(|h| h.as_u64()).is_some() && f.get("vcodec").is_none()))
        .filter(|f| f.get("height").and_then(|h| h.as_u64()).unwrap_or(0) >= 144)
        .collect();
    let mut yukseklikler: Vec<u64> = goruntuler.iter().filter_map(|f| f.get("height").and_then(|h| h.as_u64())).collect();
    yukseklikler.sort_unstable_by(|a, b| b.cmp(a));
    yukseklikler.dedup();

    let mut sonuc = Vec::new();
    for h in yukseklikler.into_iter().take(7) {
        let ayni: Vec<&&Value> = goruntuler.iter().filter(|f| f.get("height").and_then(|x| x.as_u64()) == Some(h)).collect();
        // Tercih: H.264 (her yerde oynar), yalnız görüntü (indirmede ses ayrıca eklenir), https (m3u8 değil).
        let yalniz = |f: &&&Value| !kodek_var(f.get("acodec").and_then(|x| x.as_str()));
        let secilen = ayni
            .iter()
            .filter(|f| h <= 1080 && s(f, "vcodec").map(|c| c.starts_with("avc1")).unwrap_or(false) && !m3u8(f) && yalniz(f))
            .max_by(|a, b| tbr(a).total_cmp(&tbr(b)))
            .or_else(|| {
                ayni.iter()
                    .filter(|f| h <= 1080 && s(f, "vcodec").map(|c| c.starts_with("avc1")).unwrap_or(false) && !m3u8(f))
                    .max_by(|a, b| tbr(a).total_cmp(&tbr(b)))
            })
            .or_else(|| ayni.iter().filter(|f| !m3u8(f) && yalniz(f)).max_by(|a, b| tbr(a).total_cmp(&tbr(b))))
            .or_else(|| ayni.iter().filter(|f| !m3u8(f)).max_by(|a, b| tbr(a).total_cmp(&tbr(b))))
            .or_else(|| ayni.iter().max_by(|a, b| tbr(a).total_cmp(&tbr(b))));
        let Some(f) = secilen else { continue };
        let fps = f.get("fps").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let birlesik = kodek_var(f.get("acodec").and_then(|x| x.as_str()));
        let toplam = boyut(f).map(|b| b + if birlesik { 0 } else { ses_boyut.unwrap_or(0) });
        let kodek = kodek_adi(&s(f, "vcodec").unwrap_or_default());
        sonuc.push(Secenek {
            id: format!("v{h}"),
            ad: format!("{h}p{}", if fps > 30.0 { format!("{}", fps.round() as u64) } else { String::new() }),
            ayrinti: [kodek, "MP4"].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · "),
            boyut: toplam,
            tur: "video".into(),
        });
    }
    let goruntu_yok = sonuc.is_empty();
    if goruntu_yok && (bicimler.iter().any(|f| !kodek_var(f.get("acodec").and_then(|x| x.as_str())) || kodek_var(f.get("vcodec").and_then(|x| x.as_str()))) || v.get("url").is_some()) {
        sonuc.push(Secenek { id: "en_iyi".into(), ad: "En iyi kalite".into(), ayrinti: String::new(), boyut: None, tur: "video".into() });
    }
    if !sesler.is_empty() || bicimler.iter().any(|f| kodek_var(f.get("acodec").and_then(|x| x.as_str()))) {
        sonuc.push(Secenek { id: "ses_m4a".into(), ad: "Sadece ses".into(), ayrinti: "M4A".into(), boyut: ses_boyut, tur: "ses".into() });
        sonuc.push(Secenek {
            id: "ses_mp3".into(),
            ad: "Sadece ses".into(),
            ayrinti: "MP3".into(),
            boyut: (sure > 0.0).then_some((sure * 192.0 * 125.0) as u64),
            tur: "ses".into(),
        });
    }
    sonuc
}

pub fn hata_turkce(ham: &str) -> String {
    let satir = ham
        .lines()
        .rev()
        .find(|l| l.starts_with("ERROR:"))
        .or_else(|| ham.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("bilinmeyen hata")
        .trim();
    let k = satir.to_lowercase();
    let t = if k.contains("unsupported url") {
        "Bu link desteklenmiyor (video sitesi değil)."
    } else if k.contains("not a bot") || k.contains("sign in to confirm") {
        "YouTube bot doğrulaması istedi. Biraz sonra tekrar dene."
    } else if k.contains("private video") || k.contains("video unavailable") || k.contains("has been removed") {
        "Video erişilemez (özel ya da kaldırılmış)."
    } else if k.contains("age") && k.contains("restrict") || k.contains("confirm your age") {
        "Yaş sınırlı video; giriş yapmadan indirilemiyor."
    } else if k.contains("login") || k.contains("log in") || k.contains("cookies") {
        "Bu içerik giriş istiyor; şimdilik indirilemiyor."
    } else if k.contains("http error 403") {
        "Site erişimi reddetti (403). Link süresi dolmuş olabilir."
    } else if k.contains("http error 404") {
        "Bulunamadı (404). Link süresi dolmuş olabilir."
    } else if k.contains("name or service not known") || k.contains("errno -3") || k.contains("try again") {
        "İnternete ulaşılamadı (DNS)."
    } else if k.contains("live event") || k.contains("is live") {
        "Canlı yayınlar indirilemez."
    } else {
        ""
    };
    let ham_kisa: String = satir.trim_start_matches("ERROR:").trim().chars().take(300).collect();
    if t.is_empty() {
        ham_kisa
    } else {
        t.to_string()
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn aria2_denetim_dosyasi() {
        // 1 MiB parçalı 2,5 MiB dosya: 0. ve 2. parça tamam (2. parça son, 0,5 MiB),
        // 1. parça yarım: 4 blok (64 KiB) dolu.
        let mut b = vec![0u8, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        b.extend(1_048_576u32.to_be_bytes());
        b.extend(2_621_440u64.to_be_bytes());
        b.extend(0u64.to_be_bytes());
        b.extend(1u32.to_be_bytes());
        b.push(0b1010_0000);
        b.extend(1u32.to_be_bytes());
        b.extend(1u32.to_be_bytes());
        b.extend(1_048_576u32.to_be_bytes());
        b.extend(8u32.to_be_bytes());
        b.extend([0b1111_0000, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(aria2_ilerleme(&b), Some((1_048_576 + 524_288 + 65_536, 2_621_440)));
        // Yarım parça bölümü yoksa yalnız tam parçalar sayılır.
        let kisa = &b[..b.len() - 24];
        assert_eq!(aria2_ilerleme(kisa), Some((1_048_576 + 524_288, 2_621_440)));
        assert_eq!(aria2_ilerleme(&[0, 2, 0]), None);
        assert_eq!(aria2_ilerleme(&[]), None);
    }

    #[test]
    fn yarim_dosyalar() {
        assert!(yarim_dosya_mi("Başlık [abc] 1080p.mp4.part.aria2"));
        assert!(yarim_dosya_mi("Başlık [abc].f137.mp4"));
        assert!(yarim_dosya_mi("Başlık [abc].f140.m4a.part"));
        assert!(yarim_dosya_mi("Başlık [abc].mp4.ytdl"));
        assert!(!yarim_dosya_mi("Başlık [abc].mp4"));
        assert!(!yarim_dosya_mi("Başlık [abc].tr.vtt"));
        assert!(!yarim_dosya_mi("for.fun [abc].mp4"));
    }

    #[test]
    fn secenekler_youtube_gibi() {
        let v = json!({"duration": 100.0, "formats": [
            {"format_id":"140","ext":"m4a","acodec":"mp4a.40.2","vcodec":"none","tbr":128.0,"filesize":1_600_000,"protocol":"https"},
            {"format_id":"773","ext":"m4a","acodec":"iamf.001.001.Opus","vcodec":"none","tbr":337.0,"filesize":4_000_000,"protocol":"https"},
            {"format_id":"251","ext":"webm","acodec":"opus","vcodec":"none","tbr":140.0,"filesize":1_700_000,"protocol":"https"},
            {"format_id":"137","ext":"mp4","acodec":"none","vcodec":"avc1.640028","height":1080,"fps":30.0,"tbr":4000.0,"filesize":50_000_000,"protocol":"https"},
            {"format_id":"299","ext":"mp4","acodec":"none","vcodec":"avc1.64002a","height":1080,"fps":60.0,"tbr":6000.0,"filesize":75_000_000,"protocol":"https"},
            {"format_id":"303","ext":"webm","acodec":"none","vcodec":"vp9","height":1080,"fps":60.0,"tbr":5000.0,"filesize":60_000_000,"protocol":"https"},
            {"format_id":"313","ext":"webm","acodec":"none","vcodec":"vp9","height":2160,"fps":30.0,"tbr":20000.0,"filesize":250_000_000,"protocol":"https"},
            {"format_id":"18","ext":"mp4","acodec":"mp4a.40.2","vcodec":"avc1.42001E","height":360,"fps":30.0,"tbr":500.0,"protocol":"https"},
            {"format_id":"sb0","ext":"mhtml","acodec":"none","vcodec":"none","protocol":"mhtml"}
        ]});
        let s = secenekleri_cikar(&v);
        let idler: Vec<&str> = s.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(idler, ["v2160", "v1080", "v360", "ses_m4a", "ses_mp3"]);
        let f1080 = &s[1];
        assert_eq!(f1080.ad, "1080p60");
        assert_eq!(f1080.ayrinti, "H.264 · MP4");
        assert_eq!(f1080.boyut, Some(75_000_000 + 1_600_000));
        assert_eq!(s[0].ayrinti, "VP9 · MP4");
        // birleşik biçime ses eklenmez
        assert_eq!(s[2].boyut, Some((500.0 * 125.0 * 100.0) as u64));
        assert_eq!(s[3].boyut, Some(1_600_000));
    }

    #[test]
    fn secenekler_dogrudan_dosya() {
        let v = json!({"url": "http://10.0.2.2/a.mp4", "ext": "mp4", "formats": [
            {"format_id":"mp4","url":"http://10.0.2.2/a.mp4","ext":"mp4","vcodec":null,"acodec":null}
        ]});
        let s = secenekleri_cikar(&v);
        assert!(!s.is_empty(), "{s:?}");
    }

    #[test]
    fn altyazi_secimi() {
        let v = json!({"subtitles": {"en": []}, "automatic_captions": {"en": [], "en-orig": [], "tr-en": [], "tr-de": [], "de-en": []}});
        assert_eq!(altyazi_dili(&v).as_deref(), Some("tr-en"));
        let v = json!({"subtitles": {"tr": []}, "automatic_captions": {"tr-en": []}});
        assert_eq!(altyazi_dili(&v).as_deref(), Some("tr"));
        let v = json!({"language": "de", "automatic_captions": {"tr-en": [], "tr-de": []}});
        assert_eq!(altyazi_dili(&v).as_deref(), Some("tr-de"));
        assert_eq!(altyazi_dili(&json!({"automatic_captions": {"en": []}})), None);
    }

    #[test]
    fn hata_cevirisi() {
        assert!(hata_turkce("ERROR: Unsupported URL: https://x").contains("desteklenmiyor"));
        assert!(hata_turkce("WARNING: x\nERROR: [youtube] a: Private video").contains("özel"));
        assert_eq!(hata_turkce("ERROR: garip şey"), "garip şey");
    }
}
