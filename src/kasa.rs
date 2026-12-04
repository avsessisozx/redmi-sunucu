//! Beyin kasası: telefondaki not klasörüne güvenli erişim (MCP araçlarının işi).
//!
//! Kurallar: yalnız kök klasörün içi; `..`, mutlak yol ve sembolik bağ ile dışarı çıkılmaz.
//! Gizli klasörlere (.stfolder, .stversions, .obsidian, .cop, .git …) yazılmaz ve aramaya girmez.
//! Silme yoktur: "sil" dosyayı `.cop/` klasörüne taşır.

use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Okunan dosyanın en büyük boyutu.
pub const OKUMA_SINIRI: u64 = 512 * 1024;
/// Yazılan içeriğin en büyük boyutu.
pub const YAZMA_SINIRI: usize = 512 * 1024;
const ARAMA_UZANTILARI: [&str; 4] = ["md", "txt", "canvas", "base"];
const COP: &str = ".cop";

#[derive(Debug, Clone)]
pub struct Kasa {
    pub kok: PathBuf,
}

/// Aramada büyük/küçük harf ve Türkçe i/ı/İ/I farkını yok sayar.
pub fn katla(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'İ' | 'I' | 'ı' => vec!['i'],
            '\u{307}' => vec![],
            c => c.to_lowercase().collect(),
        })
        .collect()
}

fn gizli(ad: &str) -> bool {
    ad.starts_with('.')
}

fn simdi_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

impl Kasa {
    pub fn yeni(kok: impl Into<PathBuf>) -> Self {
        Kasa { kok: kok.into() }
    }

    /// Göreli yolu güvenle kökün altına çevirir. `yazma` ise gizli klasör/dosya reddedilir.
    pub fn coz(&self, goreli: &str, yazma: bool) -> Result<PathBuf, String> {
        let temiz = goreli.trim().replace('\\', "/");
        let temiz = temiz.trim_start_matches("./").trim_matches('/');
        let mut yol = self.kok.clone();
        for p in Path::new(temiz).components() {
            match p {
                Component::Normal(ad) => {
                    let ad = ad.to_string_lossy();
                    if yazma && gizli(&ad) {
                        return Err(format!("Gizli klasör ya da dosyaya yazılmaz: {ad}"));
                    }
                    yol.push(ad.as_ref());
                    // Var olan her parça sembolik bağ olmamalı (kasadan dışarı kaçış).
                    if let Ok(m) = std::fs::symlink_metadata(&yol) {
                        if m.file_type().is_symlink() {
                            return Err(format!("Sembolik bağ izlenmez: {temiz}"));
                        }
                    }
                }
                Component::CurDir => {}
                _ => return Err(format!("Geçersiz yol (yalnız kasanın içi, '..' ve mutlak yol yok): {goreli}")),
            }
        }
        Ok(yol)
    }

    fn goreli(&self, p: &Path) -> String {
        p.strip_prefix(&self.kok).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }

    /// Klasörün içeriği. `derin` ise alt klasörler de (en çok 2000 satır).
    pub fn listele(&self, klasor: &str, derin: bool) -> Result<String, String> {
        let yol = self.coz(klasor, false)?;
        if !yol.is_dir() {
            return Err(format!("Klasör yok: {klasor}"));
        }
        let mut satirlar = Vec::new();
        self.listele_ic(&yol, derin, &mut satirlar);
        let toplam = satirlar.len();
        satirlar.truncate(2000);
        if toplam > 2000 {
            satirlar.push(format!("… ve {} satır daha (daha dar bir klasör iste)", toplam - 2000));
        }
        if satirlar.is_empty() {
            return Ok("(boş klasör)".into());
        }
        Ok(satirlar.join("\n"))
    }

    fn listele_ic(&self, yol: &Path, derin: bool, satirlar: &mut Vec<String>) {
        let Ok(oku) = std::fs::read_dir(yol) else { return };
        let mut ogeler: Vec<_> = oku.flatten().filter(|e| !gizli(&e.file_name().to_string_lossy())).collect();
        ogeler.sort_by_key(|e| e.file_name());
        for e in ogeler {
            let Ok(m) = e.metadata() else { continue };
            let p = e.path();
            if m.is_dir() {
                satirlar.push(format!("{}/", self.goreli(&p)));
                if derin && satirlar.len() < 5000 {
                    self.listele_ic(&p, true, satirlar);
                }
            } else {
                satirlar.push(format!("{}  ({} B)", self.goreli(&p), m.len()));
            }
        }
    }

    /// Dosyayı okur; satır aralığı verilirse yalnız o kısmı (1'den başlar).
    pub fn oku(&self, dosya: &str, baslangic: Option<usize>, adet: Option<usize>) -> Result<String, String> {
        let yol = self.coz(dosya, false)?;
        let m = std::fs::metadata(&yol).map_err(|_| format!("Dosya yok: {dosya}"))?;
        if m.is_dir() {
            return Err(format!("Bu bir klasör: {dosya} (listele aracını kullan)"));
        }
        if m.len() > OKUMA_SINIRI {
            return Err(format!("Dosya çok büyük ({} B); en çok {OKUMA_SINIRI} B okunur.", m.len()));
        }
        let metin = std::fs::read_to_string(&yol).map_err(|_| format!("Metin dosyası değil: {dosya}"))?;
        if baslangic.is_none() && adet.is_none() {
            return Ok(metin);
        }
        let bas = baslangic.unwrap_or(1).max(1);
        let n = adet.unwrap_or(usize::MAX);
        let satirlar: Vec<&str> = metin.lines().collect();
        let toplam = satirlar.len();
        let parca: Vec<String> =
            satirlar.iter().enumerate().skip(bas - 1).take(n).map(|(i, s)| format!("{}\t{s}", i + 1)).collect();
        Ok(format!("[{dosya}: {toplam} satır]\n{}", parca.join("\n")))
    }

    /// Dosya adlarında ve .md/.txt içeriğinde arar (büyük/küçük harf, i/ı farkı yok).
    pub fn ara(&self, sorgu: &str, klasor: &str, en_fazla: usize) -> Result<String, String> {
        let s = katla(sorgu.trim());
        if s.is_empty() {
            return Err("Arama metni boş.".into());
        }
        let yol = self.coz(klasor, false)?;
        let en_fazla = en_fazla.clamp(1, 200);
        let mut sonuc = Vec::new();
        let mut dosyalar = Vec::new();
        topla(&yol, &mut dosyalar);
        dosyalar.sort();
        let mut fazla = false;
        for d in dosyalar {
            let goreli = self.goreli(&d);
            if katla(&goreli).contains(&s) {
                sonuc.push(format!("{goreli}  (dosya adı)"));
            }
            let uzanti = d.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if !ARAMA_UZANTILARI.contains(&uzanti.as_str()) {
                continue;
            }
            if std::fs::metadata(&d).map(|m| m.len() > OKUMA_SINIRI * 4).unwrap_or(true) {
                continue;
            }
            let Ok(metin) = std::fs::read_to_string(&d) else { continue };
            for (i, satir) in metin.lines().enumerate() {
                if katla(satir).contains(&s) {
                    let kisa: String = satir.trim().chars().take(240).collect();
                    sonuc.push(format!("{goreli}:{}: {kisa}", i + 1));
                    if sonuc.len() >= en_fazla {
                        break;
                    }
                }
            }
            if sonuc.len() >= en_fazla {
                fazla = true;
                break;
            }
        }
        if sonuc.is_empty() {
            return Ok(format!("'{sorgu}' bulunamadı."));
        }
        if fazla {
            sonuc.push(format!("(ilk {en_fazla} sonuç; daha fazlası için en_fazla değerini artır ya da klasörü daralt)"));
        }
        Ok(sonuc.join("\n"))
    }

    /// Yeni dosya yazar. Var olan dosyanın üzerine yalnız `uzerine_yaz` ile yazılır.
    pub fn yaz(&self, dosya: &str, icerik: &str, uzerine_yaz: bool) -> Result<String, String> {
        if icerik.len() > YAZMA_SINIRI {
            return Err(format!("İçerik çok büyük; en çok {YAZMA_SINIRI} B."));
        }
        let yol = self.coz(dosya, true)?;
        if yol == self.kok {
            return Err("Dosya adı gerekli.".into());
        }
        if yol.is_dir() {
            return Err(format!("Bu bir klasör: {dosya}"));
        }
        let vardi = yol.exists();
        if vardi && !uzerine_yaz {
            return Err(format!("Dosya zaten var: {dosya}. Değiştirmek için duzenle aracını ya da uzerine_yaz=true kullan."));
        }
        if let Some(ust) = yol.parent() {
            std::fs::create_dir_all(ust).map_err(|e| format!("Klasör açılamadı: {e}"))?;
        }
        guvenli_yaz(&yol, icerik)?;
        Ok(format!("{} {dosya} ({} B)", if vardi { "Üzerine yazıldı:" } else { "Oluşturuldu:" }, icerik.len()))
    }

    /// Dosyada tam olarak bir kez geçen metni değiştirir.
    pub fn duzenle(&self, dosya: &str, eski: &str, yeni: &str) -> Result<String, String> {
        if eski.is_empty() {
            return Err("'eski' metin boş olamaz.".into());
        }
        let yol = self.coz(dosya, true)?;
        let metin = std::fs::read_to_string(&yol).map_err(|_| format!("Dosya yok ya da metin değil: {dosya}"))?;
        // Windows satır sonlu dosyada da eşleşsin.
        let (metin_n, crlf) = if metin.contains("\r\n") { (metin.replace("\r\n", "\n"), true) } else { (metin.clone(), false) };
        let eski_n = eski.replace("\r\n", "\n");
        let sayi = metin_n.matches(&eski_n).count();
        if sayi == 0 {
            return Err(format!("'eski' metin {dosya} içinde bulunamadı. Önce oku aracıyla güncel hâline bak."));
        }
        if sayi > 1 {
            return Err(format!("'eski' metin {dosya} içinde {sayi} kez geçiyor; tek olacak kadar çevresini de ekle."));
        }
        let mut yeni_metin = metin_n.replacen(&eski_n, &yeni.replace("\r\n", "\n"), 1);
        if crlf {
            yeni_metin = yeni_metin.replace('\n', "\r\n");
        }
        if yeni_metin.len() > YAZMA_SINIRI * 2 {
            return Err("Sonuç çok büyük.".into());
        }
        guvenli_yaz(&yol, &yeni_metin)?;
        Ok(format!("Düzenlendi: {dosya}"))
    }

    /// Dosyanın sonuna ekler (dosya yoksa oluşturur).
    pub fn ekle(&self, dosya: &str, metin: &str) -> Result<String, String> {
        if metin.len() > YAZMA_SINIRI {
            return Err(format!("Metin çok büyük; en çok {YAZMA_SINIRI} B."));
        }
        let yol = self.coz(dosya, true)?;
        if yol.is_dir() || yol == self.kok {
            return Err(format!("Dosya adı gerekli: {dosya}"));
        }
        let mut eski = if yol.exists() {
            std::fs::read_to_string(&yol).map_err(|_| format!("Metin dosyası değil: {dosya}"))?
        } else {
            if let Some(ust) = yol.parent() {
                std::fs::create_dir_all(ust).map_err(|e| format!("Klasör açılamadı: {e}"))?;
            }
            String::new()
        };
        if !eski.is_empty() && !eski.ends_with('\n') {
            eski.push('\n');
        }
        eski.push_str(metin);
        guvenli_yaz(&yol, &eski)?;
        Ok(format!("Eklendi: {dosya}"))
    }

    /// Dosyayı ya da klasörü silmez, `.cop/` altına taşır.
    pub fn sil(&self, dosya: &str) -> Result<String, String> {
        let yol = self.coz(dosya, true)?;
        if yol == self.kok {
            return Err("Kasanın kendisi silinmez.".into());
        }
        if !yol.exists() {
            return Err(format!("Yok: {dosya}"));
        }
        let ad = yol.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
        let cop = self.kok.join(COP);
        std::fs::create_dir_all(&cop).map_err(|e| format!("Çöp klasörü açılamadı: {e}"))?;
        let hedef = cop.join(format!("{}-{ad}", simdi_ms()));
        std::fs::rename(&yol, &hedef).map_err(|e| format!("Taşınamadı: {e}"))?;
        Ok(format!("{dosya} çöpe taşındı: {}", self.goreli(&hedef)))
    }
}

fn topla(yol: &Path, dosyalar: &mut Vec<PathBuf>) {
    let Ok(oku) = std::fs::read_dir(yol) else { return };
    for e in oku.flatten() {
        if gizli(&e.file_name().to_string_lossy()) {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            topla(&e.path(), dosyalar);
        } else if t.is_file() {
            dosyalar.push(e.path());
        }
    }
}

/// Önce geçici dosyaya yazar, sonra yerine taşır (yarım dosya kalmasın).
fn guvenli_yaz(yol: &Path, icerik: &str) -> Result<(), String> {
    let ad = yol.file_name().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let gecici = yol.with_file_name(format!(".{ad}.{}.yaziliyor", simdi_ms()));
    std::fs::write(&gecici, icerik).map_err(|e| format!("Yazılamadı: {e}"))?;
    std::fs::rename(&gecici, yol).map_err(|e| {
        let _ = std::fs::remove_file(&gecici);
        format!("Yazılamadı: {e}")
    })
}

#[cfg(test)]
mod testler {
    use super::*;

    fn kasa() -> (tempfile::TempDir, Kasa) {
        let d = tempfile::tempdir().unwrap();
        let k = Kasa::yeni(d.path());
        std::fs::create_dir_all(d.path().join("Notlar/Alt")).unwrap();
        std::fs::write(d.path().join("Notlar/İstanbul.md"), "# Başlık\nIşık ve istanbul\nson\n").unwrap();
        std::fs::create_dir_all(d.path().join(".obsidian")).unwrap();
        std::fs::write(d.path().join(".obsidian/gizli.md"), "istanbul").unwrap();
        (d, k)
    }

    #[test]
    fn yol_kacisi_engellenir() {
        let (_d, k) = kasa();
        assert!(k.coz("../disari.md", false).is_err());
        assert!(k.coz("Notlar/../../disari.md", false).is_err());
        assert_eq!(k.coz("/etc/passwd", false).unwrap(), k.kok.join("etc/passwd"));
        assert!(k.coz(".obsidian/x.md", true).is_err());
        assert!(k.coz("Notlar/a.md", true).is_ok());
        assert!(k.coz("\\Notlar\\a.md", true).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn sembolik_bag_izlenmez() {
        let (d, k) = kasa();
        std::os::unix::fs::symlink("/etc", d.path().join("bag")).unwrap();
        assert!(k.oku("bag/passwd", None, None).is_err());
        assert!(k.yaz("bag/x.md", "a", false).is_err());
    }

    #[test]
    fn turkce_arama() {
        let (_d, k) = kasa();
        let s = k.ara("İSTANBUL", "", 50).unwrap();
        assert!(s.contains("Notlar/İstanbul.md  (dosya adı)"), "{s}");
        assert!(s.contains("Notlar/İstanbul.md:2: Işık ve istanbul"), "{s}");
        assert!(!s.contains(".obsidian"), "{s}");
        assert!(k.ara("işik", "", 50).unwrap().contains(":2:"));
        assert!(k.ara("yokyok", "", 50).unwrap().contains("bulunamadı"));
    }

    #[test]
    fn yaz_duzenle_ekle_sil() {
        let (d, k) = kasa();
        assert!(k.yaz("Yeni/not.md", "bir\niki\n", false).unwrap().starts_with("Oluşturuldu"));
        assert!(k.yaz("Yeni/not.md", "x", false).is_err());
        assert!(k.duzenle("Yeni/not.md", "yok", "x").is_err());
        k.duzenle("Yeni/not.md", "iki", "İKİ").unwrap();
        k.ekle("Yeni/not.md", "üç").unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("Yeni/not.md")).unwrap(), "bir\nİKİ\nüç");
        std::fs::write(d.path().join("crlf.md"), "a\r\nb\r\na\r\n").unwrap();
        assert!(k.duzenle("crlf.md", "a", "z").unwrap_err().contains("2 kez"));
        k.duzenle("crlf.md", "a\nb", "a\nB").unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("crlf.md")).unwrap(), "a\r\nB\r\na\r\n");
        let s = k.sil("Yeni/not.md").unwrap();
        assert!(s.contains(".cop/"), "{s}");
        assert!(!d.path().join("Yeni/not.md").exists());
        assert!(k.sil("").is_err());
        // Geçici dosya kalmamalı.
        assert!(std::fs::read_dir(d.path().join("Yeni")).unwrap().next().is_none());
    }

    #[test]
    fn oku_ve_listele() {
        let (_d, k) = kasa();
        assert_eq!(k.oku("Notlar/İstanbul.md", Some(2), Some(1)).unwrap(), "[Notlar/İstanbul.md: 3 satır]\n2\tIşık ve istanbul");
        assert!(k.oku("Notlar", None, None).is_err());
        let l = k.listele("", true).unwrap();
        assert!(l.contains("Notlar/Alt/") && l.contains("Notlar/İstanbul.md") && !l.contains(".obsidian"), "{l}");
    }
}
