//! Paylaşım linkleri: bir dosyayı panel şifresi olmadan, süreli bir linkle indirtmek.
//!
//! Link `/p/<anahtar>` biçimindedir; anahtar 128 bit rastgeledir. Süresi dolan ya da
//! silinen link 404 verir. Kayıtlar `veri/paylasim.json`'da durur.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const EN_COK: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Paylasim {
    pub anahtar: String,
    /// Kök klasöre göre dosya yolu.
    pub yol: String,
    pub olusturma: u64,
    pub bitis: u64,
    #[serde(default)]
    pub indirme: u32,
}

fn simdi() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
pub struct Paylasimlar {
    dosya: PathBuf,
    liste: Arc<Mutex<Vec<Paylasim>>>,
}

impl Paylasimlar {
    pub fn yeni(veri_klasoru: &Path) -> Self {
        let dosya = veri_klasoru.join("paylasim.json");
        let liste = std::fs::read_to_string(&dosya).ok().and_then(|m| serde_json::from_str(&m).ok()).unwrap_or_default();
        Paylasimlar { dosya, liste: Arc::new(Mutex::new(liste)) }
    }

    fn kaydet(&self, l: &[Paylasim]) {
        let gecici = self.dosya.with_extension("json.yeni");
        if let Ok(m) = serde_json::to_string(l) {
            if std::fs::write(&gecici, m).is_ok() {
                let _ = std::fs::rename(&gecici, &self.dosya);
            }
        }
    }

    /// Süresi dolanları atar; değişiklik olduysa kaydeder.
    fn temizle(&self, l: &mut Vec<Paylasim>) {
        let n = l.len();
        let s = simdi();
        l.retain(|p| p.bitis > s);
        if l.len() != n {
            self.kaydet(l);
        }
    }

    pub fn ekle(&self, yol: &str, saat: u64) -> Result<Paylasim, String> {
        if !(1..=24 * 30).contains(&saat) {
            return Err(t!("Süre 1 saat ile 30 gün arasında olmalı.", "The duration must be between 1 hour and 30 days.").into());
        }
        let mut l = kilit(&self.liste);
        self.temizle(&mut l);
        if l.len() >= EN_COK {
            return Err(tf!("En çok {EN_COK} paylaşım olabilir; eskileri sil.", "At most {EN_COK} shares are allowed; delete old ones."));
        }
        let anahtar = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 16]>());
        let s = simdi();
        let p = Paylasim { anahtar, yol: yol.trim_matches('/').to_string(), olusturma: s, bitis: s + saat * 3600, indirme: 0 };
        l.push(p.clone());
        self.kaydet(&l);
        bilgi!("Paylaşım linki oluşturuldu: {} ({saat} saat)", p.yol);
        Ok(p)
    }

    pub fn sil(&self, anahtar: &str) -> bool {
        let mut l = kilit(&self.liste);
        let n = l.len();
        l.retain(|p| p.anahtar != anahtar);
        let silindi = l.len() != n;
        if silindi {
            self.kaydet(&l);
        }
        silindi
    }

    pub fn liste(&self) -> Vec<Paylasim> {
        let mut l = kilit(&self.liste);
        self.temizle(&mut l);
        let mut v = l.clone();
        v.sort_by_key(|p| std::cmp::Reverse(p.olusturma));
        v
    }

    /// Geçerli paylaşımı bulur. `say`: indirme sayısını artır.
    pub fn bul(&self, anahtar: &str, say: bool) -> Option<Paylasim> {
        let mut l = kilit(&self.liste);
        let s = simdi();
        let p = l.iter_mut().find(|p| crate::web::sabit_zamanli_esit(p.anahtar.as_bytes(), anahtar.as_bytes()) && p.bitis > s)?;
        if say {
            p.indirme = p.indirme.saturating_add(1);
        }
        let p = p.clone();
        if say {
            self.kaydet(&l);
        }
        Some(p)
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn paylasim_dongusu() {
        let d = tempfile::tempdir().unwrap();
        let p = Paylasimlar::yeni(d.path());
        assert!(p.ekle("a.txt", 0).is_err());
        assert!(p.ekle("a.txt", 24 * 31).is_err());
        let a = p.ekle("/Belgeler/a.txt", 2).unwrap();
        assert_eq!(a.anahtar.len(), 22);
        assert_eq!(a.yol, "Belgeler/a.txt");
        assert!(p.bul(&a.anahtar, true).is_some());
        assert!(p.bul("yanlis", true).is_none());
        // Yeniden yüklenince kayıt ve sayaç duruyor.
        let p2 = Paylasimlar::yeni(d.path());
        assert_eq!(p2.liste()[0].indirme, 1);
        assert!(p2.sil(&a.anahtar));
        assert!(p2.bul(&a.anahtar, false).is_none());
        // Süresi dolan atılır.
        let b = p2.ekle("b.txt", 1).unwrap();
        kilit(&p2.liste)[0].bitis = simdi() - 1;
        assert!(p2.bul(&b.anahtar, false).is_none());
        assert!(p2.liste().is_empty());
    }
}
