//! Dosya işlemleri: arşiv açma/sıkıştırma (7-Zip), video/ses dönüştürme (ffmpeg), buluta yükleme (rclone).
//!
//! İşler arka planda sırayla çalışır (yerel işler bir, bulut yüklemeleri ayrı bir sırada); panel ilerlemeyi gösterir,
//! iş iptal edilebilir. Çıktı kaynak dosyanın yanına yazılır, var olan dosyanın üstüne yazılmaz.

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Notify, Semaphore};

/// Listede en çok bu kadar iş tutulur (eski bitenler atılır).
const LISTE_SINIRI: usize = 50;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Islem {
    pub id: String,
    /// ac | sikistir | donustur | yukle
    pub tur: String,
    /// Kullanıcıya gösterilen ad (ör. "tatil.zip → klasöre aç").
    pub ad: String,
    /// sirada | calisiyor | bitti | hata | iptal
    pub durum: String,
    pub yuzde: Option<u32>,
    pub hata: Option<String>,
    /// Çıktının dosya köküne göre yolu.
    pub cikti: Option<String>,
    pub basla: u64,
    pub bitis: Option<u64>,
}

/// Video dönüştürme seçenekleri.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Donusum {
    /// Her yerde oynayan MP4 (H.264 + AAC).
    Mp4,
    /// 720p MP4 (küçük boyut).
    Mp4_720,
    /// Yalnız ses (MP3).
    Mp3,
}

impl Donusum {
    pub fn coz(s: &str) -> Option<Self> {
        match s {
            "mp4" => Some(Donusum::Mp4),
            "720p" => Some(Donusum::Mp4_720),
            "mp3" => Some(Donusum::Mp3),
            _ => None,
        }
    }

    fn ek(self) -> (&'static str, &'static str) {
        match self {
            Donusum::Mp4 => (t!(" (uyumlu)", " (compatible)"), "mp4"),
            Donusum::Mp4_720 => (" (720p)", "mp4"),
            Donusum::Mp3 => ("", "mp3"),
        }
    }

    /// ffmpeg çıktı seçenekleri.
    pub fn argumanlar(self) -> Vec<&'static str> {
        let video = ["-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"];
        match self {
            Donusum::Mp4 => [&["-map", "0:v:0", "-map", "0:a:0?"][..], &video[..]].concat(),
            Donusum::Mp4_720 => [&["-map", "0:v:0", "-map", "0:a:0?", "-vf", "scale=-2:'min(720,ih)'"][..], &video[..]].concat(),
            Donusum::Mp3 => vec!["-vn", "-map", "0:a:0", "-c:a", "libmp3lame", "-q:a", "2"],
        }
    }
}

/// "film.tar.gz" → "film", "a.zip" → "a", "x.mkv.001" → "x.mkv".
pub fn arsiv_kok_adi(ad: &str) -> String {
    let k = ad.to_lowercase();
    for u in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"] {
        if k.ends_with(u) {
            return ad[..ad.len() - u.len()].to_string();
        }
    }
    match ad.rsplit_once('.') {
        Some((a, _)) if !a.is_empty() => a.to_string(),
        _ => tf!("{ad} (açılan)", "{ad} (extracted)"),
    }
}

/// Var olmayan bir yol: "ad", "ad (2)", "ad (3)"… (uzantı korunur).
pub fn bos_yol(klasor: &Path, kok: &str, uzanti: &str) -> PathBuf {
    let ad = |n: u32| {
        let ek = if n > 1 { format!(" ({n})") } else { String::new() };
        if uzanti.is_empty() { format!("{kok}{ek}") } else { format!("{kok}{ek}.{uzanti}") }
    };
    (1..10_000).map(|n| klasor.join(ad(n))).find(|p| !p.exists()).unwrap_or_else(|| klasor.join(ad(10_000)))
}

/// 7-Zip ilerleme çıktısındaki son yüzde ("  37% 12 - dosya").
pub fn yedizip_yuzde(metin: &str) -> Option<u32> {
    metin
        .split(['\u{8}', '\r', '\n'])
        .filter_map(|p| {
            let p = p.trim_start();
            let (sayi, kalan) = p.split_once('%')?;
            let _ = kalan;
            sayi.trim().parse::<u32>().ok().filter(|y| *y <= 100)
        })
        .next_back()
}

/// ffmpeg -progress satırından geçen süre (mikrosaniye).
pub fn ffmpeg_gecen_us(satir: &str) -> Option<u64> {
    let (a, d) = satir.trim().split_once('=')?;
    match a {
        "out_time_us" | "out_time_ms" => d.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn simdi() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
pub struct Islemler {
    liste: Arc<Mutex<Vec<Islem>>>,
    durdur: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    sira: Arc<Semaphore>,
    bulut_sira: Arc<Semaphore>,
    pub bulut: crate::bulut::Bulut,
    kok: PathBuf,
    yedizip: PathBuf,
    ffmpeg: PathBuf,
}

enum Is {
    Ac { kaynak: PathBuf, hedef: PathBuf, sifre: String },
    Sikistir { klasor: PathBuf, adlar: Vec<String>, hedef: PathBuf, tur: &'static str },
    Donustur { kaynak: PathBuf, hedef: PathBuf, d: Donusum },
    Yukle { kaynak: PathBuf, uzak: String, tasi: bool },
}

impl Islemler {
    pub fn yeni(kok: &Path, program_klasoru: &Path, ffmpeg: PathBuf, bulut: crate::bulut::Bulut) -> Self {
        Islemler {
            liste: Default::default(),
            durdur: Default::default(),
            sira: Arc::new(Semaphore::new(1)),
            bulut_sira: Arc::new(Semaphore::new(1)),
            bulut,
            kok: kok.to_path_buf(),
            yedizip: program_klasoru.join("7zz"),
            ffmpeg,
        }
    }

    pub fn yedizip_var(&self) -> bool {
        self.yedizip.is_file()
    }

    pub fn liste(&self) -> Vec<Islem> {
        kilit(&self.liste).iter().rev().cloned().collect()
    }

    pub fn temizle(&self) {
        kilit(&self.liste).retain(|i| matches!(i.durum.as_str(), "sirada" | "calisiyor"));
    }

    pub fn iptal(&self, id: &str) -> bool {
        match kilit(&self.durdur).get(id) {
            Some(n) => {
                n.notify_one();
                true
            }
            None => false,
        }
    }

    fn goreli(&self, p: &Path) -> String {
        p.strip_prefix(&self.kok).map(|g| g.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string_lossy().into_owned())
    }

    fn guncelle(&self, id: &str, f: impl FnOnce(&mut Islem)) {
        if let Some(i) = kilit(&self.liste).iter_mut().find(|i| i.id == id) {
            f(i);
        }
    }

    fn baslat(&self, tur: &str, ad: String, cikti: Option<&Path>, is: Is) -> String {
        let sira = if matches!(is, Is::Yukle { .. }) { self.bulut_sira.clone() } else { self.sira.clone() };
        let id = format!("i{:x}", SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        {
            let mut l = kilit(&self.liste);
            l.push(Islem { id: id.clone(), tur: tur.into(), ad, durum: "sirada".into(), cikti: cikti.map(|c| self.goreli(c)), basla: simdi(), ..Default::default() });
            while l.len() > LISTE_SINIRI {
                match l.iter().position(|i| !matches!(i.durum.as_str(), "sirada" | "calisiyor")) {
                    Some(p) => {
                        l.remove(p);
                    }
                    None => break,
                }
            }
        }
        let durdur = Arc::new(Notify::new());
        kilit(&self.durdur).insert(id.clone(), durdur.clone());
        let ben = self.clone();
        let id2 = id.clone();
        tokio::spawn(async move {
            let izin = tokio::select! {
                i = sira.acquire_owned() => i.ok(),
                _ = durdur.notified() => None,
            };
            let sonuc = match izin {
                None => Err("iptal".to_string()),
                Some(_izin) => {
                    ben.guncelle(&id2, |i| i.durum = "calisiyor".into());
                    ben.calistir(&id2, is, &durdur).await
                }
            };
            kilit(&ben.durdur).remove(&id2);
            ben.guncelle(&id2, |i| {
                i.bitis = Some(simdi());
                match sonuc {
                    Ok(()) => {
                        i.durum = "bitti".into();
                        i.yuzde = Some(100);
                    }
                    Err(e) if e == "iptal" => {
                        i.durum = "iptal".into();
                        i.cikti = None;
                    }
                    Err(e) => {
                        i.durum = "hata".into();
                        i.hata = Some(e);
                        i.cikti = None;
                    }
                }
            });
        });
        id
    }

    /// Arşivi yanındaki yeni bir klasöre açar.
    pub fn ac(&self, kaynak: PathBuf, sifre: Option<String>) -> Result<String, String> {
        if !self.yedizip_var() {
            return Err(t!("7-Zip programı modülde yok.", "The 7-Zip program is not in the module.").into());
        }
        let ad = kaynak.file_name().map(|a| a.to_string_lossy().into_owned()).ok_or(t!("dosya adı yok", "no file name"))?;
        if !kaynak.is_file() {
            return Err(t!("Dosya bulunamadı.", "File not found.").into());
        }
        let klasor = kaynak.parent().ok_or(t!("klasör yok", "no folder"))?.to_path_buf();
        alan_yeter(&klasor, std::fs::metadata(&kaynak).map(|m| m.len()).unwrap_or(0))?;
        let hedef = bos_yol(&klasor, &arsiv_kok_adi(&ad), "");
        bilgi!("Arşiv açılıyor: {ad}");
        Ok(self.baslat("ac", tf!("{ad} açılıyor", "Extracting {ad}"), Some(&hedef.clone()), Is::Ac { kaynak, hedef, sifre: sifre.unwrap_or_default() }))
    }

    /// Aynı klasördeki dosya/klasörleri tek arşive koyar. `tur`: zip | 7z.
    pub fn sikistir(&self, kaynaklar: Vec<PathBuf>, ad: &str, tur: &str) -> Result<String, String> {
        if !self.yedizip_var() {
            return Err(t!("7-Zip programı modülde yok.", "The 7-Zip program is not in the module.").into());
        }
        let tur: &'static str = match tur {
            "zip" => "zip",
            "7z" => "7z",
            _ => return Err(t!("Tür zip ya da 7z olmalı.", "Type must be zip or 7z.").into()),
        };
        let ilk = kaynaklar.first().ok_or(t!("Sıkıştırılacak bir şey seçilmedi.", "Nothing was chosen to compress."))?;
        let klasor = ilk.parent().ok_or(t!("klasör yok", "no folder"))?.to_path_buf();
        let mut adlar = Vec::new();
        let mut toplam = 0u64;
        for k in &kaynaklar {
            if k.parent() != Some(klasor.as_path()) {
                return Err(t!("Hepsi aynı klasörde olmalı.", "All of them must be in the same folder.").into());
            }
            if !k.exists() {
                return Err(tf!("Bulunamadı: {}", "Not found: {}", self.goreli(k)));
            }
            toplam += boyut_toplam(k);
            adlar.push(k.file_name().map(|a| a.to_string_lossy().into_owned()).ok_or(t!("ad yok", "no name"))?);
        }
        alan_yeter(&klasor, toplam)?;
        let kok_ad = {
            let a = ad.trim().trim_end_matches(&format!(".{tur}")).replace(['/', '\\', '\0'], "_");
            if a.is_empty() || a == "." || a == ".." {
                if adlar.len() == 1 { arsiv_kok_adi(&adlar[0]).trim_end_matches(t!(" (açılan)", " (extracted)")).to_string() } else { t!("Arşiv", "Archive").into() }
            } else {
                a
            }
        };
        let hedef = bos_yol(&klasor, &kok_ad, tur);
        let gorunen = hedef.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
        bilgi!("Sıkıştırılıyor: {} öğe → {gorunen}", adlar.len());
        Ok(self.baslat("sikistir", tf!("{gorunen} hazırlanıyor", "Preparing {gorunen}"), Some(&hedef.clone()), Is::Sikistir { klasor, adlar, hedef, tur }))
    }

    /// Videoyu ya da sesi dönüştürür; çıktı yanına yazılır.
    pub fn donustur(&self, kaynak: PathBuf, d: Donusum) -> Result<String, String> {
        if !self.ffmpeg.is_file() {
            return Err(t!("ffmpeg modülde yok (video araçları hazır değil).", "ffmpeg is not in the module (video tools are not ready).").into());
        }
        if !kaynak.is_file() {
            return Err(t!("Dosya bulunamadı.", "File not found.").into());
        }
        let klasor = kaynak.parent().ok_or(t!("klasör yok", "no folder"))?.to_path_buf();
        alan_yeter(&klasor, std::fs::metadata(&kaynak).map(|m| m.len()).unwrap_or(0) / 2)?;
        let kok = kaynak.file_stem().map(|a| a.to_string_lossy().into_owned()).unwrap_or_else(|| t!("çıktı", "output").into());
        let (ek, uzanti) = d.ek();
        let hedef = bos_yol(&klasor, &format!("{kok}{ek}"), uzanti);
        let ad = format!(
            "{} → {}",
            kaynak.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default(),
            hedef.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default()
        );
        bilgi!("Dönüştürülüyor: {ad}");
        Ok(self.baslat("donustur", ad, Some(&hedef.clone()), Is::Donustur { kaynak, hedef, d }))
    }

    /// Dosya ya da klasörü bağlı buluta yükler. `tasi`: bitince telefondan siler.
    pub fn yukle(&self, kaynak: PathBuf, tasi: bool) -> Result<String, String> {
        if !self.bulut.program_var() {
            return Err(t!("rclone programı modülde yok.", "The rclone program is not in the module.").into());
        }
        if !self.bulut.bagli() {
            return Err(t!("Önce Dosyalar sekmesindeki Bulut kartından bir hesap bağla.", "First connect an account from the Cloud card in the Files tab.").into());
        }
        if !kaynak.exists() || kaynak == self.kok {
            return Err(t!("Dosya bulunamadı.", "File not found.").into());
        }
        let ad = kaynak.file_name().map(|a| a.to_string_lossy().into_owned()).ok_or(t!("dosya adı yok", "no file name"))?;
        let uzak = format!("{}:{}/{ad}", crate::bulut::UZAK, self.bulut.klasor());
        bilgi!("Buluta yükleniyor: {ad}");
        let gorunen = tf!("{ad} → bulut/{}{}", "{ad} → cloud/{}{}", self.bulut.klasor(), if tasi { t!(" (sonra telefondan silinir)", " (then deleted from the phone)") } else { "" });
        let cikti = kaynak.clone();
        Ok(self.baslat("yukle", gorunen, (!tasi).then_some(cikti.as_path()), Is::Yukle { kaynak, uzak, tasi }))
    }

    async fn calistir(&self, id: &str, is: Is, durdur: &Notify) -> Result<(), String> {
        match is {
            Is::Ac { kaynak, hedef, sifre } => {
                let mut k = Command::new(&self.yedizip);
                k.arg("x").arg(&kaynak).arg(format!("-o{}", hedef.display())).arg(format!("-p{sifre}")).args(["-y", "-bsp1", "-bso0", "-bse1"]);
                let s = self.yedizip_calistir(id, k, durdur).await;
                if let Err(e) = s {
                    let _ = tokio::fs::remove_dir_all(&hedef).await;
                    return Err(e);
                }
                // .tar.gz gibi iki katlı arşivlerde içteki .tar da açılır.
                let icindekiler: Vec<PathBuf> = std::fs::read_dir(&hedef).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
                if let [tek] = icindekiler.as_slice() {
                    if tek.extension().is_some_and(|u| u.eq_ignore_ascii_case("tar")) && tek.is_file() {
                        let mut k = Command::new(&self.yedizip);
                        k.arg("x").arg(tek).arg(format!("-o{}", hedef.display())).args(["-y", "-bsp1", "-bso0", "-bse1"]);
                        self.yedizip_calistir(id, k, durdur).await?;
                        let _ = tokio::fs::remove_file(tek).await;
                    }
                }
                bilgi!("Arşiv açıldı: {}", self.goreli(&hedef));
                Ok(())
            }
            Is::Sikistir { klasor, adlar, hedef, tur } => {
                let mut k = Command::new(&self.yedizip);
                k.current_dir(&klasor).arg("a").arg(format!("-t{tur}")).arg(&hedef).args(["-bsp1", "-bso0", "-bse1", "-mx=5", "--"]).args(&adlar);
                let s = self.yedizip_calistir(id, k, durdur).await;
                if s.is_err() {
                    let _ = tokio::fs::remove_file(&hedef).await;
                }
                s.inspect(|_| bilgi!("Arşiv hazır: {}", self.goreli(&hedef)))
            }
            Is::Donustur { kaynak, hedef, d } => {
                let sure_us = self.sure_us(&kaynak).await;
                let mut k = Command::new(&self.ffmpeg);
                k.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-progress", "pipe:1", "-nostats", "-i"])
                    .arg(&kaynak)
                    .args(d.argumanlar())
                    .arg(&hedef)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                let mut c = k.spawn().map_err(|e| tf!("ffmpeg başlatılamadı: {e}", "could not start ffmpeg: {e}"))?;
                let cikti = c.stdout.take().ok_or(t!("çıktı yok", "no output"))?;
                let mut hata_akisi = c.stderr.take().ok_or(t!("çıktı yok", "no output"))?;
                let hata_metni = tokio::spawn(async move {
                    let mut s = String::new();
                    let _ = hata_akisi.read_to_string(&mut s).await;
                    s
                });
                let mut satirlar = BufReader::new(cikti).lines();
                let iptal = loop {
                    tokio::select! {
                        s = satirlar.next_line() => match s {
                            Ok(Some(satir)) => {
                                if let (Some(g), Some(t)) = (ffmpeg_gecen_us(&satir), sure_us) {
                                    let y = (g.saturating_mul(100) / t.max(1)).min(99) as u32;
                                    self.guncelle(id, |i| i.yuzde = Some(y));
                                }
                            }
                            _ => break false,
                        },
                        _ = durdur.notified() => break true,
                    }
                };
                if iptal {
                    let _ = c.kill().await;
                    let _ = tokio::fs::remove_file(&hedef).await;
                    return Err("iptal".into());
                }
                let durum = c.wait().await.map_err(|e| e.to_string())?;
                let hata = hata_metni.await.unwrap_or_default();
                if !durum.success() {
                    let _ = tokio::fs::remove_file(&hedef).await;
                    let son: String = hata.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(t!("bilinmeyen hata", "unknown error")).chars().take(300).collect();
                    return Err(if hata.contains("matches no streams") { t!("Dosyada ses yok.", "The file has no audio.").into() } else { format!("ffmpeg: {son}") });
                }
                bilgi!("Dönüştürüldü: {}", self.goreli(&hedef));
                Ok(())
            }
            Is::Yukle { kaynak, uzak, tasi } => {
                let klasor = kaynak.is_dir();
                let alt = match (klasor, tasi) {
                    (true, true) => "move",
                    (true, false) => "copy",
                    (false, true) => "moveto",
                    (false, false) => "copyto",
                };
                let mut k = self.bulut.komut().await;
                k.arg(alt).arg(&kaynak).arg(&uzak).args(["--use-json-log", "--log-level", "NOTICE", "--stats", "1s", "--stats-log-level", "NOTICE"]);
                if klasor && tasi {
                    k.arg("--delete-empty-src-dirs");
                }
                k.stdout(Stdio::null()).stderr(Stdio::piped());
                let mut c = k.spawn().map_err(|e| tf!("rclone başlatılamadı: {e}", "could not start rclone: {e}"))?;
                let mut satirlar = BufReader::new(c.stderr.take().ok_or(t!("çıktı yok", "no output"))?).lines();
                let mut gunluk = String::new();
                let iptal = loop {
                    tokio::select! {
                        s = satirlar.next_line() => match s {
                            Ok(Some(satir)) => {
                                if let Some((b, t)) = crate::bulut::istatistik(&satir) {
                                    if let Some(y) = b.saturating_mul(100).checked_div(t) {
                                        self.guncelle(id, |i| i.yuzde = Some(y.min(99) as u32));
                                    }
                                } else {
                                    gunluk.push_str(&satir);
                                    gunluk.push('\n');
                                    if gunluk.len() > 32 * 1024 {
                                        gunluk.drain(..gunluk.len() - 16 * 1024);
                                    }
                                }
                            }
                            _ => break false,
                        },
                        _ = durdur.notified() => break true,
                    }
                };
                if iptal {
                    let _ = c.kill().await;
                    return Err("iptal".into());
                }
                let durum = c.wait().await.map_err(|e| e.to_string())?;
                if !durum.success() {
                    return Err(crate::bulut::rclone_hatasi(&gunluk));
                }
                if tasi && klasor && kaynak.exists() {
                    let _ = tokio::fs::remove_dir(&kaynak).await;
                }
                bilgi!("Buluta yüklendi: {uzak}");
                Ok(())
            }
        }
    }

    /// 7-Zip'i çalıştırır, yüzdeyi işler; hata metnini Türkçeleştirir.
    async fn yedizip_calistir(&self, id: &str, mut k: Command, durdur: &Notify) -> Result<(), String> {
        k.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let mut c = k.spawn().map_err(|e| tf!("7-Zip başlatılamadı: {e}", "could not start 7-Zip: {e}"))?;
        let mut cikti = c.stdout.take().ok_or(t!("çıktı yok", "no output"))?;
        let mut tum = String::new();
        let mut tampon = [0u8; 4096];
        let iptal = loop {
            tokio::select! {
                n = cikti.read(&mut tampon) => match n {
                    Ok(0) | Err(_) => break false,
                    Ok(n) => {
                        let parca = String::from_utf8_lossy(&tampon[..n]).into_owned();
                        if let Some(y) = yedizip_yuzde(&parca) {
                            self.guncelle(id, |i| i.yuzde = Some(y.min(99)));
                        }
                        tum.push_str(&parca);
                        if tum.len() > 64 * 1024 {
                            tum.drain(..tum.len() - 32 * 1024);
                        }
                    }
                },
                _ = durdur.notified() => break true,
            }
        };
        if iptal {
            let _ = c.kill().await;
            return Err("iptal".into());
        }
        let durum = c.wait().await.map_err(|e| e.to_string())?;
        if durum.success() {
            return Ok(());
        }
        let k = tum.to_lowercase();
        Err(if k.contains("wrong password") || k.contains("enter password") {
            t!("Arşiv şifreli: şifreyi yazıp yeniden dene.", "The archive is password-protected: type the password and try again.").into()
        } else if k.contains("is not archive") || k.contains("open the file as") {
            t!("Bu dosya açılabilen bir arşiv değil.", "This file is not an archive that can be opened.").into()
        } else if k.contains("no space") || k.contains("disk full") {
            t!("Telefonda yer kalmadı.", "No space left on the phone.").into()
        } else {
            let son: String = tum.lines().map(str::trim).rfind(|l| !l.is_empty() && !l.ends_with('%') && *l != "ERRORS:").unwrap_or("").chars().take(300).collect();
            tf!("7-Zip hata kodu {}{}", "7-Zip error code {}{}", durum.code().unwrap_or(-1), if son.is_empty() { String::new() } else { format!(": {son}") })
        })
    }

    async fn sure_us(&self, dosya: &Path) -> Option<u64> {
        let mut k = Command::new(&self.ffmpeg);
        k.arg("-hide_banner").arg("-i").arg(dosya).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        let c = tokio::time::timeout(std::time::Duration::from_secs(30), k.output()).await.ok()?.ok()?;
        crate::telegram::medya_bilgisi(&String::from_utf8_lossy(&c.stderr)).0.map(|sn| sn * 1_000_000)
    }
}

fn boyut_toplam(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).map(|r| r.flatten().map(|e| boyut_toplam(&e.path())).sum()).unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Çıktı için yaklaşık yer var mı (en az gerekli + 100 MB)?
fn alan_yeter(klasor: &Path, gerekli: u64) -> Result<(), String> {
    match crate::web::disk_bilgisi(klasor) {
        Some(d) if d.bos < gerekli + 100 * 1024 * 1024 => Err(tf!("Telefonda yer yetmez: yaklaşık {} gerekiyor, {} boş.", "Not enough space on the phone: about {} needed, {} free.",
            crate::telegram::boyut_yaz(gerekli),
            crate::telegram::boyut_yaz(d.bos)
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn adlar() {
        assert_eq!(arsiv_kok_adi("film.tar.gz"), "film");
        assert_eq!(arsiv_kok_adi("Tatil 2024.zip"), "Tatil 2024");
        assert_eq!(arsiv_kok_adi("dizi.mkv.001"), "dizi.mkv");
        assert_eq!(arsiv_kok_adi(".gizli"), ".gizli (açılan)");
        let d = std::env::temp_dir().join(format!("islem-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(bos_yol(&d, "a", "zip"), d.join("a.zip"));
        std::fs::write(d.join("a.zip"), b"x").unwrap();
        assert_eq!(bos_yol(&d, "a", "zip"), d.join("a (2).zip"));
        std::fs::create_dir(d.join("k")).unwrap();
        assert_eq!(bos_yol(&d, "k", ""), d.join("k (2)"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn ilerleme() {
        assert_eq!(yedizip_yuzde("  0%\u{8}\u{8}\u{8}\u{8}  12% 3 - a.bin\u{8}\u{8}  47% 9 - b.bin"), Some(47));
        assert_eq!(yedizip_yuzde("\r 100%\n"), Some(100));
        assert_eq!(yedizip_yuzde("Everything is Ok"), None);
        assert_eq!(ffmpeg_gecen_us("out_time_us=1500000"), Some(1_500_000));
        assert_eq!(ffmpeg_gecen_us("frame=3"), None);
        assert_eq!(Donusum::coz("720p"), Some(Donusum::Mp4_720));
        assert!(Donusum::Mp3.argumanlar().contains(&"libmp3lame"));
        assert!(Donusum::coz("exe").is_none());
    }
}
