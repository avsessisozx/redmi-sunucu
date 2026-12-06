//! Panelden güncelleme: GitHub'daki son sürümü kontrol eder, Magisk modül zip'ini
//! indirir, doğrular ve `magisk --install-module` ile kurar. Kurulum yeniden
//! başlatınca etkinleşir.

use crate::ayar::GuncellemeAyar;
use serde::Serialize;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Default)]
pub struct GuncellemeDurum {
    pub mevcut: String,
    /// GitHub'daki son sürüm (ör. "0.3.0").
    pub son: Option<String>,
    pub yeni_var: bool,
    pub notlar: Option<String>,
    /// bos | kontrol | indiriliyor | kuruluyor | kuruldu | hata
    pub asama: String,
    pub ilerleme: Option<u8>,
    pub mesaj: Option<String>,
    pub son_kontrol: Option<String>,
}

pub type PaylasilanGuncelleme = Arc<Mutex<GuncellemeDurum>>;

pub fn yeni(mevcut: &str) -> PaylasilanGuncelleme {
    Arc::new(Mutex::new(GuncellemeDurum {
        mevcut: mevcut.to_string(),
        asama: "bos".into(),
        ..Default::default()
    }))
}

fn guncelle(d: &PaylasilanGuncelleme, f: impl FnOnce(&mut GuncellemeDurum)) {
    f(&mut d.lock().unwrap_or_else(|e| e.into_inner()));
}

/// "v1.2.3" / "1.2.3" → (1,2,3)
pub fn surum_coz(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches('v');
    let mut p = s.split(['.', '-']);
    Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
}

#[derive(Debug, Clone)]
pub struct Surum {
    pub surum: String,
    pub notlar: String,
    pub zip_adi: String,
    pub zip_url: String,
    pub boyut: u64,
    pub sha256: Option<String>,
}

pub fn surum_bilgisi_coz(json: &str) -> Result<Surum, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| tf!("GitHub yanıtı okunamadı: {e}", "Could not read GitHub's reply: {e}"))?;
    let etiket = v.get("tag_name").and_then(|x| x.as_str()).ok_or(t!("sürüm etiketi yok", "no version tag"))?;
    surum_coz(etiket).ok_or_else(|| tf!("sürüm anlaşılamadı: {etiket}", "could not understand the version: {etiket}"))?;
    let varliklar = v.get("assets").and_then(|x| x.as_array()).ok_or(t!("sürüm dosyası yok", "no version file"))?;
    let zip = varliklar
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .map(|n| n.starts_with("redmi-sunucu-v") && n.ends_with(".zip"))
                .unwrap_or(false)
        })
        .ok_or(t!("sürümde modül zip'i yok", "the release has no module zip"))?;
    let al = |k: &str| zip.get(k).and_then(|x| x.as_str()).map(String::from);
    Ok(Surum {
        surum: etiket.trim_start_matches('v').to_string(),
        notlar: v.get("body").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        zip_adi: al("name").unwrap_or_default(),
        zip_url: al("browser_download_url").ok_or(t!("indirme linki yok", "no download link"))?,
        boyut: zip.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
        sha256: al("digest").and_then(|d| d.strip_prefix("sha256:").map(|s| s.to_lowercase())),
    })
}

fn ajan() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(600)))
        .user_agent(concat!("redmi-sunucu/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn son_surum_al(api: &str, depo: &str) -> Result<Surum, String> {
    let url = format!("{}/repos/{depo}/releases/latest", api.trim_end_matches('/'));
    let mut y = ajan()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| tf!("GitHub'a ulaşılamadı: {e}", "Could not reach GitHub: {e}"))?;
    let metin = y
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| tf!("GitHub yanıtı okunamadı: {e}", "Could not read GitHub's reply: {e}"))?;
    surum_bilgisi_coz(&metin)
}

fn sha256_hex(veri: &[u8]) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(veri);
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Kontrol: GitHub'daki son sürümü okur, durumu günceller.
pub async fn kontrol(a: &GuncellemeAyar, d: &PaylasilanGuncelleme) -> Result<Option<Surum>, String> {
    let mevcut = a.mevcut_surum.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    guncelle(d, |x| {
        if !matches!(x.asama.as_str(), "indiriliyor" | "kuruluyor") {
            x.asama = "kontrol".into();
        }
    });
    let depo = a.depo.clone();
    let api = a.api_adresi.clone();
    let sonuc = tokio::task::spawn_blocking(move || son_surum_al(&api, &depo))
        .await
        .map_err(|e| e.to_string())?;
    let zaman = crate::gunluk::zaman_damgasi();
    match sonuc {
        Ok(s) => {
            let yeni_var = match (surum_coz(&s.surum), surum_coz(&mevcut)) {
                (Some(a), Some(b)) => a > b,
                _ => false,
            };
            guncelle(d, |x| {
                x.mevcut = mevcut.clone();
                x.son = Some(s.surum.clone());
                x.yeni_var = yeni_var;
                x.notlar = Some(s.notlar.clone());
                x.son_kontrol = Some(zaman);
                if x.asama == "kontrol" {
                    x.asama = "bos".into();
                    x.mesaj = None;
                }
            });
            Ok(yeni_var.then_some(s))
        }
        Err(e) => {
            guncelle(d, |x| {
                x.son_kontrol = Some(zaman);
                if x.asama == "kontrol" {
                    x.asama = "bos".into();
                    x.mesaj = Some(e.clone());
                }
            });
            Err(e)
        }
    }
}

/// İndir + doğrula + kur. Arka planda çalışır; ilerleme durumda görünür.
pub async fn kur(a: GuncellemeAyar, d: PaylasilanGuncelleme) {
    let hata = |d: &PaylasilanGuncelleme, m: String| {
        hata!("Güncelleme: {m}");
        guncelle(d, |x| {
            x.asama = "hata".into();
            x.mesaj = Some(m);
            x.ilerleme = None;
        });
    };
    let s = match kontrol(&a, &d).await {
        Ok(Some(s)) => s,
        Ok(None) => {
            guncelle(&d, |x| {
                x.asama = "bos".into();
                x.mesaj = Some(t!("Zaten en son sürüm kurulu.", "The latest version is already installed.").into());
            });
            return;
        }
        Err(e) => return hata(&d, e),
    };
    bilgi!("Güncelleme: v{} indiriliyor ({} bayt)", s.surum, s.boyut);
    guncelle(&d, |x| {
        x.asama = "indiriliyor".into();
        x.ilerleme = Some(0);
        x.mesaj = Some(tf!("v{} indiriliyor...", "Downloading v{}...", s.surum));
    });

    let d2 = d.clone();
    let s2 = s.clone();
    let indirilen = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let mut y = ajan().get(&s2.zip_url).call().map_err(|e| tf!("indirilemedi: {e}", "could not download: {e}"))?;
        let mut okuyucu = y.body_mut().with_config().limit(200 * 1024 * 1024).reader();
        let mut veri = Vec::with_capacity(s2.boyut as usize);
        let mut tampon = [0u8; 64 * 1024];
        loop {
            let n = okuyucu.read(&mut tampon).map_err(|e| tf!("indirme yarıda kaldı: {e}", "the download stopped halfway: {e}"))?;
            if n == 0 {
                break;
            }
            veri.extend_from_slice(&tampon[..n]);
            if let Some(yuzde) = (veri.len() as u64 * 100).checked_div(s2.boyut) {
                guncelle(&d2, |x| x.ilerleme = Some(yuzde.min(100) as u8));
            }
        }
        Ok(veri)
    })
    .await;
    let veri = match indirilen {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return hata(&d, e),
        Err(e) => return hata(&d, e.to_string()),
    };

    // Doğrulama: boyut, sha256 (GitHub verdiyse), zip imzası ve içinde modül dosyaları.
    if s.boyut > 0 && veri.len() as u64 != s.boyut {
        return hata(&d, tf!("indirilen boyut yanlış ({} / {})", "downloaded size is wrong ({} / {})", veri.len(), s.boyut));
    }
    if let Some(beklenen) = &s.sha256 {
        let gercek = sha256_hex(&veri);
        if &gercek != beklenen {
            return hata(&d, t!("dosya bozuk (sha256 uyuşmuyor)", "the file is corrupt (sha256 does not match)").into());
        }
    }
    if !veri.starts_with(b"PK\x03\x04") {
        return hata(&d, t!("indirilen dosya zip değil", "the downloaded file is not a zip").into());
    }
    let icerik = String::from_utf8_lossy(&veri);
    for gerekli in ["module.prop", "service.sh", "redmi-sunucu"] {
        if !icerik.contains(gerekli) {
            return hata(&d, tf!("zip içinde {gerekli} yok", "{gerekli} is missing in the zip"));
        }
    }

    let _ = std::fs::create_dir_all(&a.gecici_klasor);
    let yol: PathBuf = a.gecici_klasor.join(&s.zip_adi);
    if let Err(e) = tokio::fs::write(&yol, &veri).await {
        return hata(&d, tf!("zip kaydedilemedi: {e}", "could not save the zip: {e}"));
    }
    drop(veri);

    guncelle(&d, |x| {
        x.asama = "kuruluyor".into();
        x.ilerleme = None;
        x.mesaj = Some(tf!("v{} Magisk ile kuruluyor...", "Installing v{} with Magisk...", s.surum));
    });
    let cikti = tokio::time::timeout(
        Duration::from_secs(180),
        tokio::process::Command::new(&a.magisk)
            .arg("--install-module")
            .arg(&yol)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let _ = tokio::fs::remove_file(&yol).await;
    match cikti {
        Ok(Ok(o)) if o.status.success() => {
            bilgi!("Güncelleme: v{} kuruldu, yeniden başlatınca etkin olacak.", s.surum);
            guncelle(&d, |x| {
                x.asama = "kuruldu".into();
                x.mesaj = Some(tf!("v{} kuruldu. Etkin olması için telefonu yeniden başlat.", "v{} installed. Restart the phone to activate it.", s.surum));
            });
        }
        Ok(Ok(o)) => {
            let m = tf!("Magisk kuramadı (kod {:?}): {} {}", "Magisk could not install it (code {:?}): {} {}",
                o.status.code(),
                String::from_utf8_lossy(&o.stdout).trim(),
                String::from_utf8_lossy(&o.stderr).trim()
            );
            hata(&d, m.chars().take(800).collect())
        }
        Ok(Err(e)) => hata(&d, tf!("magisk çalıştırılamadı: {e}", "could not run magisk: {e}")),
        Err(_) => hata(&d, t!("Magisk kurulumu 3 dakikada bitmedi", "The Magisk install did not finish in 3 minutes").into()),
    }
}

/// Açılışta ve her 12 saatte bir yeni sürüm var mı bakar (kurmaz, sadece haber verir).
pub async fn dongu(a: GuncellemeAyar, d: PaylasilanGuncelleme, mut kapat: tokio::sync::watch::Receiver<bool>) {
    if !a.otomatik_kontrol {
        return;
    }
    // Açılışta ağın gelmesi için biraz bekle.
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
        _ = kapat.changed() => return,
    }
    loop {
        match kontrol(&a, &d).await {
            Ok(Some(s)) => bilgi!("Yeni sürüm var: v{} (panelden Güncelle'ye bas).", s.surum),
            Ok(None) => {}
            Err(e) => uyari!("Güncelleme kontrolü yapılamadı: {e}"),
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(12 * 3600)) => {}
            _ = kapat.changed() => return,
        }
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn surum_karsilastirma() {
        assert_eq!(surum_coz("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(surum_coz("1.10.3"), Some((1, 10, 3)));
        assert!(surum_coz("v0.10.0") > surum_coz("v0.9.9"));
        assert_eq!(surum_coz("abc"), None);
    }

    #[test]
    fn github_yaniti() {
        let j = r#"{"tag_name":"v0.3.0","body":"notlar","assets":[
            {"name":"redmi-sunucu-arm64","browser_download_url":"https://x/a","size":5},
            {"name":"redmi-sunucu-v0.3.0.zip","browser_download_url":"https://x/z.zip","size":1234,
             "digest":"sha256:ABCDEF"}]}"#;
        let s = surum_bilgisi_coz(j).unwrap();
        assert_eq!(s.surum, "0.3.0");
        assert_eq!(s.zip_url, "https://x/z.zip");
        assert_eq!(s.boyut, 1234);
        assert_eq!(s.sha256.as_deref(), Some("abcdef"));
        assert!(surum_bilgisi_coz(r#"{"tag_name":"v1.0.0","assets":[]}"#).is_err());
    }

    #[test]
    fn sha() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
