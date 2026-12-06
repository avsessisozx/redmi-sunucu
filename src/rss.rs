//! RSS ile otomatik indirme.
//!
//! Eklenen beslemeler belirli aralıklarla okunur; filtreye uyan yeni öğelerin linki
//! (torrent eki, magnet ya da doğrudan link) İndir sekmesine (aria2) eklenir.
//! Besleme ilk eklendiğinde içindeki eski öğeler indirilmez, yalnız "görüldü" sayılır.

use crate::indirme::Indirici;
use crate::telegram::Telegram;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

/// Besleme başına hatırlanan en çok öğe kimliği.
const GORULEN_SINIRI: usize = 1000;
/// Bir okumada en çok bu kadar öğe indirmeye eklenir (yanlış filtreyle sel olmasın).
const TUR_SINIRI: usize = 20;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Besleme {
    pub id: String,
    pub ad: String,
    pub url: String,
    /// Virgülle ayrılmış seçenekler; her seçenekteki kelimelerin hepsi başlıkta geçmeli. Boş = hepsi.
    pub filtre: String,
    /// Virgülle ayrılmış; biri başlıkta geçerse indirilmez.
    pub haric: String,
    pub aktif: bool,
    pub gorulen: Vec<String>,
    pub son_kontrol: Option<u64>,
    pub son_hata: Option<String>,
    /// Bugüne kadar indirmeye eklenen öğe sayısı.
    pub eklenen: u64,
    /// Son eklenen öğelerin başlıkları (en yeni başta).
    pub son_eklenenler: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Kayit {
    beslemeler: Vec<Besleme>,
    aralik_dk: u32,
    /// Yeni öğe eklenince Telegram'dan haber ver.
    bildir: bool,
}

impl Default for Kayit {
    fn default() -> Self {
        Kayit { beslemeler: Vec::new(), aralik_dk: 30, bildir: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Oge {
    pub baslik: String,
    /// İndirilecek link (torrent eki > magnet > link).
    pub link: String,
    pub kimlik: String,
}

// ---------- Küçük XML okuyucu (RSS 2.0 ve Atom için yeterli) ----------

fn varlik_coz(s: &str) -> String {
    let mut c = String::with_capacity(s.len());
    let mut kalan = s;
    while let Some(i) = kalan.find('&') {
        c.push_str(&kalan[..i]);
        kalan = &kalan[i..];
        let Some(j) = kalan.char_indices().take(12).find(|(_, c)| *c == ';').map(|(i, _)| i) else {
            c.push('&');
            kalan = &kalan[1..];
            continue;
        };
        let ad = &kalan[1..j];
        let k = match ad {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ad.starts_with("#x") || ad.starts_with("#X") => u32::from_str_radix(&ad[2..], 16).ok().and_then(char::from_u32),
            _ if ad.starts_with('#') => ad[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match k {
            Some(ch) => {
                c.push(ch);
                kalan = &kalan[j + 1..];
            }
            None => {
                c.push('&');
                kalan = &kalan[1..];
            }
        }
    }
    c.push_str(kalan);
    c
}

/// `<ad` ile başlayan (ad'dan sonra boşluk, `>` ya da `/` gelen) ilk etiketin başlangıcı.
fn etiket_bul(xml: &str, ad: &str, bas: usize) -> Option<usize> {
    let aranan = format!("<{ad}");
    let mut i = bas;
    while let Some(k) = xml[i..].find(&aranan) {
        let p = i + k;
        let sonraki = xml[p + aranan.len()..].chars().next();
        if matches!(sonraki, Some(c) if c.is_whitespace() || c == '>' || c == '/') {
            return Some(p);
        }
        i = p + aranan.len();
    }
    None
}

/// `<ad ...>içerik</ad>` blokları (içerik dahil tüm blok).
fn bloklar<'a>(xml: &'a str, ad: &str) -> Vec<&'a str> {
    let mut l = Vec::new();
    let kapanis = format!("</{ad}>");
    let mut i = 0;
    while let Some(p) = etiket_bul(xml, ad, i) {
        let Some(k) = xml[p..].find(&kapanis) else { break };
        let son = p + k + kapanis.len();
        l.push(&xml[p..son]);
        i = son;
    }
    l
}

/// İlk `<ad>` etiketinin metni (CDATA açılır, varlıklar çözülür).
fn metin(blok: &str, ad: &str) -> Option<String> {
    let p = etiket_bul(blok, ad, 0)?;
    let ac = p + blok[p..].find('>')?;
    if blok[..ac].ends_with('/') {
        return Some(String::new());
    }
    let kapanis = format!("</{ad}>");
    let k = ac + 1 + blok[ac + 1..].find(&kapanis)?;
    let ic = blok[ac + 1..k].trim();
    let duz = match (ic.strip_prefix("<![CDATA["), ic.ends_with("]]>")) {
        (Some(x), true) => x[..x.len() - 3].to_string(),
        _ => varlik_coz(ic),
    };
    Some(duz.trim().to_string())
}

/// `<ad ...>` etiketlerinin nitelikleri (her etiket için ad → değer listesi).
fn nitelikler(blok: &str, ad: &str) -> Vec<Vec<(String, String)>> {
    let mut l = Vec::new();
    let mut i = 0;
    while let Some(p) = etiket_bul(blok, ad, i) {
        let Some(k) = blok[p..].find('>') else { break };
        let ic = &blok[p + ad.len() + 1..p + k];
        let mut n = Vec::new();
        let mut kalan = ic;
        while let Some(e) = kalan.find('=') {
            let isim = kalan[..e].trim().rsplit(char::is_whitespace).next().unwrap_or("").to_string();
            let sonra = kalan[e + 1..].trim_start();
            let Some(tirnak) = sonra.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
            let Some(bitis) = sonra[1..].find(tirnak) else { break };
            n.push((isim, varlik_coz(&sonra[1..1 + bitis])));
            kalan = &sonra[bitis + 2..];
        }
        l.push(n);
        i = p + k;
    }
    l
}

fn nitelik<'a>(n: &'a [(String, String)], ad: &str) -> Option<&'a str> {
    n.iter().find(|(a, _)| a == ad).map(|(_, d)| d.as_str())
}

fn magnet_bul(blok: &str) -> Option<String> {
    let p = blok.find("magnet:?")?;
    let son = blok[p..].find(|c: char| c == '<' || c == '"' || c == '\'' || c.is_whitespace()).map(|k| p + k).unwrap_or(blok.len());
    Some(varlik_coz(&blok[p..son]))
}

/// RSS 2.0 ya da Atom beslemesindeki öğeler (sırayla, en yeni genelde başta).
pub fn besleme_coz(xml: &str) -> Vec<Oge> {
    let mut ogeler = Vec::new();
    let (rss, atom) = (bloklar(xml, "item"), bloklar(xml, "entry"));
    for b in rss.iter().chain(atom.iter()) {
        let baslik = metin(b, "title").unwrap_or_default();
        let linkler = nitelikler(b, "link");
        let ek = nitelikler(b, "enclosure")
            .into_iter()
            .find_map(|n| nitelik(&n, "url").map(String::from))
            .or_else(|| linkler.iter().find(|n| nitelik(n, "rel") == Some("enclosure")).and_then(|n| nitelik(n, "href").map(String::from)));
        let duz_link = metin(b, "link").filter(|s| !s.is_empty()).or_else(|| {
            linkler.iter().find(|n| matches!(nitelik(n, "rel"), None | Some("alternate"))).and_then(|n| nitelik(n, "href").map(String::from))
        });
        let link = ek.or_else(|| magnet_bul(b)).or(duz_link.clone()).unwrap_or_default();
        if link.is_empty() {
            continue;
        }
        let kimlik = metin(b, "guid").or_else(|| metin(b, "id")).filter(|s| !s.is_empty()).unwrap_or_else(|| link.clone());
        ogeler.push(Oge { baslik, link, kimlik });
    }
    ogeler
}

/// Başlık filtreye uyuyor mu? Büyük/küçük harf ayrılmaz.
pub fn eslesir(baslik: &str, filtre: &str, haric: &str) -> bool {
    let b = baslik.to_lowercase();
    if haric.split(',').map(|h| h.trim().to_lowercase()).any(|h| !h.is_empty() && b.contains(&h)) {
        return false;
    }
    let secenekler: Vec<String> = filtre.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
    secenekler.is_empty() || secenekler.iter().any(|s| s.split_whitespace().all(|k| b.contains(k)))
}

/// Telegram ve aria2'nin kabul ettiği link mi?
fn indirilebilir(link: &str) -> bool {
    let k = link.to_ascii_lowercase();
    k.starts_with("magnet:?") || crate::indirme::link_gecerli(link)
}

fn simdi() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Besleme okuma aralığı; testler RS_RSS_ARALIK (saniye) ile kısaltır.
fn aralik(dk: u32) -> Duration {
    match std::env::var("RS_RSS_ARALIK").ok().and_then(|s| s.parse::<u64>().ok()) {
        Some(sn) => Duration::from_secs(sn),
        None => Duration::from_secs(u64::from(dk.max(5)) * 60),
    }
}

fn indir_engelli(url: &str) -> Result<String, String> {
    let ajan: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!("redmi-sunucu/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut y = ajan.get(url).call().map_err(|e| tf!("okunamadı: {e}", "could not read: {e}"))?;
    y.body_mut().with_config().limit(5 * 1024 * 1024).read_to_string().map_err(|e| tf!("okunamadı: {e}", "could not read: {e}"))
}

pub async fn besleme_oku(url: &str) -> Result<Vec<Oge>, String> {
    let u = url.to_string();
    let metin = tokio::task::spawn_blocking(move || indir_engelli(&u)).await.map_err(|e| e.to_string())??;
    let l = besleme_coz(&metin);
    if l.is_empty() && !metin.contains("<item") && !metin.contains("<entry") {
        return Err(t!("RSS/Atom beslemesi değil", "not an RSS/Atom feed").into());
    }
    Ok(l)
}

#[derive(Clone)]
pub struct Rss {
    kayit: Arc<Mutex<Kayit>>,
    dosya: PathBuf,
    indirici: Indirici,
    telegram: Telegram,
    simdi_kontrol: Arc<Notify>,
    /// Aynı anda iki okuma olmasın.
    calisiyor: Arc<tokio::sync::Mutex<()>>,
}

impl Rss {
    pub fn yeni(veri_klasoru: &Path, indirici: Indirici, telegram: Telegram) -> Self {
        let dosya = veri_klasoru.join("rss.json");
        let kayit: Kayit = std::fs::read_to_string(&dosya).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Rss {
            kayit: Arc::new(Mutex::new(kayit)),
            dosya,
            indirici,
            telegram,
            simdi_kontrol: Arc::new(Notify::new()),
            calisiyor: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    fn kaydet(&self) {
        let metin = serde_json::to_string_pretty(&*kilit(&self.kayit)).unwrap_or_default();
        let gecici = self.dosya.with_extension("json.yeni");
        if std::fs::write(&gecici, metin).is_ok() {
            let _ = std::fs::rename(&gecici, &self.dosya);
        }
    }

    pub fn panel_bilgisi(&self) -> Value {
        let k = kilit(&self.kayit);
        let l: Vec<Value> = k
            .beslemeler
            .iter()
            .map(|b| {
                json!({
                    "id": b.id, "ad": b.ad, "url": b.url, "filtre": b.filtre, "haric": b.haric, "aktif": b.aktif,
                    "son_kontrol": b.son_kontrol, "son_hata": b.son_hata, "eklenen": b.eklenen,
                    "son_eklenenler": b.son_eklenenler, "gorulen": b.gorulen.len(),
                })
            })
            .collect();
        json!({ "beslemeler": l, "aralik_dk": k.aralik_dk, "bildir": k.bildir })
    }

    /// Beslemeyi ekler; bir kez okunur, içindeki mevcut öğeler indirilmez.
    pub async fn ekle(&self, url: &str, ad: &str, filtre: &str, haric: &str) -> Result<(String, usize), String> {
        let url = url.trim();
        let k = url.to_ascii_lowercase();
        if !(k.starts_with("http://") || k.starts_with("https://")) || !crate::indirme::link_gecerli(url) {
            return Err(t!("Besleme adresi http:// ya da https:// ile başlamalı.", "The feed address must start with http:// or https://.").into());
        }
        if kilit(&self.kayit).beslemeler.len() >= 50 {
            return Err(t!("En çok 50 besleme eklenebilir.", "At most 50 feeds can be added.").into());
        }
        let ogeler = besleme_oku(url).await?;
        let id = format!("r{:x}", SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let ad = if ad.trim().is_empty() { url.split('/').nth(2).unwrap_or(url).to_string() } else { ad.trim().chars().take(80).collect() };
        let n = ogeler.len();
        let b = Besleme {
            id: id.clone(),
            ad: ad.clone(),
            url: url.to_string(),
            filtre: filtre.trim().chars().take(500).collect(),
            haric: haric.trim().chars().take(500).collect(),
            aktif: true,
            gorulen: ogeler.into_iter().map(|o| o.kimlik).take(GORULEN_SINIRI).collect(),
            son_kontrol: Some(simdi()),
            ..Default::default()
        };
        kilit(&self.kayit).beslemeler.push(b);
        self.kaydet();
        bilgi!("RSS beslemesi eklendi: {ad} ({n} öğe görüldü, bunlar indirilmeyecek).");
        Ok((id, n))
    }

    pub fn duzenle(&self, id: &str, ad: Option<&str>, filtre: Option<&str>, haric: Option<&str>, aktif: Option<bool>) -> Result<(), String> {
        {
            let mut k = kilit(&self.kayit);
            let b = k.beslemeler.iter_mut().find(|b| b.id == id).ok_or(t!("Besleme bulunamadı.", "Feed not found."))?;
            if let Some(a) = ad.filter(|a| !a.trim().is_empty()) {
                b.ad = a.trim().chars().take(80).collect();
            }
            if let Some(f) = filtre {
                b.filtre = f.trim().chars().take(500).collect();
            }
            if let Some(h) = haric {
                b.haric = h.trim().chars().take(500).collect();
            }
            if let Some(a) = aktif {
                b.aktif = a;
            }
        }
        self.kaydet();
        Ok(())
    }

    pub fn sil(&self, id: &str) -> Result<(), String> {
        let ad = {
            let mut k = kilit(&self.kayit);
            let i = k.beslemeler.iter().position(|b| b.id == id).ok_or(t!("Besleme bulunamadı.", "Feed not found."))?;
            k.beslemeler.remove(i).ad
        };
        self.kaydet();
        bilgi!("RSS beslemesi kaldırıldı: {ad}");
        Ok(())
    }

    pub fn ayar(&self, aralik_dk: Option<u32>, bildir: Option<bool>) -> Result<(), String> {
        {
            let mut k = kilit(&self.kayit);
            if let Some(a) = aralik_dk {
                if !(5..=24 * 60).contains(&a) {
                    return Err(t!("Aralık 5 dakika ile 24 saat arasında olmalı.", "The interval must be between 5 minutes and 24 hours.").into());
                }
                k.aralik_dk = a;
            }
            if let Some(b) = bildir {
                k.bildir = b;
            }
        }
        self.kaydet();
        Ok(())
    }

    pub fn simdi(&self) {
        self.simdi_kontrol.notify_one();
    }

    pub async fn dongu(self, mut kapat: tokio::sync::watch::Receiver<bool>) {
        loop {
            let bekle = aralik(kilit(&self.kayit).aralik_dk);
            let zorla = tokio::select! {
                _ = kapat.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(60).min(bekle)) => false,
                _ = self.simdi_kontrol.notified() => true,
            };
            self.tur(zorla, bekle).await;
        }
    }

    /// Zamanı gelen (ya da `zorla` ise tüm) etkin beslemeleri okur.
    async fn tur(&self, zorla: bool, bekle: Duration) {
        let _tek = self.calisiyor.lock().await;
        let su_an = simdi();
        let sirada: Vec<Besleme> = kilit(&self.kayit)
            .beslemeler
            .iter()
            .filter(|b| b.aktif && (zorla || b.son_kontrol.is_none_or(|s| su_an.saturating_sub(s) >= bekle.as_secs())))
            .cloned()
            .collect();
        for b in sirada {
            let sonuc = besleme_oku(&b.url).await;
            let mut eklenenler: Vec<String> = Vec::new();
            let mut hata: Option<String> = None;
            let mut yeni_kimlikler: Vec<String> = Vec::new();
            match sonuc {
                Ok(ogeler) => {
                    let yeniler: Vec<&Oge> = ogeler.iter().filter(|o| !b.gorulen.contains(&o.kimlik)).collect();
                    for o in &yeniler {
                        if !eslesir(&o.baslik, &b.filtre, &b.haric) {
                            yeni_kimlikler.push(o.kimlik.clone());
                            continue;
                        }
                        if eklenenler.len() >= TUR_SINIRI || !indirilebilir(&o.link) {
                            yeni_kimlikler.push(o.kimlik.clone());
                            continue;
                        }
                        match self.indir(&o.link).await {
                            Ok(()) => {
                                yeni_kimlikler.push(o.kimlik.clone());
                                eklenenler.push(if o.baslik.is_empty() { o.link.clone() } else { o.baslik.clone() });
                            }
                            Err(e) => {
                                // İndirici hazır değilse öğe görülmedi sayılır; sonraki turda yeniden denenir.
                                hata = Some(tf!("indirmeye eklenemedi: {e}", "could not add to downloads: {e}"));
                            }
                        }
                    }
                }
                Err(e) => hata = Some(e),
            }
            let bildir = {
                let mut k = kilit(&self.kayit);
                let bildir = k.bildir;
                let Some(x) = k.beslemeler.iter_mut().find(|x| x.id == b.id) else { continue };
                x.son_kontrol = Some(simdi());
                if x.son_hata != hata {
                    if let Some(h) = &hata {
                        uyari!("RSS ({}): {h}", x.ad);
                    }
                }
                x.son_hata = hata;
                x.gorulen.extend(yeni_kimlikler);
                let fazla = x.gorulen.len().saturating_sub(GORULEN_SINIRI);
                x.gorulen.drain(..fazla);
                x.eklenen += eklenenler.len() as u64;
                for e in &eklenenler {
                    x.son_eklenenler.insert(0, e.chars().take(200).collect());
                }
                x.son_eklenenler.truncate(10);
                bildir
            };
            self.kaydet();
            if !eklenenler.is_empty() {
                bilgi!("RSS ({}): {} öğe indirmeye eklendi.", b.ad, eklenenler.len());
                if bildir {
                    let liste: String = eklenenler.iter().take(10).map(|e| format!("\n• {}", kisalt(e, 150))).collect();
                    let _ = self.telegram.sahibe_yaz(&tf!("📡 RSS · {}: {} yeni öğe indiriliyor{liste}", "📡 RSS · {}: downloading {} new items{liste}", html(&b.ad), eklenenler.len())).await;
                }
            }
        }
    }

    async fn indir(&self, link: &str) -> Result<(), String> {
        if !self.indirici.hazir() {
            return Err(t!("indirici hazır değil", "downloader not ready").into());
        }
        if kilit(&self.indirici.durum).alan_az {
            return Err(t!("telefonda boş alan az", "low free space on the phone").into());
        }
        self.indirici.rpc("aria2.addUri", vec![json!([link]), json!({})]).await.map(|_| ())
    }
}

fn kisalt(s: &str, n: usize) -> String {
    let k: String = s.chars().take(n).collect();
    html(&k)
}

fn html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn rss_cozumu() {
        let xml = r#"<?xml version="1.0"?><rss version="2.0" xmlns:nyaa="https://nyaa.si/xmlns/nyaa"><channel><title>Kanal</title>
          <item><title>Dizi S01E02 1080p &amp; Türkçe</title><link>https://ornek.com/a.torrent</link><guid isPermaLink="false">g2</guid></item>
          <item><title><![CDATA[Film <2024> 720p]]></title><link>https://ornek.com/sayfa</link>
            <enclosure url="https://ornek.com/dl?id=5&amp;x=1" type="application/x-bittorrent" length="1"/></item>
          <item><title>Mıknatıs</title><description>bak: magnet:?xt=urn:btih:abc&amp;dn=x</description><link>https://ornek.com/m</link></item>
          <item><title>Linksiz</title></item>
        </channel></rss>"#;
        let l = besleme_coz(xml);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0], Oge { baslik: "Dizi S01E02 1080p & Türkçe".into(), link: "https://ornek.com/a.torrent".into(), kimlik: "g2".into() });
        assert_eq!(l[1].baslik, "Film <2024> 720p");
        assert_eq!(l[1].link, "https://ornek.com/dl?id=5&x=1");
        assert_eq!(l[1].kimlik, "https://ornek.com/dl?id=5&x=1");
        assert_eq!(l[2].link, "magnet:?xt=urn:btih:abc&dn=x");
    }

    #[test]
    fn atom_cozumu() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>A</title>
          <entry><title type="text">Bölüm 3</title><id>urn:3</id><link rel="alternate" href="https://o.com/3"/><link rel="enclosure" href="https://o.com/3.torrent"/></entry>
          <entry><title>Bölüm 4</title><id>urn:4</id><link href='https://o.com/4.mkv'/></entry></feed>"#;
        let l = besleme_coz(xml);
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].link.as_str(), l[0].kimlik.as_str()), ("https://o.com/3.torrent", "urn:3"));
        assert_eq!(l[1].link, "https://o.com/4.mkv");
    }

    #[test]
    fn filtre() {
        assert!(eslesir("Dizi S01E02 1080p", "", ""));
        assert!(eslesir("Dizi S01E02 1080P WEB", "dizi 1080p", ""));
        assert!(!eslesir("Dizi S01E02 720p", "dizi 1080p", ""));
        assert!(eslesir("Başka 720p", "dizi 1080p, başka", ""));
        assert!(!eslesir("Dizi 1080p HEVC", "dizi 1080p", "hevc, x265"));
        assert!(eslesir("İSTANBUL", "istanbul", "") || eslesir("İSTANBUL", "i̇stanbul", ""));
        assert!(indirilebilir("magnet:?xt=urn:btih:abc") && indirilebilir("https://a.com/x.torrent") && !indirilebilir("javascript:1"));
    }

    #[test]
    fn varliklar() {
        assert_eq!(varlik_coz("a &amp; b &lt;c&gt; &#305; &#x131; &bilinmez; & son"), "a & b <c> ı ı &bilinmez; & son");
    }
}
