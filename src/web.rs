//! Web paneli ve dosya sunucusu (axum).

use crate::ayar::Ayar;
use crate::baglanti;
use crate::denetci::PaylasilanServisler;
use crate::gunluk;
use crate::pil::PaylasilanPil;
use crate::guncelleme::PaylasilanGuncelleme;
use crate::indirme::Indirici;
use crate::tailscale::PaylasilanUzak;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::AsyncWriteExt;

pub const SURUM: &str = env!("CARGO_PKG_VERSION");
const PANEL: &str = include_str!("panel.html");

#[derive(Clone)]
pub struct Durum {
    pub ayar: Arc<Ayar>,
    pub pil: PaylasilanPil,
    pub servisler: PaylasilanServisler,
    pub uzak: PaylasilanUzak,
    pub guncelleme: PaylasilanGuncelleme,
    pub indirici: Indirici,
    pub baslangic: Instant,
    pub dinleme: &'static str,
}

pub fn yonlendirici(durum: Durum) -> Router {
    let korumali = Router::new()
        .route("/", get(panel))
        .route("/api/durum", get(api_durum))
        .route("/api/dosyalar", get(api_dosyalar))
        .route("/api/indir", get(api_indir))
        .route(
            "/api/yukle",
            post(api_yukle).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/klasor", post(api_klasor))
        .route("/api/sil", post(api_sil))
        .route("/api/uzak", get(api_uzak))
        .route("/api/guncelleme", get(api_guncelleme))
        .route("/api/guncelleme/kontrol", post(api_guncelleme_kontrol))
        .route("/api/guncelleme/kur", post(api_guncelleme_kur))
        .route("/api/yeniden-baslat", post(api_yeniden_baslat))
        .route("/api/indirmeler", get(api_indirmeler))
        .route("/api/indirmeler/ekle", post(api_indirme_ekle))
        .route(
            "/api/indirmeler/torrent",
            post(api_indirme_torrent).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/api/indirmeler/iptal", post(api_indirme_iptal))
        .route("/api/indirmeler/duraklat", post(api_indirme_duraklat))
        .route("/api/indirmeler/devam", post(api_indirme_devam))
        .route("/api/indirmeler/temizle", post(api_indirme_temizle))
        .route("/api/gunluk", get(api_gunluk))
        .route("/api/hata-raporu", get(api_hata_raporu))
        .layer(middleware::from_fn_with_state(durum.clone(), giris_kontrol));
    Router::new()
        .route("/saglik", get(|| async { "tamam" }))
        .merge(korumali)
        .with_state(durum)
}

// ---------- Giriş ----------

fn sabit_zamanli_esit(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn giris_gecerli(basliklar: &HeaderMap, kullanici: &str, sifre: &str) -> bool {
    let Some(deger) = basliklar.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(kod) = deger.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(cozulmus) = base64::engine::general_purpose::STANDARD.decode(kod.trim()) else {
        return false;
    };
    let beklenen = format!("{kullanici}:{sifre}");
    sabit_zamanli_esit(&cozulmus, beklenen.as_bytes())
}

async fn giris_kontrol(State(d): State<Durum>, istek: Request, sonraki: Next) -> Response {
    if giris_gecerli(istek.headers(), &d.ayar.kullanici, &d.ayar.sifre) {
        return sonraki.run(istek).await;
    }
    if istek.headers().contains_key(header::AUTHORIZATION) {
        uyari!("Hatalı giriş denemesi: {}", istek.uri().path());
        // Şifre denemelerini yavaşlat.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"Redmi Sunucu\", charset=\"UTF-8\"")],
        "Giriş gerekli",
    )
        .into_response()
}

// ---------- Hata yanıtı ----------

pub struct Hata(StatusCode, String);

impl IntoResponse for Hata {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "hata": self.1 }))).into_response()
    }
}

fn kotu(m: impl Into<String>) -> Hata {
    Hata(StatusCode::BAD_REQUEST, m.into())
}
fn bulunamadi(m: impl Into<String>) -> Hata {
    Hata(StatusCode::NOT_FOUND, m.into())
}
fn ic(m: impl std::fmt::Display) -> Hata {
    Hata(StatusCode::INTERNAL_SERVER_ERROR, m.to_string())
}

// ---------- Güvenli yol ----------

/// Kullanıcıdan gelen göreli yolu kök klasör içinde güvenli bir yola çevirir.
/// "..", mutlak yol ve kök dışına çıkan sembolik bağlar reddedilir.
pub fn guvenli_yol(kok: &Path, goreli: &str) -> Result<PathBuf, Hata> {
    if goreli.contains('\0') || goreli.contains('\\') {
        return Err(kotu("geçersiz yol"));
    }
    let mut sonuc = kok.to_path_buf();
    for parca in Path::new(goreli.trim_start_matches('/')).components() {
        match parca {
            Component::Normal(p) => sonuc.push(p),
            Component::CurDir => {}
            _ => return Err(kotu("geçersiz yol")),
        }
    }
    // Var olan en derin üst klasörü bulup gerçek yolunun kök içinde olduğunu doğrula.
    let kok_gercek = kok.canonicalize().map_err(|e| ic(format!("kök klasör okunamadı: {e}")))?;
    let mut kontrol = sonuc.clone();
    while !kontrol.exists() {
        if !kontrol.pop() {
            return Err(kotu("geçersiz yol"));
        }
    }
    let gercek = kontrol.canonicalize().map_err(ic)?;
    if !gercek.starts_with(&kok_gercek) {
        return Err(kotu("kök klasör dışına çıkılamaz"));
    }
    Ok(sonuc)
}

fn dosya_adi_temizle(ad: &str) -> Option<String> {
    let ad = ad.rsplit(['/', '\\']).next()?.trim();
    if ad.is_empty() || ad == "." || ad == ".." || ad.contains('\0') {
        return None;
    }
    Some(ad.to_string())
}

// ---------- Panel ----------

async fn panel() -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Html(PANEL.replace("{{SURUM}}", SURUM)),
    )
}

#[derive(Serialize)]
pub struct Disk {
    pub toplam: u64,
    pub bos: u64,
}

pub fn disk_bilgisi(yol: &Path) -> Option<Disk> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(yol.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let blok = s.f_frsize as u64;
    Some(Disk {
        toplam: s.f_blocks as u64 * blok,
        bos: s.f_bavail as u64 * blok,
    })
}

fn sistem_acik_kalma() -> Option<u64> {
    std::fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .map(|s| s as u64)
}

fn bellek() -> Option<(u64, u64)> {
    let m = std::fs::read_to_string("/proc/meminfo").ok()?;
    let al = |anahtar: &str| -> Option<u64> {
        m.lines()
            .find(|l| l.starts_with(anahtar))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
            .map(|kb| kb * 1024)
    };
    Some((al("MemTotal:")?, al("MemAvailable:")?))
}

async fn api_durum(State(d): State<Durum>) -> impl IntoResponse {
    let pil = d.pil.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let servisler = d.servisler.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (bellek_toplam, bellek_bos) = bellek().unwrap_or((0, 0));
    let uzak = d.uzak.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Json(serde_json::json!({
        "uzak": uzak,
        "guncelleme": guncelleme_json(&d),
        "surum": SURUM,
        "program_suresi": d.baslangic.elapsed().as_secs(),
        "sistem_suresi": sistem_acik_kalma(),
        "pil": pil,
        "disk": disk_bilgisi(&d.ayar.dosya_klasoru),
        "bellek": { "toplam": bellek_toplam, "bos": bellek_bos },
        "servisler": servisler,
        "adresler": baglanti::adresler(),
        "port": d.ayar.port,
        "dinleme": d.dinleme,
        "dosya_klasoru": d.ayar.dosya_klasoru.display().to_string(),
    }))
}

// ---------- Dosyalar ----------

#[derive(Deserialize)]
struct YolSorgu {
    #[serde(default)]
    yol: String,
}

#[derive(Serialize)]
struct Girdi {
    ad: String,
    klasor: bool,
    boyut: u64,
    degistirme: u64,
}

async fn api_dosyalar(State(d): State<Durum>, Query(q): Query<YolSorgu>) -> Result<impl IntoResponse, Hata> {
    let yol = guvenli_yol(&d.ayar.dosya_klasoru, &q.yol)?;
    let mut oku = tokio::fs::read_dir(&yol).await.map_err(|e| bulunamadi(format!("klasör açılamadı: {e}")))?;
    let mut girdiler = Vec::new();
    while let Some(g) = oku.next_entry().await.map_err(ic)? {
        let Ok(m) = g.metadata().await else { continue };
        let ad = g.file_name().to_string_lossy().to_string();
        if ad.starts_with(".yukleniyor-") {
            continue;
        }
        girdiler.push(Girdi {
            ad,
            klasor: m.is_dir(),
            boyut: if m.is_dir() { 0 } else { m.len() },
            degistirme: m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        });
    }
    girdiler.sort_by(|a, b| b.klasor.cmp(&a.klasor).then(a.ad.to_lowercase().cmp(&b.ad.to_lowercase())));
    Ok(Json(serde_json::json!({ "yol": q.yol, "girdiler": girdiler })))
}

fn yuzde_kodla(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

async fn api_indir(State(d): State<Durum>, Query(q): Query<YolSorgu>) -> Result<Response, Hata> {
    let yol = guvenli_yol(&d.ayar.dosya_klasoru, &q.yol)?;
    let m = tokio::fs::metadata(&yol).await.map_err(|_| bulunamadi("dosya yok"))?;
    if m.is_dir() {
        return Err(kotu("klasör indirilemez"));
    }
    let dosya = tokio::fs::File::open(&yol).await.map_err(ic)?;
    let ad = yol.file_name().map(|a| a.to_string_lossy().to_string()).unwrap_or_default();
    let ascii: String = ad.chars().map(|c| if c.is_ascii_graphic() && c != '"' { c } else { '_' }).collect();
    let mut yanit = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(dosya)));
    let h = yanit.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(m.len()));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        yuzde_kodla(&ad)
    )) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(yanit)
}

async fn api_yukle(
    State(d): State<Durum>,
    Query(q): Query<YolSorgu>,
    mut cok: Multipart,
) -> Result<impl IntoResponse, Hata> {
    let klasor = guvenli_yol(&d.ayar.dosya_klasoru, &q.yol)?;
    if !klasor.is_dir() {
        return Err(bulunamadi("hedef klasör yok"));
    }
    let mut kaydedilen = Vec::new();
    while let Some(mut alan) = cok.next_field().await.map_err(|e| kotu(format!("yükleme okunamadı: {e}")))? {
        let Some(ad) = alan.file_name().and_then(dosya_adi_temizle) else { continue };
        let gecici = klasor.join(format!(".yukleniyor-{ad}"));
        let hedef = klasor.join(&ad);
        let mut f = tokio::fs::File::create(&gecici).await.map_err(ic)?;
        let mut boyut = 0u64;
        loop {
            match alan.chunk().await {
                Ok(Some(parca)) => {
                    boyut += parca.len() as u64;
                    if let Err(e) = f.write_all(&parca).await {
                        let _ = tokio::fs::remove_file(&gecici).await;
                        return Err(ic(format!("yazılamadı: {e}")));
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&gecici).await;
                    return Err(kotu(format!("yükleme yarıda kesildi: {e}")));
                }
            }
        }
        f.flush().await.map_err(ic)?;
        drop(f);
        tokio::fs::rename(&gecici, &hedef).await.map_err(ic)?;
        bilgi!("Yüklendi: {} ({boyut} bayt)", hedef.display());
        kaydedilen.push(serde_json::json!({ "ad": ad, "boyut": boyut }));
    }
    if kaydedilen.is_empty() {
        return Err(kotu("dosya gönderilmedi"));
    }
    Ok(Json(serde_json::json!({ "kaydedilen": kaydedilen })))
}

#[derive(Deserialize)]
struct KlasorIstek {
    #[serde(default)]
    yol: String,
    ad: String,
}

async fn api_klasor(State(d): State<Durum>, Json(i): Json<KlasorIstek>) -> Result<impl IntoResponse, Hata> {
    let ust = guvenli_yol(&d.ayar.dosya_klasoru, &i.yol)?;
    let ad = dosya_adi_temizle(&i.ad).ok_or_else(|| kotu("geçersiz klasör adı"))?;
    let yeni = ust.join(&ad);
    if yeni.exists() {
        return Err(kotu("bu adda bir şey zaten var"));
    }
    tokio::fs::create_dir(&yeni).await.map_err(ic)?;
    Ok(Json(serde_json::json!({ "tamam": true })))
}

#[derive(Deserialize)]
struct SilIstek {
    yol: String,
}

async fn api_sil(State(d): State<Durum>, Json(i): Json<SilIstek>) -> Result<impl IntoResponse, Hata> {
    let yol = guvenli_yol(&d.ayar.dosya_klasoru, &i.yol)?;
    let m = tokio::fs::symlink_metadata(&yol).await.map_err(|_| bulunamadi("bulunamadı"))?;
    let kok = d.ayar.dosya_klasoru.canonicalize().map_err(ic)?;
    if yol.canonicalize().map(|g| g == kok).unwrap_or(false) {
        return Err(kotu("kök klasör silinemez"));
    }
    if m.is_dir() {
        tokio::fs::remove_dir_all(&yol).await.map_err(ic)?;
    } else {
        tokio::fs::remove_file(&yol).await.map_err(ic)?;
    }
    bilgi!("Silindi: {}", yol.display());
    Ok(Json(serde_json::json!({ "tamam": true })))
}

// ---------- Uzaktan erişim ----------

async fn api_uzak(State(d): State<Durum>) -> impl IntoResponse {
    Json(d.uzak.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

// ---------- Güncelleme ----------

fn guncelleme_json(d: &Durum) -> serde_json::Value {
    serde_json::to_value(d.guncelleme.lock().unwrap_or_else(|e| e.into_inner()).clone()).unwrap_or_default()
}

async fn api_guncelleme(State(d): State<Durum>) -> impl IntoResponse {
    Json(guncelleme_json(&d))
}

async fn api_guncelleme_kontrol(State(d): State<Durum>) -> Result<impl IntoResponse, Hata> {
    crate::guncelleme::kontrol(&d.ayar.guncelleme, &d.guncelleme)
        .await
        .map_err(|e| Hata(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(guncelleme_json(&d)))
}

async fn api_guncelleme_kur(State(d): State<Durum>) -> Result<impl IntoResponse, Hata> {
    {
        let mut g = d.guncelleme.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(g.asama.as_str(), "indiriliyor" | "kuruluyor") {
            return Err(Hata(StatusCode::CONFLICT, "güncelleme zaten sürüyor".into()));
        }
        g.asama = "indiriliyor".into();
        g.mesaj = Some("Başlıyor...".into());
    }
    bilgi!("Panelden güncelleme başlatıldı.");
    tokio::spawn(crate::guncelleme::kur(d.ayar.guncelleme.clone(), d.guncelleme.clone()));
    Ok(Json(serde_json::json!({ "tamam": true })))
}

async fn api_yeniden_baslat(State(d): State<Durum>) -> Result<impl IntoResponse, Hata> {
    let k = d.ayar.guncelleme.yeniden_baslat.clone();
    uyari!("Panelden yeniden başlatma istendi: {}", k.join(" "));
    // Yanıt tarayıcıya ulaşsın diye 2 sn sonra.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        match tokio::process::Command::new(&k[0]).args(&k[1..]).status().await {
            Ok(st) if st.success() => bilgi!("Yeniden başlatma komutu çalıştı."),
            Ok(st) => hata!("Yeniden başlatma komutu başarısız: {st}"),
            Err(e) => hata!("Yeniden başlatma komutu çalıştırılamadı: {e}"),
        }
    });
    Ok(Json(serde_json::json!({ "tamam": true })))
}

// ---------- İndirme ----------

fn indirici_hazir(d: &Durum) -> Result<&Indirici, Hata> {
    if d.indirici.hazir() {
        Ok(&d.indirici)
    } else {
        let m = d.indirici.durum.lock().unwrap_or_else(|e| e.into_inner()).aciklama.clone();
        Err(Hata(StatusCode::SERVICE_UNAVAILABLE, format!("indirici hazır değil: {m}")))
    }
}

fn rpc_hatasi(e: String) -> Hata {
    Hata(StatusCode::BAD_GATEWAY, e)
}

async fn api_indirmeler(State(d): State<Durum>) -> impl IntoResponse {
    let durum = d.indirici.durum.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (liste, hata) = if d.indirici.hazir() {
        match d.indirici.liste().await {
            Ok(l) => (l, None),
            Err(e) => (Vec::new(), Some(e)),
        }
    } else {
        (Vec::new(), None)
    };
    Json(serde_json::json!({
        "durum": durum,
        "liste": liste,
        "hata": hata,
        "disk": disk_bilgisi(&d.indirici.klasor),
    }))
}

#[derive(Deserialize)]
struct EkleIstek {
    link: String,
}

async fn api_indirme_ekle(State(d): State<Durum>, Json(i): Json<EkleIstek>) -> Result<impl IntoResponse, Hata> {
    let ind = indirici_hazir(&d)?;
    let link = i.link.trim().to_string();
    if !crate::indirme::link_gecerli(&link) {
        return Err(kotu("geçersiz link: sadece http, https, ftp ve magnet linkleri"));
    }
    if d.indirici.durum.lock().unwrap_or_else(|e| e.into_inner()).alan_az {
        return Err(kotu("boş alan az; önce yer aç"));
    }
    let gid = ind.rpc("aria2.addUri", vec![serde_json::json!([link])]).await.map_err(rpc_hatasi)?;
    let kisa: String = link.chars().take(120).collect();
    bilgi!("İndirme eklendi: {kisa}");
    Ok(Json(serde_json::json!({ "gid": gid })))
}

async fn api_indirme_torrent(State(d): State<Durum>, mut cok: Multipart) -> Result<impl IntoResponse, Hata> {
    let ind = indirici_hazir(&d)?;
    let mut gidler = Vec::new();
    while let Some(alan) = cok.next_field().await.map_err(|e| kotu(format!("yükleme okunamadı: {e}")))? {
        let ad = alan.file_name().unwrap_or("").to_string();
        let veri = alan.bytes().await.map_err(|e| kotu(format!("yükleme okunamadı: {e}")))?;
        // .torrent dosyası bencode sözlüğüdür: 'd' ile başlar ve 'info' içerir.
        if veri.is_empty() || veri[0] != b'd' || !veri.windows(6).any(|w| w == b"4:info") {
            return Err(kotu(format!("{ad} geçerli bir .torrent dosyası değil")));
        }
        let kod = base64::engine::general_purpose::STANDARD.encode(&veri);
        let gid = ind
            .rpc("aria2.addTorrent", vec![serde_json::json!(kod)])
            .await
            .map_err(rpc_hatasi)?;
        bilgi!("Torrent eklendi: {ad}");
        gidler.push(gid);
    }
    if gidler.is_empty() {
        return Err(kotu("dosya gönderilmedi"));
    }
    Ok(Json(serde_json::json!({ "gidler": gidler })))
}

#[derive(Deserialize)]
struct GidIstek {
    gid: String,
}

fn gid_gecerli(g: &str) -> Result<(), Hata> {
    if g.len() == 16 && g.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(kotu("geçersiz indirme kimliği"))
    }
}

async fn api_indirme_iptal(State(d): State<Durum>, Json(i): Json<GidIstek>) -> Result<impl IntoResponse, Hata> {
    gid_gecerli(&i.gid)?;
    indirici_hazir(&d)?.iptal(&i.gid).await.map_err(rpc_hatasi)?;
    Ok(Json(serde_json::json!({ "tamam": true })))
}

async fn api_indirme_duraklat(State(d): State<Durum>, Json(i): Json<GidIstek>) -> Result<impl IntoResponse, Hata> {
    gid_gecerli(&i.gid)?;
    indirici_hazir(&d)?
        .rpc("aria2.forcePause", vec![serde_json::json!(i.gid)])
        .await
        .map_err(rpc_hatasi)?;
    Ok(Json(serde_json::json!({ "tamam": true })))
}

async fn api_indirme_devam(State(d): State<Durum>, Json(i): Json<GidIstek>) -> Result<impl IntoResponse, Hata> {
    gid_gecerli(&i.gid)?;
    if d.indirici.durum.lock().unwrap_or_else(|e| e.into_inner()).alan_az {
        return Err(kotu("boş alan az; önce yer aç"));
    }
    indirici_hazir(&d)?
        .rpc("aria2.unpause", vec![serde_json::json!(i.gid)])
        .await
        .map_err(rpc_hatasi)?;
    Ok(Json(serde_json::json!({ "tamam": true })))
}

async fn api_indirme_temizle(State(d): State<Durum>) -> Result<impl IntoResponse, Hata> {
    indirici_hazir(&d)?
        .rpc("aria2.purgeDownloadResult", vec![])
        .await
        .map_err(rpc_hatasi)?;
    Ok(Json(serde_json::json!({ "tamam": true })))
}

// ---------- Günlük ve hata raporu ----------

async fn api_gunluk() -> impl IntoResponse {
    Json(gunluk::son_satirlar(200))
}

fn android_ozellik(ad: &str) -> Option<String> {
    let c = std::process::Command::new("getprop").arg(ad).output().ok()?;
    let s = String::from_utf8_lossy(&c.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

pub fn hata_raporu_metni(d: &Durum) -> String {
    let pil = d.pil.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let servisler = d.servisler.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut r = String::new();
    let mut ekle = |s: String| {
        r.push_str(&s);
        r.push('\n');
    };
    ekle("=== REDMI SUNUCU HATA RAPORU ===".into());
    ekle(format!("Zaman: {}", gunluk::zaman_damgasi()));
    ekle(format!("Sürüm: {SURUM}"));
    ekle(format!("Program açık: {} sn, sistem açık: {:?} sn", d.baslangic.elapsed().as_secs(), sistem_acik_kalma()));
    for p in ["ro.product.model", "ro.build.version.release", "ro.build.display.id", "ro.product.cpu.abi"] {
        ekle(format!("{p}: {}", android_ozellik(p).unwrap_or_else(|| "-".into())));
    }
    ekle(format!(
        "Çekirdek: {}",
        std::fs::read_to_string("/proc/version").unwrap_or_default().trim()
    ));
    ekle(format!("Port: {} ({})", d.ayar.port, d.dinleme));
    ekle(format!("Dosya klasörü: {} (var: {})", d.ayar.dosya_klasoru.display(), d.ayar.dosya_klasoru.is_dir()));
    ekle(format!("Disk: {:?}", disk_bilgisi(&d.ayar.dosya_klasoru).map(|x| (x.toplam, x.bos))));
    ekle(format!("Pil ayarı: alt %{} üst %{} max {} °C aktif {}", d.ayar.pil.alt_sinir, d.ayar.pil.ust_sinir, d.ayar.pil.max_sicaklik, d.ayar.pil.aktif));
    ekle(format!("Pil durumu: {}", serde_json::to_string(&pil).unwrap_or_default()));
    ekle(format!("Servisler: {}", serde_json::to_string(&servisler).unwrap_or_default()));
    {
        let i = d.indirici.durum.lock().unwrap_or_else(|e| e.into_inner()).clone();
        ekle(format!(
            "İndirme: durum {} ({}) aria2 {:?} klasör {} alan az {} yeniden başlatma {}",
            i.durum, i.aciklama, i.surum, i.klasor, i.alan_az, i.yeniden_baslatma
        ));
    }
    {
        let g = d.guncelleme.lock().unwrap_or_else(|e| e.into_inner()).clone();
        ekle(format!(
            "Güncelleme: son {:?} yeni var {} aşama {} mesaj {:?} son kontrol {:?}",
            g.son, g.yeni_var, g.asama, g.mesaj, g.son_kontrol
        ));
    }
    {
        let u = d.uzak.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // Giriş linki rapora yazılmaz (rapor başkasıyla paylaşılabilir).
        ekle(format!(
            "Uzaktan erişim: aktif {} durum {} kip {} sürüm {:?} ip {:?} yeniden başlatma {} son hata {:?}",
            u.aktif, u.durum, u.kip, u.surum, u.ipler, u.yeniden_baslatma, u.son_hata
        ));
    }
    ekle(format!("Adresler: {}", serde_json::to_string(&baglanti::adresler()).unwrap_or_default()));
    ekle("--- Son günlük satırları ---".into());
    for s in gunluk::son_satirlar(80) {
        ekle(s);
    }
    r
}

async fn api_hata_raporu(State(d): State<Durum>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        hata_raporu_metni(&d),
    )
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn guvenli_yol_kontrolleri() {
        let d = tempfile::tempdir().unwrap();
        let kok = d.path().join("kok");
        std::fs::create_dir_all(kok.join("a/b")).unwrap();
        assert!(guvenli_yol(&kok, "").is_ok());
        assert!(guvenli_yol(&kok, "a/b").is_ok());
        assert!(guvenli_yol(&kok, "/a/b").is_ok());
        assert!(guvenli_yol(&kok, "a/yeni.txt").is_ok());
        assert!(guvenli_yol(&kok, "../disari").is_err());
        assert!(guvenli_yol(&kok, "a/../../disari").is_err());
        assert!(guvenli_yol(&kok, "a\\..\\x").is_err());
        #[cfg(unix)]
        {
            std::fs::create_dir_all(d.path().join("gizli")).unwrap();
            std::os::unix::fs::symlink(d.path().join("gizli"), kok.join("bag")).unwrap();
            assert!(guvenli_yol(&kok, "bag").is_err());
            assert!(guvenli_yol(&kok, "bag/dosya").is_err());
        }
    }

    #[test]
    fn dosya_adi() {
        assert_eq!(dosya_adi_temizle("a/b/c.txt").as_deref(), Some("c.txt"));
        assert_eq!(dosya_adi_temizle("C:\\x\\y.jpg").as_deref(), Some("y.jpg"));
        assert_eq!(dosya_adi_temizle(".."), None);
        assert_eq!(dosya_adi_temizle("  "), None);
    }

    #[test]
    fn giris() {
        let mut h = HeaderMap::new();
        assert!(!giris_gecerli(&h, "admin", "x"));
        let kod = base64::engine::general_purpose::STANDARD.encode("admin:gizli");
        h.insert(header::AUTHORIZATION, format!("Basic {kod}").parse().unwrap());
        assert!(giris_gecerli(&h, "admin", "gizli"));
        assert!(!giris_gecerli(&h, "admin", "gizlii"));
    }

    #[test]
    fn kodlama() {
        assert_eq!(yuzde_kodla("ğ a.txt"), "%C4%9F%20a.txt");
    }
}
