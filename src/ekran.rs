//! Ekran görme ve kontrol: hazır scrcpy-server (Genymobile, Apache 2.0) telefonda root ile çalıştırılır.
//! Video soketinden gelen H.264 paketleri başlıkları ayıklanıp tarayıcıya düz Annex-B akışı olarak verilir
//! (tarayıcıda jmuxer ile <video>'ya). Dokunma ve tuşlar scrcpy'nin kontrol soketine yazılır.
//! Aynı anda tek oturum: yeni izleyici eskisini kapatır.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Kullanılan scrcpy-server sürümü (istemci ve sunucu sürümü birebir aynı olmalı).
pub const SCRCPY_SURUM: &str = "5.0.1";

const BAYRAK_OTURUM: u64 = 1 << 63;

/// Video soketindeki 12 baytlık başlık.
#[derive(Debug, PartialEq)]
pub enum Baslik {
    /// Ekran boyutu (döndürünce yeniden gelir).
    Oturum { genislik: u32, yukseklik: u32 },
    /// Kodlanmış kare (ya da SPS/PPS yapılandırma paketi).
    Paket { boyut: u32 },
}

pub fn baslik_coz(b: &[u8; 12]) -> Baslik {
    let ilk = u64::from_be_bytes(b[0..8].try_into().unwrap());
    if ilk & BAYRAK_OTURUM != 0 {
        Baslik::Oturum {
            genislik: u32::from_be_bytes(b[4..8].try_into().unwrap()),
            yukseklik: u32::from_be_bytes(b[8..12].try_into().unwrap()),
        }
    } else {
        Baslik::Paket { boyut: u32::from_be_bytes(b[8..12].try_into().unwrap()) }
    }
}

/// Dokunma eylemi (Android MotionEvent).
#[derive(Debug, Clone, Copy)]
pub enum Dokunma {
    Bas = 0,
    Birak = 1,
    Kaydir = 2,
}

/// scrcpy kontrol mesajı: dokunma (32 bayt).
pub fn dokunma_mesaji(eylem: Dokunma, x: i32, y: i32, g: u16, y_: u16) -> Vec<u8> {
    let mut m = Vec::with_capacity(32);
    m.push(2u8);
    m.push(eylem as u8);
    m.extend_from_slice(&(-2i64).to_be_bytes()); // sanal parmak (fare değil)
    m.extend_from_slice(&x.to_be_bytes());
    m.extend_from_slice(&y.to_be_bytes());
    m.extend_from_slice(&g.to_be_bytes());
    m.extend_from_slice(&y_.to_be_bytes());
    let basinc: u16 = if matches!(eylem, Dokunma::Birak) { 0 } else { 0xffff };
    m.extend_from_slice(&basinc.to_be_bytes());
    m.extend_from_slice(&1u32.to_be_bytes()); // birincil düğme
    m.extend_from_slice(&if matches!(eylem, Dokunma::Birak) { 0u32 } else { 1u32 }.to_be_bytes());
    m
}

/// Tuş basıp bırakma (iki mesaj, 14'er bayt).
pub fn tus_mesaji(kod: u32) -> Vec<u8> {
    let mut m = Vec::with_capacity(28);
    for eylem in [0u8, 1u8] {
        m.push(0u8);
        m.push(eylem);
        m.extend_from_slice(&kod.to_be_bytes());
        m.extend_from_slice(&0u32.to_be_bytes());
        m.extend_from_slice(&0u32.to_be_bytes());
    }
    m
}

/// Metin yazma (en çok 300 bayt; scrcpy sınırı).
pub fn metin_mesaji(metin: &str) -> Vec<u8> {
    let mut b = metin.as_bytes();
    if b.len() > 300 {
        let mut s = 300;
        while !metin.is_char_boundary(s) {
            s -= 1;
        }
        b = &b[..s];
    }
    let mut m = vec![1u8];
    m.extend_from_slice(&(b.len() as u32).to_be_bytes());
    m.extend_from_slice(b);
    m
}

/// Telefon ekranının ışığını aç/kapat (yansıtma sürer).
pub fn ekran_isigi_mesaji(acik: bool) -> Vec<u8> {
    vec![10u8, acik as u8]
}

struct Oturum {
    kimlik: u64,
    cocuk: tokio::process::Child,
    kontrol: Arc<tokio::sync::Mutex<tokio::net::unix::OwnedWriteHalf>>,
}

#[derive(Clone)]
pub struct Ekran {
    sunucu: PathBuf,
    oturum: Arc<Mutex<Option<Oturum>>>,
    sayac: Arc<AtomicU64>,
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(any(target_os = "android", target_os = "linux"))]
fn soyut_baglan(ad: &str) -> std::io::Result<tokio::net::UnixStream> {
    #[cfg(target_os = "android")]
    use std::os::android::net::SocketAddrExt;
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    let adres = std::os::unix::net::SocketAddr::from_abstract_name(ad.as_bytes())?;
    let s = std::os::unix::net::UnixStream::connect_addr(&adres)?;
    s.set_nonblocking(true)?;
    tokio::net::UnixStream::from_std(s)
}

#[cfg(not(any(target_os = "android", target_os = "linux")))]
fn soyut_baglan(_ad: &str) -> std::io::Result<tokio::net::UnixStream> {
    Err(std::io::Error::other(t!("yalnız Android/Linux", "only Android/Linux")))
}

async fn tam_oku(s: &mut tokio::net::unix::OwnedReadHalf, b: &mut [u8]) -> std::io::Result<()> {
    s.read_exact(b).await.map(|_| ())
}

impl Ekran {
    pub fn yeni(program_klasoru: &std::path::Path) -> Self {
        Ekran { sunucu: program_klasoru.join("scrcpy-server"), oturum: Default::default(), sayac: Default::default() }
    }

    pub fn hazir(&self) -> bool {
        self.sunucu.is_file()
    }

    pub fn acik(&self) -> bool {
        kilit(&self.oturum).is_some()
    }

    /// Açık oturumu kapatır.
    pub fn kapat(&self) {
        if let Some(mut o) = kilit(&self.oturum).take() {
            let _ = o.cocuk.start_kill();
            bilgi!("Ekran yansıtma kapandı.");
        }
    }

    fn kapat_eger(&self, kimlik: u64) {
        let mut g = kilit(&self.oturum);
        if g.as_ref().is_some_and(|o| o.kimlik == kimlik) {
            if let Some(mut o) = g.take() {
                let _ = o.cocuk.start_kill();
                bilgi!("Ekran yansıtma kapandı (izleyici ayrıldı).");
            }
        }
    }

    /// scrcpy-server'ı başlatır; tarayıcıya gidecek düz H.264 akışını okuyan ucu döndürür.
    pub async fn baslat(&self, en_buyuk: u32, kbps: u32, fps: u32) -> Result<tokio::io::DuplexStream, String> {
        if !self.hazir() {
            return Err(tf!("scrcpy-server bulunamadı: {}", "scrcpy-server not found: {}", self.sunucu.display()));
        }
        self.kapat();
        let kimlik = self.sayac.fetch_add(1, Ordering::Relaxed) + 1;
        let scid = (rand::random::<u32>() & 0x7fff_ffff) | 1;
        let soket = format!("scrcpy_{scid:08x}");
        let arg = [
            "/".to_string(),
            "com.genymobile.scrcpy.Server".into(),
            SCRCPY_SURUM.into(),
            format!("scid={scid:08x}"),
            "log_level=warn".into(),
            "tunnel_forward=true".into(),
            "audio=false".into(),
            "control=true".into(),
            "cleanup=false".into(),
            "send_device_meta=false".into(),
            "send_dummy_byte=false".into(),
            "stay_awake=false".into(),
            format!("max_size={}", en_buyuk.clamp(320, 2400)),
            format!("video_bit_rate={}", kbps.clamp(200, 16_000) * 1000),
            format!("max_fps={}", fps.clamp(5, 60)),
            // Ara sıra anahtar kare: tarayıcı kopan bağlantıdan sonra çabuk toparlansın.
            "video_codec_options=i-frame-interval=2".into(),
        ];
        let cocuk = tokio::process::Command::new("app_process")
            .args(&arg)
            .env("CLASSPATH", &self.sunucu)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| tf!("app_process başlatılamadı: {e}", "could not start app_process: {e}"))?;
        // Sunucunun soketi açmasını bekle: önce video, sonra kontrol bağlanır.
        let mut video = None;
        for _ in 0..50 {
            if let Ok(s) = soyut_baglan(&soket) {
                video = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut cocuk = cocuk;
        let Some(video) = video else {
            let _ = cocuk.start_kill();
            let hata = match cocuk.stderr.take() {
                Some(mut e) => {
                    let mut s = String::new();
                    let _ = tokio::time::timeout(Duration::from_secs(1), e.read_to_string(&mut s)).await;
                    s
                }
                None => String::new(),
            };
            return Err(tf!("scrcpy-server bağlanmadı. {}", "scrcpy-server did not connect. {}", hata.trim()));
        };
        let kontrol = soyut_baglan(&soket).map_err(|e| tf!("kontrol soketi: {e}", "control socket: {e}"))?;
        let (mut k_oku, k_yaz) = kontrol.into_split();
        // Telefonun kontrol soketinden gönderdiklerini (pano vb.) boşalt.
        tokio::spawn(async move {
            let mut b = [0u8; 4096];
            while matches!(k_oku.read(&mut b).await, Ok(n) if n > 0) {}
        });
        if let Some(mut e) = cocuk.stderr.take() {
            tokio::spawn(async move {
                let mut s = String::new();
                let _ = e.read_to_string(&mut s).await;
                for satir in s.lines().filter(|l| !l.trim().is_empty()).take(20) {
                    uyari!("scrcpy: {satir}");
                }
            });
        }
        *kilit(&self.oturum) = Some(Oturum { kimlik, cocuk, kontrol: Arc::new(tokio::sync::Mutex::new(k_yaz)) });
        bilgi!("Ekran yansıtma başladı ({en_buyuk} px, {kbps} kbps, {fps} fps).");

        let (mut yaz, oku) = tokio::io::duplex(1 << 20);
        let ben = self.clone();
        tokio::spawn(async move {
            let (mut v, _v_yaz) = video.into_split();
            let sonuc: std::io::Result<()> = async {
                let mut kodek = [0u8; 4];
                tam_oku(&mut v, &mut kodek).await?;
                if &kodek != b"h264" {
                    return Err(std::io::Error::other(tf!("beklenmeyen kodek {:?}", "unexpected codec {:?}", String::from_utf8_lossy(&kodek))));
                }
                let mut b = [0u8; 12];
                let mut veri = Vec::new();
                loop {
                    tam_oku(&mut v, &mut b).await?;
                    match baslik_coz(&b) {
                        Baslik::Oturum { .. } => {}
                        Baslik::Paket { boyut } => {
                            if boyut > 16 << 20 {
                                return Err(std::io::Error::other(t!("paket çok büyük", "packet too large")));
                            }
                            veri.resize(boyut as usize, 0);
                            tam_oku(&mut v, &mut veri).await?;
                            yaz.write_all(&veri).await?;
                        }
                    }
                }
            }
            .await;
            if let Err(e) = sonuc {
                if e.kind() != std::io::ErrorKind::BrokenPipe {
                    bilgi!("Ekran akışı bitti: {e}");
                }
            }
            ben.kapat_eger(kimlik);
        });
        Ok(oku)
    }

    /// Kontrol soketine ham mesaj yazar.
    pub async fn gonder(&self, mesaj: &[u8]) -> Result<(), String> {
        let k = kilit(&self.oturum).as_ref().map(|o| o.kontrol.clone()).ok_or(t!("Ekran yansıtma açık değil.", "Screen mirroring is not on."))?;
        let mut k = k.lock().await;
        k.write_all(mesaj).await.map_err(|e| tf!("kontrol yazılamadı: {e}", "could not write the control: {e}"))
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn basliklar() {
        let mut b = [0u8; 12];
        b[0] = 0x80;
        b[4..8].copy_from_slice(&460u32.to_be_bytes());
        b[8..12].copy_from_slice(&1024u32.to_be_bytes());
        assert_eq!(baslik_coz(&b), Baslik::Oturum { genislik: 460, yukseklik: 1024 });
        let mut b = [0u8; 12];
        b[0] = 0x40; // yapılandırma paketi
        b[8..12].copy_from_slice(&30u32.to_be_bytes());
        assert_eq!(baslik_coz(&b), Baslik::Paket { boyut: 30 });
        let mut b = [0u8; 12];
        b[0] = 0x20; // anahtar kare
        b[7] = 5;
        b[8..12].copy_from_slice(&1888u32.to_be_bytes());
        assert_eq!(baslik_coz(&b), Baslik::Paket { boyut: 1888 });
    }

    #[test]
    fn kontrol_mesajlari() {
        let m = dokunma_mesaji(Dokunma::Bas, 100, 200, 460, 1024);
        assert_eq!(m.len(), 32);
        assert_eq!(&m[..2], &[2, 0]);
        assert_eq!(&m[10..14], &100i32.to_be_bytes());
        assert_eq!(&m[18..20], &460u16.to_be_bytes());
        assert_eq!(&m[22..24], &[0xff, 0xff]);
        let m = dokunma_mesaji(Dokunma::Birak, 1, 2, 3, 4);
        assert_eq!(&m[22..24], &[0, 0]);
        let t = tus_mesaji(4);
        assert_eq!(t.len(), 28);
        assert_eq!(&t[..6], &[0, 0, 0, 0, 0, 4]);
        assert_eq!(&t[14..16], &[0, 1]);
        let y = metin_mesaji("çay");
        assert_eq!(y[0], 1);
        assert_eq!(u32::from_be_bytes(y[1..5].try_into().unwrap()), 4);
        let uzun = "ş".repeat(200);
        let y = metin_mesaji(&uzun);
        assert_eq!(u32::from_be_bytes(y[1..5].try_into().unwrap()), 300);
        assert_eq!(ekran_isigi_mesaji(false), vec![10, 0]);
    }
}
