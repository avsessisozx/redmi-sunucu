//! Beyin: bilgisayardaki not kasasının telefondaki kopyası ve ona dışarıdan (claude.ai) erişim.
//!
//! - Senkron: Syncthing'de iki yönlü "beyin" klasörü (köprünün Syncthing'i), 30 gün sürüm geçmişi.
//! - Erişim: telefonun içinde (127.0.0.1) MCP sunucusu; dışarıya yalnız Tailscale Funnel ile
//!   `https://<telefon>.<tailnet>.ts.net/mcp` açılır. Her istek uzun rastgele anahtar (Bearer) ister.
//! - Araçlar kasanın dışına çıkamaz; silme dosyayı `.cop/` klasörüne taşır.

use crate::ayar::TailscaleAyar;
use crate::kasa::Kasa;
use crate::kopru::Kopru;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::{session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

/// MCP sunucusunun telefonun içindeki portu (dışarıya Funnel açar).
pub const MCP_PORTU: u16 = 8090;
const SON_ISLEM_SAYISI: usize = 30;

/// Senkrona girmeyenler (iki tarafta aynı olmalı; bilgisayar betiği de bunu yazar).
pub const STIGNORE: &str = "// Beyin: senkrona girmeyenler (redmi-sunucu yazdı)\n!/.cop\n/.*\n*.tmp\n";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BeyinSecenek {
    pub aktif: bool,
    /// Telefondaki kasa klasörü.
    pub kok: PathBuf,
    /// Erişim anahtarı (claude.ai connector'da "Bearer" olarak girilir).
    pub anahtar: String,
    /// Kasanın eşleneceği bilgisayarın Syncthing kimliği.
    pub cihaz: String,
    /// Tailscale Funnel ile dışarı açılsın mı.
    pub funnel: bool,
}

impl Default for BeyinSecenek {
    fn default() -> Self {
        BeyinSecenek {
            aktif: false,
            kok: PathBuf::from("/storage/emulated/0/Beyin"),
            anahtar: String::new(),
            cihaz: String::new(),
            funnel: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct BeyinDurum {
    /// kapali | acik | izin_gerekli | hata | tailscale_kapali | bekliyor
    pub funnel_durum: String,
    pub adres: Option<String>,
    pub funnel_link: Option<String>,
    pub funnel_hata: Option<String>,
    pub senkron: Value,
    pub senkron_hata: Option<String>,
    pub cakismalar: Vec<String>,
    pub not_sayisi: u64,
    pub son_islemler: Vec<String>,
    pub istek_sayisi: u64,
    pub hatali_giris: u64,
    pub son_hatali_giris: Option<u64>,
}

#[derive(Clone)]
pub struct Beyin {
    secenek: Arc<Mutex<BeyinSecenek>>,
    pub durum: Arc<Mutex<BeyinDurum>>,
    dosya: PathBuf,
    kopru: Kopru,
    ts: TailscaleAyar,
    yeniden: Arc<Notify>,
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn simdi() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Sabit zamanlı karşılaştırma (anahtar tahmini için zaman farkı vermesin).
fn esit(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |f, (x, y)| f | (x ^ y)) == 0
}

/// `Authorization: Bearer <anahtar>` başlığı doğru mu.
pub fn anahtar_dogru(baslik: Option<&str>, anahtar: &str) -> bool {
    let Some(b) = baslik else { return false };
    let Some(verilen) = b.strip_prefix("Bearer ").or_else(|| b.strip_prefix("bearer ")) else { return false };
    !anahtar.is_empty() && esit(verilen.trim().as_bytes(), anahtar.as_bytes())
}

/// `tailscale funnel status --json` çıktısında bu portu dışarı açan adres (https://…/mcp).
pub fn funnel_coz(json: &str, port: u16) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    let hedef = format!("127.0.0.1:{port}");
    for (konak, w) in v["Web"].as_object()? {
        let bizim = w["Handlers"].as_object().into_iter().flatten().any(|(yol, h)| {
            yol.starts_with("/mcp") && h["Proxy"].as_str().is_some_and(|p| p.contains(&hedef))
        });
        if bizim && v["AllowFunnel"][konak].as_bool() == Some(true) {
            let ad = konak.strip_suffix(":443").unwrap_or(konak);
            return Some(format!("https://{ad}/mcp"));
        }
    }
    None
}

/// Komut çıktısındaki Tailscale yönetim linki (Funnel izni için).
pub fn link_bul(metin: &str) -> Option<String> {
    let i = metin.find("https://login.tailscale.com/")?;
    Some(metin[i..].split_whitespace().next()?.trim_end_matches(['.', ',', ')']).to_string())
}

/// Tailscale henüz bağlanmamışken verdiği geçici hatalar.
pub fn tailscale_hazir_degil(cikti: &str) -> bool {
    ["NoState", "Starting", "NeedsLogin", "Stopped", "not running", "connection refused"].iter().any(|s| cikti.contains(s))
}

/// Kasadaki Syncthing çakışma dosyaları.
fn cakismalari_bul(kok: &Path) -> (Vec<String>, u64) {
    fn gez(kok: &Path, yol: &Path, c: &mut Vec<String>, n: &mut u64) {
        let Ok(oku) = std::fs::read_dir(yol) else { return };
        for e in oku.flatten() {
            let ad = e.file_name().to_string_lossy().into_owned();
            if ad.starts_with('.') {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                gez(kok, &p, c, n);
            } else {
                if ad.ends_with(".md") {
                    *n += 1;
                }
                if ad.contains(".sync-conflict-") {
                    c.push(p.strip_prefix(kok).unwrap_or(&p).to_string_lossy().into_owned());
                }
            }
        }
    }
    let (mut c, mut n) = (Vec::new(), 0);
    gez(kok, kok, &mut c, &mut n);
    c.sort();
    (c, n)
}

/// Panelden gelen ayar. Verilmeyen alan değişmez.
#[derive(Debug, Deserialize)]
pub struct BeyinIstek {
    pub aktif: Option<bool>,
    pub kok: Option<String>,
    pub cihaz: Option<String>,
    pub funnel: Option<bool>,
}

impl Beyin {
    pub fn yeni(veri_klasoru: &Path, kopru: Kopru, ts: TailscaleAyar) -> Self {
        let dosya = veri_klasoru.join("beyin.json");
        let mut s: BeyinSecenek =
            std::fs::read_to_string(&dosya).ok().and_then(|m| serde_json::from_str(&m).ok()).unwrap_or_default();
        let yeni_anahtar = s.anahtar.is_empty();
        if yeni_anahtar {
            s.anahtar = crate::ayar::rastgele_sifre(43);
        }
        let b = Beyin {
            secenek: Arc::new(Mutex::new(s)),
            durum: Default::default(),
            dosya,
            kopru,
            ts,
            yeniden: Arc::new(Notify::new()),
        };
        if yeni_anahtar {
            let _ = b.kaydet();
        }
        b
    }

    fn kaydet(&self) -> Result<(), String> {
        let s = kilit(&self.secenek).clone();
        let metin = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
        let gecici = self.dosya.with_extension("json.yeni");
        std::fs::write(&gecici, metin).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&gecici, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&gecici, &self.dosya).map_err(|e| e.to_string())
    }

    pub fn secenek(&self) -> BeyinSecenek {
        kilit(&self.secenek).clone()
    }

    fn kasa(&self) -> Kasa {
        Kasa::yeni(kilit(&self.secenek).kok.clone())
    }

    pub fn ayarla(&self, i: BeyinIstek) -> Result<(), String> {
        {
            let mut s = kilit(&self.secenek);
            let mut yeni = s.clone();
            if let Some(a) = i.aktif {
                yeni.aktif = a;
            }
            if let Some(f) = i.funnel {
                yeni.funnel = f;
            }
            if let Some(k) = i.kok {
                let k = PathBuf::from(k.trim());
                if !k.is_absolute() || k.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                    return Err(t!("Kasa klasörü tam yol olmalı (ör. /storage/emulated/0/Beyin).", "The vault folder must be a full path (e.g. /storage/emulated/0/Beyin).").into());
                }
                yeni.kok = k;
            }
            if let Some(c) = i.cihaz {
                yeni.cihaz = if c.trim().is_empty() {
                    String::new()
                } else {
                    crate::kopru::cihaz_id_duzelt(&c).ok_or(t!("Bilgisayarın Syncthing kimliği hatalı.", "The computer's Syncthing ID is wrong."))?
                };
            }
            *s = yeni;
        }
        self.kaydet()?;
        self.yeniden.notify_one();
        Ok(())
    }

    pub fn anahtar_yenile(&self) -> Result<String, String> {
        let a = crate::ayar::rastgele_sifre(43);
        kilit(&self.secenek).anahtar = a.clone();
        self.kaydet()?;
        bilgi!("Beyin: erişim anahtarı yenilendi (eski anahtar artık geçmez).");
        Ok(a)
    }

    pub fn panel_bilgisi(&self) -> Value {
        let s = self.secenek();
        let mut v = serde_json::to_value(kilit(&self.durum).clone()).unwrap_or(Value::Null);
        v["aktif"] = s.aktif.into();
        v["kok"] = s.kok.to_string_lossy().into();
        v["cihaz"] = s.cihaz.into();
        v["funnel"] = s.funnel.into();
        v["port"] = MCP_PORTU.into();
        v
    }

    fn islem_kaydet(&self, metin: String) {
        let mut d = kilit(&self.durum);
        d.son_islemler.insert(0, format!("{} {metin}", simdi()));
        d.son_islemler.truncate(SON_ISLEM_SAYISI);
    }

    /// Yazan araçlardan sonra: günlük, panel ve Syncthing'e hemen tarama.
    fn yazildi(&self, arac: &str, yol: &str, r: &Result<String, String>) {
        match r {
            Ok(_) => {
                bilgi!("Beyin (MCP): {arac} {yol}");
                self.islem_kaydet(format!("{arac} {yol}"));
                let k = self.kopru.clone();
                let alt = yol.trim_matches('/').to_string();
                let sil = arac == "sil";
                tokio::spawn(async move {
                    k.beyin_tara(&alt).await;
                    if sil {
                        k.beyin_tara(".cop").await; // çöpe taşınan kopya da bilgisayara gitsin
                    }
                });
            }
            Err(e) => self.islem_kaydet(format!("{arac} {yol} → hata: {e}")),
        }
    }

    // ---------- HTTP (MCP) ----------

    /// 127.0.0.1:8090'da dinlenecek yönlendirici: anahtar denetimi + MCP.
    pub fn yonlendirici(&self) -> axum::Router {
        let mut cfg = StreamableHttpServerConfig::default().disable_allowed_hosts();
        // Durumsuz: telefon yeniden başlasa da istemcinin oturumu bozulmaz.
        cfg.legacy_session_mode = false;
        cfg.json_response = true;
        let b = self.clone();
        let hizmet = StreamableHttpService::new(
            move || Ok(Araclar { beyin: b.clone() }),
            Arc::new(LocalSessionManager::default()),
            cfg,
        );
        // Funnel yolu öneki kırpıp kırpmamasına göre /mcp ya da / gelir; ikisi de aynı hizmet.
        axum::Router::new()
            .route_service("/mcp", hizmet.clone())
            .route_service("/", hizmet)
            .layer(axum::middleware::from_fn_with_state(self.clone(), bekci))
    }

    // ---------- Döngü ----------

    pub async fn dongu(self, mut kapat: tokio::sync::watch::Receiver<bool>) {
        let mut son_funnel_denemesi = 0u64;
        let mut funnel_bizde = false;
        loop {
            if *kapat.borrow() {
                return;
            }
            let s = self.secenek();
            if s.aktif {
                if let Err(e) = std::fs::create_dir_all(&s.kok) {
                    kilit(&self.durum).senkron_hata = Some(tf!("Kasa klasörü açılamadı: {e}", "Could not open the vault folder: {e}"));
                }
                let ig = s.kok.join(".stignore");
                if !ig.exists() {
                    let _ = std::fs::write(&ig, STIGNORE);
                }
                // Syncthing klasörü ve durumu.
                let senkron = if s.cihaz.is_empty() {
                    Err(t!("Bilgisayarın Syncthing kimliği girilmedi.", "The computer's Syncthing ID was not entered.").to_string())
                } else {
                    match self.kopru.beyin_klasoru_kur(&s.kok, &s.cihaz).await {
                        Ok(_) => self.kopru.beyin_durumu(&s.cihaz).await,
                        Err(e) => Err(e),
                    }
                };
                let (cak, n) = {
                    let kok = s.kok.clone();
                    tokio::task::spawn_blocking(move || cakismalari_bul(&kok)).await.unwrap_or_default()
                };
                {
                    let mut d = kilit(&self.durum);
                    match senkron {
                        Ok(v) => {
                            d.senkron = v;
                            d.senkron_hata = None;
                        }
                        Err(e) => {
                            d.senkron = Value::Null;
                            d.senkron_hata = Some(e);
                        }
                    }
                    if cak.len() > d.cakismalar.len() {
                        uyari!("Beyin: {} çakışma dosyası var (aynı not iki yerde birden değişmiş).", cak.len());
                    }
                    d.cakismalar = cak;
                    d.not_sayisi = n;
                }
            }
            // Funnel.
            self.funnel_ayarla(&s, &mut son_funnel_denemesi, &mut funnel_bizde).await;
            tokio::select! {
                _ = self.yeniden.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                _ = kapat.changed() => return,
            }
        }
    }

    async fn funnel_ayarla(&self, s: &BeyinSecenek, son_deneme: &mut u64, bizde: &mut bool) {
        let isteniyor = s.aktif && s.funnel;
        if !self.ts.aktif {
            let mut d = kilit(&self.durum);
            d.funnel_durum = if isteniyor { "tailscale_kapali".into() } else { "kapali".into() };
            d.adres = None;
            return;
        }
        let (tamam, cikti) = crate::tailscale::komut(&self.ts, &["funnel", "status", "--json"], Duration::from_secs(10)).await;
        let adres = if tamam { funnel_coz(&cikti, MCP_PORTU) } else { None };
        if !tamam {
            let mut d = kilit(&self.durum);
            d.funnel_durum = if isteniyor { "bekliyor".into() } else { "kapali".into() };
            d.funnel_hata = Some(tf!("Tailscale'e ulaşılamadı: {}", "Could not reach Tailscale: {}", cikti.chars().take(200).collect::<String>()));
            return;
        }
        match (isteniyor, &adres) {
            (true, Some(a)) => {
                if !*bizde {
                    bilgi!("Beyin: dışarıdan erişim açık: {a}");
                    *bizde = true;
                }
                let mut d = kilit(&self.durum);
                d.funnel_durum = "acik".into();
                d.adres = Some(a.clone());
                d.funnel_link = None;
                d.funnel_hata = None;
            }
            (true, None) => {
                // En çok 5 dakikada bir dene (izin yoksa komut linki yazıp bekliyor).
                if simdi().saturating_sub(*son_deneme) < 300 {
                    return;
                }
                *son_deneme = simdi();
                let hedef = format!("http://127.0.0.1:{MCP_PORTU}/mcp");
                let (ok, cikti) = crate::tailscale::komut(
                    &self.ts,
                    &["funnel", "--bg", "--https=443", "--set-path=/mcp", &hedef],
                    Duration::from_secs(15),
                )
                .await;
                let mut d = kilit(&self.durum);
                d.adres = None;
                if let Some(l) = link_bul(&cikti) {
                    d.funnel_durum = "izin_gerekli".into();
                    d.funnel_link = Some(l);
                    d.funnel_hata = None;
                } else if ok {
                    d.funnel_durum = "bekliyor".into();
                    d.funnel_hata = None;
                    *son_deneme = 0;
                    self.yeniden.notify_one();
                } else if tailscale_hazir_degil(&cikti) {
                    // Açılışta tailscaled henüz bağlanmamış: hata sayma, bir sonraki turda (1 dk) yeniden dene.
                    d.funnel_durum = "bekliyor".into();
                    d.funnel_hata = None;
                    *son_deneme = 0;
                } else {
                    d.funnel_durum = "hata".into();
                    d.funnel_hata = Some(cikti.chars().take(400).collect());
                    uyari!("Beyin: Funnel açılamadı: {}", cikti.chars().take(200).collect::<String>());
                }
            }
            (false, Some(_)) => {
                let (ok, cikti) =
                    crate::tailscale::komut(&self.ts, &["funnel", "--https=443", "--set-path=/mcp", "off"], Duration::from_secs(15)).await;
                if ok {
                    bilgi!("Beyin: dışarıdan erişim kapatıldı.");
                } else {
                    uyari!("Beyin: Funnel kapatılamadı: {}", cikti.chars().take(200).collect::<String>());
                }
                *bizde = false;
                let mut d = kilit(&self.durum);
                d.funnel_durum = "kapali".into();
                d.adres = None;
            }
            (false, None) => {
                let mut d = kilit(&self.durum);
                d.funnel_durum = "kapali".into();
                d.adres = None;
                d.funnel_link = None;
            }
        }
    }
}

/// Her MCP isteğinde: modül açık mı, anahtar doğru mu.
async fn bekci(State(b): State<Beyin>, istek: Request, sonraki: Next) -> Response {
    let (aktif, anahtar) = {
        let s = kilit(&b.secenek);
        (s.aktif, s.anahtar.clone())
    };
    if !aktif {
        return (StatusCode::SERVICE_UNAVAILABLE, t!("Beyin kapalı", "Beyin is off")).into_response();
    }
    let baslik = istek.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    if !anahtar_dogru(baslik, &anahtar) {
        let ilk = {
            let mut d = kilit(&b.durum);
            d.hatali_giris += 1;
            let ilk = d.son_hatali_giris.is_none_or(|t| simdi().saturating_sub(t) > 600);
            d.son_hatali_giris = Some(simdi());
            ilk
        };
        if ilk {
            uyari!("Beyin: anahtarsız ya da yanlış anahtarlı istek reddedildi.");
        }
        // Tahmin denemelerini yavaşlat.
        tokio::time::sleep(Duration::from_secs(1)).await;
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], t!("Anahtar gerekli", "Key required")).into_response();
    }
    kilit(&b.durum).istek_sayisi += 1;
    sonraki.run(istek).await
}

// ---------- MCP araçları ----------

#[derive(Clone)]
struct Araclar {
    beyin: Beyin,
}

fn sonuc(r: Result<String, String>) -> Result<CallToolResult, ErrorData> {
    Ok(match r {
        Ok(s) => CallToolResult::success(vec![ContentBlock::text(s)]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(e)]),
    })
}

fn elli() -> usize {
    50
}

#[derive(Deserialize, schemars::JsonSchema)]
struct AraIstek {
    /// Aranacak metin (büyük/küçük harf ve i/ı farkı yok sayılır).
    sorgu: String,
    /// Yalnız bu klasörde ara (boş = tüm kasa).
    #[serde(default)]
    klasor: String,
    /// En çok kaç eşleşme (varsayılan 50, en çok 200).
    #[serde(default = "elli")]
    en_fazla: usize,
    /// Aynı çağrıda aranacak başka sorgular (herhangi biri eşleşirse satır gelir; en çok 20 toplam).
    /// Ör. sorgu "MB/s", ek_sorgular ["Mbps", "aktarım hızı"].
    #[serde(default)]
    ek_sorgular: Vec<String>,
    /// Eşleşen satırın önünden ve arkasından kaç satır daha gösterilsin (0-10, varsayılan 0).
    #[serde(default)]
    cevre: usize,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct OkuCokluIstek {
    /// Okunacak dosyaların kasa içindeki yolları (en çok 20, toplam 1 MB).
    yollar: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct OkuIstek {
    /// Kasa içindeki dosya yolu, ör. "🔮 850-Companion/Threads.md".
    yol: String,
    /// Okumaya başlanacak satır (1'den başlar). Boşsa dosyanın tamamı.
    baslangic: Option<usize>,
    /// Kaç satır okunsun.
    adet: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ListeleIstek {
    /// Kasa içindeki klasör (boş = kök).
    #[serde(default)]
    klasor: String,
    /// Alt klasörler de listelensin mi.
    #[serde(default)]
    derin: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct YazIstek {
    /// Yeni dosyanın kasa içindeki yolu (klasörler yoksa açılır).
    yol: String,
    /// Dosya içeriği (Markdown).
    icerik: String,
    /// Dosya varsa üzerine yazılsın mı (varsayılan hayır).
    #[serde(default)]
    uzerine_yaz: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DuzenleIstek {
    /// Dosyanın kasa içindeki yolu.
    yol: String,
    /// Değiştirilecek metin; dosyada tam olarak bir kez geçmeli.
    eski: String,
    /// Yerine konacak metin.
    yeni: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct EkleIstek {
    /// Dosyanın kasa içindeki yolu (yoksa oluşturulur).
    yol: String,
    /// Dosyanın sonuna eklenecek metin.
    metin: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SilIstek {
    /// Çöpe (.cop/) taşınacak dosya ya da klasör.
    yol: String,
}

#[tool_router]
impl Araclar {
    #[tool(description = "Kasadaki notlarda ve dosya adlarında metin arar. Birden fazla kelimeyi tek çağrıda aramak için 'ek_sorgular' ver (herhangi biri eşleşirse gelir, her sorgunun eşleşme sayısı başta yazar). 'cevre' ile eşleşen satırın çevresindeki satırlar da gelir. Sonuç 'yol:satır: metin' biçimindedir; cevre varsa '── yol:a-b' başlıklı parçalar, eşleşen satır '>' ile işaretli.")]
    async fn ara(&self, Parameters(i): Parameters<AraIstek>) -> Result<CallToolResult, ErrorData> {
        let k = self.beyin.kasa();
        let mut sorgular = vec![i.sorgu];
        sorgular.extend(i.ek_sorgular);
        sonuc(
            tokio::task::spawn_blocking(move || k.ara_coklu(&sorgular, &i.klasor, i.en_fazla, i.cevre))
                .await
                .unwrap_or_else(|e| Err(e.to_string())),
        )
    }

    #[tool(description = "Birden fazla dosyayı tek çağrıda baştan sona okur (en çok 20 dosya, toplam 1 MB). Her dosya '=== yol (N satır) ===' başlığıyla gelir; okunamayan dosya hatası diğerlerini durdurmaz.")]
    async fn oku_coklu(&self, Parameters(i): Parameters<OkuCokluIstek>) -> Result<CallToolResult, ErrorData> {
        let k = self.beyin.kasa();
        sonuc(tokio::task::spawn_blocking(move || k.oku_coklu(&i.yollar)).await.unwrap_or_else(|e| Err(e.to_string())))
    }

    #[tool(description = "Kasadaki bir dosyayı okur; istenirse yalnız belirli satırları (satır numaralı).")]
    async fn oku(&self, Parameters(i): Parameters<OkuIstek>) -> Result<CallToolResult, ErrorData> {
        sonuc(self.beyin.kasa().oku(&i.yol, i.baslangic, i.adet))
    }

    #[tool(description = "Kasadaki bir klasörün içeriğini listeler (gizli klasörler hariç).")]
    async fn listele(&self, Parameters(i): Parameters<ListeleIstek>) -> Result<CallToolResult, ErrorData> {
        let k = self.beyin.kasa();
        sonuc(tokio::task::spawn_blocking(move || k.listele(&i.klasor, i.derin)).await.unwrap_or_else(|e| Err(e.to_string())))
    }

    #[tool(description = "Yeni dosya oluşturur. Var olan dosyayı değiştirmek için 'duzenle' ya da 'ekle' kullan.")]
    async fn yaz(&self, Parameters(i): Parameters<YazIstek>) -> Result<CallToolResult, ErrorData> {
        let r = self.beyin.kasa().yaz(&i.yol, &i.icerik, i.uzerine_yaz);
        self.beyin.yazildi("yaz", &i.yol, &r);
        sonuc(r)
    }

    #[tool(description = "Dosyada tam olarak bir kez geçen 'eski' metni 'yeni' ile değiştirir. Önce 'oku' ile güncel hâline bak.")]
    async fn duzenle(&self, Parameters(i): Parameters<DuzenleIstek>) -> Result<CallToolResult, ErrorData> {
        let r = self.beyin.kasa().duzenle(&i.yol, &i.eski, &i.yeni);
        self.beyin.yazildi("duzenle", &i.yol, &r);
        sonuc(r)
    }

    #[tool(description = "Dosyanın sonuna metin ekler (dosya yoksa oluşturur).")]
    async fn ekle(&self, Parameters(i): Parameters<EkleIstek>) -> Result<CallToolResult, ErrorData> {
        let r = self.beyin.kasa().ekle(&i.yol, &i.metin);
        self.beyin.yazildi("ekle", &i.yol, &r);
        sonuc(r)
    }

    #[tool(description = "Dosyayı ya da klasörü silmez, kasadaki .cop/ klasörüne taşır (geri alınabilir).")]
    async fn sil(&self, Parameters(i): Parameters<SilIstek>) -> Result<CallToolResult, ErrorData> {
        let r = self.beyin.kasa().sil(&i.yol);
        self.beyin.yazildi("sil", &i.yol, &r);
        sonuc(r)
    }

    #[tool(description = "Telefondaki kasanın bilgisayarla senkron durumunu ve çakışma dosyalarını gösterir.")]
    async fn senkron_durumu(&self) -> Result<CallToolResult, ErrorData> {
        let s = self.beyin.secenek();
        let canli = if s.cihaz.is_empty() {
            Err(t!("Bilgisayar kimliği girilmedi.", "The computer ID was not entered.").to_string())
        } else {
            self.beyin.kopru.beyin_durumu(&s.cihaz).await
        };
        let d = kilit(&self.beyin.durum).clone();
        let v = serde_json::json!({
            "senkron": canli.unwrap_or_else(Value::String),
            "cakismalar": d.cakismalar,
            "not_sayisi": d.not_sayisi,
            "son_islemler": d.son_islemler.iter().take(10).collect::<Vec<_>>(),
        });
        sonuc(Ok(serde_json::to_string_pretty(&v).unwrap_or_default()))
    }
}

#[tool_handler]
impl ServerHandler for Araclar {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Kullanıcının 'Beyin' not kasası (Obsidian, Markdown). Telefonda durur ve bilgisayarla eşlenir. \
             Bulmak için 'ara' ya da 'listele', okumak için 'oku'. Çağrı sayısını az tut: birkaç kelimeyi tek \
             'ara' çağrısında 'ek_sorgular' ile ara, bağlam için 'cevre' ver, birkaç dosyayı 'oku_coklu' ile birlikte oku. Var olan notu değiştirirken 'duzenle' \
             (tek eşleşen parça) ya da 'ekle' kullan; 'yaz' yeni dosya içindir. 'sil' çöpe taşır. \
             Kasadaki AGENTS.md düzenine uy: kullanıcı notlarını ezme, kendi kartını/kaydını güncelle.",
        )
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn anahtar_denetimi() {
        assert!(anahtar_dogru(Some("Bearer abc123"), "abc123"));
        assert!(anahtar_dogru(Some("bearer abc123 "), "abc123"));
        assert!(!anahtar_dogru(Some("Bearer abc124"), "abc123"));
        assert!(!anahtar_dogru(Some("Basic abc123"), "abc123"));
        assert!(!anahtar_dogru(None, "abc123"));
        assert!(!anahtar_dogru(Some("Bearer "), ""));
    }

    #[test]
    fn funnel_durumu_cozulur() {
        let j = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"redmi.tail1234.ts.net:443":{"Handlers":{"/mcp":{"Proxy":"http://127.0.0.1:8090/mcp"}}}},"AllowFunnel":{"redmi.tail1234.ts.net:443":true}}"#;
        assert_eq!(funnel_coz(j, 8090).as_deref(), Some("https://redmi.tail1234.ts.net/mcp"));
        assert_eq!(funnel_coz(j, 8091), None);
        let kapali = j.replace("\"AllowFunnel\":{\"redmi.tail1234.ts.net:443\":true}", "\"AllowFunnel\":{}");
        assert_eq!(funnel_coz(&kapali, 8090), None);
        assert_eq!(funnel_coz("{}", 8090), None);
        assert_eq!(funnel_coz("bozuk", 8090), None);
    }

    #[test]
    fn izin_linki_bulunur() {
        let m = "Funnel is not enabled on your tailnet.\nTo enable, visit:\n\n         https://login.tailscale.com/f/funnel?node=nABC123\n";
        assert_eq!(link_bul(m).as_deref(), Some("https://login.tailscale.com/f/funnel?node=nABC123"));
        assert_eq!(link_bul("hata yok"), None);
        assert!(tailscale_hazir_degil("unexpected state: NoState"));
        assert!(!tailscale_hazir_degil("funnel not allowed"));
    }

    #[test]
    fn cakismalar_bulunur() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/.stversions")).unwrap();
        std::fs::write(d.path().join("a/not.md"), "x").unwrap();
        std::fs::write(d.path().join("a/not.sync-conflict-20261204-101010-ABCDEFG.md"), "y").unwrap();
        std::fs::write(d.path().join("a/.stversions/eski.sync-conflict-1.md"), "z").unwrap();
        let (c, n) = cakismalari_bul(d.path());
        assert_eq!(c, vec!["a/not.sync-conflict-20261204-101010-ABCDEFG.md".to_string()]);
        assert_eq!(n, 2);
    }
}
