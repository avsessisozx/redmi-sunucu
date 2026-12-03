//! Dosya arama ve küçük resimler (fotoğraf/video önizlemesi).
//!
//! Küçük resimleri modüldeki ffmpeg üretir (hazır araç); `veri/kucuk` altında saklanır,
//! dosya değişince (boyut/tarih) yeniden üretilir. Önbellek 200 MB'ı geçince en eskiler silinir.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use tokio::sync::Semaphore;

const ONBELLEK_SINIRI: u64 = 200 * 1024 * 1024;
const BOYUT: u32 = 160;
/// Aramada en çok bu kadar sonuç ve bu kadar öğe taranır.
pub const SONUC_SINIRI: usize = 300;
const TARAMA_SINIRI: usize = 300_000;

/// Türkçe harfleri ve büyük/küçük farkını yok sayan biçim ("Çiçek" → "cicek").
pub fn katla(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'ç' | 'Ç' => vec!['c'],
            'ğ' | 'Ğ' => vec!['g'],
            'ı' | 'I' | 'İ' => vec!['i'],
            'ö' | 'Ö' => vec!['o'],
            'ş' | 'Ş' => vec!['s'],
            'ü' | 'Ü' => vec!['u'],
            c => c.to_lowercase().filter(|x| *x != '\u{307}').collect(),
        })
        .collect()
}

/// Ad, aranan kelimelerin hepsini içeriyor mu?
pub fn eslesir(ad: &str, kelimeler: &[String]) -> bool {
    let a = katla(ad);
    kelimeler.iter().all(|k| a.contains(k.as_str()))
}

#[derive(Debug, Clone, Serialize)]
pub struct Bulunan {
    /// Kök klasöre göre yol.
    pub yol: String,
    pub ad: String,
    pub klasor: bool,
    pub boyut: u64,
    pub degistirme: u64,
}

/// `baslangic` altında adı eşleşenleri bulur (sembolik bağlar izlenmez). (sonuçlar, sınıra takıldı mı)
pub fn ara(kok: &Path, baslangic: &Path, sorgu: &str) -> (Vec<Bulunan>, bool) {
    let kelimeler: Vec<String> = katla(sorgu).split_whitespace().map(str::to_string).collect();
    let mut sonuc = Vec::new();
    if kelimeler.is_empty() {
        return (sonuc, false);
    }
    let mut yigin = vec![baslangic.to_path_buf()];
    let mut taranan = 0usize;
    while let Some(k) = yigin.pop() {
        let Ok(oku) = std::fs::read_dir(&k) else { continue };
        for g in oku.flatten() {
            taranan += 1;
            if taranan > TARAMA_SINIRI {
                return (sonuc, true);
            }
            let ad = g.file_name().to_string_lossy().into_owned();
            if ad.starts_with(".yukleniyor-") {
                continue;
            }
            let Ok(m) = g.file_type() else { continue };
            if m.is_symlink() {
                continue;
            }
            let yol = g.path();
            if m.is_dir() {
                yigin.push(yol.clone());
            }
            if eslesir(&ad, &kelimeler) {
                let md = g.metadata().ok();
                sonuc.push(Bulunan {
                    yol: yol.strip_prefix(kok).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                    ad,
                    klasor: m.is_dir(),
                    boyut: if m.is_dir() { 0 } else { md.as_ref().map(|m| m.len()).unwrap_or(0) },
                    degistirme: md.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0),
                });
                if sonuc.len() >= SONUC_SINIRI {
                    return (sonuc, true);
                }
            }
        }
    }
    (sonuc, false)
}

pub fn resim_mi(ad: &str) -> bool {
    matches!(ad.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp")
}

pub fn video_mu(ad: &str) -> bool {
    matches!(ad.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(), "mp4" | "m4v" | "webm" | "mkv" | "mov" | "3gp" | "avi" | "ts")
}

#[derive(Clone)]
pub struct Onizleme {
    klasor: PathBuf,
    sira: Arc<Semaphore>,
    uretilen: Arc<AtomicU32>,
}

impl Onizleme {
    pub fn yeni(veri_klasoru: &Path) -> Self {
        let o = Onizleme { klasor: veri_klasoru.join("kucuk"), sira: Arc::new(Semaphore::new(2)), uretilen: Default::default() };
        let k = o.klasor.clone();
        std::thread::spawn(move || budama(&k, ONBELLEK_SINIRI));
        o
    }

    /// Dosyanın küçük resmini (JPEG) döner; gerekirse ffmpeg ile üretir.
    pub async fn kucuk(&self, ffmpeg: &Path, dosya: &Path) -> Option<Vec<u8>> {
        let ad = dosya.file_name()?.to_string_lossy().into_owned();
        let video = video_mu(&ad);
        if !video && !resim_mi(&ad) {
            return None;
        }
        let m = tokio::fs::metadata(dosya).await.ok()?;
        if !m.is_file() {
            return None;
        }
        let zaman = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        let anahtar = {
            let mut h = Sha256::new();
            h.update(dosya.to_string_lossy().as_bytes());
            h.update(m.len().to_le_bytes());
            h.update(zaman.to_le_bytes());
            h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect::<String>()
        };
        let hedef = self.klasor.join(format!("{anahtar}.jpg"));
        if let Ok(v) = tokio::fs::read(&hedef).await {
            return (!v.is_empty()).then_some(v);
        }
        if !ffmpeg.is_file() {
            return None;
        }
        let _izin = self.sira.acquire().await.ok()?;
        // Bekleyen başka istek aynı resmi üretmiş olabilir.
        if let Ok(v) = tokio::fs::read(&hedef).await {
            return (!v.is_empty()).then_some(v);
        }
        tokio::fs::create_dir_all(&self.klasor).await.ok()?;
        let gecici = self.klasor.join(format!("{anahtar}.yeni.jpg"));
        let mut uretildi = false;
        // Videoda 2. saniyeden kare alınır (ilk kare çoğu zaman siyah); kısa videoda baştan.
        for atla in if video { &["2", ""][..] } else { &[""][..] } {
            let _ = tokio::fs::remove_file(&gecici).await;
            let mut k = tokio::process::Command::new(ffmpeg);
            k.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            if !atla.is_empty() {
                k.args(["-ss", atla]);
            }
            k.arg("-i")
                .arg(dosya)
                .args(["-frames:v", "1", "-an", "-vf"])
                .arg(format!("scale={BOYUT}:{BOYUT}:force_original_aspect_ratio=increase,crop={BOYUT}:{BOYUT}"))
                .args(["-q:v", "6", "-f", "image2", "-y"])
                .arg(&gecici)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let tamam = matches!(tokio::time::timeout(Duration::from_secs(20), k.status()).await, Ok(Ok(s)) if s.success());
            if tamam && tokio::fs::metadata(&gecici).await.map(|m| m.len() > 0).unwrap_or(false) {
                uretildi = true;
                break;
            }
        }
        if !uretildi {
            let _ = tokio::fs::remove_file(&gecici).await;
            // Üretilemeyen dosya için boş kayıt: her açılışta yeniden denenmesin.
            let _ = tokio::fs::write(&hedef, b"").await;
            return None;
        }
        tokio::fs::rename(&gecici, &hedef).await.ok()?;
        if self.uretilen.fetch_add(1, Ordering::Relaxed) % 200 == 199 {
            let k = self.klasor.clone();
            tokio::task::spawn_blocking(move || budama(&k, ONBELLEK_SINIRI));
        }
        tokio::fs::read(&hedef).await.ok()
    }
}

/// Önbellek sınırı aşıldıysa en eski dosyaları siler.
pub fn budama(klasor: &Path, sinir: u64) {
    let Ok(oku) = std::fs::read_dir(klasor) else { return };
    let mut l: Vec<(std::time::SystemTime, u64, PathBuf)> = oku
        .flatten()
        .filter_map(|g| {
            let m = g.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), g.path()))
        })
        .collect();
    let mut toplam: u64 = l.iter().map(|x| x.1).sum();
    if toplam <= sinir {
        return;
    }
    l.sort_by_key(|x| x.0);
    for (_, b, p) in l {
        if toplam <= sinir * 8 / 10 {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            toplam = toplam.saturating_sub(b);
        }
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn katlama() {
        assert_eq!(katla("Çiçek İSTANBUL ığüşö"), "cicek istanbul igusö".replace('ö', "o"));
        assert!(eslesir("Tatil Fotoğrafları 2026.zip", &["fotograf".into(), "2026".into()]));
        assert!(!eslesir("Tatil.zip", &["fotograf".into()]));
    }

    #[test]
    fn arama() {
        let d = tempfile::tempdir().unwrap();
        let k = d.path();
        std::fs::create_dir_all(k.join("Belgeler/Eski Fotoğraflar")).unwrap();
        std::fs::write(k.join("Belgeler/fotoğraf.jpg"), b"x").unwrap();
        std::fs::write(k.join("Belgeler/Eski Fotoğraflar/a.txt"), b"x").unwrap();
        std::fs::write(k.join("diger.txt"), b"x").unwrap();
        let (s, fazla) = ara(k, k, "FOTOGRAF");
        assert!(!fazla);
        let mut yollar: Vec<_> = s.iter().map(|b| b.yol.clone()).collect();
        yollar.sort();
        assert_eq!(yollar, vec!["Belgeler/Eski Fotoğraflar", "Belgeler/fotoğraf.jpg"]);
        assert!(s.iter().any(|b| b.klasor));
        let (s, _) = ara(k, &k.join("Belgeler/Eski Fotoğraflar"), "a");
        assert_eq!(s.len(), 1);
        assert!(ara(k, k, "  ").0.is_empty());
    }

    #[test]
    fn budama_eskileri_siler() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..10 {
            let p = d.path().join(format!("{i}.jpg"));
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            let t = std::time::SystemTime::now() - Duration::from_secs(1000 - i * 10);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        budama(d.path(), 5000);
        let kalan: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().map(|g| g.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(kalan.len(), 4);
        assert!(kalan.contains(&"9.jpg".to_string()) && !kalan.contains(&"0.jpg".to_string()));
    }
}
