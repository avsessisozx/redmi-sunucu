//! Pil okuma ve şarj koruması.
//! Root ile sysfs'teki şarj kontrol dosyasına yazarak şarjı açar/kapatır.
//! Pil alt_sinir'a inince şarj açılır, ust_sinir'a çıkınca ya da sıcaklık
//! max_sicaklik'ı geçince kesilir. Program kapanırken şarj her zaman geri açılır.

use crate::ayar::PilAyar;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Bilinen şarj kontrol dosyaları: (power_supply altındaki yol, şarj açık değeri, şarj kapalı değeri).
/// Sıra önemlidir; ilk bulunan kullanılır.
pub const ADAYLAR: &[(&str, &str, &str)] = &[
    ("battery/input_suspend", "0", "1"),
    ("battery/battery_charging_enabled", "1", "0"),
    ("battery/charging_enabled", "1", "0"),
    ("battery/charge_disable", "0", "1"),
    ("battery/store_mode", "0", "1"),
    ("main/charge_enabled", "1", "0"),
];

#[derive(Debug, Clone, Serialize, Default)]
pub struct PilDurumu {
    pub yuzde: Option<u8>,
    pub sicaklik: Option<f32>,
    /// Çekirdeğin bildirdiği durum: Charging, Discharging, Not charging, Full...
    pub durum: Option<String>,
    pub saglik: Option<String>,
    pub voltaj_mv: Option<u32>,
    /// Program şarja izin veriyor mu.
    pub sarj_izni: bool,
    /// Kullanılan kontrol dosyası (yoksa koruma pasif).
    pub kontrol_dosyasi: Option<String>,
    pub koruma_aktif: bool,
    pub son_karar: String,
}

#[derive(Debug, Clone)]
pub struct Kontrol {
    pub yol: PathBuf,
    pub acik: String,
    pub kapali: String,
}

impl Kontrol {
    pub fn sarj_ayarla(&self, acik: bool) -> std::io::Result<()> {
        let deger = if acik { &self.acik } else { &self.kapali };
        std::fs::write(&self.yol, deger)
    }
    pub fn mevcut(&self) -> Option<bool> {
        let v = std::fs::read_to_string(&self.yol).ok()?;
        let v = v.trim();
        if v == self.acik {
            Some(true)
        } else if v == self.kapali {
            Some(false)
        } else {
            None
        }
    }
}

fn oku(yol: &Path) -> Option<String> {
    std::fs::read_to_string(yol)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn oku_pil(kok: &Path) -> PilDurumu {
    let b = kok.join("battery");
    let yuzde = oku(&b.join("capacity")).and_then(|s| s.parse::<u8>().ok());
    // power_supply 'temp' değeri 0.1 °C birimindedir (ör. 312 = 31.2 °C).
    let sicaklik = oku(&b.join("temp"))
        .and_then(|s| s.parse::<f32>().ok())
        .map(|t| t / 10.0);
    let voltaj_mv = oku(&b.join("voltage_now"))
        .and_then(|s| s.parse::<u64>().ok())
        .map(|uv| if uv > 100_000 { (uv / 1000) as u32 } else { uv as u32 });
    PilDurumu {
        yuzde,
        sicaklik,
        durum: oku(&b.join("status")),
        saglik: oku(&b.join("health")),
        voltaj_mv,
        ..Default::default()
    }
}

/// Elle verilen ya da otomatik bulunan kontrol dosyası.
pub fn kontrol_bul(ayar: &PilAyar) -> Option<Kontrol> {
    if let Some(elle) = &ayar.kontrol_dosyasi {
        // Biçim: "yol" ya da "yol:acik:kapali"
        let parcalar: Vec<&str> = elle.split(':').collect();
        let (yol, acik, kapali) = match parcalar.as_slice() {
            [y] => {
                let aday = ADAYLAR.iter().find(|(a, _, _)| y.ends_with(a));
                match aday {
                    Some((_, a, k)) => (*y, *a, *k),
                    None => (*y, "1", "0"),
                }
            }
            [y, a, k] => (*y, *a, *k),
            _ => return None,
        };
        let yol = if Path::new(yol).is_absolute() {
            PathBuf::from(yol)
        } else {
            ayar.sysfs_kok.join(yol)
        };
        return yol.exists().then(|| Kontrol {
            yol,
            acik: acik.into(),
            kapali: kapali.into(),
        });
    }
    ADAYLAR.iter().find_map(|(yol, acik, kapali)| {
        let tam = ayar.sysfs_kok.join(yol);
        tam.exists().then(|| Kontrol {
            yol: tam,
            acik: (*acik).into(),
            kapali: (*kapali).into(),
        })
    })
}

/// Saf karar fonksiyonu: şarja izin verilsin mi?
/// `sicak_kesti`: önceki kapatma sıcaklık yüzünden miydi.
pub fn karar(
    ayar: &PilAyar,
    yuzde: u8,
    sicaklik: Option<f32>,
    onceki: bool,
    sicak_kesti: bool,
) -> (bool, bool, &'static str) {
    if let Some(t) = sicaklik {
        if t >= ayar.max_sicaklik {
            return (false, true, "sıcaklık sınırı aşıldı, şarj kesildi");
        }
        if sicak_kesti {
            if t > ayar.max_sicaklik - 3.0 {
                return (false, true, "pil soğuması bekleniyor");
            }
            if yuzde < ayar.ust_sinir {
                return (true, false, "pil soğudu, şarj yeniden açıldı");
            }
        }
    }
    if yuzde >= ayar.ust_sinir {
        (false, false, "üst sınıra ulaşıldı, şarj kesildi")
    } else if yuzde <= ayar.alt_sinir {
        (true, false, "alt sınıra inildi, şarj açık")
    } else if onceki {
        (true, false, "aralıkta, şarj ediliyor")
    } else {
        (false, false, "aralıkta, şarj bekliyor")
    }
}

pub type PaylasilanPil = Arc<Mutex<PilDurumu>>;

/// Arka planda çalışan pil koruma döngüsü.
pub async fn dongu(ayar: PilAyar, durum: PaylasilanPil, mut kapat: tokio::sync::watch::Receiver<bool>) {
    let kontrol = if ayar.aktif { kontrol_bul(&ayar) } else { None };
    match (&kontrol, ayar.aktif) {
        (Some(k), _) => bilgi!("Pil koruması: {} kullanılıyor (%{}-%{})", k.yol.display(), ayar.alt_sinir, ayar.ust_sinir),
        (None, true) => uyari!("Pil koruması: şarj kontrol dosyası bulunamadı, koruma pasif. 'redmi-sunucu pil-test' ile kontrol edin."),
        (None, false) => bilgi!("Pil koruması ayarlardan kapalı."),
    }
    // Başlangıçta şarj açık kabul edilir; ilk karar aşağıda verilir.
    let mut sarj_izni = kontrol.as_ref().and_then(|k| k.mevcut()).unwrap_or(true);
    let mut sicak_kesti = false;
    let mut son_yazilan: Option<bool> = None;
    let mut aralik = tokio::time::interval(std::time::Duration::from_secs(ayar.aralik_sn));
    loop {
        tokio::select! {
            _ = aralik.tick() => {}
            _ = kapat.changed() => break,
        }
        let mut oku_d = oku_pil(&ayar.sysfs_kok);
        let mut karar_metni = String::from("koruma pasif");
        if let (Some(k), Some(yuzde)) = (&kontrol, oku_d.yuzde) {
            let (izin, sicak, neden) = karar(&ayar, yuzde, oku_d.sicaklik, sarj_izni, sicak_kesti);
            sicak_kesti = sicak;
            karar_metni = neden.to_string();
            // Dosyaya sadece değişince ya da başka biri değiştirdiyse yaz.
            if son_yazilan != Some(izin) || k.mevcut() != Some(izin) {
                match k.sarj_ayarla(izin) {
                    Ok(()) => {
                        if son_yazilan != Some(izin) {
                            bilgi!("Pil %{yuzde}: {neden}");
                        }
                        son_yazilan = Some(izin);
                    }
                    Err(e) => {
                        hata!("Şarj kontrol dosyasına yazılamadı ({}): {e}", k.yol.display());
                        karar_metni = format!("yazma hatası: {e}");
                    }
                }
            }
            sarj_izni = izin;
        } else if kontrol.is_some() {
            karar_metni = "pil yüzdesi okunamadı".into();
        }
        oku_d.sarj_izni = sarj_izni;
        oku_d.kontrol_dosyasi = kontrol.as_ref().map(|k| k.yol.display().to_string());
        oku_d.koruma_aktif = kontrol.is_some();
        oku_d.son_karar = karar_metni;
        *durum.lock().unwrap_or_else(|e| e.into_inner()) = oku_d;
    }
    // Kapanırken şarjı mutlaka aç: telefon kapalı kalıp ölmesin.
    if let Some(k) = &kontrol {
        match k.sarj_ayarla(true) {
            Ok(()) => bilgi!("Kapanış: şarj yeniden açıldı."),
            Err(e) => hata!("Kapanış: şarj açılamadı: {e}"),
        }
    }
}

/// `pil-test` komutu: kontrol dosyalarını listeler, isteğe bağlı olarak şarjı 10 sn kesip geri açar.
pub fn test_komutu(ayar: &PilAyar, dene: bool) -> i32 {
    let d = oku_pil(&ayar.sysfs_kok);
    println!("Pil: %{:?}  Sıcaklık: {:?} °C  Durum: {:?}", d.yuzde, d.sicaklik, d.durum);
    println!("Bilinen kontrol dosyaları:");
    for (yol, a, k) in ADAYLAR {
        let tam = ayar.sysfs_kok.join(yol);
        let deger = oku(&tam);
        println!(
            "  {} -> {} (açık={a}, kapalı={k})",
            tam.display(),
            deger.as_deref().unwrap_or("YOK")
        );
    }
    let Some(kontrol) = kontrol_bul(ayar) else {
        println!("SONUÇ: kullanılabilir kontrol dosyası YOK.");
        return 2;
    };
    println!("Seçilen: {}", kontrol.yol.display());
    if !dene {
        println!("Gerçek deneme için: redmi-sunucu pil-test --dene");
        return 0;
    }
    println!("Şarj kesiliyor, 10 sn bekleniyor...");
    if let Err(e) = kontrol.sarj_ayarla(false) {
        println!("SONUÇ: yazılamadı: {e}");
        return 3;
    }
    std::thread::sleep(std::time::Duration::from_secs(10));
    let kesik = oku_pil(&ayar.sysfs_kok).durum;
    let geri = kontrol.sarj_ayarla(true);
    std::thread::sleep(std::time::Duration::from_secs(5));
    let acik = oku_pil(&ayar.sysfs_kok).durum;
    println!("Kesikken durum: {kesik:?}  Geri açınca: {acik:?}  Geri açma: {geri:?}");
    let calisti = matches!(kesik.as_deref(), Some("Discharging") | Some("Not charging"));
    println!(
        "SONUÇ: {}",
        if calisti { "ÇALIŞIYOR" } else { "ÇALIŞMIYOR GİBİ (şarj aleti takılı mı?)" }
    );
    if calisti { 0 } else { 4 }
}

#[cfg(test)]
mod testler {
    use super::*;

    fn ayar(kok: &Path) -> PilAyar {
        PilAyar {
            sysfs_kok: kok.to_path_buf(),
            ..Default::default()
        }
    }

    #[test]
    fn karar_mantigi() {
        let a = PilAyar::default(); // 40-80, 45 °C
        assert_eq!(karar(&a, 85, Some(30.0), true, false).0, false);
        assert_eq!(karar(&a, 80, Some(30.0), true, false).0, false);
        assert_eq!(karar(&a, 40, Some(30.0), false, false).0, true);
        assert_eq!(karar(&a, 60, Some(30.0), true, false).0, true);
        assert_eq!(karar(&a, 60, Some(30.0), false, false).0, false);
        // Sıcak: kes
        let (izin, sicak, _) = karar(&a, 30, Some(46.0), true, false);
        assert!(!izin && sicak);
        // Hâlâ ılık: bekle
        let (izin, sicak, _) = karar(&a, 30, Some(43.0), false, true);
        assert!(!izin && sicak);
        // Soğudu: aç
        let (izin, sicak, _) = karar(&a, 60, Some(40.0), false, true);
        assert!(izin && !sicak);
        // Sıcaklık okunamıyorsa yüzdeye göre
        assert_eq!(karar(&a, 30, None, false, false).0, true);
    }

    #[test]
    fn sahte_sysfs_okuma_ve_yazma() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("battery");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("capacity"), "77\n").unwrap();
        std::fs::write(b.join("temp"), "312\n").unwrap();
        std::fs::write(b.join("status"), "Charging\n").unwrap();
        std::fs::write(b.join("charging_enabled"), "1\n").unwrap();
        let a = ayar(d.path());
        let p = oku_pil(d.path());
        assert_eq!(p.yuzde, Some(77));
        assert!((p.sicaklik.unwrap() - 31.2).abs() < 0.01);
        let k = kontrol_bul(&a).expect("kontrol bulunmalı");
        assert!(k.yol.ends_with("charging_enabled"));
        assert_eq!(k.mevcut(), Some(true));
        k.sarj_ayarla(false).unwrap();
        assert_eq!(k.mevcut(), Some(false));
    }

    #[test]
    fn oncelik_input_suspend() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("battery");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("charging_enabled"), "1").unwrap();
        std::fs::write(b.join("input_suspend"), "0").unwrap();
        let k = kontrol_bul(&ayar(d.path())).unwrap();
        assert!(k.yol.ends_with("input_suspend"));
        assert_eq!(k.kapali, "1");
    }

    #[test]
    fn elle_kontrol_dosyasi() {
        let d = tempfile::tempdir().unwrap();
        let ozel = d.path().join("ozel_dosya");
        std::fs::write(&ozel, "Y").unwrap();
        let mut a = ayar(d.path());
        a.kontrol_dosyasi = Some(format!("{}:Y:N", ozel.display()));
        let k = kontrol_bul(&a).unwrap();
        assert_eq!(k.acik, "Y");
        assert_eq!(k.mevcut(), Some(true));
    }

    #[tokio::test]
    async fn dongu_kapanista_sarji_acar() {
        let d = tempfile::tempdir().unwrap();
        let b = d.path().join("battery");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("capacity"), "90").unwrap();
        std::fs::write(b.join("temp"), "300").unwrap();
        std::fs::write(b.join("charging_enabled"), "1").unwrap();
        let mut a = ayar(d.path());
        a.aralik_sn = 1;
        let durum: PaylasilanPil = Default::default();
        let (tx, rx) = tokio::sync::watch::channel(false);
        let is = tokio::spawn(dongu(a, durum.clone(), rx));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        // %90 > %80 → şarj kesilmiş olmalı
        assert_eq!(std::fs::read_to_string(b.join("charging_enabled")).unwrap(), "0");
        assert!(!durum.lock().unwrap().sarj_izni);
        tx.send(true).unwrap();
        is.await.unwrap();
        assert_eq!(std::fs::read_to_string(b.join("charging_enabled")).unwrap(), "1");
    }
}
