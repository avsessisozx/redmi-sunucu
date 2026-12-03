//! Fotoğraf köprüsü.
//!
//! Bilgisayar ve diğer telefonlar fotoğraflarını Syncthing ile bu telefona gönderir.
//! Dosyalar DCIM/Kopru altına iner; Google Fotoğraflar DCIM'i "film rulosu" sayıp
//! (bu telefonda sınırsız, orijinal kalitede) yedekler. Google'a yüklendiği kesinleşen
//! dosyalar belirlenen süre sonra telefondan silinir; kaynak cihazdaki asılları kalır
//! (klasörler telefonda "yalnızca al" türündedir, silme geri gönderilmez).
//!
//! "Yüklendi mi" bilgisi Google Fotoğraflar'ın kendi veritabanından (local_media ile
//! remote_media aynı dedup_key) salt okunur bir kopya üzerinden okunur. Okunamazsa
//! hiçbir şey silinmez.

use crate::ayar::KopruAyar;
use crate::telegram::Telegram;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

/// Panelden değişen ayarlar (veri/kopru/ayar.json).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KopruSecenek {
    pub aktif: bool,
    /// Google'a yüklenen dosyalar kaç saat sonra telefondan silinsin (0 = silme).
    pub sil_saat: u32,
    /// Boş alan bu GB'ın altına inince Telegram'dan uyar (0 = uyarma).
    pub uyari_gb: u32,
    /// Syncthing yönetim anahtarı (ilk açılışta üretilir).
    pub api_anahtari: String,
}

impl Default for KopruSecenek {
    fn default() -> Self {
        KopruSecenek { aktif: false, sil_saat: 24, uyari_gb: 5, api_anahtari: String::new() }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GelenDosya {
    pub ad: String,
    pub klasor: String,
    pub zaman: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct KopruDurum {
    /// kapali | baslatiliyor | calisiyor | hata | program-yok
    pub durum: String,
    pub aciklama: String,
    pub cihaz_id: String,
    pub surum: String,
    /// Son kontrolde köprüdeki dosyalardan Google'a yüklenmiş olanlar.
    pub yuklenen: u64,
    /// Köprüde olup henüz Google'a yüklenmemiş (ya da Google'ın henüz görmediği) dosyalar.
    pub bekleyen: u64,
    pub silinen_toplam: u64,
    pub silinen_bayt: u64,
    pub son_kontrol: Option<u64>,
    pub kontrol_hatasi: Option<String>,
    pub son_gelenler: Vec<GelenDosya>,
}

#[derive(Clone)]
pub struct Kopru {
    secenek: Arc<Mutex<KopruSecenek>>,
    pub durum: Arc<Mutex<KopruDurum>>,
    ayar: KopruAyar,
    klasor: PathBuf,
    prog: PathBuf,
    dns: Vec<String>,
    yeniden: Arc<Notify>,
    tara: Arc<Notify>,
    kontrol_et: Arc<Notify>,
    telegram: Telegram,
    son_uyari: Arc<Mutex<u64>>,
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn simdi() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn rastgele_anahtar() -> String {
    use rand::Rng;
    let mut r = rand::thread_rng();
    (0..32).map(|_| char::from(b"abcdefghijkmnpqrstuvwxyz23456789"[r.gen_range(0..32)])).collect()
}

/// Syncthing cihaz kimliğini düzeltir (boşluk, küçük harf) ve doğrular.
pub fn cihaz_id_duzelt(id: &str) -> Option<String> {
    let sade: String = id.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase();
    if !(sade.len() == 56 || sade.len() == 52) || !sade.chars().all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c)) {
        return None;
    }
    let parcalar: Vec<String> = sade.as_bytes().chunks(7).map(|p| String::from_utf8_lossy(p).into_owned()).collect();
    Some(parcalar.join("-"))
}

/// Klasör adı için güvenli metin (Türkçe harfler kalır; / \ : gibi işaretler gider).
pub fn temiz_ad(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_().".contains(c) { c } else { '_' })
        .collect::<String>()
        .trim()
        .trim_start_matches('.')
        .chars()
        .take(60)
        .collect();
    let t = t.trim().to_string();
    if t.is_empty() { "Cihaz".into() } else { t }
}

/// Yeni klasörün yolu: <hedef>/<cihaz> - <etiket>. Doluysa sonuna sayı eklenir.
pub fn klasor_yolu(hedef: &Path, cihaz: &str, etiket: &str, kullanilan: &HashSet<PathBuf>) -> PathBuf {
    let c = temiz_ad(cihaz);
    let e = temiz_ad(etiket);
    let taban = if etiket.trim().is_empty() || c == e { c } else { format!("{c} - {e}") };
    let mut yol = hedef.join(&taban);
    let mut n = 2;
    while kullanilan.contains(&yol) {
        yol = hedef.join(format!("{taban} {n}"));
        n += 1;
    }
    yol
}

/// Google Fotoğraflar'ın ana veritabanı: gphotosN.db (N rakam; "-1" hesapsız olan) içinde en yenisi.
pub fn gphotos_db(klasor: &Path) -> Option<PathBuf> {
    let mut en: Option<(SystemTime, PathBuf)> = None;
    for g in std::fs::read_dir(klasor).ok()?.flatten() {
        let ad = g.file_name().to_string_lossy().into_owned();
        let Some(orta) = ad.strip_prefix("gphotos").and_then(|s| s.strip_suffix(".db")) else { continue };
        if orta.is_empty() || !orta.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let z = g.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
        if en.as_ref().map(|(ez, _)| z > *ez).unwrap_or(true) {
            en = Some((z, g.path()));
        }
    }
    en.map(|(_, p)| p)
}

/// sqlite3 çıktısını ("yol|0" ya da "yol|1") çözer: yol → yüklendi mi.
pub fn sorgu_coz(cikti: &str) -> HashMap<String, bool> {
    cikti
        .lines()
        .filter_map(|l| {
            let (yol, b) = l.trim_end_matches('\r').rsplit_once('|')?;
            Some((yol.to_string(), b.trim() == "1"))
        })
        .collect()
}

/// Silinecek dosyalar: hedefin içinde, Google'a yüklenmiş, en az `sil_saat` saattir duran dosyalar.
/// Dosyanın telefona geliş zamanı. Syncthing kaynağın değişiklik tarihini korur (eski bir
/// fotoğrafın mtime'ı yıllar öncesidir); ctime ise dosyanın buraya yazıldığı ana yakındır.
fn gelis_zamani(m: &std::fs::Metadata) -> Option<SystemTime> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let sn = u64::try_from(m.ctime()).ok()?;
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(sn))
    }
    #[cfg(not(unix))]
    {
        m.modified().ok()
    }
}

/// Silme eşiği: ayardaki saat. Testler RS_KOPRU_SAAT ile bir "saatin" kaç saniye olduğunu kısaltabilir.
fn silme_esigi(sil_saat: u32) -> Duration {
    let saat = std::env::var("RS_KOPRU_SAAT").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(3600);
    Duration::from_secs(u64::from(sil_saat) * saat)
}

pub fn silinecekler(hedef: &Path, durumlar: &HashMap<String, bool>, esik: Duration, simdi: SystemTime) -> Vec<PathBuf> {
    let mut liste = Vec::new();
    for (yol, yuklendi) in durumlar {
        if !*yuklendi {
            continue;
        }
        let p = PathBuf::from(yol);
        if !p.starts_with(hedef) || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if !m.is_file() {
            continue;
        }
        let yas = gelis_zamani(&m).and_then(|z| simdi.duration_since(z).ok()).unwrap_or_default();
        if yas >= esik {
            liste.push(p);
        }
    }
    liste.sort();
    liste
}

// ---------- Syncthing REST ----------

fn istek_engelli(port: u16, anahtar: &str, yontem: &str, yol: &str, govde: Option<&Value>, sure: Duration) -> Result<Value, String> {
    let ajan: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(sure))
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    let url = format!("http://127.0.0.1:{port}{yol}");
    let sonuc = match (yontem, govde) {
        ("GET", _) => ajan.get(&url).header("X-API-Key", anahtar).call(),
        ("DELETE", _) => ajan.delete(&url).header("X-API-Key", anahtar).call(),
        ("POST", g) => ajan.post(&url).header("X-API-Key", anahtar).header("Content-Type", "application/json").send(g.map(|v| v.to_string()).unwrap_or_default()),
        ("PUT", g) => ajan.put(&url).header("X-API-Key", anahtar).header("Content-Type", "application/json").send(g.map(|v| v.to_string()).unwrap_or_default()),
        ("PATCH", g) => ajan.patch(&url).header("X-API-Key", anahtar).header("Content-Type", "application/json").send(g.map(|v| v.to_string()).unwrap_or_default()),
        _ => return Err("bilinmeyen yöntem".into()),
    };
    let mut y = sonuc.map_err(|e| format!("Syncthing'e ulaşılamadı: {e}"))?;
    let kod = y.status().as_u16();
    let metin = y.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().unwrap_or_default();
    if !(200..300).contains(&kod) {
        return Err(format!("Syncthing {kod}: {}", metin.trim().chars().take(200).collect::<String>()));
    }
    if metin.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&metin).map_err(|e| format!("Syncthing yanıtı okunamadı: {e}"))
}

impl Kopru {
    pub fn yeni(veri_klasoru: &Path, ayar: KopruAyar, dns: Vec<String>, telegram: Telegram) -> Self {
        let klasor = veri_klasoru.join("kopru");
        let _ = std::fs::create_dir_all(&klasor);
        let prog = ayar
            .program_klasoru
            .clone()
            .or_else(|| std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("syncthing");
        let mut secenek: KopruSecenek =
            std::fs::read_to_string(klasor.join("ayar.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let yeni_anahtar = secenek.api_anahtari.is_empty();
        if yeni_anahtar {
            secenek.api_anahtari = rastgele_anahtar();
        }
        let k = Kopru {
            secenek: Arc::new(Mutex::new(secenek)),
            durum: Arc::new(Mutex::new(KopruDurum { durum: "kapali".into(), ..Default::default() })),
            ayar,
            klasor,
            prog,
            dns,
            yeniden: Arc::new(Notify::new()),
            tara: Arc::new(Notify::new()),
            kontrol_et: Arc::new(Notify::new()),
            telegram,
            son_uyari: Arc::new(Mutex::new(0)),
        };
        if yeni_anahtar {
            k.secenek_kaydet();
        }
        k
    }

    fn secenek_kaydet(&self) {
        let s = kilit(&self.secenek).clone();
        let yol = self.klasor.join("ayar.json");
        let gecici = yol.with_extension("yeni");
        if std::fs::write(&gecici, serde_json::to_string_pretty(&s).unwrap_or_default()).and_then(|_| std::fs::rename(&gecici, &yol)).is_err() {
            uyari!("Köprü: {} yazılamadı", yol.display());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&yol, std::fs::Permissions::from_mode(0o600));
        }
    }

    fn durum_ayarla(&self, d: &str, aciklama: impl Into<String>) {
        let mut x = kilit(&self.durum);
        x.durum = d.into();
        x.aciklama = aciklama.into();
    }

    fn calisiyor(&self) -> bool {
        kilit(&self.durum).durum == "calisiyor"
    }

    async fn st(&self, yontem: &str, yol: &str, govde: Option<Value>) -> Result<Value, String> {
        self.st_sure(yontem, yol, govde, Duration::from_secs(15)).await
    }

    async fn st_sure(&self, yontem: &str, yol: &str, govde: Option<Value>, sure: Duration) -> Result<Value, String> {
        let (port, anahtar) = (self.ayar.gui_portu, kilit(&self.secenek).api_anahtari.clone());
        let (yontem, yol) = (yontem.to_string(), yol.to_string());
        tokio::task::spawn_blocking(move || istek_engelli(port, &anahtar, &yontem, &yol, govde.as_ref(), sure))
            .await
            .map_err(|e| e.to_string())?
    }

    // ---------- Panel ----------

    pub async fn panel_bilgisi(&self) -> Value {
        let s = kilit(&self.secenek).clone();
        let disk = crate::web::disk_bilgisi(&self.ayar.hedef).or_else(|| crate::web::disk_bilgisi(self.ayar.hedef.parent().unwrap_or(Path::new("/"))));
        let mut v = json!({
            "secenek": { "aktif": s.aktif, "sil_saat": s.sil_saat, "uyari_gb": s.uyari_gb },
            "durum": kilit(&self.durum).clone(),
            "program_var": self.prog.is_file(),
            "hedef": self.ayar.hedef,
            "disk": disk,
            "cihazlar": [],
            "klasorler": [],
            "bekleyen_cihazlar": [],
        });
        if !self.calisiyor() {
            return v;
        }
        let benim = kilit(&self.durum).cihaz_id.clone();
        let cihazlar = self.st("GET", "/rest/config/devices", None).await.unwrap_or(Value::Null);
        let baglantilar = self.st("GET", "/rest/system/connections", None).await.unwrap_or(Value::Null);
        let mut adlar = HashMap::new();
        let mut cl = Vec::new();
        for c in cihazlar.as_array().into_iter().flatten() {
            let id = c["deviceID"].as_str().unwrap_or("").to_string();
            if id == benim {
                continue;
            }
            let ad = c["name"].as_str().unwrap_or("").to_string();
            adlar.insert(id.clone(), ad.clone());
            let b = &baglantilar["connections"][&id];
            cl.push(json!({
                "id": id, "ad": ad,
                "bagli": b["connected"].as_bool().unwrap_or(false),
                "adres": b["address"].as_str().unwrap_or(""),
                "son_gorulme": b["lastSeen"].as_str().unwrap_or(""),
            }));
        }
        v["cihazlar"] = json!(cl);
        let klasorler = self.st("GET", "/rest/config/folders", None).await.unwrap_or(Value::Null);
        let mut kl = Vec::new();
        for k in klasorler.as_array().into_iter().flatten() {
            let id = k["id"].as_str().unwrap_or("");
            let d = self.st("GET", &format!("/rest/db/status?folder={}", url_kodla(id)), None).await.unwrap_or(Value::Null);
            let kimden: Vec<String> = k["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x["deviceID"].as_str())
                .filter(|x| *x != benim)
                .map(|x| adlar.get(x).cloned().unwrap_or_else(|| x.chars().take(7).collect()))
                .collect();
            kl.push(json!({
                "id": id, "etiket": k["label"], "yol": k["path"], "tur": k["type"], "kimden": kimden,
                "dosya": d["localFiles"], "bayt": d["localBytes"], "durum": d["state"],
                "eksik": d["needFiles"], "eksik_bayt": d["needBytes"],
                "yerel_degisen": d["receiveOnlyChangedFiles"], "hata": d["error"],
            }));
        }
        v["klasorler"] = json!(kl);
        let bekleyen = self.st("GET", "/rest/cluster/pending/devices", None).await.unwrap_or(Value::Null);
        let bl: Vec<Value> = bekleyen
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, b)| json!({ "id": id, "ad": b["name"], "adres": b["address"], "zaman": b["time"] }))
            .collect();
        v["bekleyen_cihazlar"] = json!(bl);
        v
    }

    pub fn secenek_degistir(&self, aktif: bool, sil_saat: u32, uyari_gb: u32) -> Result<(), String> {
        if sil_saat > 24 * 365 || uyari_gb > 1000 {
            return Err("Değer çok büyük.".into());
        }
        let mut s = kilit(&self.secenek);
        let degisti = s.aktif != aktif;
        s.aktif = aktif;
        s.sil_saat = sil_saat;
        s.uyari_gb = uyari_gb;
        drop(s);
        self.secenek_kaydet();
        bilgi!("Köprü ayarları değişti (açık: {aktif}, silme: {sil_saat} saat, uyarı: {uyari_gb} GB).");
        if degisti {
            self.yeniden.notify_one();
        }
        Ok(())
    }

    /// Cihaz ekler ya da bekleyen bağlantı isteğini onaylar. Paylaştığı klasörler kendiliğinden kabul edilir.
    pub async fn cihaz_ekle(&self, id: &str, ad: &str) -> Result<(), String> {
        if !self.calisiyor() {
            return Err("Köprü çalışmıyor; önce aç.".into());
        }
        let id = cihaz_id_duzelt(id).ok_or("Cihaz kimliği hatalı. Syncthing'deki 7'şerli 8 gruptan oluşan kimliği yapıştır.")?;
        if id == kilit(&self.durum).cihaz_id {
            return Err("Bu, telefonun kendi kimliği. Bilgisayarın ya da diğer telefonun kimliğini gir.".into());
        }
        let ad = { let a = temiz_ad(ad); if ad.trim().is_empty() { id.chars().take(7).collect() } else { a } };
        self.st("POST", "/rest/config/devices", Some(json!({ "deviceID": id, "name": ad, "addresses": ["dynamic"], "autoAcceptFolders": false })))
            .await?;
        bilgi!("Köprü: cihaz eklendi: {ad} ({})", &id[..7]);
        let _ = self.klasorleri_kabul_et().await;
        Ok(())
    }

    /// Cihazı ve yalnız ona ait klasörleri Syncthing'den kaldırır (dosyalar telefonda kalır).
    pub async fn cihaz_sil(&self, id: &str) -> Result<(), String> {
        let id = cihaz_id_duzelt(id).ok_or("Cihaz kimliği hatalı.")?;
        let benim = kilit(&self.durum).cihaz_id.clone();
        let klasorler = self.st("GET", "/rest/config/folders", None).await?;
        for k in klasorler.as_array().into_iter().flatten() {
            let digerleri: Vec<&str> =
                k["devices"].as_array().into_iter().flatten().filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != benim).collect();
            if digerleri == [id.as_str()] {
                if let Some(fid) = k["id"].as_str() {
                    self.st("DELETE", &format!("/rest/config/folders/{}", url_kodla(fid)), None).await?;
                }
            }
        }
        self.st("DELETE", &format!("/rest/config/devices/{id}"), None).await?;
        bilgi!("Köprü: cihaz kaldırıldı ({})", &id[..7]);
        Ok(())
    }

    /// Bekleyen bağlantı isteğini reddeder.
    pub async fn istek_reddet(&self, id: &str) -> Result<(), String> {
        let id = cihaz_id_duzelt(id).ok_or("Cihaz kimliği hatalı.")?;
        self.st("DELETE", &format!("/rest/cluster/pending/devices?device={id}"), None).await.map(|_| ())
    }

    /// Kontrolü (ve süresi dolanları silmeyi) hemen yapar.
    pub fn simdi_kontrol(&self) {
        self.kontrol_et.notify_one();
    }

    /// Onaylı cihazların paylaştığı klasörleri "yalnızca al" olarak kabul eder.
    async fn klasorleri_kabul_et(&self) -> Result<(), String> {
        let bekleyen = self.st("GET", "/rest/cluster/pending/folders", None).await?;
        let Some(b) = bekleyen.as_object() else { return Ok(()) };
        if b.is_empty() {
            return Ok(());
        }
        let cihazlar = self.st("GET", "/rest/config/devices", None).await?;
        let adlar: HashMap<String, String> = cihazlar
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c["deviceID"].as_str()?.to_string(), c["name"].as_str().unwrap_or("").to_string())))
            .collect();
        let mevcut = self.st("GET", "/rest/config/folders", None).await?;
        let mevcut_idler: HashSet<String> = mevcut.as_array().into_iter().flatten().filter_map(|k| k["id"].as_str().map(String::from)).collect();
        let mut kullanilan: HashSet<PathBuf> =
            mevcut.as_array().into_iter().flatten().filter_map(|k| k["path"].as_str().map(PathBuf::from)).collect();
        for (fid, f) in b {
            if mevcut_idler.contains(fid) {
                continue;
            }
            for (cihaz, teklif) in f["offeredBy"].as_object().into_iter().flatten() {
                let Some(ad) = adlar.get(cihaz) else { continue };
                if teklif["remoteEncrypted"].as_bool() == Some(true) {
                    continue;
                }
                let etiket = teklif["label"].as_str().unwrap_or(fid);
                let yol = klasor_yolu(&self.ayar.hedef, ad, etiket, &kullanilan);
                kullanilan.insert(yol.clone());
                let klasor = json!({
                    "id": fid, "label": format!("{ad} - {etiket}"), "path": yol, "type": "receiveonly",
                    "devices": [{ "deviceID": cihaz }], "fsWatcherEnabled": false, "rescanIntervalS": 3600,
                    "ignorePerms": true, "maxConflicts": 0,
                });
                match self.st("POST", "/rest/config/folders", Some(klasor)).await {
                    Ok(_) => bilgi!("Köprü: '{etiket}' klasörü {ad} cihazından kabul edildi → {}", yol.display()),
                    Err(e) => uyari!("Köprü: '{etiket}' klasörü kabul edilemedi: {e}"),
                }
                break; // aynı klasörü bir cihazdan almak yeter
            }
        }
        Ok(())
    }

    // ---------- Ana döngü ----------

    pub async fn dongu(self, mut kapat: tokio::sync::watch::Receiver<bool>) {
        {
            let k = self.clone();
            tokio::spawn(async move { k.tarama_dongusu().await });
            let k = self.clone();
            tokio::spawn(async move { k.kontrol_dongusu().await });
        }
        let mut dns_hazir = false;
        loop {
            if *kapat.borrow() {
                return;
            }
            if !kilit(&self.secenek).aktif {
                self.durum_ayarla("kapali", "");
                tokio::select! {
                    _ = self.yeniden.notified() => continue,
                    _ = kapat.changed() => return,
                }
            }
            if !self.prog.is_file() {
                self.durum_ayarla("program-yok", format!("syncthing bulunamadı: {}", self.prog.display()));
                tokio::select! {
                    _ = self.yeniden.notified() => continue,
                    _ = kapat.changed() => return,
                }
            }
            if !dns_hazir {
                let adresler: Vec<&str> = self.ayar.dns_adresleri.iter().map(String::as_str).collect();
                dns_hazir = crate::dns::baslat(self.dns.clone(), &adresler).await;
            }
            let ev = self.klasor.join("syncthing");
            let _ = std::fs::create_dir_all(&ev);
            let _ = std::fs::create_dir_all(&self.ayar.hedef);
            // Sunucu yeniden başlatıldıysa (güncelleme, pkill) önceki Syncthing açık kalmış olabilir;
            // kilidi tuttuğu için yenisi hemen "exit status: 1" ile düşer.
            let eski = eski_surecleri_kapat(Path::new("/proc"), &ev);
            if eski > 0 {
                bilgi!("Köprü: önceki çalışmadan kalan {eski} Syncthing süreci kapatıldı.");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let gunluk = std::fs::File::create(self.klasor.join("syncthing.log"));
            let mut komut = tokio::process::Command::new(&self.prog);
            komut
                .arg("serve")
                .arg(format!("--home={}", ev.display()))
                .arg(format!("--gui-address=127.0.0.1:{}", self.ayar.gui_portu))
                .arg("--no-browser")
                .arg("--no-upgrade")
                .env("HOME", &ev)
                .env("STGUIAPIKEY", kilit(&self.secenek).api_anahtari.clone())
                .env("STNODEFAULTFOLDER", "1")
                .env("STNOUPGRADE", "1")
                // İzleyici (monitor) süreci açılmasın: tek süreç olur, kill ve PDEATHSIG onu bulur.
                // Yeniden başlatmayı zaten bu döngü yapıyor.
                .env("STMONITORED", "yes")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            match gunluk.and_then(|g| Ok((g.try_clone()?, g))) {
                Ok((a, b)) => {
                    komut.stdout(a).stderr(b);
                }
                Err(_) => {
                    komut.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                }
            }
            crate::denetci::ebeveynle_olsun(&mut komut);
            self.durum_ayarla("baslatiliyor", "Syncthing başlatılıyor");
            let mut cocuk = match komut.spawn() {
                Ok(c) => c,
                Err(e) => {
                    self.durum_ayarla("hata", format!("Syncthing başlatılamadı: {e}"));
                    hata!("Köprü: Syncthing başlatılamadı: {e}");
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(30)) => continue,
                        _ = kapat.changed() => return,
                    }
                }
            };
            let calisma = async {
                if let Err(e) = self.hazirla().await {
                    self.durum_ayarla("hata", e.clone());
                    hata!("Köprü: {e}");
                    std::future::pending::<()>().await;
                }
                self.olay_dongusu().await
            };
            let bitti_cunku_ayar = tokio::select! {
                s = cocuk.wait() => {
                    let kod = s.map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                    self.durum_ayarla("hata", format!("Syncthing durdu ({kod}); 10 sn sonra yeniden başlatılıyor"));
                    uyari!("Köprü: Syncthing durdu ({kod}).");
                    false
                }
                _ = calisma => false,
                _ = self.yeniden.notified() => true,
                _ = kapat.changed() => {
                    let _ = cocuk.kill().await;
                    return;
                }
            };
            let _ = cocuk.kill().await;
            let _ = cocuk.wait().await;
            if !bitti_cunku_ayar {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                    _ = self.yeniden.notified() => {}
                    _ = kapat.changed() => return,
                }
            }
        }
    }

    /// Syncthing açılınca: kimliği öğren, gereksiz özellikleri kapat, cihaz adını koy.
    async fn hazirla(&self) -> Result<(), String> {
        let mut durum = Value::Null;
        for _ in 0..60 {
            if let Ok(d) = self.st_sure("GET", "/rest/system/status", None, Duration::from_secs(3)).await {
                durum = d;
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let id = durum["myID"].as_str().ok_or("Syncthing 60 sn içinde yanıt vermedi")?.to_string();
        let surum = self.st("GET", "/rest/system/version", None).await.ok().and_then(|v| v["version"].as_str().map(String::from)).unwrap_or_default();
        self.st(
            "PATCH",
            "/rest/config/options",
            Some(json!({ "urAccepted": -1, "autoUpgradeIntervalH": 0, "crashReportingEnabled": false, "startBrowser": false })),
        )
        .await?;
        let _ = self.st("PATCH", &format!("/rest/config/devices/{id}"), Some(json!({ "name": "Redmi Sunucu" }))).await;
        {
            let mut d = kilit(&self.durum);
            d.cihaz_id = id.clone();
            d.surum = surum.clone();
        }
        self.durum_ayarla("calisiyor", "");
        bilgi!("Köprü hazır: Syncthing {surum}, kimlik {}…", &id[..7.min(id.len())]);
        let _ = self.klasorleri_kabul_et().await;
        self.tara.notify_one();
        Ok(())
    }

    async fn olay_dongusu(&self) {
        let mut since: u64 = 0;
        let olaylar = "ItemFinished,PendingFoldersChanged,PendingDevicesChanged";
        loop {
            let yol = format!("/rest/events?events={olaylar}&since={since}&timeout=50");
            let liste = match self.st_sure("GET", &yol, None, Duration::from_secs(70)).await {
                Ok(v) => v,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            };
            for o in liste.as_array().into_iter().flatten() {
                since = since.max(o["id"].as_u64().unwrap_or(0));
                match o["type"].as_str().unwrap_or("") {
                    "ItemFinished" => {
                        let v = &o["data"];
                        if !v["error"].is_null() {
                            continue;
                        }
                        self.tara.notify_one();
                        if v["action"].as_str() == Some("update") && v["type"].as_str() == Some("file") {
                            let mut d = kilit(&self.durum);
                            d.son_gelenler.insert(
                                0,
                                GelenDosya { ad: v["item"].as_str().unwrap_or("").into(), klasor: v["folder"].as_str().unwrap_or("").into(), zaman: simdi() },
                            );
                            d.son_gelenler.truncate(20);
                        }
                    }
                    "PendingFoldersChanged" => {
                        let _ = self.klasorleri_kabul_et().await;
                    }
                    "PendingDevicesChanged" => {
                        let eklenen = o["data"]["added"].as_array().cloned().unwrap_or_default();
                        for e in eklenen {
                            let ad = e["name"].as_str().unwrap_or("");
                            bilgi!("Köprü: '{ad}' cihazı bağlanmak istiyor; panelden onaylanmalı.");
                            let _ = self
                                .telegram
                                .sahibe_yaz(&format!("📷 Fotoğraf köprüsü: '{}' cihazı bağlanmak istiyor. Panel → Köprü'den onaylayabilirsin.", html_kacis(ad)))
                                .await;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Yeni dosyalar gelince (art arda gelenleri toplayıp) medya kütüphanesini tarar.
    async fn tarama_dongusu(&self) {
        loop {
            self.tara.notified().await;
            let son = tokio::time::Instant::now() + Duration::from_secs(60);
            // Dosyalar akarken 5 sn sessizlik ya da en çok 60 sn bekle.
            loop {
                match tokio::time::timeout(Duration::from_secs(5), self.tara.notified()).await {
                    Ok(_) if tokio::time::Instant::now() < son => continue,
                    _ => break,
                }
            }
            self.medya_tara().await;
        }
    }

    async fn medya_tara(&self) {
        let Some((prog, arg)) = self.ayar.tarama_komutu.split_first() else { return };
        let sonuc = tokio::time::timeout(
            Duration::from_secs(120),
            tokio::process::Command::new(prog).args(arg).stdin(std::process::Stdio::null()).output(),
        )
        .await;
        match sonuc {
            Ok(Ok(o)) if o.status.success() => {}
            Ok(Ok(o)) => uyari!("Köprü: medya taraması hata verdi: {}", String::from_utf8_lossy(&o.stderr).trim()),
            Ok(Err(e)) => uyari!("Köprü: medya taraması çalışmadı: {e}"),
            Err(_) => uyari!("Köprü: medya taraması 2 dakikada bitmedi"),
        }
    }

    /// Yarım saatte bir: hangi dosyalar Google'a yüklendi, süresi dolanları sil, boş alanı denetle.
    async fn kontrol_dongusu(&self) {
        // İlk kontrol açılıştan 90 sn sonra; panelden istenirse hemen.
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(90)) => {}
            _ = self.kontrol_et.notified() => {}
        }
        loop {
            if kilit(&self.secenek).aktif {
                self.kontrol().await;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1800)) => {}
                _ = self.kontrol_et.notified() => {}
            }
        }
    }

    async fn yukleme_durumlari(&self) -> Result<HashMap<String, bool>, String> {
        let hedef = self.ayar.hedef.to_string_lossy().into_owned();
        if hedef.contains('\'') {
            return Err("Köprü klasörünün adında ' olamaz".into());
        }
        let db = gphotos_db(&self.ayar.gphotos_klasoru).ok_or("Google Fotoğraflar veritabanı bulunamadı")?;
        let kopya = self.klasor.join("gp");
        let _ = std::fs::remove_dir_all(&kopya);
        std::fs::create_dir_all(&kopya).map_err(|e| e.to_string())?;
        let ad = db.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
        for ek in ["", "-wal", "-shm"] {
            let kaynak = db.with_file_name(format!("{ad}{ek}"));
            if kaynak.exists() {
                std::fs::copy(&kaynak, kopya.join(format!("{ad}{ek}"))).map_err(|e| format!("veritabanı kopyalanamadı: {e}"))?;
            }
        }
        let sorgu = format!(
            "SELECT l.filepath, EXISTS(SELECT 1 FROM remote_media r WHERE r.dedup_key = l.dedup_key) \
             FROM local_media l WHERE substr(l.filepath, 1, {}) = '{}/';",
            hedef.chars().count() + 1,
            hedef
        );
        let cikti = tokio::time::timeout(
            Duration::from_secs(60),
            tokio::process::Command::new(&self.ayar.sqlite).arg(kopya.join(&ad)).arg(sorgu).stdin(std::process::Stdio::null()).output(),
        )
        .await
        .map_err(|_| "sqlite3 1 dakikada bitmedi".to_string())?
        .map_err(|e| format!("sqlite3 çalışmadı: {e}"))?;
        let _ = std::fs::remove_dir_all(&kopya);
        if !cikti.status.success() {
            return Err(format!("Veritabanı okunamadı: {}", String::from_utf8_lossy(&cikti.stderr).trim()));
        }
        Ok(sorgu_coz(&String::from_utf8_lossy(&cikti.stdout)))
    }

    async fn kontrol(&self) {
        let s = kilit(&self.secenek).clone();
        match self.yukleme_durumlari().await {
            Ok(durumlar) => {
                let yuklenen = durumlar.values().filter(|b| **b).count() as u64;
                let mut silinen = 0u64;
                let mut bayt = 0u64;
                if s.sil_saat > 0 {
                    for p in silinecekler(&self.ayar.hedef, &durumlar, silme_esigi(s.sil_saat), SystemTime::now()) {
                        let boyut = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        if std::fs::remove_file(&p).is_ok() {
                            silinen += 1;
                            bayt += boyut;
                        }
                    }
                    if silinen > 0 {
                        bilgi!("Köprü: Google'a yüklenmiş {silinen} dosya telefondan silindi ({}).", crate::telegram::boyut_yaz(bayt));
                        self.medya_tara().await;
                    }
                }
                let mut d = kilit(&self.durum);
                d.yuklenen = yuklenen.saturating_sub(silinen);
                d.bekleyen = durumlar.len() as u64 - yuklenen;
                d.silinen_toplam += silinen;
                d.silinen_bayt += bayt;
                d.son_kontrol = Some(simdi());
                d.kontrol_hatasi = None;
            }
            Err(e) => {
                let mut d = kilit(&self.durum);
                if d.kontrol_hatasi.as_deref() != Some(e.as_str()) {
                    uyari!("Köprü: yükleme durumu okunamadı, hiçbir şey silinmedi: {e}");
                }
                d.son_kontrol = Some(simdi());
                d.kontrol_hatasi = Some(e);
            }
        }
        // Boş alan uyarısı (12 saatte en çok bir kez).
        if s.uyari_gb > 0 {
            if let Some(disk) = crate::web::disk_bilgisi(&self.ayar.hedef) {
                let esik = u64::from(s.uyari_gb) * 1024 * 1024 * 1024;
                let mut son = *kilit(&self.son_uyari);
                if disk.bos < esik && simdi().saturating_sub(son) > 12 * 3600 {
                    let metin = format!(
                        "⚠️ Fotoğraf köprüsü: telefonda {} boş yer kaldı. Google Fotoğraflar yüklemeyi bitirdikçe yer açılacak.",
                        crate::telegram::boyut_yaz(disk.bos)
                    );
                    uyari!("{metin}");
                    if self.telegram.sahibe_yaz(&metin).await {
                        son = simdi();
                        *kilit(&self.son_uyari) = son;
                    }
                }
            }
        }
    }
}

fn url_kodla(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn html_kacis(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Komut satırında `--home=<ev>` geçen (bizim Syncthing'imiz) süreçlerin pid'leri. Kendi süreci hariç.
fn eski_syncthing_pidleri(proc_kok: &Path, ev: &Path) -> Vec<i32> {
    let aranan = format!("--home={}", ev.display());
    let ben = std::process::id() as i32;
    let mut pidler = Vec::new();
    let Ok(girdiler) = std::fs::read_dir(proc_kok) else { return pidler };
    for g in girdiler.flatten() {
        let Some(pid) = g.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
        if pid == ben {
            continue;
        }
        let Ok(satir) = std::fs::read(g.path().join("cmdline")) else { continue };
        if satir.split(|b| *b == 0).any(|a| a == aranan.as_bytes()) {
            pidler.push(pid);
        }
    }
    pidler
}

/// Önceki çalışmadan kalan Syncthing süreçlerini SIGKILL ile kapatır; kaç tane bulduğunu döndürür.
fn eski_surecleri_kapat(proc_kok: &Path, ev: &Path) -> usize {
    let pidler = eski_syncthing_pidleri(proc_kok, ev);
    #[cfg(unix)]
    for pid in &pidler {
        unsafe {
            libc::kill(*pid, libc::SIGKILL);
        }
    }
    pidler.len()
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn eski_syncthing_bulma() {
        let d = tempfile::tempdir().unwrap();
        let ev = Path::new("/data/adb/redmi-sunucu/kopru/syncthing");
        let yaz = |pid: &str, cmd: &[&str]| {
            std::fs::create_dir_all(d.path().join(pid)).unwrap();
            std::fs::write(d.path().join(pid).join("cmdline"), cmd.join("\0") + "\0").unwrap();
        };
        yaz("101", &["/m/ek/syncthing", "serve", "--home=/data/adb/redmi-sunucu/kopru/syncthing", "--no-browser"]);
        yaz("102", &["/m/ek/syncthing", "serve", "--home=/baska/yer"]);
        yaz("103", &["sh", "-c", "grep --home=/data/adb/redmi-sunucu/kopru/syncthing x"]);
        yaz("self", &["--home=/data/adb/redmi-sunucu/kopru/syncthing"]);
        std::fs::create_dir_all(d.path().join("104")).unwrap(); // cmdline yok (çekirdek süreci gibi)
        let mut p = eski_syncthing_pidleri(d.path(), ev);
        p.sort();
        assert_eq!(p, vec![101]);
    }

    #[test]
    fn kimlik() {
        let id = "4khzgvw-zw4izhl-arqsj4a-dzifto5-ss3fp5r-pabqm2h-tcy2t5n-6h477ag";
        assert_eq!(cihaz_id_duzelt(id).unwrap(), "4KHZGVW-ZW4IZHL-ARQSJ4A-DZIFTO5-SS3FP5R-PABQM2H-TCY2T5N-6H477AG");
        assert_eq!(cihaz_id_duzelt(" 4KHZGVWZW4IZHLARQSJ4ADZIFTO5SS3FP5RPABQM2HTCY2T5N6H477AG ").unwrap().len(), 63);
        assert!(cihaz_id_duzelt("kisa").is_none());
        assert!(cihaz_id_duzelt("4KHZGVW-ZW4IZHL-ARQSJ4A-DZIFTO5-SS3FP5R-PABQM2H-TCY2T5N-6H477A1").is_none()); // 1 base32 değil
    }

    #[test]
    fn klasor_adlari() {
        assert_eq!(temiz_ad("Mehmet'in PC/../x"), "Mehmet_in PC_.._x");
        assert_eq!(temiz_ad("  ..gizli"), "gizli");
        assert_eq!(temiz_ad("Çiçek Ğ"), "Çiçek Ğ");
        assert_eq!(temiz_ad(""), "Cihaz");
        let h = Path::new("/k");
        let mut k = HashSet::new();
        assert_eq!(klasor_yolu(h, "PC", "Resimler", &k), PathBuf::from("/k/PC - Resimler"));
        assert_eq!(klasor_yolu(h, "Telefon", "", &k), PathBuf::from("/k/Telefon"));
        k.insert(PathBuf::from("/k/PC - Resimler"));
        assert_eq!(klasor_yolu(h, "PC", "Resimler", &k), PathBuf::from("/k/PC - Resimler 2"));
    }

    #[test]
    fn veritabani_secimi() {
        let d = tempfile::tempdir().unwrap();
        for a in ["gphotos-1.db", "gphotos44.db-wal", "baska.db", "gphotos44.db"] {
            std::fs::write(d.path().join(a), "x").unwrap();
        }
        assert_eq!(gphotos_db(d.path()).unwrap().file_name().unwrap(), "gphotos44.db");
        let bos = tempfile::tempdir().unwrap();
        assert!(gphotos_db(bos.path()).is_none());
    }

    #[test]
    fn silme_karari() {
        let d = tempfile::tempdir().unwrap();
        let hedef = d.path().join("Kopru");
        std::fs::create_dir_all(hedef.join("PC")).unwrap();
        let yuklenmis = hedef.join("PC/a.jpg");
        let yuklenmemis = hedef.join("PC/b.jpg");
        let disarda = d.path().join("dis.jpg");
        for p in [&yuklenmis, &yuklenmemis, &disarda] {
            std::fs::write(p, "x").unwrap();
        }
        let cikti = format!(
            "{}|1\n{}|0\n{}|1\n{}/PC/../../dis.jpg|1\n{}/PC/yok.jpg|1\n",
            yuklenmis.display(),
            yuklenmemis.display(),
            disarda.display(),
            hedef.display(),
            hedef.display()
        );
        let durum = sorgu_coz(&cikti);
        assert_eq!(durum.len(), 5);
        // Yeni dosya: 24 saat dolmadı, silinmez.
        assert!(silinecekler(&hedef, &durum, Duration::from_secs(24 * 3600), SystemTime::now()).is_empty());
        // 25 saat sonra: yalnız yüklenmiş ve klasör içindeki dosya.
        let sonra = SystemTime::now() + Duration::from_secs(25 * 3600);
        assert_eq!(silinecekler(&hedef, &durum, Duration::from_secs(24 * 3600), sonra), vec![yuklenmis.clone()]);
        // Eşik 0 saat: yüklenen hemen silinir (panelde 0 "silme" demektir; kontrol() o zaman bunu hiç çağırmaz).
        assert_eq!(silinecekler(&hedef, &durum, Duration::ZERO, SystemTime::now()), vec![yuklenmis.clone()]);
        // Eski tarihli fotoğraf (Syncthing kaynağın tarihini korur) yeni gelmişse yine beklenir.
        let eski = SystemTime::now() - Duration::from_secs(400 * 24 * 3600);
        std::fs::File::options().write(true).open(&yuklenmis).unwrap().set_modified(eski).unwrap();
        #[cfg(unix)]
        assert!(silinecekler(&hedef, &durum, Duration::from_secs(24 * 3600), SystemTime::now()).is_empty());
    }

    #[test]
    fn kodlama() {
        assert_eq!(url_kodla("kopru-pc"), "kopru-pc");
        assert_eq!(url_kodla("a b/ç"), "a%20b%2F%C3%A7");
    }
}
