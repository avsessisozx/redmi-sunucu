//! Uzaktan indirme: modülle gelen aria2c'yi arka planda çalıştırır ve yerel
//! JSON-RPC (127.0.0.1) ile yönetir. Doğrudan link (http/https/ftp), .torrent ve
//! magnet desteklenir. Aynı anda en çok 2 indirme; boş alan %5'in altına düşerse
//! tüm indirmeler duraklatılır.

use crate::ayar::IndirmeAyar;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::{Child, Command};

#[derive(Debug, Clone, Serialize, Default)]
pub struct IndirmeDurum {
    /// kapali | baslatiliyor | hazir | hata
    pub durum: String,
    pub aciklama: String,
    pub klasor: String,
    /// Boş alan yüzde 5'in altına düştüğü için duraklatıldı mı.
    pub alan_az: bool,
    pub yeniden_baslatma: u32,
    pub surum: Option<String>,
}

#[derive(Clone)]
pub struct Indirici {
    pub durum: Arc<Mutex<IndirmeDurum>>,
    port: u16,
    gizli: String,
    pub klasor: PathBuf,
}

fn rastgele_gizli() -> String {
    crate::ayar::rastgele_sifre(32)
}

impl Indirici {
    pub fn yeni(a: &IndirmeAyar) -> Self {
        Indirici {
            durum: Arc::new(Mutex::new(IndirmeDurum {
                durum: if a.aktif { "baslatiliyor".into() } else { "kapali".into() },
                aciklama: if a.aktif { t!("Başlatılıyor...", "Starting...").into() } else { t!("İndirme ayarlarda kapalı.", "Downloading is turned off in the settings.").into() },
                klasor: a.klasor.display().to_string(),
                ..Default::default()
            })),
            port: a.rpc_portu,
            gizli: rastgele_gizli(),
            klasor: a.klasor.clone(),
        }
    }

    fn guncelle(&self, f: impl FnOnce(&mut IndirmeDurum)) {
        f(&mut self.durum.lock().unwrap_or_else(|e| e.into_inner()));
    }

    pub fn hazir(&self) -> bool {
        self.durum.lock().unwrap_or_else(|e| e.into_inner()).durum == "hazir"
    }

    /// aria2 JSON-RPC çağrısı (bloklayan; spawn_blocking içinden çağrılır).
    fn rpc_engelli(port: u16, gizli: &str, yontem: &str, mut parametreler: Vec<Value>) -> Result<Value, String> {
        parametreler.insert(0, json!(format!("token:{gizli}")));
        let govde = json!({ "jsonrpc": "2.0", "id": "rs", "method": yontem, "params": parametreler });
        let ajan: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into();
        let mut y = ajan
            .post(&format!("http://127.0.0.1:{port}/jsonrpc"))
            .header("Content-Type", "application/json")
            .send(govde.to_string())
            .map_err(|e| tf!("aria2'ye ulaşılamadı: {e}", "Could not reach aria2: {e}"))?;
        let metin = y
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| tf!("aria2 yanıtı okunamadı: {e}", "Could not read aria2's reply: {e}"))?;
        let v: Value = serde_json::from_str(&metin).map_err(|e| tf!("aria2 yanıtı okunamadı: {e}", "Could not read aria2's reply: {e}"))?;
        if let Some(h) = v.get("error") {
            return Err(h.get("message").and_then(|m| m.as_str()).unwrap_or(t!("aria2 hatası", "aria2 error")).to_string());
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn rpc(&self, yontem: &str, parametreler: Vec<Value>) -> Result<Value, String> {
        let (port, gizli, yontem) = (self.port, self.gizli.clone(), yontem.to_string());
        tokio::task::spawn_blocking(move || Self::rpc_engelli(port, &gizli, &yontem, parametreler))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Bütün indirmeler (aktif, sırada, biten), panel için sade biçimde.
    pub async fn liste(&self) -> Result<Vec<Girdi>, String> {
        let alanlar = json!([
            "gid", "status", "totalLength", "completedLength", "downloadSpeed", "uploadSpeed",
            "connections", "errorCode", "errorMessage", "files", "bittorrent", "followedBy", "infoHash", "numSeeders"
        ]);
        let mut tum = Vec::new();
        for (yontem, p) in [
            ("aria2.tellActive", vec![alanlar.clone()]),
            ("aria2.tellWaiting", vec![json!(0), json!(100), alanlar.clone()]),
            ("aria2.tellStopped", vec![json!(0), json!(100), alanlar.clone()]),
        ] {
            if let Value::Array(a) = self.rpc(yontem, p).await? {
                tum.extend(a);
            }
        }
        Ok(tum.iter().filter_map(girdi_coz).collect())
    }

    /// Bir indirmenin dosya yolları (iptalde yarım dosyaları silmek için).
    async fn dosyalari(&self, gid: &str) -> Vec<PathBuf> {
        match self.rpc("aria2.getFiles", vec![json!(gid)]).await {
            Ok(Value::Array(a)) => a
                .iter()
                .filter_map(|f| f.get("path").and_then(|p| p.as_str()))
                .filter(|p| !p.is_empty() && !p.starts_with("[METADATA]"))
                .map(PathBuf::from)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Torrent'in içindeki dosyalar (seçim ekranı için).
    pub async fn torrent_dosyalari(&self, gid: &str) -> Result<Vec<TorrentDosya>, String> {
        let v = self.rpc("aria2.getFiles", vec![json!(gid)]).await?;
        Ok(torrent_dosyalari_coz(&v))
    }

    /// Torrent'te yalnız verilen dosyalar insin (1'den başlayan sıra numaraları).
    /// İndirme sürerken de çalışır; seçilmeyenler bitince silinir (bt-remove-unselected-file).
    pub async fn dosya_sec(&self, gid: &str, secilen: &[u32], baslat: bool) -> Result<(), String> {
        let deger = secim_degeri(secilen)?;
        self.rpc("aria2.changeOption", vec![json!(gid), json!({ "select-file": deger })]).await?;
        bilgi!("Torrent dosya seçimi: {gid} → {deger}");
        if baslat {
            let durum = self.rpc("aria2.tellStatus", vec![json!(gid), json!(["status"])]).await?;
            if durum.get("status").and_then(|s| s.as_str()) == Some("paused") {
                self.rpc("aria2.unpause", vec![json!(gid)]).await?;
            }
        }
        Ok(())
    }

    /// İptal: indirmeyi durdurur, yarım kalan dosyaları siler, listeden kaldırır.
    pub async fn iptal(&self, gid: &str) -> Result<(), String> {
        let durum = self
            .rpc("aria2.tellStatus", vec![json!(gid), json!(["status"])])
            .await?
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let dosyalar = self.dosyalari(gid).await;
        if matches!(durum.as_str(), "active" | "waiting" | "paused") {
            self.rpc("aria2.forceRemove", vec![json!(gid)]).await?;
            // Durması için bekle.
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(v) = self.rpc("aria2.tellStatus", vec![json!(gid), json!(["status"])]).await {
                    if v.get("status").and_then(|s| s.as_str()) == Some("removed") {
                        break;
                    }
                }
            }
            // Bitmemiş indirmenin yarım dosyalarını sil (sadece indirme klasörünün içindekileri).
            let kok = self.klasor.canonicalize().unwrap_or_else(|_| self.klasor.clone());
            for d in dosyalar {
                for yol in [d.clone(), PathBuf::from(format!("{}.aria2", d.display()))] {
                    let gercek = yol.canonicalize().unwrap_or(yol.clone());
                    if gercek.starts_with(&kok) && gercek != kok && gercek.is_file() {
                        let _ = std::fs::remove_file(&gercek);
                    }
                }
                // Boş kalan alt klasörleri temizle.
                let mut ust = d.parent().map(Path::to_path_buf);
                while let Some(u) = ust {
                    let g = u.canonicalize().unwrap_or(u.clone());
                    if g == kok || !g.starts_with(&kok) || std::fs::remove_dir(&g).is_err() {
                        break;
                    }
                    ust = u.parent().map(Path::to_path_buf);
                }
            }
            bilgi!("İndirme iptal edildi: {gid}");
        }
        let _ = self.rpc("aria2.removeDownloadResult", vec![json!(gid)]).await;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Girdi {
    pub gid: String,
    pub ad: String,
    /// aktif | sirada | duraklatildi | bitti | hata | iptal
    pub durum: String,
    pub tur: String,
    pub toplam: u64,
    pub inen: u64,
    pub hiz: u64,
    pub yukleme_hizi: u64,
    pub baglanti: u64,
    pub kaynak: u64,
    pub hata: Option<String>,
    pub metadata: bool,
    /// Torrent'teki dosya sayısı (1'den fazlaysa panel "Dosyalar" düğmesini gösterir).
    pub dosya_sayisi: usize,
    /// Kaç dosyası seçili (hepsi seçiliyse dosya_sayisi ile aynı).
    pub secili_sayisi: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TorrentDosya {
    pub sira: u32,
    /// Torrent'in kök klasörüne göre yol (tek dosyada yalnız adı).
    pub yol: String,
    pub boyut: u64,
    pub inen: u64,
    pub secili: bool,
}

/// aria2.getFiles yanıtını panel için sadeleştirir; ortak üst klasörü (torrent adı) atar.
pub fn torrent_dosyalari_coz(v: &Value) -> Vec<TorrentDosya> {
    let ham: Vec<(u32, String, u64, u64, bool)> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    let yol = f.get("path")?.as_str()?.to_string();
                    if yol.starts_with("[METADATA]") {
                        return None;
                    }
                    Some((
                        f.get("index")?.as_str()?.parse().ok()?,
                        yol,
                        sayi(f, "length"),
                        sayi(f, "completedLength"),
                        f.get("selected").and_then(|s| s.as_str()) == Some("true"),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    // Hepsinin paylaştığı en uzun klasör önekini bul ve at.
    let parcalar: Vec<Vec<&str>> = ham.iter().map(|h| h.1.split('/').collect()).collect();
    // Ortak önek yalnız klasörlerden oluşur (son parça dosya adıdır, atılmaz).
    let mut ortak = parcalar.first().map(|p| p.len().saturating_sub(1)).unwrap_or(0);
    if let Some(ilk) = parcalar.first() {
        for p in &parcalar[1..] {
            ortak = ortak.min(p.len().saturating_sub(1));
            ortak = (0..ortak).take_while(|&i| p[i] == ilk[i]).count();
        }
    }
    ham.iter()
        .zip(parcalar.iter())
        .map(|((sira, _, boyut, inen, secili), p)| TorrentDosya {
            sira: *sira,
            yol: p[ortak..].join("/"),
            boyut: *boyut,
            inen: *inen,
            secili: *secili,
        })
        .collect()
}

/// Seçim listesini aria2'nin "select-file" biçimine çevirir ("1,3,7").
pub fn secim_degeri(secilen: &[u32]) -> Result<String, String> {
    let mut s: Vec<u32> = secilen.iter().copied().filter(|&i| i > 0).collect();
    s.sort_unstable();
    s.dedup();
    if s.is_empty() {
        return Err(t!("en az bir dosya seçilmeli", "choose at least one file").into());
    }
    if s.len() > 10000 {
        return Err(t!("çok fazla dosya", "too many files").into());
    }
    Ok(s.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(","))
}

fn sayi(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(|x| x.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0)
}

pub fn girdi_coz(v: &Value) -> Option<Girdi> {
    let gid = v.get("gid")?.as_str()?.to_string();
    let durum_ham = v.get("status").and_then(|s| s.as_str()).unwrap_or("");
    // Magnet'in metadata aşaması bitince yerini gerçek indirmeye bırakır; onu gösterme.
    let devami_var = v.get("followedBy").and_then(|f| f.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
    if devami_var && durum_ham == "complete" {
        return None;
    }
    let dosyalar = v.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let gercek: Vec<&Value> = dosyalar
        .iter()
        .filter(|f| !f.get("path").and_then(|p| p.as_str()).unwrap_or("").starts_with("[METADATA]"))
        .collect();
    let dosya_sayisi = gercek.len();
    let secili_sayisi = gercek.iter().filter(|f| f.get("selected").and_then(|s| s.as_str()) != Some("false")).count();
    let ilk_yol = dosyalar.first().and_then(|f| f.get("path")).and_then(|p| p.as_str()).unwrap_or("");
    let ilk_link = dosyalar
        .first()
        .and_then(|f| f.get("uris"))
        .and_then(|u| u.as_array())
        .and_then(|u| u.first())
        .and_then(|u| u.get("uri"))
        .and_then(|u| u.as_str())
        .unwrap_or("");
    let bt = v.get("bittorrent");
    let bt_ad = bt.and_then(|b| b.get("info")).and_then(|i| i.get("name")).and_then(|n| n.as_str());
    let metadata = ilk_yol.starts_with("[METADATA]") || (bt.is_some() && bt_ad.is_none() && v.get("infoHash").is_some());
    let ad = if let Some(n) = bt_ad {
        n.to_string()
    } else if metadata {
        tf!("Torrent bilgisi alınıyor ({})", "Getting torrent info ({})", v.get("infoHash").and_then(|h| h.as_str()).map(|h| &h[..h.len().min(12)]).unwrap_or("magnet"))
    } else if !ilk_yol.is_empty() {
        Path::new(ilk_yol).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| ilk_yol.to_string())
    } else if !ilk_link.is_empty() {
        ilk_link.rsplit('/').find(|s| !s.is_empty()).unwrap_or(ilk_link).to_string()
    } else {
        gid.clone()
    };
    let durum = match durum_ham {
        "active" => "aktif",
        "waiting" => "sirada",
        "paused" => "duraklatildi",
        "complete" => "bitti",
        "error" => "hata",
        "removed" => "iptal",
        _ => "bilinmiyor",
    };
    let hata = (durum == "hata").then(|| {
        let kod = v.get("errorCode").and_then(|x| x.as_str()).unwrap_or("?");
        let m = v.get("errorMessage").and_then(|x| x.as_str()).unwrap_or("");
        tf!("{} (kod {kod})", "{} (code {kod})", hata_turkce(kod, m))
    });
    Some(Girdi {
        gid,
        ad,
        durum: durum.into(),
        tur: if bt.is_some() || metadata { "torrent".into() } else { "link".into() },
        toplam: sayi(v, "totalLength"),
        inen: sayi(v, "completedLength"),
        hiz: sayi(v, "downloadSpeed"),
        yukleme_hizi: sayi(v, "uploadSpeed"),
        baglanti: sayi(v, "connections"),
        kaynak: sayi(v, "numSeeders"),
        hata,
        metadata,
        dosya_sayisi,
        secili_sayisi,
    })
}

fn hata_turkce(kod: &str, ham: &str) -> String {
    let t = match kod {
        "1" => t!("bilinmeyen hata", "unknown error"),
        "2" => t!("zaman aşımı", "timed out"),
        "3" => t!("dosya bulunamadı (404)", "file not found (404)"),
        "6" => t!("ağ hatası", "network error"),
        "9" => t!("yer yok", "no space"),
        "13" => t!("dosya zaten var", "file already exists"),
        "19" => t!("adres çözülemedi (DNS)", "could not resolve the address (DNS)"),
        "22" => t!("sunucu hatalı yanıt verdi", "the server gave a bad answer"),
        "24" => t!("yetki gerekli", "authorization required"),
        _ => "",
    };
    if t.is_empty() {
        ham.to_string()
    } else if ham.is_empty() {
        t.to_string()
    } else {
        format!("{t}: {ham}")
    }
}

/// Kullanıcının yapıştırdığı link kabul edilebilir mi? (sadece http, https, ftp, magnet)
pub fn link_gecerli(link: &str) -> bool {
    let l = link.trim();
    if l.len() > 8192 || l.chars().any(|c| c.is_control() || c == ' ') {
        return false;
    }
    let k = l.to_ascii_lowercase();
    (k.starts_with("http://") || k.starts_with("https://") || k.starts_with("ftp://")) && l.len() > 8
        || k.starts_with("magnet:?") && k.contains("xt=urn:btih:")
}

/// Android'in sertifika klasörlerinden aria2 için tek bir PEM dosyası hazırlar.
fn sertifika_dosyasi(hedef: &Path) -> Option<PathBuf> {
    let mut metin = String::new();
    for klasor in ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"] {
        if let Ok(oku) = std::fs::read_dir(klasor) {
            for g in oku.flatten() {
                if let Ok(s) = std::fs::read_to_string(g.path()) {
                    metin.push_str(&s);
                    metin.push('\n');
                }
            }
        }
        if !metin.is_empty() {
            break;
        }
    }
    if metin.is_empty() {
        for dosya in ["/etc/ssl/certs/ca-certificates.crt", "/etc/ssl/cert.pem", "/etc/pki/tls/certs/ca-bundle.crt"] {
            if Path::new(dosya).is_file() {
                return Some(PathBuf::from(dosya));
            }
        }
        return None;
    }
    std::fs::write(hedef, metin).ok()?;
    Some(hedef.to_path_buf())
}

fn program_klasoru(a: &IndirmeAyar) -> PathBuf {
    if let Some(k) = &a.program_klasoru {
        return k.clone();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn aria2_baslat(a: &IndirmeAyar, ind: &Indirici, prog: &Path, sertifika: &Option<PathBuf>) -> std::io::Result<Child> {
    let v = &a.durum_klasoru;
    let oturum = v.join("oturum.txt");
    if !oturum.exists() {
        let _ = std::fs::write(&oturum, "");
    }
    let gunluk = v.join("aria2.txt");
    if std::fs::metadata(&gunluk).map(|m| m.len() > 1024 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&gunluk, gunluk.with_extension("eski.txt"));
    }
    let mut k = Command::new(prog);
    k.arg("--enable-rpc=true")
        .arg(format!("--rpc-listen-port={}", a.rpc_portu))
        .arg("--rpc-listen-all=false")
        .arg(format!("--rpc-secret={}", ind.gizli))
        .arg("--rpc-max-request-size=16M")
        .arg(format!("--dir={}", a.klasor.display()))
        .arg(format!("--max-concurrent-downloads={}", a.ayni_anda.clamp(1, 5)))
        .arg("--continue=true")
        .arg("--file-allocation=none")
        .arg("--auto-file-renaming=true")
        .arg("--max-connection-per-server=16")
        .arg("--split=16")
        .arg("--min-split-size=1M")
        .arg("--max-download-result=100")
        .arg(format!("--input-file={}", oturum.display()))
        .arg(format!("--save-session={}", oturum.display()))
        .arg("--save-session-interval=30")
        .arg("--force-save=false")
        .arg(format!("--seed-time={}", a.paylasim_dakika))
        .arg("--bt-save-metadata=false")
        .arg("--follow-torrent=mem")
        .arg("--bt-remove-unselected-file=true")
        .arg(format!("--dht-file-path={}", v.join("dht.dat").display()))
        .arg(format!("--dht-file-path6={}", v.join("dht6.dat").display()))
        .arg("--enable-dht=true")
        .arg(format!("--log={}", gunluk.display()))
        .arg("--log-level=warn")
        .arg("--console-log-level=error")
        .arg("--summary-interval=0")
        .arg("--disk-cache=32M")
        .arg("--bt-max-peers=100")
        .arg("--check-certificate=true");
    if a.hiz_siniri_kb > 0 {
        k.arg(format!("--max-overall-download-limit={}K", a.hiz_siniri_kb));
    }
    if !a.dns_sunuculari.is_empty() {
        k.arg(format!("--async-dns-server={}", a.dns_sunuculari.join(",")));
    }
    match sertifika {
        Some(s) => {
            k.arg(format!("--ca-certificate={}", s.display()));
        }
        None => uyari!("İndirme: sertifika dosyası bulunamadı; https linkler çalışmayabilir."),
    }
    crate::denetci::ebeveynle_olsun(&mut k);
    k.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    k.spawn()
}

/// aria2c'yi çalıştırır, çökerse yeniden açar; boş alanı ve biten indirmeleri izler.
pub async fn dongu(a: IndirmeAyar, ind: Indirici, mut kapat: tokio::sync::watch::Receiver<bool>) {
    if !a.aktif {
        bilgi!("İndirme ayarlarda kapalı.");
        return;
    }
    let prog = program_klasoru(&a).join("aria2c");
    if !prog.is_file() {
        let m = tf!("aria2c bulunamadı ({})", "aria2c not found ({})", prog.display());
        hata!("{m}");
        ind.guncelle(|d| {
            d.durum = "hata".into();
            d.aciklama = m;
        });
        return;
    }
    for k in [&a.klasor, &a.durum_klasoru] {
        if let Err(e) = std::fs::create_dir_all(k) {
            hata!("İndirme klasörü oluşturulamadı ({}): {e}", k.display());
        }
    }
    let sertifika = sertifika_dosyasi(&a.durum_klasoru.join("sertifikalar.pem"));
    let surum = std::process::Command::new(&prog)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next().map(|l| l.replace("aria2 version ", "")));

    let mut cocuk: Option<Child> = None;
    let mut bekleme = Duration::from_secs(2);
    let mut bildirilen: HashSet<String> = HashSet::new();
    let mut ilk_tur = true;
    let mut biz_duraklattik = false;
    loop {
        if *kapat.borrow() {
            break;
        }
        let olu = match cocuk.as_mut() {
            None => true,
            Some(c) => !matches!(c.try_wait(), Ok(None)),
        };
        if olu {
            if cocuk.take().is_some() {
                uyari!("aria2 durdu; yeniden başlatılacak.");
                ind.guncelle(|d| {
                    d.durum = "baslatiliyor".into();
                    d.aciklama = t!("aria2 yeniden başlatılıyor...", "Restarting aria2...").into();
                    d.yeniden_baslatma += 1;
                });
                tokio::select! {
                    _ = tokio::time::sleep(bekleme) => {}
                    _ = kapat.changed() => break,
                }
                bekleme = (bekleme * 2).min(Duration::from_secs(60));
            }
            match aria2_baslat(&a, &ind, &prog, &sertifika) {
                Ok(c) => {
                    bilgi!("aria2 başladı (pid {:?}). Klasör: {}", c.id(), a.klasor.display());
                    cocuk = Some(c);
                }
                Err(e) => {
                    hata!("aria2 başlatılamadı: {e}");
                    ind.guncelle(|d| {
                        d.durum = "hata".into();
                        d.aciklama = tf!("aria2 başlatılamadı: {e}", "Could not start aria2: {e}");
                    });
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                        _ = kapat.changed() => break,
                    }
                    continue;
                }
            }
            // RPC hazır olana kadar bekle.
            let mut hazir = false;
            for _ in 0..50 {
                if ind.rpc("aria2.getVersion", vec![]).await.is_ok() {
                    hazir = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if hazir {
                bekleme = Duration::from_secs(2);
                ind.guncelle(|d| {
                    d.durum = "hazir".into();
                    d.aciklama = t!("Hazır.", "Ready.").into();
                    d.surum = surum.clone();
                });
            }
        }

        // Boş alan denetimi.
        if let Some(disk) = crate::web::disk_bilgisi(&a.klasor) {
            let yuzde = disk.bos.saturating_mul(100).checked_div(disk.toplam).unwrap_or(100);
            if yuzde < a.min_bos_yuzde as u64 && !biz_duraklattik {
                uyari!("Boş alan %{yuzde}: tüm indirmeler duraklatıldı.");
                if ind.rpc("aria2.forcePauseAll", vec![]).await.is_ok() {
                    biz_duraklattik = true;
                    ind.guncelle(|d| d.alan_az = true);
                }
            } else if yuzde >= a.min_bos_yuzde as u64 + 2 && biz_duraklattik {
                bilgi!("Boş alan %{yuzde}: indirmeler devam ediyor.");
                if ind.rpc("aria2.unpauseAll", vec![]).await.is_ok() {
                    biz_duraklattik = false;
                    ind.guncelle(|d| d.alan_az = false);
                }
            }
        }

        // Biten/hatalı indirmeleri günlüğe bir kez yaz.
        if let Ok(liste) = ind.liste().await {
            for g in liste {
                if matches!(g.durum.as_str(), "bitti" | "hata") && bildirilen.insert(g.gid.clone()) && !ilk_tur {
                    if g.durum == "bitti" {
                        bilgi!("İndirme bitti: {} ({} bayt)", g.ad, g.toplam);
                    } else {
                        uyari!("İndirme başarısız: {} — {}", g.ad, g.hata.unwrap_or_default());
                    }
                }
            }
            ilk_tur = false;
        }

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            _ = kapat.changed() => break,
        }
    }
    if let Some(mut c) = cocuk.take() {
        // Oturumu kaydetsin diye önce düzgün kapat.
        let _ = ind.rpc("aria2.saveSession", vec![]).await;
        let _ = ind.rpc("aria2.shutdown", vec![]).await;
        if tokio::time::timeout(Duration::from_secs(5), c.wait()).await.is_err() {
            let _ = c.kill().await;
        }
        bilgi!("aria2 kapatıldı.");
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn linkler() {
        assert!(link_gecerli("https://example.com/a.iso"));
        assert!(link_gecerli("http://192.168.1.5/x"));
        assert!(link_gecerli("magnet:?xt=urn:btih:ABCDEF&dn=x"));
        assert!(!link_gecerli("file:///etc/passwd"));
        assert!(!link_gecerli("javascript:alert(1)"));
        assert!(!link_gecerli("https://a b"));
        assert!(!link_gecerli("magnet:?dn=x"));
        assert!(!link_gecerli("http://"));
    }

    #[test]
    fn girdi_link() {
        let v = json!({"gid":"abc","status":"active","totalLength":"1000","completedLength":"250",
            "downloadSpeed":"50","uploadSpeed":"0","connections":"3",
            "files":[{"path":"/sdcard/Sunucu/İndirilenler/dosya.iso","uris":[{"uri":"https://x/dosya.iso"}]}]});
        let g = girdi_coz(&v).unwrap();
        assert_eq!(g.ad, "dosya.iso");
        assert_eq!(g.durum, "aktif");
        assert_eq!(g.tur, "link");
        assert_eq!((g.toplam, g.inen, g.hiz, g.baglanti), (1000, 250, 50, 3));
    }

    #[test]
    fn torrent_dosyalari() {
        let v = json!([
            {"index":"1","path":"/s/İndirilenler/Paket/a.txt","length":"10","completedLength":"0","selected":"true"},
            {"index":"2","path":"/s/İndirilenler/Paket/Sezon 1/b.mkv","length":"2000","completedLength":"500","selected":"false"},
            {"index":"3","path":"/s/İndirilenler/Paket/Sezon 1/c.mkv","length":"3000","completedLength":"0","selected":"true"}
        ]);
        let d = torrent_dosyalari_coz(&v);
        assert_eq!(d.iter().map(|x| x.yol.as_str()).collect::<Vec<_>>(), ["a.txt", "Sezon 1/b.mkv", "Sezon 1/c.mkv"]);
        assert_eq!((d[1].sira, d[1].boyut, d[1].inen, d[1].secili), (2, 2000, 500, false));
        // Tek dosyalı torrent: yalnız dosya adı kalır.
        let tek = torrent_dosyalari_coz(&json!([{"index":"1","path":"/s/x/film.mp4","length":"5","completedLength":"5","selected":"true"}]));
        assert_eq!(tek[0].yol, "film.mp4");
        // Metadata aşaması listede görünmez.
        assert!(torrent_dosyalari_coz(&json!([{"index":"1","path":"[METADATA]abc","length":"0","completedLength":"0","selected":"true"}])).is_empty());
        let g = girdi_coz(&json!({"gid":"t","status":"paused","bittorrent":{"info":{"name":"Paket"}},"files":v})).unwrap();
        assert_eq!((g.dosya_sayisi, g.secili_sayisi), (3, 2));
    }

    #[test]
    fn secim() {
        assert_eq!(secim_degeri(&[3, 1, 3, 0]).unwrap(), "1,3");
        assert!(secim_degeri(&[]).is_err());
        assert!(secim_degeri(&[0]).is_err());
    }

    #[test]
    fn girdi_magnet() {
        let meta = json!({"gid":"m1","status":"active","infoHash":"0123456789abcdef0123",
            "files":[{"path":"[METADATA]0123456789abcdef0123","uris":[]}],"bittorrent":{}});
        let g = girdi_coz(&meta).unwrap();
        assert!(g.metadata);
        assert_eq!(g.tur, "torrent");
        assert!(g.ad.starts_with("Torrent bilgisi alınıyor"));
        let bitmis_meta = json!({"gid":"m1","status":"complete","followedBy":["m2"],"files":[]});
        assert!(girdi_coz(&bitmis_meta).is_none());
        let asil = json!({"gid":"m2","status":"error","errorCode":"3","errorMessage":"x",
            "bittorrent":{"info":{"name":"Linux ISO"}},"files":[]});
        let g = girdi_coz(&asil).unwrap();
        assert_eq!(g.ad, "Linux ISO");
        assert_eq!(g.durum, "hata");
        assert!(g.hata.unwrap().contains("404"));
    }
}
