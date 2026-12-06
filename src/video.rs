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

fn simdi_ns() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

/// Tarayıcı kimliği: bazı sunucular aria2/yt-dlp gibi programları reddediyor.
pub const TARAYICI: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

/// Linkin geldiği site (Referer). IDM'den kopyalanan akış linkleri sitenin video
/// sunucusundadır; sunucu çoğu zaman isteğin o siteden geldiğini görmek ister.
pub fn tahmini_referer(link: &str) -> Option<String> {
    let (sema, kalan) = link.split_once("://")?;
    if sema != "http" && sema != "https" {
        return None;
    }
    let host = kalan.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let son = |ekler: &[&str]| ekler.iter().any(|e| host == *e || host.ends_with(&format!(".{e}")));
    let bilinen = if son(&["okcdn.ru", "mycdn.me", "ok.ru"]) {
        Some("https://ok.ru/")
    } else if son(&["vkuser.net", "vkuseraudio.net", "vkuservideo.net", "userapi.com", "vk-cdn.net", "vk.com", "vkvideo.ru"]) {
        Some("https://vk.com/")
    } else if son(&["dzcdn.net", "dailymotion.com", "dmcdn.net"]) {
        Some("https://www.dailymotion.com/")
    } else if son(&["rutube.ru", "rtbcdn.ru"]) {
        Some("https://rutube.ru/")
    } else {
        None
    };
    Some(bilinen.map(str::to_string).unwrap_or_else(|| format!("{sema}://{host}/")))
}

/// Sormadan indirilecek siteler (kısa video ve fotoğraf siteleri, YouTube Shorts).
pub fn oto_site_mi(link: &str) -> bool {
    let k = link.to_ascii_lowercase();
    let Some((_, kalan)) = k.split_once("://") else { return false };
    let host = kalan.split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("");
    let yol = kalan.get(host.len()..).unwrap_or("");
    let son = |e: &str| host == e || host.ends_with(&format!(".{e}"));
    ["instagram.com", "instagr.am", "tiktok.com", "x.com", "twitter.com", "facebook.com", "fb.watch", "threads.net", "threads.com", "pinterest.com", "pin.it", "reddit.com", "redd.it", "snapchat.com", "likee.video", "vt.tiktok.com"]
        .iter()
        .any(|e| son(e))
        || ((son("youtube.com") || son("youtu.be")) && yol.starts_with("/shorts/"))
}

/// Klasördeki tamamlanmış dosyalar (yarım parçalar ve yardımcı dosyalar hariç), ada göre sıralı.
fn bitmis_dosyalar(klasor: &Path) -> Vec<PathBuf> {
    let mut l: Vec<PathBuf> = std::fs::read_dir(klasor)
        .map(|o| {
            o.flatten()
                .map(|g| g.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    let ad = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                    !yarim_dosya_mi(&ad) && !ad.ends_with(".json") && !ad.ends_with(".txt") && !ad.starts_with('.')
                })
                .collect()
        })
        .unwrap_or_default();
    l.sort();
    l
}

/// Sormadan indirmenin sonucu.
pub struct OtoSonuc {
    pub baslik: String,
    pub klasor: PathBuf,
    pub dosyalar: Vec<PathBuf>,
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
            durum: Arc::new(Mutex::new(VideoDurum { aciklama: t!("Hazırlanıyor...", "Preparing...").into(), ..Default::default() })),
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

    /// Kullanıcının gönderdiği tarayıcı çerezleri (Netscape cookies.txt). Instagram
    /// fotoğrafları gibi giriş isteyen içerikler için yt-dlp ve gallery-dl'e verilir.
    pub fn cerez_yolu(&self) -> PathBuf {
        self.veri.join("cerezler.txt")
    }

    /// Modülle gelen gallery-dl (saf Python paketleri, video/gdl altında).
    fn gdl_klasoru(&self) -> PathBuf {
        self.prog.join("gdl")
    }

    pub fn gdl_var(&self) -> bool {
        self.gdl_klasoru().join("gallery_dl").is_dir()
    }

    /// Modüldeki Python'u ortak ortam değişkenleriyle çalıştıracak komut.
    fn python_komut(&self) -> Command {
        let p = &self.prog;
        let mut k = Command::new(p.join("ld-musl"));
        k.arg("--library-path")
            .arg(p.join("python/lib"))
            .arg(p.join("python/bin/python"))
            .arg("-X")
            .arg("utf8")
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

    /// gallery-dl komutu (fotoğraf ve albümler için).
    fn gdl_komut(&self) -> Command {
        let mut k = self.python_komut();
        k.env("PYTHONPATH", self.gdl_klasoru()).arg("-m").arg("gallery_dl");
        let c = self.cerez_yolu();
        if c.is_file() {
            k.arg("--cookies").arg(c);
        }
        k
    }

    /// yt-dlp'yi çalıştıracak komut (ortak ayarlarla).
    fn komut(&self, ytdlp: &Path) -> Command {
        let p = &self.prog;
        let mut k = Command::new(p.join("ld-musl"));
        // yt-dlp çerez dosyasını yeniden yazar; kullanıcının dosyası bozulmasın diye kopyası verilir.
        let cerez = Some(self.cerez_yolu()).filter(|c| c.is_file()).and_then(|c| {
            let kopya = self.veri.join("tmp").join(format!("cerez-{:x}.txt", std::process::id() as u128 ^ simdi_ns()));
            std::fs::copy(&c, &kopya).ok().map(|_| kopya)
        });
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
            .arg(self.veri.join("onbellek"));
        if let Some(kopya) = cerez {
            k.arg("--cookies").arg(kopya);
        }
        k.env("HOME", &self.veri)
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
            ayarla(false, t!("İndirme ayarlarda kapalı.", "Downloading is turned off in the settings.").into(), None);
            return;
        }
        if let Some(e) = self.eksik_dosya() {
            ayarla(false, tf!("Video indirme araçları eksik ({})", "Video download tools are missing ({})", e.display()), None);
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
                ayarla(true, t!("Hazır.", "Ready.").into(), Some(s));
            }
            None => {
                hata!("Video: yt-dlp çalışmadı.");
                ayarla(false, t!("yt-dlp çalışmadı (hata raporuna bak).", "yt-dlp did not run (see the error report).").into(), None);
            }
        }
    }

    /// yt-dlp'yi GitHub'daki son sürüme günceller.
    pub async fn guncelle(&self) -> Result<String, String> {
        {
            let mut d = kilit(&self.durum);
            if d.guncelleniyor {
                return Err(t!("güncelleme zaten sürüyor", "an update is already running").into());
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
            Ok(Err(e)) => return Err(tf!("çalıştırılamadı: {e}", "could not run: {e}")),
            Err(_) => return Err(t!("zaman aşımı", "timed out").into()),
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
        let calistir = |referer: Option<String>| {
            let mut k = self.komut(&self.ytdlp());
            k.args(["-J", "--no-playlist", "--flat-playlist", "--no-warnings"]);
            if let Some(r) = referer {
                k.arg("--referer").arg(r);
            }
            k.arg("--").arg(link).stdout(Stdio::piped()).stderr(Stdio::piped());
            async move {
                tokio::time::timeout(BILGI_SURESI, k.output())
                    .await
                    .map_err(|_| t!("zaman aşımı: site yanıt vermedi", "timed out: the site did not answer").to_string())?
                    .map_err(|e| tf!("yt-dlp çalıştırılamadı: {e}", "could not run yt-dlp: {e}"))
            }
        };
        let mut c = calistir(None).await?;
        if !c.status.success() {
            let hata = String::from_utf8_lossy(&c.stderr).to_string();
            // Akış sunucusu reddettiyse linkin sitesinden geliyormuş gibi bir kez daha dene
            // (seçilen biçimin başlıkları bilgi dosyasına yazılır, indirmede de kullanılır).
            if hata.contains("403") {
                if let Some(r) = tahmini_referer(link) {
                    c = calistir(Some(r)).await?;
                }
            }
            if !c.status.success() {
                let hata2 = String::from_utf8_lossy(&c.stderr).to_string();
                return Err(hata_turkce(if hata2.is_empty() { &hata } else { &hata2 }));
            }
        }
        let mut v: Value = serde_json::from_slice(&c.stdout).map_err(|e| tf!("yanıt okunamadı: {e}", "could not read the reply: {e}"))?;
        if v.get("_type").and_then(|t| t.as_str()) == Some("playlist") {
            return Err(t!("Bu bir oynatma listesi. Tek bir videonun linkini yapıştır.", "This is a playlist. Paste the link of a single video.").into());
        }
        let secenekler = secenekleri_cikar(&v);
        if secenekler.is_empty() {
            return Err(t!("Bu linkte indirilebilir video ya da ses bulunamadı.", "No downloadable video or audio was found at this link.").into());
        }
        let anahtar = anahtar_uret(link);
        // Sayfası olmayan akış linkinde (IDM) başlık ve kimlik linkin kendisidir
        // ("generic video #?expires=…"): okunur bir ad ver.
        if let Some(ad) = genel_ad(&v, link, &anahtar) {
            v["title"] = json!(ad);
            v["id"] = json!(anahtar.clone());
        }
        let json_yolu = self.veri.join("bilgi").join(format!("{anahtar}.json"));
        let _ = std::fs::create_dir_all(self.veri.join("bilgi"));
        let metin = serde_json::to_vec(&v).map_err(|e| tf!("bilgi yazılamadı: {e}", "could not write the info: {e}"))?;
        std::fs::write(&json_yolu, metin).map_err(|e| tf!("bilgi kaydedilemedi: {e}", "could not save the info: {e}"))?;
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
            video_kimligi: kimlik_kisalt(&s("id").unwrap_or_default()),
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
                .ok_or(t!("Seçeneklerin süresi doldu; linki yeniden yapıştır.", "The options have expired; paste the link again."))?;
            let sec = b.secenekler.iter().find(|x| x.id == secenek).ok_or(t!("geçersiz seçenek", "invalid option"))?.clone();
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
            asama: t!("Sırada", "Queued").into(),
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

    /// Linki sormadan indirir: önce yt-dlp (en çok 1080p, H.264 öncelikli; albümde en çok 20
    /// öğe), video yoksa (fotoğraf, albüm) gallery-dl. Dosyalar kendi klasörüne iner.
    pub async fn oto_indir(&self, link: &str, durdur: Arc<Notify>) -> Result<OtoSonuc, String> {
        if !self.hazir() {
            return Err(kilit(&self.durum).aciklama.clone());
        }
        self.dns_yaz();
        let klasor = self.klasor.join(format!(".oto-{:x}", simdi_ns()));
        std::fs::create_dir_all(&klasor).map_err(|e| tf!("klasör açılamadı: {e}", "could not open the folder: {e}"))?;
        let k = link.to_ascii_lowercase();
        let instagram = k.contains("instagram.com") || k.contains("instagr.am");
        // Çerez varsa Instagram'da gallery-dl hem fotoğrafı hem videoyu tek seferde alır.
        let gdl_once = instagram && self.cerez_yolu().is_file() && self.gdl_var();
        let sira: [&str; 2] = if gdl_once { ["gdl", "ytdlp"] } else { ["ytdlp", "gdl"] };
        let mut hatalar: Vec<String> = Vec::new();
        for arac in sira {
            if arac == "gdl" && !self.gdl_var() {
                continue;
            }
            let sonuc = if arac == "ytdlp" { self.oto_ytdlp(link, &klasor, &durdur).await } else { self.oto_gdl(link, &klasor, &durdur).await };
            let dosyalar = bitmis_dosyalar(&klasor);
            match sonuc {
                Err(e) if e == IPTAL => {
                    let _ = std::fs::remove_dir_all(&klasor);
                    return Err(IPTAL.into());
                }
                Ok(baslik) if !dosyalar.is_empty() => {
                    bilgi!("Sormadan indirildi ({arac}): {} dosya", dosyalar.len());
                    return Ok(OtoSonuc { baslik: baslik.unwrap_or_else(|| "video".into()), klasor, dosyalar });
                }
                Ok(_) => hatalar.push(t!("Bu linkte indirilebilir video ya da fotoğraf bulunamadı.", "No downloadable video or photo was found at this link.").into()),
                Err(e) => hatalar.push(e),
            }
            // Yarım kalanları sil, sonraki araç temiz klasörle başlasın.
            if let Ok(o) = std::fs::read_dir(&klasor) {
                for g in o.flatten() {
                    let _ = std::fs::remove_file(g.path());
                }
            }
        }
        let _ = std::fs::remove_dir_all(&klasor);
        uyari!("Sormadan indirme olmadı: {}", hatalar.join(" | "));
        Err(hatalar
            .iter()
            .find(|h| !h.contains("desteklenmiyor"))
            .or(hatalar.first())
            .cloned()
            .unwrap_or_else(|| "indirilemedi".into()))
    }

    /// Komutu çalıştırır; iptal ya da süre dolunca bütün süreç grubunu durdurur.
    async fn bekle_calistir(&self, mut k: Command, durdur: &Notify, sure: Duration) -> Result<(bool, String, String), String> {
        k.stdout(Stdio::piped()).stderr(Stdio::piped());
        let cocuk = k.spawn().map_err(|e| tf!("başlatılamadı: {e}", "could not start: {e}"))?;
        let pid = cocuk.id();
        let durdur_grup = || {
            #[cfg(unix)]
            if let Some(p) = pid {
                unsafe {
                    libc::kill(-(p as i32), libc::SIGKILL);
                }
            }
        };
        tokio::select! {
            c = tokio::time::timeout(sure, cocuk.wait_with_output()) => match c {
                Ok(Ok(c)) => Ok((c.status.success(), String::from_utf8_lossy(&c.stdout).to_string(), String::from_utf8_lossy(&c.stderr).to_string())),
                Ok(Err(e)) => Err(tf!("çalıştırılamadı: {e}", "could not run: {e}")),
                Err(_) => {
                    durdur_grup();
                    Err(t!("zaman aşımı: indirme çok uzun sürdü", "timed out: the download took too long").into())
                }
            },
            _ = durdur.notified() => {
                durdur_grup();
                Err(IPTAL.into())
            }
        }
    }

    async fn oto_ytdlp(&self, link: &str, klasor: &Path, durdur: &Notify) -> Result<Option<String>, String> {
        let mut k = self.komut(&self.ytdlp());
        k.args(["--no-mtime", "--windows-filenames", "--no-simulate", "--no-warnings", "--playlist-items", "1:20"])
            .args(["-S", "vcodec:h264,res:1080,acodec:m4a", "--merge-output-format", "mp4"])
            .args(["--print", "after_move:RST %(title)s"])
            .arg("-P")
            .arg(klasor)
            .args(["-o", "%(title).80B [%(id).40B].%(ext)s", "--"])
            .arg(link);
        let (tamam, cikti, hata) = self.bekle_calistir(k, durdur, Duration::from_secs(3600)).await?;
        let baslik = cikti.lines().find_map(|l| l.strip_prefix("RST ")).map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s != "NA");
        if tamam || !bitmis_dosyalar(klasor).is_empty() {
            Ok(baslik)
        } else {
            Err(hata_turkce(&hata))
        }
    }

    async fn oto_gdl(&self, link: &str, klasor: &Path, durdur: &Notify) -> Result<Option<String>, String> {
        let mut k = self.gdl_komut();
        k.arg("-D").arg(klasor).args(["--range", "1-20", "--no-mtime", "--"]).arg(link);
        let (tamam, _, hata) = self.bekle_calistir(k, durdur, Duration::from_secs(1800)).await?;
        if tamam || !bitmis_dosyalar(klasor).is_empty() {
            Ok(None)
        } else {
            Err(hata_turkce(&gdl_hatasi(&hata)))
        }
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
            x.asama = t!("Başlıyor...", "Starting...").into();
        });
        // Kalite dosya adında olsun; yoksa aynı videonun başka kalitesi "zaten indirilmiş" sayılır.
        let etiket: String = if sec.tur == "ses" { "ses".to_string() } else { sec.ad.chars().filter(|c| c.is_ascii_alphanumeric()).collect() };
        // Başlık ve kimlik kısaltılır: IDM'den gelen akış linklerinde ikisi de linkin tamamı olabiliyor
        // ve Android'deki 255 baytlık dosya adı sınırını aşıyor.
        let sablon = format!("%(title).100B [%(id).40B] {etiket}.%(ext)s");
        // Yarım parçalar işin kendi klasöründe durur: ilerleme oradan okunur, iptalde klasör silinir
        // (dosya adındaki ?, # gibi karakterler değiştirildiği için adla eşleştirmek güvenilmez).
        let gecici = self.gecici_klasor(id);
        let _ = std::fs::create_dir_all(&gecici);
        let altyazi_istendi = altyazi.filter(|_| sec.tur == "video");
        // Önce aria2 ile çoklu bağlantı (YouTube tek bağlantıyı kısıyor); olmazsa tek bağlantı.
        let aria2 = self.aria2();
        let mut hizli = aria2.is_some();
        let mut yeniden = false;
        let (durum, dosya, son_hata) = loop {
            let mut k = self.komut(&self.ytdlp());
            k.args(["--newline", "--progress", "--no-simulate", "--no-mtime", "--windows-filenames", "--no-playlist"])
                .arg("--progress-template")
                .arg("download:RSI %(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s")
                .arg("--print")
                .arg("after_move:RSD %(filepath)s")
                .arg("-P")
                .arg(format!("home:{}", self.klasor.display()))
                .arg("-P")
                .arg(format!("temp:{}", gecici.display()))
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
            if yeniden {
                // İkinci denemede ffmpeg'in son düzeltmesi (ör. HLS'te MPEG-TS → MP4) olmazsa
                // inen video kaybolmasın; düzeltilmemiş hâliyle teslim edilsin.
                k.args(["--fixup", "warn"]);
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
                        x.hata = Some(tf!("yt-dlp başlatılamadı: {e}", "could not start yt-dlp: {e}"));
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
                            tf!("{} indiriliyor ({}/{parca})", "Downloading {} ({}/{parca})", if biten == 0 { t!("Görüntü", "Video") } else { t!("Ses", "Audio") }, (biten + 1).min(parca))
                        } else {
                            t!("İndiriliyor", "Downloading").to_string()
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
                                if sec.tur == "ses" { t!("Dönüştürülüyor...", "Converting...") } else { t!("Birleştiriliyor...", "Merging...") }.to_string()
                            } else if parca > 1 {
                                tf!("{} indiriliyor ({}/{parca})", "Downloading {} ({}/{parca})", if biten == 0 { t!("Görüntü", "Video") } else { t!("Ses", "Audio") }, (biten + 1).min(parca))
                            } else {
                                t!("İndiriliyor", "Downloading").to_string()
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
                    x.asama = t!("İptal edildi", "Cancelled").into();
                    x.hiz = 0;
                    x.kalan_sn = None;
                });
                bilgi!("Video indirmesi iptal edildi: {id}");
                return;
            }
            let basarili = cocuk.wait().await.map(|s| s.success()).unwrap_or(false);
            let dosya_var = dosya.as_ref().map(|d| d.is_file()).unwrap_or(false);
            if hizli && !basarili && !dosya_var {
                uyari!("Video: çoklu bağlantıyla inmedi ({}); tek bağlantıyla yeniden deneniyor.", son_hata.as_deref().unwrap_or(t!("bilinmeyen hata", "unknown error")));
                self.yarim_dosyalari_sil(id);
                self.is_guncelle(id, |x| {
                    x.asama = t!("Yeniden deneniyor...", "Retrying...").into();
                    x.inen = 0;
                    x.hiz = 0;
                    x.kalan_sn = None;
                });
                hizli = false;
                yeniden = true;
                continue;
            }
            break (basarili || altyazi_istendi.is_some(), dosya, son_hata);
        };
        let _ = std::fs::remove_dir_all(&gecici);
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
                x.asama = t!("Bitti", "Done").into();
                x.dosya = goreli;
                if let Some(b) = boyut {
                    x.inen = b;
                    x.toplam = b;
                }
                x.hiz = 0;
                x.kalan_sn = None;
            });
        } else {
            let h = son_hata.unwrap_or_else(|| t!("indirme başarısız oldu", "the download failed").into());
            uyari!("Video indirilemedi: {h}");
            self.yarim_dosyalari_sil(id);
            self.is_guncelle(id, |x| {
                x.durum = "hata".into();
                x.asama = t!("Hata", "Error").into();
                x.hata = Some(h);
                x.hiz = 0;
                x.kalan_sn = None;
            });
        }
    }

    /// İşin yarım parçalarının durduğu klasör (indirme klasöründe gizli).
    fn gecici_klasor(&self, id: &str) -> PathBuf {
        self.klasor.join(format!(".gecici-{id}"))
    }

    /// Bu işin aria2 denetim dosyası (işin geçici klasöründe), en yenisi.
    fn aria2_dosyasi(&self, id: &str) -> Option<PathBuf> {
        std::fs::read_dir(self.gecici_klasor(id))
            .ok()?
            .flatten()
            .filter(|g| g.file_name().to_string_lossy().ends_with(".aria2"))
            .filter_map(|g| Some((g.metadata().ok()?.modified().ok()?, g.path())))
            .max_by_key(|(z, _)| *z)
            .map(|(_, p)| p)
    }

    /// İptal/hata sonrası yarım kalan parçaları (.part, .ytdl, .fNNN.*) siler.
    fn yarim_dosyalari_sil(&self, id: &str) {
        let _ = std::fs::remove_dir_all(self.gecici_klasor(id));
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
        let durum = self.is_durumu(id).ok_or(t!("indirme bulunamadı", "download not found"))?;
        match durum.as_str() {
            "sirada" | "aktif" | "isleniyor" => {
                if durum == "sirada" {
                    self.is_guncelle(id, |x| {
                        x.durum = "iptal".into();
                        x.asama = t!("İptal edildi", "Cancelled").into();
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

/// Dosya adındaki "[%(id).40B]" ile aynı kısaltma (en çok 40 bayt, karakter ortasından bölmeden).
fn kimlik_kisalt(id: &str) -> String {
    let mut s = String::new();
    for c in id.chars() {
        if s.len() + c.len_utf8() > 40 {
            break;
        }
        s.push(c);
    }
    s
}

/// Akış/dosya linkinin (Generic) başlığı linkin kendisiyse okunur ad: "ok.ru videosu 3fa2c1d0".
fn genel_ad(v: &Value, link: &str, anahtar: &str) -> Option<String> {
    let site = v.get("extractor_key").and_then(|x| x.as_str()).unwrap_or("");
    if !site.eq_ignore_ascii_case("generic") {
        return None;
    }
    let baslik = v.get("title").and_then(|x| x.as_str()).unwrap_or("");
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("");
    let cirkin = |t: &str| t.is_empty() || t.starts_with("generic video") || t.contains('?') || t.contains('&') || t.contains('=') || t.len() > 80;
    if !cirkin(baslik) && !cirkin(id) {
        return None;
    }
    let host = tahmini_referer(link)
        .and_then(|r| r.split("://").nth(1).map(|h| h.trim_end_matches('/').trim_start_matches("www.").to_string()))
        .unwrap_or_else(|| "video".into());
    let kisa: String = anahtar.chars().take(8).collect();
    if cirkin(baslik) {
        Some(tf!("{host} videosu {kisa}", "{host} video {kisa}"))
    } else {
        Some(baslik.chars().take(80).collect())
    }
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
        sonuc.push(Secenek { id: "en_iyi".into(), ad: t!("En iyi kalite", "Best quality").into(), ayrinti: String::new(), boyut: None, tur: "video".into() });
    }
    if !sesler.is_empty() || bicimler.iter().any(|f| kodek_var(f.get("acodec").and_then(|x| x.as_str()))) {
        sonuc.push(Secenek { id: "ses_m4a".into(), ad: t!("Sadece ses", "Audio only").into(), ayrinti: "M4A".into(), boyut: ses_boyut, tur: "ses".into() });
        sonuc.push(Secenek {
            id: "ses_mp3".into(),
            ad: t!("Sadece ses", "Audio only").into(),
            ayrinti: "MP3".into(),
            boyut: (sure > 0.0).then_some((sure * 192.0 * 125.0) as u64),
            tur: "ses".into(),
        });
    }
    sonuc
}

pub const IPTAL: &str = "iptal edildi";

/// gallery-dl'in hata çıktısını yt-dlp biçimine ("ERROR: ...") çevirir.
pub fn gdl_hatasi(ham: &str) -> String {
    let Some(satir) = ham.lines().rev().find(|l| l.contains("][error]")) else {
        return ham.to_string();
    };
    let k = satir.to_lowercase();
    if k.starts_with("[instagram]") && (k.contains("401") || k.contains("403") || k.contains("login") || k.contains("redirect")) {
        return "ERROR: [instagram] login required, use --cookies".into();
    }
    if k.contains("unsupported url") || k.contains("no suitable extractor") {
        return "ERROR: Unsupported URL".into();
    }
    format!("ERROR: {}", satir.split_once("][error]").map(|(_, m)| m.trim()).unwrap_or(satir))
}

pub fn hata_turkce(ham: &str) -> String {
    let satir = ham
        .lines()
        .rev()
        .find(|l| l.starts_with("ERROR:"))
        .or_else(|| ham.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or(t!("bilinmeyen hata", "unknown error"))
        .trim();
    let k = satir.to_lowercase();
    let t = if k.contains("unsupported url") || k.contains("no suitable extractor") {
        t!("Bu link desteklenmiyor (video sitesi değil).", "This link is not supported (not a video site).")
    } else if k.contains("not a bot") || k.contains("sign in to confirm") {
        t!("YouTube bot doğrulaması istedi. Biraz sonra tekrar dene.", "YouTube asked for a bot check. Try again a bit later.")
    } else if k.contains("there is no video in this post") {
        t!("Bu gönderide video yok (fotoğraf). Fotoğrafları almak için Instagram girişi gerekiyor: bota cookies.txt dosyasını gönder.", "There is no video in this post (photo). An Instagram login is needed for photos: send the cookies.txt file to the bot.")
    } else if k.contains("ip address is blocked") || k.contains("blocked by network security") {
        t!("Site bu içeriği telefonun internet bağlantısına kapatmış.", "The site has blocked this content for the phone's internet connection.")
    } else if k.contains("private video") || k.contains("video unavailable") || k.contains("video is unavailable") || k.contains("has been removed") {
        t!("Video erişilemez (özel ya da kaldırılmış).", "The video is not available (private or removed).")
    } else if k.contains("age") && k.contains("restrict") || k.contains("confirm your age") {
        t!("Yaş sınırlı video; giriş yapmadan indirilemiyor.", "Age-restricted video; it cannot be downloaded without a login.")
    } else if k.contains("instagram") && (k.contains("login") || k.contains("cookies") || k.contains("rate-limit") || k.contains("no video formats")) {
        t!("Instagram giriş istiyor. Tarayıcından cookies.txt dosyasını alıp bota gönderirsen inebilir.", "Instagram wants a login. Get the cookies.txt file from your browser and send it to the bot, then it can download.")
    } else if k.contains("login") || k.contains("log in") || k.contains("cookies") {
        t!("Bu içerik giriş istiyor. Sitenin cookies.txt dosyasını bota gönderirsen inebilir.", "This content needs a login. Send the site's cookies.txt file to the bot, then it can download.")
    } else if k.contains("http error 403") || k.contains("status=403") || k.contains("403 forbidden") {
        t!("Site erişimi reddetti (403). Link süreli ya da korumalı: IDM'den yeniden kopyalayıp hemen at ya da videonun sayfa linkini gönder.", "The site refused access (403). The link is time-limited or protected: copy it again from IDM and send it right away, or send the video's page link.")
    } else if k.contains("http error 404") || k.contains("status=404") {
        t!("Bulunamadı (404). Link süresi dolmuş olabilir.", "Not found (404). The link may have expired.")
    } else if k.contains("http error 410") || k.contains("status=410") || k.contains("expired") {
        t!("Linkin süresi dolmuş. IDM'den yeniden kopyalayıp at.", "The link has expired. Copy it again from IDM and send it.")
    } else if k.contains("http error 400") || k.contains("status=400") {
        t!("Site isteği reddetti (400). Link eksik ya da bozuk kopyalanmış olabilir.", "The site rejected the request (400). The link may have been copied incomplete or broken.")
    } else if k.contains("filename too long") {
        t!("Dosya adı çok uzun.", "File name too long.")
    } else if k.contains("name or service not known") || k.contains("errno -3") || k.contains("try again") {
        t!("İnternete ulaşılamadı (DNS).", "Could not reach the internet (DNS).")
    } else if k.contains("live event") || k.contains("is live") {
        t!("Canlı yayınlar indirilemez.", "Live streams cannot be downloaded.")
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
    fn sormadan_siteler() {
        assert!(oto_site_mi("https://www.instagram.com/reel/abc/"));
        assert!(oto_site_mi("https://instagram.com/p/DQm6yYDAn1/?igsh=x"));
        assert!(oto_site_mi("https://vm.tiktok.com/ZTR45GpSF/"));
        assert!(oto_site_mi("https://x.com/a/status/1"));
        assert!(oto_site_mi("https://www.facebook.com/reel/1"));
        assert!(oto_site_mi("https://youtube.com/shorts/abc"));
        assert!(!oto_site_mi("https://www.youtube.com/watch?v=abc"));
        assert!(!oto_site_mi("https://youtu.be/RoUkzzX-4XM"));
        assert!(!oto_site_mi("https://ok.ru/video/1"));
        assert!(!oto_site_mi("https://notinstagram.com.evil.org/x"));
        assert!(!oto_site_mi("https://ornek.com/instagram.com"));
    }

    #[test]
    fn referer_tahmini() {
        assert_eq!(tahmini_referer("https://vd423.okcdn.ru/?expires=1&srcIp=1").as_deref(), Some("https://ok.ru/"));
        assert_eq!(tahmini_referer("https://cdn.ornek.com:8443/a/b.mkv.mp4?t=1").as_deref(), Some("https://cdn.ornek.com/"));
        assert_eq!(tahmini_referer("magnet:?xt=urn:btih:abc"), None);
    }

    #[test]
    fn kimlik_kisaltma() {
        let uzun = "generic video #?expires=1796505207423&srcIp=91.93.236.13&pr=10&srcAg=CHROME";
        assert_eq!(kimlik_kisalt(uzun).len(), 40);
        assert_eq!(kimlik_kisalt("abc"), "abc");
        assert!(kimlik_kisalt(&"ş".repeat(30)).len() <= 40);
    }

    #[test]
    fn gallery_dl_hatasi() {
        let h = gdl_hatasi("[instagram][error] HttpError: '401 Unauthorized' for 'https://www.instagram.com/api/v1/media/5/info/'");
        assert!(hata_turkce(&h).contains("cookies.txt"), "{h}");
        assert!(hata_turkce(&gdl_hatasi("[reddit][error] \"You've been blocked by network security.\"")).contains("kapatmış"));
        assert!(hata_turkce(&gdl_hatasi("[gallery-dl][error] Unsupported URL 'x'")).contains("desteklenmiyor"));
    }

    #[test]
    fn hata_cevirisi() {
        assert!(hata_turkce("ERROR: [Instagram] DQm6yYDAn1: There is no video in this post").contains("fotoğraf"));
        assert!(hata_turkce("ERROR: [TikTok] 1: Your IP address is blocked from accessing this post").contains("kapatmış"));
        assert!(hata_turkce("The response status is not successful. status=403").contains("IDM"));
        assert!(hata_turkce("ERROR: [youtube] 7TgXy9bxdD0: This video is unavailable").contains("erişilemez"));
        assert!(hata_turkce("ERROR: [Instagram] DYuzMFOMRtq: No video formats found!; please report this issue").contains("Instagram giriş"));
    }

    #[test]
    fn akis_linki_adi() {
        let link = "https://vd423.okcdn.ru/?expires=1796586359133&srcIp=91.93.236.13&sig=fjkJnXUy-Es";
        let v = json!({"extractor_key": "Generic", "title": "generic video #?expires=1796586359133&srcIp=91", "id": "?expires=1796586359133&srcIp=91.93"});
        assert_eq!(genel_ad(&v, link, "3fa2c1d0aabbccdd").as_deref(), Some("ok.ru videosu 3fa2c1d0"));
        let v = json!({"extractor_key": "Generic", "title": "Deneme sayfasi", "id": "sayfa"});
        assert_eq!(genel_ad(&v, "http://127.0.0.1:8765/sayfa.html", "x"), None);
        let v = json!({"extractor_key": "Youtube", "title": "a?b", "id": "abc"});
        assert_eq!(genel_ad(&v, "https://youtu.be/abc", "x"), None);
        assert!(hata_turkce("ERROR: [Instagram] x: Requested content is not available, rate-limit reached or login required. Use --cookies").contains("Instagram giriş"));
        assert!(hata_turkce("ERROR: Unsupported URL: https://x").contains("desteklenmiyor"));
        assert!(hata_turkce("WARNING: x\nERROR: [youtube] a: Private video").contains("özel"));
        assert_eq!(hata_turkce("ERROR: garip şey"), "garip şey");
    }
}
