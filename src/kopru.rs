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

/// Beyin modülünün Syncthing klasör kimliği (köprü bu klasöre dokunmaz).
pub const BEYIN_KLASORU: &str = "beyin";

/// Beyin klasörünün Syncthing ayarı: iki yönlü, 30 gün kademeli sürüm geçmişi.
pub fn beyin_klasor_ayari(yol: &Path, cihaz: &str) -> Value {
    json!({
        "id": BEYIN_KLASORU, "label": "Beyin", "path": yol, "type": "sendreceive",
        "devices": [{ "deviceID": cihaz }], "fsWatcherEnabled": true, "fsWatcherDelayS": 5, "rescanIntervalS": 300,
        "ignorePerms": true, "maxConflicts": 10,
        "versioning": { "type": "staggered", "params": { "maxAge": "2592000", "cleanInterval": "3600" }, "cleanupIntervalS": 3600 },
    })
}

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
    /// Dosyalar Google'a yüklenince Telegram'dan haber ver.
    pub bildir_yuklendi: bool,
    /// Telefona gelen dosya bu kadar dakikada yüklenmezse uyar (0 = uyarma).
    pub takilma_dk: u32,
    /// Kotadan düşülen en son yüklemenin anı (ms); bundan yenisi görülünce bir kez uyarılır.
    pub kota_uyari_ms: u64,
    /// İkinci kopya: bu cihaz (genelde bilgisayar) bir dosyayı almadan o dosya telefondan silinmez. Boş = kapalı.
    pub kopya_cihaz: String,
    /// Telefonda her zaman boş kalacak yer (GB). Syncthing bu sınırda almayı durdurur (minDiskFree);
    /// yer bunun iki katının altına inince Google'a yüklenmiş dosyalar beklemeden silinir. 0 = Syncthing varsayılanı (%1).
    pub yedek_gb: u32,
}

impl Default for KopruSecenek {
    fn default() -> Self {
        KopruSecenek {
            aktif: false,
            sil_saat: 24,
            uyari_gb: 5,
            api_anahtari: String::new(),
            bildir_yuklendi: true,
            takilma_dk: 30,
            kota_uyari_ms: 0,
            kopya_cihaz: String::new(),
            yedek_gb: 10,
        }
    }
}

/// Panelden gelen köprü ayarı. Verilmeyen isteğe bağlı alanlar değişmez (eski panel sürümleri bozmasın).
#[derive(Debug, Deserialize)]
pub struct SecenekIstek {
    pub aktif: bool,
    pub sil_saat: u32,
    pub uyari_gb: u32,
    #[serde(default)]
    pub bildir_yuklendi: Option<bool>,
    #[serde(default)]
    pub takilma_dk: Option<u32>,
    /// İkinci kopya cihazının kimliği ("" = kapalı).
    #[serde(default)]
    pub kopya_cihaz: Option<String>,
    /// Telefonda boş bırakılacak yer (GB).
    #[serde(default)]
    pub yedek_gb: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GelenDosya {
    pub ad: String,
    pub klasor: String,
    pub zaman: u64,
}

/// Şu an gelen bir dosya (Syncthing DownloadProgress olayından).
#[derive(Debug, Clone, Serialize)]
pub struct Aktarim {
    pub klasor: String,
    pub ad: String,
    pub toplam: u64,
    pub inen: u64,
    /// bayt/sn (ilk ölçümde yok).
    pub hiz: Option<u64>,
}

/// Köprüdeki bir dosyanın geçmişi: geldi → Google gördü → yüklendi → silindi.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DosyaKaydi {
    /// Telefondaki tam yol (anahtar).
    pub yol: String,
    /// Köprü klasörünün adı (ör. "DESKTOP - Yedekleme Kanalı").
    pub klasor: String,
    /// Klasörün içindeki yol.
    pub ad: String,
    pub boyut: u64,
    pub geldi: u64,
    /// Google Fotoğraflar dosyayı listesine aldı (sunucunun ilk gördüğü an).
    pub gordu: Option<u64>,
    /// Buluta yüklendi (Google'ın kendi kaydındaki zaman).
    pub yuklendi: Option<u64>,
    pub silindi: Option<u64>,
    /// kopru | alan | kaynak | elle
    pub neden: String,
    /// Takılma uyarısı gönderildi.
    pub uyarildi: bool,
    /// "Yüklendi" bildirimi gönderildi ya da gerekmiyor.
    pub bildirildi: bool,
}

/// En çok bu kadar kayıt tutulur; fazlası en eski silinmişlerden atılır.
const GECMIS_SINIRI: usize = 1500;

/// Google Fotoğraflar'ın yedeklediği türler (köprüde yalnız bunlar izlenir).
const MEDYA_UZANTILARI: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "bmp", "dng", "raw", "cr2", "nef", "arw", "orf", "rw2", "avif",
    "mp4", "mov", "m4v", "3gp", "3g2", "mkv", "webm", "avi", "mts", "m2ts", "ts", "wmv", "mpg", "mpeg",
];

pub fn medya_mi(yol: &Path) -> bool {
    yol.extension().and_then(|e| e.to_str()).map(|e| MEDYA_UZANTILARI.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

/// Hedefin altındaki medya dosyaları (gizli klasör ve dosyalar, Syncthing'in geçici dosyaları hariç):
/// (tam yol, boyut, geliş zamanı).
pub fn medya_dosyalari(hedef: &Path) -> Vec<(PathBuf, u64, u64)> {
    let mut sonuc = Vec::new();
    let mut yigin = vec![hedef.to_path_buf()];
    while let Some(k) = yigin.pop() {
        let Ok(girdiler) = std::fs::read_dir(&k) else { continue };
        for g in girdiler.flatten() {
            if g.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(m) = g.metadata() else { continue };
            let p = g.path();
            if m.is_dir() {
                yigin.push(p);
            } else if m.is_file() && medya_mi(&p) {
                let z = gelis_zamani(&m).and_then(|z| z.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                sonuc.push((p, m.len(), z));
            }
        }
    }
    sonuc
}

/// Tam yolu (klasör, klasör içindeki yol) olarak böler.
fn yolu_bol(hedef: &Path, yol: &Path) -> (String, String) {
    let Ok(goreli) = yol.strip_prefix(hedef) else { return (String::new(), yol.to_string_lossy().into_owned()) };
    let mut p = goreli.components();
    let klasor = p.next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    let ad = p.as_path().to_string_lossy().into_owned();
    if ad.is_empty() { (String::new(), klasor) } else { (klasor, ad) }
}

pub fn sure_yaz(sn: u64) -> String {
    match sn {
        0..=59 => tf!("{sn} sn", "{sn} s"),
        60..=3599 => {
            let (d, s) = (sn / 60, sn % 60);
            if s == 0 || d >= 10 { tf!("{d} dk", "{d} min") } else { tf!("{d} dk {s} sn", "{d} min {s} s") }
        }
        3600..=86399 => {
            let (sa, d) = (sn / 3600, (sn % 3600) / 60);
            if d == 0 { tf!("{sa} sa", "{sa} h") } else { tf!("{sa} sa {d} dk", "{sa} h {d} min") }
        }
        _ => tf!("{} gün", "{} days", sn / 86400),
    }
}

/// "Yüklendi" Telegram mesajı.
pub fn yuklendi_mesaji(dosyalar: &[&DosyaKaydi]) -> String {
    if dosyalar.len() <= 3 {
        let satirlar: Vec<String> = dosyalar
            .iter()
            .map(|k| {
                let sure = k.yuklendi.map(|y| tf!(", gelişten {} sonra", ", {} after arrival", sure_yaz(y.saturating_sub(k.geldi)))).unwrap_or_default();
                format!("• {} ({}{sure})", html_kacis(&k.ad), crate::telegram::boyut_yaz(k.boyut))
            })
            .collect();
        tf!("✅ Google Fotoğraflar'a yüklendi:\n{}", "✅ Uploaded to Google Photos:\n{}", satirlar.join("\n"))
    } else {
        let toplam: u64 = dosyalar.iter().map(|k| k.boyut).sum();
        tf!("✅ {} dosya Google Fotoğraflar'a yüklendi ({}).", "✅ {} files uploaded to Google Photos ({}).", dosyalar.len(), crate::telegram::boyut_yaz(toplam))
    }
}

/// Takılma uyarısı Telegram mesajı.
pub fn takilma_mesaji(dosyalar: &[&DosyaKaydi], dk: u32) -> String {
    let ornek: Vec<String> = dosyalar.iter().take(5).map(|k| format!("• {}", html_kacis(&k.ad))).collect();
    let fazla = if dosyalar.len() > 5 { tf!("\n… ve {} dosya daha", "\n… and {} more files", dosyalar.len() - 5) } else { String::new() };
    let gordu = dosyalar.iter().filter(|k| k.gordu.is_some()).count();
    let ipucu = if gordu == 0 {
        t!("Google Fotoğraflar bu dosyaları henüz görmedi (medya taraması?).", "Google Photos has not seen these files yet (media scan?).")
    } else {
        t!("Google Fotoğraflar dosyaları gördü ama yüklemedi: yedekleme açık mı, internet var mı?", "Google Photos saw the files but did not upload them: is backup on, is there internet?")
    };
    tf!("⏳ Fotoğraf köprüsü: {} dosya {} dakikadır Google'a yüklenmedi.\n{}{fazla}\n{ipucu}", "⏳ Photo bridge: {} files have not been uploaded to Google for {} minutes.\n{}{fazla}\n{ipucu}",
        dosyalar.len(),
        dk,
        ornek.join("\n")
    )
}

/// Silinme nedeninin paneldeki metni.
pub fn neden_metni(neden: &str) -> &'static str {
    match neden {
        "kopru" => t!("Köprü sildi (yüklendikten sonra süre doldu)", "Deleted by the bridge (time ran out after upload)"),
        "alan" => t!("Telefonda silindi, yedeği Google'da (ör. Fotoğraflar → Alanı boşalt)", "Deleted on the phone, backup is in Google (e.g. Photos → Free up space)"),
        "kaynak" => t!("Gönderen cihazda silindiği için silindi", "Deleted because it was deleted on the sending device"),
        "elle" => t!("Telefonda silindi, Google'a yüklenmemişti", "Deleted on the phone, it had not been uploaded to Google"),
        _ => "",
    }
}

/// Google veritabanından okunanlar.
#[derive(Debug, Default)]
pub struct YuklemeBilgisi {
    /// Köprüdeki yol → (yüklendi mi, yükleme zamanı sn).
    pub yerel: HashMap<String, (bool, Option<u64>)>,
    /// (dosya adı, boyut) → yükleme zamanı sn: telefondan kaybolan dosyalar için bulut kaydı.
    pub uzak: HashMap<(String, u64), u64>,
    /// Sınırsız yedekleme bekçisi (sütun yoksa None).
    pub kota: Option<KotaBilgisi>,
}

/// Google Fotoğraflar'ın yüklemeleri kotadan düşüp düşmediği.
/// remote_media.quota_charged_bytes: sınırsız yedeklemede 0; hak kapanırsa dosya boyutu kadar olur.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct KotaBilgisi {
    /// Son 7 günde yüklenen dosya sayısı.
    pub yuklenen_7g: u64,
    /// Bunlardan kotadan düşülenler.
    pub ucretli_7g: u64,
    pub ucretli_bayt_7g: u64,
    /// Kotadan düşülen en son yüklemenin anı (ms, 0 = yok).
    pub son_ucretli_ms: u64,
    /// Google hesabının kota bilgisi (Fotoğraflar uygulamasının ayar dosyasından; yoksa None).
    pub fotograf_kullanim: Option<u64>,
    pub hesap_kullanim: Option<u64>,
    pub hesap_limit: Option<u64>,
}

impl KotaBilgisi {
    /// Sınırsız yedekleme çalışıyor mu: son 7 günde kotadan düşülen yükleme yok.
    pub fn sinirsiz(&self) -> bool {
        self.ucretli_7g == 0
    }
}

/// `Q|<yüklenen>|<ücretli>|<ücretli bayt>|<son ücretli ms>` satırını çözer.
pub fn kota_coz(cikti: &str) -> Option<KotaBilgisi> {
    let l = cikti.lines().map(|l| l.trim_end_matches('\r')).find(|l| l.starts_with("Q|"))?;
    let p: Vec<u64> = l[2..].split('|').map(|x| x.trim().parse().unwrap_or(0)).collect();
    (p.len() == 4).then(|| KotaBilgisi { yuklenen_7g: p[0], ucretli_7g: p[1], ucretli_bayt_7g: p[2], son_ucretli_ms: p[3], ..Default::default() })
}

/// Google Fotoğraflar'ın accounts.xml'inden kota değerlerini okur (yalnız bu üç anahtar; başka hesap bilgisi okunmaz).
/// Birden çok hesap varsa en çok Fotoğraflar kotası kullananınki alınır.
pub fn hesap_kotasi(xml: &str) -> (Option<u64>, Option<u64>, Option<u64>) {
    let mut hesaplar: HashMap<String, [Option<u64>; 3]> = HashMap::new();
    for (i, anahtar) in ["photos_storage_quota_usage", "storage_quota_usage", "storage_quota_limit"].iter().enumerate() {
        let iz = format!("cloudstorage.quota.{anahtar}\" value=\"");
        let mut kalan = xml;
        while let Some(k) = kalan.find(&iz) {
            let once = &kalan[..k];
            let on_ek = once.rsplit("name=\"").next().unwrap_or("").split('.').next().unwrap_or("").to_string();
            let son = &kalan[k + iz.len()..];
            let deger = son.split('"').next().and_then(|d| d.parse::<u64>().ok());
            hesaplar.entry(on_ek).or_default()[i] = deger;
            kalan = son;
        }
    }
    hesaplar
        .into_values()
        .max_by_key(|h| (h[0].unwrap_or(0), h[2].unwrap_or(0)))
        .map(|h| (h[0], h[1], h[2]))
        .unwrap_or((None, None, None))
}

pub fn kota_mesaji(k: &KotaBilgisi) -> String {
    tf!("⚠️ Google Fotoğraflar artık yüklemeleri kotandan düşüyor: son 7 günde {} dosya, {}. Sınırsız yedekleme kapanmış olabilir.\n\
         Köprü çalışmaya devam ediyor; yüklenenler hesabındaki alanı dolduracak. Durdurmak istersen panelden köprüyü kapat.", "⚠️ Google Photos now counts uploads against your storage: {} files in the last 7 days, {}. Unlimited backup may have ended.\nThe bridge keeps working; uploads will fill your account storage. If you want to stop it, turn the bridge off in the panel.",
        k.ucretli_7g,
        crate::telegram::boyut_yaz(k.ucretli_bayt_7g)
    )
}

#[derive(Default)]
struct Gecmis {
    kayitlar: HashMap<String, DosyaKaydi>,
    degisti: bool,
    /// gecmis.json yoktu: ilk turda bulunan dosyalar için "yüklendi" bildirimi gönderilmez.
    ilk_tur: bool,
    /// Bildirilmeyi bekleyenlerin en eskisi ne zaman yüklendi (toplu mesaj için).
    bekleyen_bildirim_basi: Option<u64>,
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
    /// Şu an gelen dosyalar.
    pub aktarim: Vec<Aktarim>,
    /// Sınırsız yedekleme bekçisi.
    pub kota: Option<KotaBilgisi>,
    /// İkinci kopya durumu (açıksa).
    pub kopya: Option<KopyaDurum>,
}

/// İkinci kopya cihazının durumu.
#[derive(Debug, Clone, Default, Serialize)]
pub struct KopyaDurum {
    pub cihaz: String,
    /// Telefonda olup kopya cihazının henüz almadığı dosyalar (bunlar silinmez).
    pub bekleyen: u64,
    pub bekleyen_bayt: u64,
    /// Kopya durumu öğrenilemedi: hiçbir şey silinmiyor.
    pub hata: Option<String>,
}

/// /rest/db/remoteneed yanıtındaki dosya adları ve boyutları (silinmiş kayıtlar hariç).
pub fn remoteneed_coz(v: &Value) -> Vec<(String, u64)> {
    ["files", "progress", "queued", "rest"]
        .iter()
        .flat_map(|a| v[*a].as_array().into_iter().flatten())
        .filter(|f| f["deleted"].as_bool() != Some(true))
        .filter_map(|f| Some((f["name"].as_str()?.to_string(), f["size"].as_u64().unwrap_or(0))))
        .collect()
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
    gecmis: Arc<Mutex<Gecmis>>,
    /// DownloadProgress hız hesabı: "klasör/dosya" → (an, inen bayt).
    onceki_ilerleme: Arc<Mutex<HashMap<String, (std::time::Instant, u64)>>>,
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
    if t.is_empty() { t!("Cihaz", "Device").into() } else { t }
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

/// sqlite3 çıktısını çözer. Satırlar:
///   `L|<0/1 yüklendi>|<yükleme ms>|<yol>`  köprüdeki dosyalar
///   `R|<yükleme ms>|<boyut>|<dosya adı>`   bulutta olan, telefondan kaybolmuş dosyalar
/// Yol en sonda olduğu için içinde | geçebilir.
pub fn sorgu_coz(cikti: &str) -> YuklemeBilgisi {
    let mut b = YuklemeBilgisi::default();
    let ms_sn = |s: &str| s.trim().parse::<u64>().ok().filter(|m| *m > 0).map(|m| m / 1000);
    for l in cikti.lines() {
        let l = l.trim_end_matches('\r');
        let p: Vec<&str> = l.splitn(4, '|').collect();
        if p.len() != 4 {
            continue;
        }
        match p[0] {
            "L" => {
                b.yerel.insert(p[3].to_string(), (p[1].trim() == "1", ms_sn(p[2])));
            }
            "R" => {
                if let (Some(ts), Ok(boyut)) = (ms_sn(p[1]), p[2].trim().parse::<u64>()) {
                    b.uzak.insert((p[3].to_string(), boyut), ts);
                }
            }
            _ => {}
        }
    }
    b
}

fn sql_metin(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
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

/// Köprü klasörlerinin Syncthing ayarı: boş yer sınırı ve sıralı (alfabetik) çekme.
/// Sıralı çekmede klasörler ve alt klasörler sırayla tamamlanır; büyük arşiv karışık sırada gelmez.
pub fn klasor_ayari(yedek_gb: u32) -> Value {
    let yer = if yedek_gb == 0 { json!({ "value": 1, "unit": "%" }) } else { json!({ "value": yedek_gb, "unit": "GB" }) };
    json!({ "minDiskFree": yer, "order": "alphabetic" })
}

/// Yer dar mı: boş yer, ayrılan yedeğin iki katından azsa (yedek 0 ise 4 GB) yüklenmiş dosyalar beklemeden silinir.
/// GB, Syncthing'deki gibi 10^9 bayttır.
pub fn yer_dar(bos: u64, yedek_gb: u32) -> bool {
    let yedek = if yedek_gb == 0 { 2 } else { u64::from(yedek_gb) };
    bos < yedek * 2 * 1_000_000_000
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
        _ => return Err(t!("bilinmeyen yöntem", "unknown method").into()),
    };
    let mut y = sonuc.map_err(|e| tf!("Syncthing'e ulaşılamadı: {e}", "Could not reach Syncthing: {e}"))?;
    let kod = y.status().as_u16();
    let metin = y.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().unwrap_or_default();
    if !(200..300).contains(&kod) {
        return Err(format!("Syncthing {kod}: {}", metin.trim().chars().take(200).collect::<String>()));
    }
    if metin.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&metin).map_err(|e| tf!("Syncthing yanıtı okunamadı: {e}", "Could not read Syncthing's reply: {e}"))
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
        let gecmis = match std::fs::read_to_string(klasor.join("gecmis.json")) {
            Ok(s) => {
                let liste: Vec<DosyaKaydi> = serde_json::from_str(&s).unwrap_or_default();
                Gecmis { kayitlar: liste.into_iter().map(|k| (k.yol.clone(), k)).collect(), ..Default::default() }
            }
            Err(_) => Gecmis { ilk_tur: true, ..Default::default() },
        };
        let k = Kopru {
            gecmis: Arc::new(Mutex::new(gecmis)),
            onceki_ilerleme: Arc::new(Mutex::new(HashMap::new())),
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

    fn gecmis_kaydet(&self) {
        let liste: Vec<DosyaKaydi> = {
            let mut g = kilit(&self.gecmis);
            if !g.degisti {
                return;
            }
            g.degisti = false;
            // Sınırı aşınca önce en eski silinmişler, sonra en eskiler atılır.
            if g.kayitlar.len() > GECMIS_SINIRI {
                let mut sira: Vec<(bool, u64, String)> =
                    g.kayitlar.values().map(|k| (k.silindi.is_none(), k.geldi, k.yol.clone())).collect();
                sira.sort();
                let fazla = g.kayitlar.len() - GECMIS_SINIRI;
                for (_, _, yol) in sira.into_iter().take(fazla) {
                    g.kayitlar.remove(&yol);
                }
            }
            g.kayitlar.values().cloned().collect()
        };
        let yol = self.klasor.join("gecmis.json");
        let gecici = yol.with_extension("yeni");
        if std::fs::write(&gecici, serde_json::to_string(&liste).unwrap_or_default()).and_then(|_| std::fs::rename(&gecici, &yol)).is_err() {
            uyari!("Köprü: {} yazılamadı", yol.display());
        }
    }

    /// Takip edilmesi gereken (yüklenmemiş, silinmemiş, son 2 günde gelmiş) dosya ya da süren aktarım var mı:
    /// varsa kontrol dakikada bir yapılır.
    fn izlenen_var(&self) -> bool {
        if !kilit(&self.durum).aktarim.is_empty() {
            return true;
        }
        let sinir = simdi().saturating_sub(2 * 86400);
        kilit(&self.gecmis).kayitlar.values().any(|k| k.silindi.is_none() && k.yuklendi.is_none() && k.geldi >= sinir)
    }

    fn durum_ayarla(&self, d: &str, aciklama: impl Into<String>) {
        let mut x = kilit(&self.durum);
        x.durum = d.into();
        x.aciklama = aciklama.into();
    }

    pub fn calisiyor(&self) -> bool {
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
        let gecmis: Vec<Value> = {
            let g = kilit(&self.gecmis);
            let mut l: Vec<&DosyaKaydi> = g.kayitlar.values().collect();
            l.sort_by(|a, b| b.geldi.cmp(&a.geldi).then_with(|| a.ad.cmp(&b.ad)));
            let esik = silme_esigi(s.sil_saat).as_secs();
            let takilma = u64::from(s.takilma_dk) * 60;
            let su_an = simdi();
            l.into_iter()
                .take(200)
                .map(|k| {
                    let mut v = serde_json::to_value(k).unwrap_or(Value::Null);
                    if k.silindi.is_none() && k.yuklendi.is_some() && s.sil_saat > 0 {
                        v["sil_zamani"] = json!(k.geldi + esik);
                    }
                    v["takildi"] = json!(k.silindi.is_none() && k.yuklendi.is_none() && takilma > 0 && su_an.saturating_sub(k.geldi) >= takilma);
                    v["neden_metni"] = json!(neden_metni(&k.neden));
                    v
                })
                .collect()
        };
        let mut v = json!({
            "secenek": { "aktif": s.aktif, "sil_saat": s.sil_saat, "uyari_gb": s.uyari_gb, "bildir_yuklendi": s.bildir_yuklendi, "takilma_dk": s.takilma_dk, "kopya_cihaz": s.kopya_cihaz, "yedek_gb": s.yedek_gb },
            "gecmis": gecmis,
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
            if id == BEYIN_KLASORU {
                continue; // Beyin kartında gösterilir.
            }
            let d = self.st("GET", &format!("/rest/db/status?folder={}", url_kodla(id)), None).await.unwrap_or(Value::Null);
            let kimden: Vec<String> = k["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x["deviceID"].as_str())
                .filter(|x| *x != benim)
                .map(|x| adlar.get(x).cloned().unwrap_or_else(|| x.chars().take(7).collect()))
                .collect();
            // Boş yer sınırına takılan dosyalar Syncthing'in klasör hatalarında "insufficient space" olarak görünür.
            let yer_bekliyor = d["needFiles"].as_u64().unwrap_or(0) > 0
                && self
                    .st("GET", &format!("/rest/folder/errors?folder={}", url_kodla(id)), None)
                    .await
                    .ok()
                    .and_then(|h| h["errors"].as_array().map(|l| l.iter().any(|e| e["error"].as_str().is_some_and(|m| m.contains("insufficient space")))))
                    .unwrap_or(false);
            kl.push(json!({
                "yer_bekliyor": yer_bekliyor,
                "id": id, "etiket": k["label"], "yol": k["path"], "tur": k["type"], "kimden": kimden,
                "dosya": d["localFiles"], "bayt": d["localBytes"], "durum": d["state"],
                "eksik": d["needFiles"], "eksik_bayt": d["needBytes"], "toplam_bayt": d["globalBytes"],
                "yer_siniri": k["minDiskFree"], "sira": k["order"],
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

    /// `bildir_yuklendi` ve `takilma_dk` verilmezse eski değerler kalır.
    pub fn secenek_degistir(&self, i: SecenekIstek) -> Result<(), String> {
        let SecenekIstek { aktif, sil_saat, uyari_gb, bildir_yuklendi, takilma_dk, kopya_cihaz, yedek_gb } = i;
        let kopya_cihaz = kopya_cihaz.as_deref();
        if sil_saat > 24 * 365 || uyari_gb > 1000 || takilma_dk.unwrap_or(0) > 7 * 24 * 60 || yedek_gb.unwrap_or(0) > 100_000 {
            return Err(t!("Değer çok büyük.", "The value is too large.").into());
        }
        let kopya = match kopya_cihaz.map(str::trim) {
            None => None,
            Some("") => Some(String::new()),
            Some(k) => Some(cihaz_id_duzelt(k).ok_or(t!("İkinci kopya cihazı hatalı.", "The second-copy device is wrong."))?),
        };
        let mut s = kilit(&self.secenek);
        let degisti = s.aktif != aktif;
        s.aktif = aktif;
        s.sil_saat = sil_saat;
        s.uyari_gb = uyari_gb;
        if let Some(b) = bildir_yuklendi {
            s.bildir_yuklendi = b;
        }
        if let Some(t) = takilma_dk {
            s.takilma_dk = t;
        }
        let kopya_degisti = kopya.as_ref().is_some_and(|k| *k != s.kopya_cihaz);
        if let Some(k) = kopya {
            s.kopya_cihaz = k;
        }
        let yedek_degisti = yedek_gb.is_some_and(|y| y != s.yedek_gb);
        if let Some(y) = yedek_gb {
            s.yedek_gb = y;
        }
        let (b, t, y) = (s.bildir_yuklendi, s.takilma_dk, s.yedek_gb);
        let kopya_kisa: String = if s.kopya_cihaz.is_empty() { t!("kapalı", "off").into() } else { s.kopya_cihaz.chars().take(7).collect() };
        drop(s);
        self.secenek_kaydet();
        bilgi!("Köprü ayarları değişti (açık: {aktif}, silme: {sil_saat} saat, uyarı: {uyari_gb} GB, yüklendi bildirimi: {b}, takılma: {t} dk, ikinci kopya: {kopya_kisa}, boş bırakılacak yer: {y} GB).");
        if yedek_degisti && self.calisiyor() {
            let k = self.clone();
            tokio::spawn(async move {
                let _ = k.klasorleri_ayarla().await;
            });
        }
        if kopya_degisti {
            kilit(&self.durum).kopya = None;
            self.kontrol_et.notify_one();
        }
        if degisti {
            self.yeniden.notify_one();
        }
        Ok(())
    }

    /// Cihaz ekler ya da bekleyen bağlantı isteğini onaylar. Paylaştığı klasörler kendiliğinden kabul edilir.
    pub async fn cihaz_ekle(&self, id: &str, ad: &str) -> Result<(), String> {
        if !self.calisiyor() {
            return Err(t!("Köprü çalışmıyor; önce aç.", "The bridge is not running; turn it on first.").into());
        }
        let id = cihaz_id_duzelt(id).ok_or(t!("Cihaz kimliği hatalı. Syncthing'deki 7'şerli 8 gruptan oluşan kimliği yapıştır.", "Wrong device ID. Paste the ID from Syncthing (8 groups of 7 characters)."))?;
        if id == kilit(&self.durum).cihaz_id {
            return Err(t!("Bu, telefonun kendi kimliği. Bilgisayarın ya da diğer telefonun kimliğini gir.", "This is the phone's own ID. Enter the ID of the computer or the other phone.").into());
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
        let id = cihaz_id_duzelt(id).ok_or(t!("Cihaz kimliği hatalı.", "Wrong device ID."))?;
        let benim = kilit(&self.durum).cihaz_id.clone();
        let klasorler = self.st("GET", "/rest/config/folders", None).await?;
        for k in klasorler.as_array().into_iter().flatten() {
            let digerleri: Vec<&str> =
                k["devices"].as_array().into_iter().flatten().filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != benim).collect();
            if digerleri == [id.as_str()] && k["id"] != BEYIN_KLASORU {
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
        let id = cihaz_id_duzelt(id).ok_or(t!("Cihaz kimliği hatalı.", "Wrong device ID."))?;
        self.st("DELETE", &format!("/rest/cluster/pending/devices?device={id}"), None).await.map(|_| ())
    }

    /// İkinci kopya cihazını köprü klasörlerine ortak yapar ve o cihazın henüz almadığı dosyaları
    /// (telefondaki tam yol → boyut) döndürür. Hata olursa çağıran hiçbir şey silmemeli.
    async fn kopya_eksikleri(&self, cihaz: &str) -> Result<HashMap<String, u64>, String> {
        let klasorler = self.st("GET", "/rest/config/folders", None).await?;
        let mut eksik = HashMap::new();
        for k in klasorler.as_array().into_iter().flatten() {
            let (Some(id), Some(yol)) = (k["id"].as_str(), k["path"].as_str()) else { continue };
            if !Path::new(yol).starts_with(&self.ayar.hedef) {
                continue;
            }
            let mut cihazlar: Vec<Value> = k["devices"].as_array().cloned().unwrap_or_default();
            if !cihazlar.iter().any(|d| d["deviceID"].as_str() == Some(cihaz)) {
                cihazlar.push(json!({ "deviceID": cihaz }));
                self.st("PATCH", &format!("/rest/config/folders/{}", url_kodla(id)), Some(json!({ "devices": cihazlar }))).await?;
                bilgi!("Köprü: '{}' klasörü ikinci kopya için {} ile paylaşıldı.", k["label"].as_str().unwrap_or(id), &cihaz[..7]);
            }
            for sayfa in 1..=200 {
                let v = self
                    .st("GET", &format!("/rest/db/remoteneed?folder={}&device={cihaz}&page={sayfa}&perpage=1000", url_kodla(id)), None)
                    .await?;
                let l = remoteneed_coz(&v);
                let n = l.len();
                for (ad, boyut) in l {
                    eksik.insert(Path::new(yol).join(ad).to_string_lossy().into_owned(), boyut);
                }
                if n < 1000 {
                    break;
                }
            }
        }
        Ok(eksik)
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
            // Beyin klasörünü beyin modülü kurar (iki yönlü); köprü onu "yalnızca al" diye kabul etmemeli.
            if mevcut_idler.contains(fid) || fid == BEYIN_KLASORU {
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
                let mut klasor = json!({
                    "id": fid, "label": format!("{ad} - {etiket}"), "path": yol, "type": "receiveonly",
                    "devices": [{ "deviceID": cihaz }], "fsWatcherEnabled": false, "rescanIntervalS": 3600,
                    "ignorePerms": true, "maxConflicts": 0,
                });
                if let (Some(k), Some(a)) = (klasor.as_object_mut(), klasor_ayari(kilit(&self.secenek).yedek_gb).as_object()) {
                    k.extend(a.clone());
                }
                match self.st("POST", "/rest/config/folders", Some(klasor)).await {
                    Ok(_) => bilgi!("Köprü: '{etiket}' klasörü {ad} cihazından kabul edildi → {}", yol.display()),
                    Err(e) => uyari!("Köprü: '{etiket}' klasörü kabul edilemedi: {e}"),
                }
                break; // aynı klasörü bir cihazdan almak yeter
            }
        }
        Ok(())
    }

    /// Var olan köprü klasörlerine (hedefin altındaki "yalnızca al" klasörler) boş yer sınırını ve sıralı çekmeyi uygular.
    async fn klasorleri_ayarla(&self) -> Result<(), String> {
        let istenen = klasor_ayari(kilit(&self.secenek).yedek_gb);
        let klasorler = self.st("GET", "/rest/config/folders", None).await?;
        for k in klasorler.as_array().into_iter().flatten() {
            let (Some(id), Some(yol)) = (k["id"].as_str(), k["path"].as_str()) else { continue };
            if k["type"] != "receiveonly" || !Path::new(yol).starts_with(&self.ayar.hedef) {
                continue;
            }
            if k["minDiskFree"] == istenen["minDiskFree"] && k["order"] == istenen["order"] {
                continue;
            }
            match self.st("PATCH", &format!("/rest/config/folders/{}", url_kodla(id)), Some(istenen.clone())).await {
                Ok(_) => bilgi!(
                    "Köprü: '{}' klasörüne boş yer sınırı ({} {}) ve sıralı alma uygulandı.",
                    k["label"].as_str().unwrap_or(id),
                    istenen["minDiskFree"]["value"],
                    istenen["minDiskFree"]["unit"].as_str().unwrap_or("")
                ),
                Err(e) => uyari!("Köprü: '{id}' klasör ayarı yapılamadı: {e}"),
            }
        }
        Ok(())
    }

    // ---------- Beyin klasörü (beyin modülü için) ----------

    /// Beyin klasörünü iki yönlü (sendreceive), sürüm geçmişli kurar ya da ayarını düzeltir.
    pub async fn beyin_klasoru_kur(&self, yol: &Path, cihaz: &str) -> Result<bool, String> {
        if !self.calisiyor() {
            return Err(t!("Köprü (Syncthing) çalışmıyor; önce köprüyü aç.", "The bridge (Syncthing) is not running; turn the bridge on first.").into());
        }
        let cihaz = cihaz_id_duzelt(cihaz).ok_or(t!("Cihaz kimliği hatalı.", "Wrong device ID."))?;
        if yol.starts_with(&self.ayar.hedef) {
            return Err(t!("Beyin klasörü köprü klasörünün içinde olamaz.", "The Beyin folder cannot be inside a bridge folder.").into());
        }
        let istenen = beyin_klasor_ayari(yol, &cihaz);
        let mevcut = self.st("GET", &format!("/rest/config/folders/{BEYIN_KLASORU}"), None).await.ok();
        match mevcut {
            Some(k) if k["id"] == BEYIN_KLASORU => {
                let ayni = k["path"] == istenen["path"]
                    && k["type"] == "sendreceive"
                    && k["devices"].as_array().into_iter().flatten().any(|d| d["deviceID"] == cihaz.as_str())
                    && k["versioning"]["type"] == "staggered";
                if ayni {
                    return Ok(false);
                }
                let mut cihazlar: Vec<Value> = k["devices"].as_array().cloned().unwrap_or_default();
                if !cihazlar.iter().any(|d| d["deviceID"] == cihaz.as_str()) {
                    cihazlar.push(json!({ "deviceID": cihaz }));
                }
                let mut yama = istenen.clone();
                yama["devices"] = Value::Array(cihazlar);
                self.st("PATCH", &format!("/rest/config/folders/{BEYIN_KLASORU}"), Some(yama)).await?;
                bilgi!("Beyin: Syncthing klasör ayarı düzeltildi.");
            }
            _ => {
                self.st("POST", "/rest/config/folders", Some(istenen)).await?;
                bilgi!("Beyin: Syncthing'de iki yönlü 'beyin' klasörü kuruldu → {}", yol.display());
            }
        }
        Ok(true)
    }

    /// Beyin klasörünün Syncthing durumu (panel ve MCP için).
    pub async fn beyin_durumu(&self, cihaz: &str) -> Result<Value, String> {
        if !self.calisiyor() {
            return Err(t!("Köprü (Syncthing) çalışmıyor.", "The bridge (Syncthing) is not running.").into());
        }
        let d = self.st("GET", &format!("/rest/db/status?folder={BEYIN_KLASORU}"), None).await?;
        let baglantilar = self.st("GET", "/rest/system/connections", None).await.unwrap_or(Value::Null);
        let tamam = if cihaz.is_empty() {
            Value::Null
        } else {
            self.st("GET", &format!("/rest/db/completion?folder={BEYIN_KLASORU}&device={cihaz}"), None)
                .await
                .map(|c| c["completion"].clone())
                .unwrap_or(Value::Null)
        };
        let hatalar = self.st("GET", &format!("/rest/folder/errors?folder={BEYIN_KLASORU}"), None).await.unwrap_or(Value::Null);
        let istatistik = self.st("GET", "/rest/stats/folder", None).await.unwrap_or(Value::Null);
        Ok(json!({
            "durum": d["state"],
            "hata": d["error"],
            "dosya": d["globalFiles"],
            "bayt": d["globalBytes"],
            "eksik_dosya": d["needFiles"],
            "pc_bagli": baglantilar["connections"][cihaz]["connected"],
            "pc_tamamlanma": tamam,
            "dosya_hatalari": hatalar["errors"].as_array().map(|a| a.len()).unwrap_or(0),
            "son_tarama": istatistik[BEYIN_KLASORU]["lastScan"],
            "son_dosya": istatistik[BEYIN_KLASORU]["lastFile"]["filename"],
        }))
    }

    /// Değişen dosyayı Syncthing'e hemen taratır (FUSE'de dosya izleyicisi her değişikliği görmeyebilir).
    pub async fn beyin_tara(&self, alt: &str) {
        if !self.calisiyor() {
            return;
        }
        let _ = self.st("POST", &format!("/rest/db/scan?folder={BEYIN_KLASORU}&sub={}", url_kodla(alt)), None).await;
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
                self.durum_ayarla("program-yok", tf!("syncthing bulunamadı: {}", "syncthing not found: {}", self.prog.display()));
                tokio::select! {
                    _ = self.yeniden.notified() => continue,
                    _ = kapat.changed() => return,
                }
            }
            if !dns_hazir {
                let adresler: Vec<&str> = self.ayar.dns_adresleri.iter().map(String::as_str).collect();
                dns_hazir = crate::dns::hazirla(self.dns.clone(), &adresler).await;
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
            // Android'de Go, kök sertifikaları /etc/ssl altında bulamaz; relay ve
            // global keşif "x509: unknown authority" ile düşer. Sistem deposunu göster.
            if let Some(d) = sertifika_klasoru() {
                komut.env("SSL_CERT_DIR", d);
            }
            match gunluk.and_then(|g| Ok((g.try_clone()?, g))) {
                Ok((a, b)) => {
                    komut.stdout(a).stderr(b);
                }
                Err(_) => {
                    komut.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                }
            }
            crate::denetci::ebeveynle_olsun(&mut komut);
            self.durum_ayarla("baslatiliyor", t!("Syncthing başlatılıyor", "Starting Syncthing"));
            let mut cocuk = match komut.spawn() {
                Ok(c) => c,
                Err(e) => {
                    self.durum_ayarla("hata", tf!("Syncthing başlatılamadı: {e}", "Could not start Syncthing: {e}"));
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
                    self.durum_ayarla("hata", tf!("Syncthing durdu ({kod}); 10 sn sonra yeniden başlatılıyor", "Syncthing stopped ({kod}); restarting in 10 s"));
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
        let id = durum["myID"].as_str().ok_or(t!("Syncthing 60 sn içinde yanıt vermedi", "Syncthing did not answer within 60 s"))?.to_string();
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
        let _ = self.klasorleri_ayarla().await;
        self.tara.notify_one();
        Ok(())
    }

    async fn olay_dongusu(&self) {
        let mut since: u64 = 0;
        let olaylar = "ItemFinished,DownloadProgress,PendingFoldersChanged,PendingDevicesChanged";
        let mut klasor_yollari: HashMap<String, PathBuf> = HashMap::new();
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
                        let (fid, item) = (v["folder"].as_str().unwrap_or(""), v["item"].as_str().unwrap_or(""));
                        kilit(&self.durum).aktarim.retain(|a| !(a.klasor == fid && a.ad == item));
                        if !v["error"].is_null() {
                            continue;
                        }
                        self.tara.notify_one();
                        if v["type"].as_str() != Some("file") {
                            continue;
                        }
                        if !klasor_yollari.contains_key(fid) {
                            if let Ok(k) = self.st("GET", &format!("/rest/config/folders/{}", url_kodla(fid)), None).await {
                                if let Some(p) = k["path"].as_str() {
                                    klasor_yollari.insert(fid.to_string(), PathBuf::from(p));
                                }
                            }
                        }
                        let tam = klasor_yollari.get(fid).map(|k| k.join(item));
                        match v["action"].as_str() {
                            Some("update") => {
                                {
                                    let mut d = kilit(&self.durum);
                                    d.son_gelenler.insert(0, GelenDosya { ad: item.into(), klasor: fid.into(), zaman: simdi() });
                                    d.son_gelenler.truncate(20);
                                }
                                if let Some(p) = tam.filter(|p| medya_mi(p) && !item.split('/').any(|c| c.starts_with('.'))) {
                                    self.gelis_kaydet(&p);
                                    // Google'ın görüp yüklemesi takip edilsin (kontrol dakikalık moda geçer).
                                    self.kontrol_et.notify_one();
                                }
                            }
                            Some("delete") => {
                                if let Some(p) = tam {
                                    let mut g = kilit(&self.gecmis);
                                    if let Some(k) = g.kayitlar.get_mut(&*p.to_string_lossy()) {
                                        if k.silindi.is_none() {
                                            k.silindi = Some(simdi());
                                            k.neden = "kaynak".into();
                                            g.degisti = true;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    "DownloadProgress" => self.ilerleme_isle(&o["data"]),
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
                                .sahibe_yaz(&tf!("📷 Fotoğraf köprüsü: '{}' cihazı bağlanmak istiyor. Panel → Köprü'den onaylayabilirsin.", "📷 Photo bridge: device '{}' wants to connect. You can approve it in Panel → Bridge.", html_kacis(ad)))
                                .await;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Syncthing'den yeni inen dosyayı geçmişe yazar (aynı yola yeniden gelirse kayıt yenilenir).
    fn gelis_kaydet(&self, p: &Path) {
        let (klasor, ad) = yolu_bol(&self.ayar.hedef, p);
        let boyut = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let yol = p.to_string_lossy().into_owned();
        let mut g = kilit(&self.gecmis);
        g.kayitlar.insert(yol.clone(), DosyaKaydi { yol, klasor, ad, boyut, geldi: simdi(), ..Default::default() });
        g.degisti = true;
    }

    /// DownloadProgress: { klasör: { dosya: { bytesTotal, bytesDone, ... } } } → şu an gelen dosyalar ve hızları.
    fn ilerleme_isle(&self, veri: &Value) {
        let an = std::time::Instant::now();
        let mut onceki = kilit(&self.onceki_ilerleme);
        let mut liste = Vec::new();
        let mut yeni_onceki = HashMap::new();
        for (fid, dosyalar) in veri.as_object().into_iter().flatten() {
            for (ad, p) in dosyalar.as_object().into_iter().flatten() {
                let toplam = p["bytesTotal"].as_u64().unwrap_or(0);
                let inen = p["bytesDone"].as_u64().unwrap_or(0);
                let anahtar = format!("{fid}/{ad}");
                let hiz = onceki.get(&anahtar).and_then(|(t, b)| {
                    let dt = an.duration_since(*t).as_secs_f64();
                    (dt >= 0.5 && inen >= *b).then(|| ((inen - b) as f64 / dt) as u64)
                });
                yeni_onceki.insert(anahtar, (an, inen));
                liste.push(Aktarim { klasor: fid.clone(), ad: ad.clone(), toplam, inen, hiz });
            }
        }
        *onceki = yeni_onceki;
        liste.sort_by(|a, b| a.ad.cmp(&b.ad));
        kilit(&self.durum).aktarim = liste;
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

    /// Hangi dosyalar Google'a yüklendi, süresi dolanları sil, boş alanı denetle.
    /// Yüklenmesi beklenen dosya varken dakikada bir, yoksa yarım saatte bir.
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
            let bekle = if self.izlenen_var() { kisa_aralik() } else { Duration::from_secs(1800) };
            tokio::select! {
                _ = tokio::time::sleep(bekle) => {}
                _ = self.kontrol_et.notified() => {}
            }
        }
    }

    async fn yukleme_durumlari(&self, kaybolanlar: &[(String, u64)]) -> Result<YuklemeBilgisi, String> {
        let hedef = self.ayar.hedef.to_string_lossy().into_owned();
        if hedef.contains('\'') {
            return Err(t!("Köprü klasörünün adında ' olamaz", "The bridge folder name cannot contain '").into());
        }
        let db = gphotos_db(&self.ayar.gphotos_klasoru).ok_or(t!("Google Fotoğraflar veritabanı bulunamadı", "Google Photos database not found"))?;
        let kopya = self.klasor.join("gp");
        let _ = std::fs::remove_dir_all(&kopya);
        std::fs::create_dir_all(&kopya).map_err(|e| e.to_string())?;
        let ad = db.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
        for ek in ["", "-wal", "-shm"] {
            let kaynak = db.with_file_name(format!("{ad}{ek}"));
            if kaynak.exists() {
                std::fs::copy(&kaynak, kopya.join(format!("{ad}{ek}"))).map_err(|e| tf!("veritabanı kopyalanamadı: {e}", "could not copy the database: {e}"))?;
            }
        }
        let n = hedef.chars().count() + 1;
        let hedef_sql = sql_metin(&format!("{hedef}/"));
        // Yeni Google Fotoğraflar şeması: buluta gerçekten yüklenenin remote_media_key'i dolu,
        // yükleme anı server_creation_timestamp. Telefondan kaybolanlar dosya adı + boyutla aranır.
        let mut sorgu = format!(
            "SELECT 'L', EXISTS(SELECT 1 FROM remote_media r WHERE r.dedup_key = l.dedup_key AND COALESCE(r.remote_media_key, '') <> ''), \
             COALESCE((SELECT MAX(r.server_creation_timestamp) FROM remote_media r WHERE r.dedup_key = l.dedup_key), 0), l.filepath \
             FROM local_media l WHERE substr(l.filepath, 1, {n}) = {hedef_sql};"
        );
        if !kaybolanlar.is_empty() {
            let adlar: Vec<String> = kaybolanlar.iter().map(|(a, _)| sql_metin(a)).collect();
            sorgu.push_str(&format!(
                " SELECT 'R', COALESCE(server_creation_timestamp, 0), size_bytes, filename FROM remote_media \
                 WHERE COALESCE(remote_media_key, '') <> '' AND filename IN ({});",
                adlar.join(",")
            ));
        }
        // Eski/sade şema (sütunlar yoksa): yalnız "aynı dedup_key bulutta var mı".
        let eski_sorgu = format!(
            "SELECT 'L', EXISTS(SELECT 1 FROM remote_media r WHERE r.dedup_key = l.dedup_key), 0, l.filepath \
             FROM local_media l WHERE substr(l.filepath, 1, {n}) = {hedef_sql};"
        );
        let db_yolu = kopya.join(&ad);
        let mut sonuc = self.sqlite_calistir(&db_yolu, &sorgu).await;
        if matches!(&sonuc, Err(e) if e.contains("no such column")) {
            sonuc = self.sqlite_calistir(&db_yolu, &eski_sorgu).await;
        }
        // Sınırsız yedekleme bekçisi: ayrı sorgu (sütun yoksa yalnız bu kısım atlanır).
        let yedi_gun_once = simdi().saturating_sub(7 * 24 * 3600) * 1000;
        let kota_sorgu = format!(
            "SELECT 'Q', COUNT(*), COALESCE(SUM(CASE WHEN COALESCE(quota_charged_bytes, 0) > 0 THEN 1 ELSE 0 END), 0), \
             COALESCE(SUM(COALESCE(quota_charged_bytes, 0)), 0), \
             COALESCE(MAX(CASE WHEN COALESCE(quota_charged_bytes, 0) > 0 THEN server_creation_timestamp END), 0) \
             FROM remote_media WHERE COALESCE(remote_media_key, '') <> '' AND server_creation_timestamp >= {yedi_gun_once};"
        );
        let mut kota = self.sqlite_calistir(&db_yolu, &kota_sorgu).await.ok().and_then(|c| kota_coz(&c));
        if let Some(k) = kota.as_mut() {
            let xml = self.ayar.gphotos_klasoru.parent().map(|p| p.join("shared_prefs/accounts.xml"));
            if let Some(x) = xml.and_then(|x| std::fs::read_to_string(x).ok()) {
                (k.fotograf_kullanim, k.hesap_kullanim, k.hesap_limit) = hesap_kotasi(&x);
            }
        }
        let _ = std::fs::remove_dir_all(&kopya);
        let mut bilgi = sorgu_coz(&sonuc?);
        bilgi.kota = kota;
        Ok(bilgi)
    }

    async fn sqlite_calistir(&self, db: &Path, sorgu: &str) -> Result<String, String> {
        let cikti = tokio::time::timeout(
            Duration::from_secs(60),
            tokio::process::Command::new(&self.ayar.sqlite).arg(db).arg(sorgu).stdin(std::process::Stdio::null()).output(),
        )
        .await
        .map_err(|_| t!("sqlite3 1 dakikada bitmedi", "sqlite3 did not finish in 1 minute").to_string())?
        .map_err(|e| tf!("sqlite3 çalışmadı: {e}", "sqlite3 did not run: {e}"))?;
        if !cikti.status.success() {
            return Err(tf!("Veritabanı okunamadı: {}", "Could not read the database: {}", String::from_utf8_lossy(&cikti.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&cikti.stdout).into_owned())
    }

    async fn kontrol(&self) {
        let s = kilit(&self.secenek).clone();
        let su_an = simdi();
        // 1. Diskteki medya dosyalarını geçmişe ekle; geçmişte olup diskte olmayanları bul.
        let diskte = medya_dosyalari(&self.ayar.hedef);
        let kaybolanlar: Vec<(String, String, u64)> = {
            let mut g = kilit(&self.gecmis);
            let ilk = g.ilk_tur;
            let mut var = HashSet::new();
            for (p, boyut, gelis) in &diskte {
                let yol = p.to_string_lossy().into_owned();
                var.insert(yol.clone());
                match g.kayitlar.get_mut(&yol) {
                    Some(k) if k.silindi.is_none() => {
                        if k.boyut != *boyut {
                            k.boyut = *boyut;
                            g.degisti = true;
                        }
                    }
                    _ => {
                        // Olay kaçtıysa (sunucu kapalıyken geldi) ya da silinen dosya yeniden geldiyse.
                        let (klasor, ad) = yolu_bol(&self.ayar.hedef, p);
                        g.kayitlar.insert(
                            yol.clone(),
                            DosyaKaydi { yol, klasor, ad, boyut: *boyut, geldi: if *gelis > 0 { *gelis } else { su_an }, bildirildi: ilk, ..Default::default() },
                        );
                        g.degisti = true;
                    }
                }
            }
            g.ilk_tur = false;
            g.kayitlar
                .values()
                .filter(|k| k.silindi.is_none() && !var.contains(&k.yol))
                .map(|k| (k.yol.clone(), Path::new(&k.yol).file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default(), k.boyut))
                .collect()
        };
        let arananlar: Vec<(String, u64)> = kaybolanlar.iter().map(|(_, a, b)| (a.clone(), *b)).collect();
        // İkinci kopya açıksa: kopya cihazının henüz almadığı dosyalar silinmez; durum öğrenilemezse hiçbiri.
        let kopya: Option<Result<HashMap<String, u64>, String>> = if s.kopya_cihaz.is_empty() {
            None
        } else if !self.calisiyor() {
            Some(Err(t!("Syncthing çalışmıyor", "Syncthing is not running").into()))
        } else {
            Some(self.kopya_eksikleri(&s.kopya_cihaz).await)
        };
        let kopya_bekliyor = |p: &Path| match &kopya {
            None => false,
            Some(Ok(e)) => e.contains_key(p.to_string_lossy().as_ref()),
            Some(Err(_)) => true,
        };
        let mut kopya_bekleyen = 0u64;
        // 2. Google'ın veritabanı.
        let mut uzak = HashMap::new();
        let mut kota: Option<KotaBilgisi> = None;
        let mut db_okundu = false;
        match self.yukleme_durumlari(&arananlar).await {
            Ok(bilgi) => {
                db_okundu = true;
                let durumlar: HashMap<String, bool> = bilgi.yerel.iter().map(|(k, (y, _))| (k.clone(), *y)).collect();
                let yuklenen = durumlar.values().filter(|b| **b).count() as u64;
                let mut silinen = 0u64;
                let mut bayt = 0u64;
                let mut silinen_yollar = Vec::new();
                let dar = crate::web::disk_bilgisi(&self.ayar.hedef).is_some_and(|d| yer_dar(d.bos, s.yedek_gb));
                if s.sil_saat > 0 || dar {
                    // Yer darsa Google'a yüklendiği kesin olanlar süre beklenmeden silinir (büyük arşiv sıkışmasın).
                    let esik = if dar { Duration::ZERO } else { silme_esigi(s.sil_saat) };
                    for p in silinecekler(&self.ayar.hedef, &durumlar, esik, SystemTime::now()) {
                        if kopya_bekliyor(&p) {
                            kopya_bekleyen += 1;
                            continue;
                        }
                        let boyut = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        if std::fs::remove_file(&p).is_ok() {
                            silinen += 1;
                            bayt += boyut;
                            silinen_yollar.push(p.to_string_lossy().into_owned());
                        }
                    }
                    if silinen > 0 {
                        if dar {
                            bilgi!("Köprü: yer az, Google'a yüklenmiş {silinen} dosya beklemeden silindi ({}).", crate::telegram::boyut_yaz(bayt));
                        } else {
                            bilgi!("Köprü: Google'a yüklenmiş {silinen} dosya telefondan silindi ({}).", crate::telegram::boyut_yaz(bayt));
                        }
                        self.medya_tara().await;
                    }
                }
                {
                    let mut g = kilit(&self.gecmis);
                    for (yol, (yuklendi, ts)) in &bilgi.yerel {
                        let Some(k) = g.kayitlar.get_mut(yol) else { continue };
                        let mut d = false;
                        if k.gordu.is_none() && k.yuklendi.is_none() {
                            k.gordu = Some(su_an);
                            d = true;
                        }
                        if *yuklendi && k.yuklendi.is_none() {
                            // Google'ın yükleme anı gelişten önce görünemez (saat farkı vb.).
                            k.yuklendi = Some(ts.unwrap_or(su_an).max(k.geldi));
                            d = true;
                        }
                        // Sunucu ilk kez baktığında zaten yüklenmişse "gördü" anı bilinmez; yüklemeden sonra gösterilmesin.
                        if let (Some(gr), Some(y)) = (k.gordu, k.yuklendi) {
                            if gr > y {
                                k.gordu = None;
                                d = true;
                            }
                        }
                        g.degisti |= d;
                    }
                    for yol in &silinen_yollar {
                        if let Some(k) = g.kayitlar.get_mut(yol) {
                            if k.yuklendi.is_none() {
                                k.yuklendi = Some(su_an);
                            }
                            k.silindi = Some(su_an);
                            k.neden = "kopru".into();
                            g.degisti = true;
                        }
                    }
                }
                uzak = bilgi.uzak;
                kota = bilgi.kota.clone();
                if kopya_bekleyen > 0 {
                    bilgi!("Köprü: {kopya_bekleyen} dosya ikinci kopyaya gitmeyi bekliyor; o zamana kadar silinmeyecek.");
                }
                let mut d = kilit(&self.durum);
                d.kota = bilgi.kota;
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
        kilit(&self.durum).kopya = kopya.as_ref().map(|k| {
            let ad = s.kopya_cihaz.chars().take(7).collect();
            match k {
                Ok(e) => {
                    let diskte_var: Vec<u64> = e.iter().filter(|(y, _)| Path::new(y.as_str()).is_file() && medya_mi(Path::new(y.as_str()))).map(|(_, b)| *b).collect();
                    KopyaDurum { cihaz: ad, bekleyen: diskte_var.len() as u64, bekleyen_bayt: diskte_var.iter().sum(), hata: None }
                }
                Err(h) => KopyaDurum { cihaz: ad, hata: Some(h.clone()), ..Default::default() },
            }
        });
        // 3. Telefondan kaybolanlar: köprü silmediyse ya Google'da yedeği vardır (Alanı boşalt) ya da elle silinmiştir.
        //    Gönderen cihazda silinenleri olay döngüsü zaten "kaynak" diye işaretler.
        {
            let mut g = kilit(&self.gecmis);
            for (yol, ad, boyut) in &kaybolanlar {
                let Some(k) = g.kayitlar.get_mut(yol) else { continue };
                if k.silindi.is_some() {
                    continue;
                }
                if k.yuklendi.is_none() {
                    if let Some(ts) = uzak.get(&(ad.clone(), *boyut)) {
                        k.yuklendi = Some((*ts).max(k.geldi));
                    } else if !db_okundu {
                        continue; // Google'a bakılamadı: nedeni bir sonraki kontrolde belirle.
                    }
                }
                k.neden = if k.yuklendi.is_some() { "alan" } else { "elle" }.into();
                k.silindi = Some(su_an);
                g.degisti = true;
            }
        }
        self.bildirimler(&s, su_an).await;
        self.gecmis_kaydet();
        // Sınırsız yedekleme bekçisi: kotadan düşülen yeni bir yükleme görülünce bir kez uyar.
        if let Some(k) = kota.filter(|k| !k.sinirsiz() && k.son_ucretli_ms > s.kota_uyari_ms) {
            let metin = kota_mesaji(&k);
            uyari!("{metin}");
            let _ = self.telegram.sahibe_yaz(&metin).await;
            kilit(&self.secenek).kota_uyari_ms = k.son_ucretli_ms;
            self.secenek_kaydet();
        }
        // Boş alan uyarısı (12 saatte en çok bir kez).
        if s.uyari_gb > 0 {
            if let Some(disk) = crate::web::disk_bilgisi(&self.ayar.hedef) {
                let esik = u64::from(s.uyari_gb) * 1024 * 1024 * 1024;
                let mut son = *kilit(&self.son_uyari);
                if disk.bos < esik && simdi().saturating_sub(son) > 12 * 3600 {
                    let metin = tf!("⚠️ Fotoğraf köprüsü: telefonda {} boş yer kaldı. Google Fotoğraflar yüklemeyi bitirdikçe yer açılacak.", "⚠️ Photo bridge: {} free space left on the phone. Space will be freed as Google Photos finishes uploading.",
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

    /// "Yüklendi" ve takılma Telegram mesajları.
    async fn bildirimler(&self, s: &KopruSecenek, su_an: u64) {
        let (yuklenenler, takilanlar) = {
            let mut g = kilit(&self.gecmis);
            // Yüklendi: dosyalar akarken her dakika mesaj atmamak için toplanır; yüklenmeyi bekleyen
            // kalmayınca ya da ilk bekleyen 10 dakikayı geçince tek mesaj gider.
            let mut yuk: Vec<DosyaKaydi> = Vec::new();
            if s.bildir_yuklendi {
                let hazir: Vec<DosyaKaydi> = g.kayitlar.values().filter(|k| k.yuklendi.is_some() && !k.bildirildi).cloned().collect();
                if !hazir.is_empty() {
                    let bas = g.bekleyen_bildirim_basi.unwrap_or(su_an);
                    let bekleyen_var =
                        g.kayitlar.values().any(|k| k.silindi.is_none() && k.yuklendi.is_none() && su_an.saturating_sub(k.geldi) < 3600);
                    if !bekleyen_var || su_an.saturating_sub(bas) >= 600 {
                        yuk = hazir;
                        g.bekleyen_bildirim_basi = None;
                    } else {
                        g.bekleyen_bildirim_basi = Some(bas);
                    }
                }
            } else {
                let mut d = false;
                for k in g.kayitlar.values_mut().filter(|k| k.yuklendi.is_some() && !k.bildirildi) {
                    k.bildirildi = true;
                    d = true;
                }
                g.degisti |= d;
            }
            let esik = u64::from(s.takilma_dk) * 60;
            let tak: Vec<DosyaKaydi> = if esik > 0 {
                g.kayitlar
                    .values()
                    .filter(|k| k.silindi.is_none() && k.yuklendi.is_none() && !k.uyarildi && su_an.saturating_sub(k.geldi) >= esik)
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            (yuk, tak)
        };
        if !yuklenenler.is_empty() {
            let mut l: Vec<&DosyaKaydi> = yuklenenler.iter().collect();
            l.sort_by_key(|k| (k.yuklendi, k.ad.clone()));
            bilgi!("Köprü: {} dosya Google'a yüklendi.", l.len());
            // Telegram kapalıysa da işaretlenir; yoksa her kontrolde birikip yeniden denenir.
            let _ = self.telegram.sahibe_yaz(&yuklendi_mesaji(&l)).await;
            let mut g = kilit(&self.gecmis);
            for k in &yuklenenler {
                if let Some(x) = g.kayitlar.get_mut(&k.yol) {
                    x.bildirildi = true;
                }
            }
            g.degisti = true;
        }
        if !takilanlar.is_empty() {
            let mut l: Vec<&DosyaKaydi> = takilanlar.iter().collect();
            l.sort_by_key(|k| (k.geldi, k.ad.clone()));
            uyari!("Köprü: {} dosya {} dakikadır Google'a yüklenmedi.", l.len(), s.takilma_dk);
            let _ = self.telegram.sahibe_yaz(&takilma_mesaji(&l, s.takilma_dk)).await;
            let mut g = kilit(&self.gecmis);
            for k in &takilanlar {
                if let Some(x) = g.kayitlar.get_mut(&k.yol) {
                    x.uyarildi = true;
                }
            }
            g.degisti = true;
        }
    }
}

/// Yüklenmeyi bekleyen dosya varken kontrol aralığı (testler RS_KOPRU_ARALIK ile kısaltır).
/// Android'in kök sertifika klasörü (Android 14+ APEX, öncesi /system). Yoksa None.
pub fn sertifika_klasoru() -> Option<&'static str> {
    ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"]
        .into_iter()
        .find(|d| std::fs::read_dir(d).map(|mut r| r.next().is_some()).unwrap_or(false))
}

fn kisa_aralik() -> Duration {
    Duration::from_secs(std::env::var("RS_KOPRU_ARALIK").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(60))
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
    fn yer_siniri_ve_darlik() {
        assert_eq!(klasor_ayari(10), json!({ "minDiskFree": { "value": 10, "unit": "GB" }, "order": "alphabetic" }));
        assert_eq!(klasor_ayari(0)["minDiskFree"], json!({ "value": 1, "unit": "%" }));
        let gb = 1_000_000_000u64;
        assert!(yer_dar(19 * gb, 10));
        assert!(!yer_dar(21 * gb, 10));
        assert!(yer_dar(3 * gb, 0));
        assert!(!yer_dar(5 * gb, 0));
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
            "L|1|0|{}\nL|0|0|{}\nL|1|0|{}\nL|1|0|{}/PC/../../dis.jpg\nL|1|0|{}/PC/yok.jpg\n",
            yuklenmis.display(),
            yuklenmemis.display(),
            disarda.display(),
            hedef.display(),
            hedef.display()
        );
        let durum: HashMap<String, bool> = sorgu_coz(&cikti).yerel.into_iter().map(|(k, (y, _))| (k, y)).collect();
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
    fn sorgu_cozumu() {
        let b = sorgu_coz("L|1|1796323425452|/k/PC/a|b.mp4\r\nL|0|0|/k/PC/c.jpg\nR|1796323425452|624415298|CMYLMZ (2008).mp4\nR|0|5|yok.jpg\nbozuk satır\n");
        assert_eq!(b.yerel.get("/k/PC/a|b.mp4"), Some(&(true, Some(1796323425))));
        assert_eq!(b.yerel.get("/k/PC/c.jpg"), Some(&(false, None)));
        assert_eq!(b.uzak.get(&("CMYLMZ (2008).mp4".to_string(), 624415298)), Some(&1796323425));
        assert_eq!(b.uzak.len(), 1); // zamanı 0 olan sayılmaz
        assert_eq!(sql_metin("Ali'nin.jpg"), "'Ali''nin.jpg'");
    }

    #[test]
    fn kota_bekcisi() {
        let k = kota_coz("Q|12|0|0|0\r\n").unwrap();
        assert!(k.sinirsiz());
        assert_eq!(k.yuklenen_7g, 12);
        let k = kota_coz("bir şey\r\nQ|5|2|300000000|1796323425452\r\n").unwrap();
        assert!(!k.sinirsiz());
        assert_eq!((k.ucretli_7g, k.ucretli_bayt_7g, k.son_ucretli_ms), (2, 300000000, 1796323425452));
        assert!(kota_coz("Q|1|2\n").is_none());
        assert!(kota_mesaji(&k).contains("2 dosya"));
        let xml = r#"<map><string name="44.account_name">gizli</string>
            <long name="44.com.google.android.apps.photos.cloudstorage.quota.photos_storage_quota_usage" value="0" />
            <long name="44.com.google.android.apps.photos.cloudstorage.quota.storage_quota_usage" value="87773092" />
            <long name="44.com.google.android.apps.photos.cloudstorage.quota.storage_quota_limit" value="16106127360" />
            <long name="7.com.google.android.apps.photos.cloudstorage.quota.storage_quota_limit" value="1" /></map>"#;
        assert_eq!(hesap_kotasi(xml), (Some(0), Some(87773092), Some(16106127360)));
        assert_eq!(hesap_kotasi("<map/>"), (None, None, None));
    }

    #[test]
    fn kopya_eksikleri_cozumu() {
        let v = json!({ "files": [
            { "name": "alt/a.jpg", "size": 10, "type": "FILE_INFO_TYPE_FILE" },
            { "name": "silinen.jpg", "size": 5, "deleted": true },
            { "name": "b.mp4", "size": 7 }
        ], "page": 1, "perpage": 1000 });
        assert_eq!(remoteneed_coz(&v), vec![("alt/a.jpg".to_string(), 10), ("b.mp4".to_string(), 7)]);
        let v = json!({ "progress": [{ "name": "p.jpg", "size": 1 }], "queued": [], "rest": [{ "name": "r.jpg", "size": 2 }] });
        assert_eq!(remoteneed_coz(&v).len(), 2);
        assert!(remoteneed_coz(&Value::Null).is_empty());
    }

    #[test]
    fn yol_ve_medya() {
        let h = Path::new("/k");
        assert_eq!(yolu_bol(h, Path::new("/k/PC - Foto/alt/a.jpg")), ("PC - Foto".into(), "alt/a.jpg".into()));
        assert_eq!(yolu_bol(h, Path::new("/k/a.jpg")), ("".into(), "a.jpg".into()));
        assert!(medya_mi(Path::new("x/VID.MP4")) && medya_mi(Path::new("a.heic")) && !medya_mi(Path::new("a.records")) && !medya_mi(Path::new("a")));
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("PC/.deleteRecord")).unwrap();
        std::fs::create_dir_all(d.path().join("PC/.stfolder")).unwrap();
        for a in ["PC/a.jpg", "PC/b.txt", "PC/.gizli.jpg", "PC/.deleteRecord/c.jpg", "PC/.syncthing.d.mp4.tmp", "PC/.stfolder/x.jpg"] {
            std::fs::write(d.path().join(a), "x").unwrap();
        }
        let l = medya_dosyalari(d.path());
        assert_eq!(l.len(), 1);
        assert!(l[0].0.ends_with("PC/a.jpg") && l[0].1 == 1 && l[0].2 > 0);
    }

    #[test]
    fn mesajlar() {
        assert_eq!(sure_yaz(45), "45 sn");
        assert_eq!(sure_yaz(90), "1 dk 30 sn");
        assert_eq!(sure_yaz(720), "12 dk");
        assert_eq!(sure_yaz(3900), "1 sa 5 dk");
        assert_eq!(sure_yaz(2 * 86400 + 5), "2 gün");
        let k = |ad: &str, boyut: u64, gordu: bool| DosyaKaydi {
            ad: ad.into(), boyut, geldi: 1000, yuklendi: Some(1090), gordu: gordu.then_some(1050), ..Default::default()
        };
        let a = k("<a>.mp4", 189_170_132, true);
        let m = yuklendi_mesaji(&[&a]);
        assert!(m.contains("&lt;a&gt;.mp4") && m.contains("gelişten 1 dk 30 sn sonra"), "{m}");
        let cok: Vec<DosyaKaydi> = (0..7).map(|i| k(&format!("{i}.jpg"), 1024, false)).collect();
        let r: Vec<&DosyaKaydi> = cok.iter().collect();
        assert!(yuklendi_mesaji(&r).starts_with("✅ 7 dosya"));
        let t = takilma_mesaji(&r, 30);
        assert!(t.contains("7 dosya 30 dakikadır") && t.contains("ve 2 dosya daha") && t.contains("henüz görmedi"), "{t}");
        assert!(takilma_mesaji(&[&a], 30).contains("gördü ama yüklemedi"));
        assert!(neden_metni("alan").contains("Alanı boşalt") && neden_metni("").is_empty());
    }

    #[test]
    fn kodlama() {
        assert_eq!(url_kodla("kopru-pc"), "kopru-pc");
        assert_eq!(url_kodla("a b/ç"), "a%20b%2F%C3%A7");
    }
}
