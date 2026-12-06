//! Arayüz dili (Türkçe / English).
//!
//! Tek bir genel dil vardır: ayar.toml'daki `dil` ("otomatik", "tr", "en").
//! "otomatik" telefonun dilini okur (persist.sys.locale, ro.product.locale);
//! Türkçe ise Türkçe, başka bir dilse İngilizce. Okunamazsa Türkçe kalır.
//!
//! Kullanım: `t!("Türkçe", "English")` → &'static str,
//! `tf!("{} dosya", "{} files", n)` → String.

/// İki dilden birini seçer: `t!("Türkçe", "English")`.
#[macro_export]
macro_rules! t {
    ($tr:literal, $en:literal $(,)?) => {
        if $crate::dil::en() {
            $en
        } else {
            $tr
        }
    };
}

/// İki dilden biriyle `format!`: `tf!("{} dosya", "{} files", n)`.
#[macro_export]
macro_rules! tf {
    ($tr:literal, $en:literal $(, $($arg:tt)*)?) => {
        if $crate::dil::en() {
            format!($en $(, $($arg)*)?)
        } else {
            format!($tr $(, $($arg)*)?)
        }
    };
}

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static INGILIZCE: AtomicBool = AtomicBool::new(false);
/// Panelden seçilen dilin yazıldığı dosya ve şu anki ayar değeri.
static SECIM: OnceLock<Mutex<(Option<PathBuf>, String)>> = OnceLock::new();

fn secim() -> &'static Mutex<(Option<PathBuf>, String)> {
    SECIM.get_or_init(|| Mutex::new((None, "otomatik".into())))
}

/// Başlangıçta: panelden seçilmiş dil (klasördeki dil.txt) varsa o, yoksa ayar.toml'daki değer.
pub fn baslat(ayar_dil: &str, klasor: Option<PathBuf>) {
    let dosya = klasor.map(|k| k.join("dil.txt"));
    let kayitli = dosya
        .as_ref()
        .and_then(|d| std::fs::read_to_string(d).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| gecerli(s));
    let deger = kayitli.unwrap_or_else(|| ayar_dil.trim().to_string());
    ayarla(&deger);
    *secim().lock().unwrap_or_else(|e| e.into_inner()) = (dosya, if gecerli(&deger) { deger } else { "otomatik".into() });
}

/// Panelden dil değiştir: dosyaya yazar ve hemen uygular.
pub fn degistir(deger: &str) -> Result<(), String> {
    if !gecerli(deger) {
        return Err(t!("dil otomatik, tr ya da en olmalı", "language must be otomatik, tr or en").into());
    }
    let mut s = secim().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = &s.0 {
        std::fs::write(d, deger).map_err(|e| tf!("dil kaydedilemedi: {e}", "could not save the language: {e}"))?;
    }
    s.1 = deger.to_string();
    ayarla(deger);
    Ok(())
}

/// Ayardaki seçim ("otomatik", "tr", "en").
pub fn ayar_degeri() -> String {
    secim().lock().unwrap_or_else(|e| e.into_inner()).1.clone()
}

/// Şu anki dil İngilizce mi.
pub fn en() -> bool {
    INGILIZCE.load(Ordering::Relaxed)
}

/// Dil kodu: "tr" ya da "en".
pub fn kod() -> &'static str {
    if en() {
        "en"
    } else {
        "tr"
    }
}

/// Ayardaki değere göre dili seç. Geçersiz değer "otomatik" sayılır.
pub fn ayarla(ayar: &str) {
    let en = match ayar.trim().to_lowercase().as_str() {
        "tr" | "türkçe" | "turkce" => false,
        "en" | "english" | "ingilizce" => true,
        _ => match telefon_dili() {
            Some(d) => !d.to_lowercase().starts_with("tr"),
            None => false,
        },
    };
    INGILIZCE.store(en, Ordering::Relaxed);
}

/// Ayar değerinin geçerli olup olmadığı.
pub fn gecerli(ayar: &str) -> bool {
    matches!(ayar, "otomatik" | "tr" | "en")
}

/// Telefonun dili (Android sistem özelliği). Android dışında None.
fn telefon_dili() -> Option<String> {
    for ozellik in ["persist.sys.locale", "ro.product.locale", "ro.product.locale.language"] {
        let cikti = std::process::Command::new("getprop").arg(ozellik).output().ok()?;
        let d = String::from_utf8_lossy(&cikti.stdout).trim().to_string();
        if !d.is_empty() {
            return Some(d);
        }
    }
    None
}

#[cfg(test)]
mod testler {
    #[test]
    fn varsayilan_turkce_ve_secim() {
        // Testler paralel koştuğu için genel dili değiştirmeyiz; yalnız varsayılanı ve makroları denetleriz.
        assert!(!super::en());
        assert_eq!(t!("dosya", "file"), "dosya");
        let n = 3;
        assert_eq!(tf!("{n} dosya", "{n} files"), "3 dosya");
        assert_eq!(tf!("{} dosya", "{} files", n), "3 dosya");
        assert!(super::gecerli("otomatik") && super::gecerli("en") && !super::gecerli("fr"));
    }
}
