//! Bulut bağlantısı (rclone): Google Drive'ı bağlama, hesap bilgisi, yükleme komutu.
//!
//! Hazır araç: rclone'un resmi statik programı modüldedir (scripts/rclone_indir.sh).
//! Ayar dosyası `veri/rclone.conf`; bağlantının adı her zaman "bulut".
//!
//! Google Drive bağlama, ekranı olmayan telefonda şöyle yapılır:
//! 1. Telefonda `rclone authorize drive` 127.0.0.1:53682'de bekler. Sunucu o adresin
//!    yönlendirdiği Google giriş bağlantısını alıp panele verir.
//! 2. Kullanıcı bilgisayarında bağlantıyı açıp izin verir. Google tarayıcıyı
//!    http://127.0.0.1:53682/?code=… adresine gönderir; bu adres bilgisayarda açılmaz.
//! 3. Kullanıcı adres çubuğundaki o adresi panele yapıştırır; sunucu aynı isteği telefonda
//!    rclone'a iletir, rclone anahtarı (token) yazar, sunucu ayar dosyasını kurar.
//!
//! Başka bir bulut (OneDrive, Mega, WebDAV…) için `rclone config` çıktısındaki bölüm
//! doğrudan yapıştırılabilir.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

pub const UZAK: &str = "bulut";
const YETKI_ADRESI: &str = "http://127.0.0.1:53682";

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Hesap {
    pub toplam: Option<u64>,
    pub kullanilan: Option<u64>,
    pub bos: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BulutDurum {
    /// rclone modülde var mı?
    pub program: bool,
    pub bagli: bool,
    /// drive, onedrive, webdav…
    pub tur: Option<String>,
    /// Yüklemelerin gittiği klasör.
    pub klasor: String,
    /// Google bağlama süreci bekliyor mu?
    pub bekliyor: bool,
}

#[derive(Clone)]
pub struct Bulut {
    prog: PathBuf,
    ev: PathBuf,
    conf: PathBuf,
    ayar_dosyasi: PathBuf,
    dns: Vec<String>,
    dns_adresleri: Vec<String>,
    yetki: Arc<tokio::sync::Mutex<Option<Yetki>>>,
    klasor: Arc<Mutex<String>>,
}

struct Yetki {
    cocuk: Child,
    cikti: Arc<Mutex<String>>,
}

/// rclone.conf içindeki bir bölümün "type" değeri.
pub fn bolum_turu(conf: &str, bolum: &str) -> Option<String> {
    let mut icinde = false;
    for satir in conf.lines() {
        let s = satir.trim();
        if s.starts_with('[') && s.ends_with(']') {
            icinde = &s[1..s.len() - 1] == bolum;
            continue;
        }
        if icinde {
            if let Some((a, d)) = s.split_once('=') {
                if a.trim() == "type" {
                    return Some(d.trim().to_string());
                }
            }
        }
    }
    None
}

/// Yapıştırılan metinden ayar dosyası içeriği üretir:
/// - `rclone authorize` anahtarı (JSON) → Google Drive bölümü,
/// - `[ad] type = …` bölümü → adı "bulut" yapılır (ilk bölüm alınır).
pub fn yapistirilandan_ayar(metin: &str) -> Result<String, String> {
    let m = metin.trim();
    if m.contains("access_token") {
        let bas = m.find('{').ok_or(t!("Anahtar (JSON) bulunamadı.", "Key (JSON) not found."))?;
        let son = m.rfind('}').ok_or(t!("Anahtar (JSON) bulunamadı.", "Key (JSON) not found."))?;
        if son < bas {
            return Err(t!("Anahtar (JSON) bulunamadı.", "Key (JSON) not found.").into());
        }
        let deger: serde_json::Value = serde_json::from_str(&m[bas..=son]).map_err(|_| t!("Anahtar (JSON) okunamadı; tamamını kopyaladığından emin ol.", "Could not read the key (JSON); make sure you copied all of it."))?;
        if deger.get("access_token").and_then(|v| v.as_str()).is_none() {
            return Err(t!("Anahtarda access_token yok.", "There is no access_token in the key.").into());
        }
        return Ok(format!("[{UZAK}]\ntype = drive\nscope = drive\ntoken = {deger}\n"));
    }
    let mut cikti = String::new();
    let mut bolum = 0;
    for satir in m.lines() {
        let s = satir.trim();
        if s.starts_with('[') && s.ends_with(']') {
            bolum += 1;
            if bolum > 1 {
                break;
            }
            cikti.push_str(&format!("[{UZAK}]\n"));
            continue;
        }
        if bolum == 1 && !s.is_empty() && !s.starts_with('#') && !s.starts_with(';') {
            cikti.push_str(s);
            cikti.push('\n');
        }
    }
    if bolum == 0 || bolum_turu(&cikti, UZAK).is_none() {
        return Err(t!("Tanınmadı: Google'ın verdiği adresi, rclone anahtarını ya da \"[ad] type = …\" ile başlayan rclone ayarını yapıştır.", "Not recognized: paste the address Google gave you, the rclone key, or an rclone config starting with \"[name] type = …\".").into());
    }
    Ok(cikti)
}

/// rclone authorize çıktısındaki "Please go to the following link" adresi.
pub fn yetki_baglantisi(cikti: &str) -> Option<String> {
    let bas = cikti.find(&format!("{YETKI_ADRESI}/auth?"))?;
    let son = cikti[bas..].find(char::is_whitespace).map(|n| bas + n).unwrap_or(cikti.len());
    Some(cikti[bas..son].to_string())
}

/// rclone authorize çıktısında "--->" ile "<---End paste" arasındaki anahtar.
pub fn yetki_anahtari(cikti: &str) -> Option<String> {
    let son = cikti.find("<---End paste")?;
    let bas = cikti[..son].rfind("--->")? + 4;
    let a = cikti[bas..son].trim();
    (a.starts_with('{') && a.ends_with('}')).then(|| a.to_string())
}

/// Kullanıcının yapıştırdığı dönüş adresindeki sorgu ("code=…&state=…").
pub fn donus_sorgusu(metin: &str) -> Option<String> {
    let m = metin.trim();
    let (_, sorgu) = m.split_once('?')?;
    let sorgu = sorgu.split('#').next().unwrap_or("");
    (sorgu.contains("code=") && sorgu.contains("state=")).then(|| sorgu.to_string())
}

/// Yükleme hedefi için güvenli klasör adı ("Redmi Sunucu/İndirilenler" gibi alt yol olabilir).
pub fn klasor_duzelt(k: &str) -> String {
    k.split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty() && *p != "." && *p != "..").collect::<Vec<_>>().join("/")
}

impl Bulut {
    pub fn yeni(veri_klasoru: &Path, program_klasoru: &Path, dns: Vec<String>, dns_adresleri: Vec<String>) -> Self {
        let ayar_dosyasi = veri_klasoru.join("bulut.json");
        let klasor = std::fs::read_to_string(&ayar_dosyasi)
            .ok()
            .and_then(|m| serde_json::from_str::<serde_json::Value>(&m).ok())
            .and_then(|v| v.get("klasor").and_then(|k| k.as_str()).map(klasor_duzelt))
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| "Redmi Sunucu".into());
        Bulut {
            prog: program_klasoru.join("rclone"),
            ev: veri_klasoru.join("rclone"),
            conf: veri_klasoru.join("rclone.conf"),
            ayar_dosyasi,
            dns,
            dns_adresleri,
            yetki: Default::default(),
            klasor: Arc::new(Mutex::new(klasor)),
        }
    }

    pub fn program_var(&self) -> bool {
        self.prog.is_file()
    }

    pub fn bagli(&self) -> bool {
        std::fs::read_to_string(&self.conf).ok().and_then(|c| bolum_turu(&c, UZAK)).is_some()
    }

    pub fn klasor(&self) -> String {
        kilit(&self.klasor).clone()
    }

    pub fn klasor_ayarla(&self, k: &str) -> Result<(), String> {
        let k = klasor_duzelt(k);
        if k.is_empty() {
            return Err(t!("Klasör adı boş olamaz.", "The folder name cannot be empty.").into());
        }
        std::fs::write(&self.ayar_dosyasi, serde_json::json!({ "klasor": k }).to_string()).map_err(|e| e.to_string())?;
        *kilit(&self.klasor) = k;
        Ok(())
    }

    pub async fn durum(&self) -> BulutDurum {
        BulutDurum {
            program: self.program_var(),
            bagli: self.bagli(),
            tur: std::fs::read_to_string(&self.conf).ok().and_then(|c| bolum_turu(&c, UZAK)),
            klasor: self.klasor(),
            bekliyor: self.yetki.lock().await.is_some(),
        }
    }

    /// rclone'u ayar dosyası, DNS ve sertifikalarla hazır komut olarak verir.
    pub async fn komut(&self) -> Command {
        let adresler: Vec<&str> = self.dns_adresleri.iter().map(String::as_str).collect();
        crate::dns::hazirla(self.dns.clone(), &adresler).await;
        let _ = std::fs::create_dir_all(&self.ev);
        let mut k = Command::new(&self.prog);
        k.env("HOME", &self.ev)
            .env("RCLONE_CONFIG", &self.conf)
            .env("RCLONE_CACHE_DIR", self.ev.join("onbellek"))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(d) = crate::kopru::sertifika_klasoru() {
            k.env("SSL_CERT_DIR", d);
        }
        k
    }

    /// Hesabın toplam/kullanılan/boş alanı (rclone about).
    pub async fn hesap(&self) -> Result<Hesap, String> {
        if !self.bagli() {
            return Err(t!("Bulut bağlı değil.", "The cloud is not connected.").into());
        }
        let mut k = self.komut().await;
        k.args(["about", &format!("{UZAK}:"), "--json"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let c = tokio::time::timeout(Duration::from_secs(40), k.output())
            .await
            .map_err(|_| t!("Buluta 40 saniyede ulaşılamadı.", "Could not reach the cloud within 40 seconds.").to_string())?
            .map_err(|e| tf!("rclone başlatılamadı: {e}", "could not start rclone: {e}"))?;
        if !c.status.success() {
            return Err(rclone_hatasi(&String::from_utf8_lossy(&c.stderr)));
        }
        let v: serde_json::Value = serde_json::from_slice(&c.stdout).map_err(|e| e.to_string())?;
        Ok(Hesap {
            toplam: v.get("total").and_then(|x| x.as_u64()),
            kullanilan: v.get("used").and_then(|x| x.as_u64()),
            bos: v.get("free").and_then(|x| x.as_u64()),
        })
    }

    /// Google Drive bağlamayı başlatır; açılacak Google bağlantısını döner.
    pub async fn google_baslat(&self) -> Result<String, String> {
        if !self.program_var() {
            return Err(t!("rclone programı modülde yok.", "The rclone program is not in the module.").into());
        }
        let mut y = self.yetki.lock().await;
        if let Some(mut eski) = y.take() {
            let _ = eski.cocuk.kill().await;
        }
        let mut k = self.komut().await;
        k.args(["authorize", "drive", "--auth-no-open-browser"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut cocuk = k.spawn().map_err(|e| tf!("rclone başlatılamadı: {e}", "could not start rclone: {e}"))?;
        let cikti = Arc::new(Mutex::new(String::new()));
        for akis in [cocuk.stdout.take().map(|a| Box::new(a) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), cocuk.stderr.take().map(|a| Box::new(a) as Box<_>)]
            .into_iter()
            .flatten()
        {
            let cikti = cikti.clone();
            tokio::spawn(async move {
                let mut akis = akis;
                let mut t = [0u8; 4096];
                while let Ok(n) = akis.read(&mut t).await {
                    if n == 0 {
                        break;
                    }
                    kilit(&cikti).push_str(&String::from_utf8_lossy(&t[..n]));
                }
            });
        }
        let mut yerel = None;
        for _ in 0..100 {
            if let Some(b) = yetki_baglantisi(&kilit(&cikti)) {
                yerel = Some(b);
                break;
            }
            if let Ok(Some(_)) = cocuk.try_wait() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let Some(yerel) = yerel else {
            let _ = cocuk.kill().await;
            let m = kilit(&cikti).clone();
            return Err(tf!("rclone bağlantı adresi vermedi: {}", "rclone did not give a connection address: {}", m.lines().last().unwrap_or("").chars().take(200).collect::<String>()));
        };
        // Yerel /auth adresi Google'a yönlendirir; o yönlendirmeyi al.
        let google = tokio::task::spawn_blocking(move || {
            let ajan: ureq::Agent = ureq::Agent::config_builder().max_redirects(0).http_status_as_error(false).timeout_global(Some(Duration::from_secs(10))).build().into();
            let c = ajan.get(&yerel).call().map_err(|e| e.to_string())?;
            c.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string).ok_or_else(|| tf!("yönlendirme yok (HTTP {})", "no redirect (HTTP {})", c.status()))
        })
        .await
        .map_err(|e| e.to_string())?;
        match google {
            Ok(g) if g.starts_with("https://") => {
                *y = Some(Yetki { cocuk, cikti });
                bilgi!("Bulut: Google Drive bağlama başladı.");
                Ok(g)
            }
            Ok(g) => {
                let _ = cocuk.kill().await;
                Err(tf!("Beklenmeyen bağlantı: {}", "Unexpected link: {}", g.chars().take(80).collect::<String>()))
            }
            Err(e) => {
                let _ = cocuk.kill().await;
                Err(tf!("Google bağlantısı alınamadı: {e}", "Could not get the Google link: {e}"))
            }
        }
    }

    /// Yapıştırılan metinle bağlamayı bitirir: Google'ın dönüş adresi, rclone anahtarı ya da rclone ayarı.
    pub async fn bagla(&self, metin: &str) -> Result<String, String> {
        if metin.contains("error=access_denied") {
            return Err(t!("Google'da izin verilmedi; yeniden dene ve \"İzin ver\"e bas.", "Permission was not given in Google; try again and press \"Allow\".").into());
        }
        let ayar = if let Some(sorgu) = donus_sorgusu(metin) {
            let mut y = self.yetki.lock().await;
            let Some(mut yetki) = y.take() else {
                return Err(t!("Önce \"Google Drive'ı bağla\" düğmesine bas; bağlantı süresi dolmuş olabilir.", "First press the \"Connect Google Drive\" button; the link may have expired.").into());
            };
            let adres = format!("{YETKI_ADRESI}/?{sorgu}");
            let gonder = tokio::task::spawn_blocking(move || {
                let ajan: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(60))).build().into();
                ajan.get(&adres).call().map(|c| c.status().as_u16()).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?;
            let mut anahtar = None;
            for _ in 0..300 {
                if let Some(a) = yetki_anahtari(&kilit(&yetki.cikti)) {
                    anahtar = Some(a);
                    break;
                }
                if let Ok(Some(_)) = yetki.cocuk.try_wait() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let _ = yetki.cocuk.kill().await;
            let Some(anahtar) = anahtar else {
                let m = kilit(&yetki.cikti).clone();
                return Err(match gonder {
                    Err(e) => tf!("rclone'a ulaşılamadı: {e}", "Could not reach rclone: {e}"),
                    Ok(_) => rclone_hatasi(&m),
                });
            };
            yapistirilandan_ayar(&anahtar)?
        } else {
            yapistirilandan_ayar(metin)?
        };
        let tur = bolum_turu(&ayar, UZAK).unwrap_or_default();
        let gecici = self.conf.with_extension("conf.yeni");
        std::fs::write(&gecici, &ayar).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&gecici, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&gecici, &self.conf).map_err(|e| e.to_string())?;
        bilgi!("Bulut bağlandı ({tur}).");
        Ok(tur)
    }

    pub async fn kopar(&self) {
        if let Some(mut y) = self.yetki.lock().await.take() {
            let _ = y.cocuk.kill().await;
        }
        let _ = std::fs::remove_file(&self.conf);
        bilgi!("Bulut bağlantısı kaldırıldı.");
    }
}

/// rclone çıktısındaki son hatayı kısa ve Türkçe anlatır.
pub fn rclone_hatasi(metin: &str) -> String {
    let k = metin.to_lowercase();
    if k.contains("auth state doesn't match") {
        return t!("Yapıştırılan adres bu bağlama denemesine ait değil: \"Google Drive'ı bağla\"ya yeniden bas ve en son açılan sayfanın adresini yapıştır.", "The pasted address is not from this connection attempt: press \"Connect Google Drive\" again and paste the address of the last page that opened.").into();
    }
    if let Some(i) = metin.rfind("Fatal error: ") {
        let s = metin[i + 13..].lines().next().unwrap_or("").trim();
        if !s.is_empty() {
            return format!("rclone: {}", s.chars().take(300).collect::<String>());
        }
    }
    if k.contains("invalid_grant") || k.contains("token expired") || k.contains("unauthorized") || k.contains("401") {
        return t!("Google izni geçersiz ya da süresi dolmuş: bağlantıyı kaldırıp yeniden bağla.", "The Google permission is invalid or expired: remove the connection and connect again.").into();
    }
    if k.contains("storagequotaexceeded") || k.contains("quota exceeded") || k.contains("insufficient storage") {
        return t!("Bulutta yer kalmadı.", "No space left in the cloud.").into();
    }
    if k.contains("no such host") || k.contains("dial tcp") || k.contains("i/o timeout") {
        return t!("Buluta ulaşılamadı (internet ya da DNS).", "Could not reach the cloud (internet or DNS).").into();
    }
    let son = metin
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() {
                return None;
            }
            match serde_json::from_str::<serde_json::Value>(l) {
                Ok(v) if v.get("level").and_then(|x| x.as_str()).is_some_and(|s| s == "error" || s == "critical") => v.get("msg").and_then(|x| x.as_str()).map(str::to_string),
                Ok(_) => None,
                Err(_) => Some(l.to_string()),
            }
        })
        .next_back()
        .unwrap_or_else(|| t!("bilinmeyen hata", "unknown error").into());
    format!("rclone: {}", son.chars().take(300).collect::<String>())
}

/// rclone --use-json-log istatistik satırından (aktarılan, toplam) bayt.
pub fn istatistik(satir: &str) -> Option<(u64, u64)> {
    let v: serde_json::Value = serde_json::from_str(satir.trim()).ok()?;
    let s = v.get("stats")?;
    Some((s.get("bytes")?.as_u64()?, s.get("totalBytes")?.as_u64()?))
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn ayar_cozumu() {
        let a = yapistirilandan_ayar("Paste the following\n--->\n{\"access_token\":\"x\",\"token_type\":\"Bearer\",\"expiry\":\"2026\"}\n<---End paste").unwrap();
        assert!(a.starts_with("[bulut]\ntype = drive\n"));
        assert!(a.contains("token = {\"access_token\":\"x\""));
        let b = yapistirilandan_ayar("[OneDrive]\ntype = onedrive\n# yorum\ntoken = {}\n\n[diger]\ntype = local\n").unwrap();
        assert_eq!(bolum_turu(&b, UZAK).as_deref(), Some("onedrive"));
        assert!(!b.contains("diger") && !b.contains("yorum"));
        assert!(yapistirilandan_ayar("merhaba").is_err());
        assert!(yapistirilandan_ayar("{\"access_token\": ").is_err());
    }

    #[test]
    fn yetki_metinleri() {
        let c = "NOTICE: Please go to the following link: http://127.0.0.1:53682/auth?state=abc_D-1\nNOTICE: Log in";
        assert_eq!(yetki_baglantisi(c).as_deref(), Some("http://127.0.0.1:53682/auth?state=abc_D-1"));
        let t = "Paste the following into your remote machine --->\n{\"access_token\":\"a\"}\n<---End paste\n";
        assert_eq!(yetki_anahtari(t).as_deref(), Some("{\"access_token\":\"a\"}"));
        assert_eq!(donus_sorgusu(" http://127.0.0.1:53682/?state=s1&code=4/0Ab&scope=x "), Some("state=s1&code=4/0Ab&scope=x".into()));
        assert_eq!(donus_sorgusu("http://127.0.0.1:53682/?state=s1"), None);
        assert_eq!(klasor_duzelt(" /Redmi Sunucu/../İndir// "), "Redmi Sunucu/İndir");
    }

    #[test]
    fn istatistik_ve_hata() {
        let s = r#"{"level":"notice","msg":"x","stats":{"bytes":512,"totalBytes":2048,"speed":10}}"#;
        assert_eq!(istatistik(s), Some((512, 2048)));
        assert_eq!(istatistik("{\"level\":\"notice\"}"), None);
        let h = "{\"level\":\"error\",\"msg\":\"Failed to copy: directory not found\"}\n{\"level\":\"notice\",\"msg\":\"bitti\"}";
        assert_eq!(rclone_hatasi(h), "rclone: Failed to copy: directory not found");
        assert!(rclone_hatasi("oauth2: \"invalid_grant\"").contains("yeniden bağla"));
        assert!(rclone_hatasi("Error: config failed to refresh token: Error: Auth state doesn't match
Help:").contains("bu bağlama denemesine"));
        assert_eq!(rclone_hatasi("Usage:
 x
2026 NOTICE: Fatal error: directory not found
Code: \"\""), "rclone: directory not found");
    }
}
