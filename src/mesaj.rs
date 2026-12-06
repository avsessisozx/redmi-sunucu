//! SMS ve bildirim görüntüleme.
//! Ekranı kırık telefonda gelen SMS'leri ve bildirimleri panelden görmek için.
//! Hazır araçlar kullanılır: SMS için Android'in `content query` komutu (SMS sağlayıcısı),
//! bildirimler için `dumpsys notification --noredact`. İkisi de root ile çalışır, uygulama kurmak gerekmez.
//! dumpsys yalnız o an duran bildirimleri gösterdiği için bildirimler 20 sn'de bir okunup son 300'ü bellekte tutulur.

use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Sms {
    pub id: u64,
    pub adres: String,
    /// Unix zamanı (ms).
    pub tarih: i64,
    /// 1 gelen, 2 giden (Android SMS türü).
    pub tur: u8,
    pub okundu: bool,
    pub metin: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Bildirim {
    /// Android bildirim anahtarı (aynı bildirim güncellenince aynı kalır).
    pub anahtar: String,
    pub paket: String,
    pub baslik: String,
    pub metin: String,
    /// Bildirimin zamanı (ms).
    pub zaman: i64,
    /// Şu an telefonda duruyor mu.
    pub duruyor: bool,
}

const SMS_ALANLARI: [&str; 6] = ["_id", "address", "date", "type", "read", "body"];

/// `content query` çıktısını çözer. Metin en sonda olduğu için virgül ve satır sonu içerebilir.
pub fn sms_coz(cikti: &str) -> Vec<Sms> {
    let mut satirlar: Vec<String> = Vec::new();
    for s in cikti.lines() {
        if s.starts_with("Row: ") && s.contains(" _id=") {
            satirlar.push(s.to_string());
        } else if let Some(son) = satirlar.last_mut() {
            son.push('\n');
            son.push_str(s);
        }
    }
    satirlar
        .iter()
        .filter_map(|satir| {
            let govde = &satir[satir.find(" _id=")? + 1..];
            let mut degerler = Vec::new();
            let mut kalan = govde;
            for (i, alan) in SMS_ALANLARI.iter().enumerate() {
                kalan = kalan.strip_prefix(&format!("{alan}="))?;
                if i + 1 == SMS_ALANLARI.len() {
                    degerler.push(kalan);
                } else {
                    let ayrac = format!(", {}=", SMS_ALANLARI[i + 1]);
                    let k = kalan.find(&ayrac)?;
                    degerler.push(&kalan[..k]);
                    kalan = &kalan[k + 2..];
                }
            }
            let metin = degerler[5];
            Some(Sms {
                id: degerler[0].parse().ok()?,
                adres: degerler[1].to_string(),
                tarih: degerler[2].parse().unwrap_or(0),
                tur: degerler[3].parse().unwrap_or(0),
                okundu: degerler[4] == "1",
                metin: if metin == "NULL" { String::new() } else { metin.to_string() },
            })
        })
        .collect()
}

/// `dumpsys notification --noredact` çıktısından duran bildirimleri çıkarır.
pub fn bildirim_coz(cikti: &str) -> Vec<Bildirim> {
    // Yalnız "Notification List:" bölümü; sonraki bölümlerde (Snoozed, ...) iki boşlukla yeni başlık gelir.
    let mut liste = Vec::new();
    let mut icinde = false;
    let mut b: Option<Bildirim> = None;
    let mut metin_uzun = String::new();
    let bitir = |b: &mut Option<Bildirim>, uzun: &mut String, liste: &mut Vec<Bildirim>| {
        if let Some(mut x) = b.take() {
            if !uzun.is_empty() {
                x.metin = std::mem::take(uzun);
            }
            if !x.baslik.is_empty() || !x.metin.is_empty() {
                liste.push(x);
            }
        }
        uzun.clear();
    };
    for s in cikti.lines() {
        if s.starts_with("  ") && !s.starts_with("   ") && s.trim_end().ends_with(':') {
            if icinde {
                bitir(&mut b, &mut metin_uzun, &mut liste);
            }
            icinde = s.trim() == "Notification List:";
            continue;
        }
        if !icinde {
            continue;
        }
        let t = s.trim();
        if let Some(r) = t.strip_prefix("NotificationRecord(") {
            bitir(&mut b, &mut metin_uzun, &mut liste);
            let al = |anah: &str| r.split(' ').find_map(|p| p.strip_prefix(anah)).unwrap_or("").trim_end_matches(':').to_string();
            b = Some(Bildirim { anahtar: al("key="), paket: al("pkg="), baslik: String::new(), metin: String::new(), zaman: 0, duruyor: true });
            continue;
        }
        let Some(x) = b.as_mut() else { continue };
        if let Some(v) = t.strip_prefix("when=") {
            if x.zaman == 0 {
                x.zaman = v.parse().unwrap_or(0);
            }
        } else if let Some(v) = t.strip_prefix("android.title=") {
            if x.baslik.is_empty() {
                x.baslik = deger(v);
            }
        } else if let Some(v) = t.strip_prefix("android.text=") {
            if x.metin.is_empty() {
                x.metin = deger(v);
            }
        } else if let Some(v) = t.strip_prefix("android.bigText=") {
            if metin_uzun.is_empty() {
                metin_uzun = deger(v);
            }
        }
    }
    bitir(&mut b, &mut metin_uzun, &mut liste);
    liste
}

/// "String (metin)" / "SpannableString (metin)" / "null" biçimindeki değeri açar.
fn deger(v: &str) -> String {
    if v == "null" {
        return String::new();
    }
    match (v.find(" ("), v.ends_with(')')) {
        (Some(i), true) => v[i + 2..v.len() - 1].to_string(),
        _ => v.to_string(),
    }
}

/// Sistemin kendi sürekli bildirimleri: panelde gürültü olmasın diye gizlenir.
fn gurultu(b: &Bildirim) -> bool {
    matches!(b.paket.as_str(), "android" | "com.android.systemui")
}

const EN_COK: usize = 300;

#[derive(Clone, Default)]
pub struct Mesajlar {
    gecmis: Arc<Mutex<VecDeque<Bildirim>>>,
    son_hata: Arc<Mutex<Option<String>>>,
}

fn kilit<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

async fn komut(prog: &str, arg: &[&str]) -> Result<String, String> {
    let c = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new(prog).args(arg).stdin(std::process::Stdio::null()).output(),
    )
    .await
    .map_err(|_| tf!("{prog} zaman aşımı", "{prog} timed out"))?
    .map_err(|e| tf!("{prog} çalışmadı: {e}", "{prog} did not run: {e}"))?;
    if !c.status.success() {
        return Err(tf!("{prog} hata: {}", "{prog} error: {}", String::from_utf8_lossy(&c.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&c.stdout).into_owned())
}

impl Mesajlar {
    /// Son SMS'ler (yeniden eskiye).
    pub async fn sms(&self, sinir: usize) -> Result<Vec<Sms>, String> {
        let alanlar = SMS_ALANLARI.join(":");
        let c = komut("content", &["query", "--uri", "content://sms", "--projection", &alanlar, "--sort", "date DESC"]).await?;
        let mut l = sms_coz(&c);
        l.truncate(sinir);
        Ok(l)
    }

    /// Yeni okumayı geçmişe ekler. Aynı anahtarlı bildirim güncellenmişse yerinde değiştirilir.
    pub fn birlestir(&self, simdi: Vec<Bildirim>) {
        let mut g = kilit(&self.gecmis);
        let anahtarlar: HashSet<&str> = simdi.iter().map(|b| b.anahtar.as_str()).collect();
        for x in g.iter_mut() {
            x.duruyor = anahtarlar.contains(x.anahtar.as_str());
        }
        for b in simdi.into_iter().filter(|b| !gurultu(b)) {
            if let Some(eski) = g.iter_mut().find(|x| x.anahtar == b.anahtar && x.zaman == b.zaman) {
                *eski = b;
            } else if let Some(i) = g.iter().position(|x| x.anahtar == b.anahtar && x.baslik == b.baslik && x.metin == b.metin) {
                g[i].duruyor = true;
            } else {
                g.push_front(b);
            }
        }
        g.make_contiguous().sort_by_key(|a| std::cmp::Reverse(a.zaman));
        g.truncate(EN_COK);
    }

    pub fn bildirimler(&self) -> (Vec<Bildirim>, Option<String>) {
        (kilit(&self.gecmis).iter().cloned().collect(), kilit(&self.son_hata).clone())
    }

    pub async fn bildirim_oku(&self) {
        match komut("dumpsys", &["notification", "--noredact"]).await {
            Ok(c) => {
                self.birlestir(bildirim_coz(&c));
                *kilit(&self.son_hata) = None;
            }
            Err(e) => *kilit(&self.son_hata) = Some(e),
        }
    }

    pub async fn dongu(self, mut kapat: tokio::sync::watch::Receiver<bool>) {
        let mut aralik = tokio::time::interval(Duration::from_secs(20));
        loop {
            tokio::select! {
                _ = aralik.tick() => {}
                _ = kapat.changed() => break,
            }
            self.bildirim_oku().await;
        }
    }
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn sms_virgul_ve_satir_sonu() {
        let c = "Row: 0 _id=12, address=HALKBANK, date=1750852715086, type=1, read=1, body=Değerli müşterimiz, kod: 1234, address=sahte\nikinci satır\nRow: 1 _id=11, address=+905551112233, date=1750772714014, type=2, read=0, body=NULL\n";
        let l = sms_coz(c);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].id, 12);
        assert_eq!(l[0].adres, "HALKBANK");
        assert_eq!(l[0].metin, "Değerli müşterimiz, kod: 1234, address=sahte\nikinci satır");
        assert!(l[0].okundu);
        assert_eq!(l[1].tur, 2);
        assert_eq!(l[1].metin, "");
        assert!(sms_coz("No result found.\n").is_empty());
    }

    const DOKUM: &str = "Current Notification Manager state:\n  Notification List:\n    NotificationRecord(0x0647f0b0: pkg=org.adaway user=UserHandle{0} id=20 tag=null importance=2 key=0|org.adaway|20|null|10706: Notification(channel=Vpn))\n      uid=10706 userId=0\n      mAdjustments=[]\n        Notification(channel=Vpn)\n            when=1796369298503\n            extras={\n                android.title=String (Reklam engelleyici)\n                android.text=null\n            }\n    NotificationRecord(0x09a37217: pkg=com.google.android.googlequicksearchbox user=UserHandle{0} id=0 tag=x key=0|com.google|0|x|10105: Notification(channel=71))\n            when=1796401941000\n                android.title=SpannableString (İstanbul 1°)\n                android.text=SpannableString (Bulutlu)\n                android.bigText=SpannableString (Bulutlu · 5°)\n    NotificationRecord(0x1: pkg=android user=UserHandle{0} id=1 tag=x key=0|android|1|x|1000: Notification(channel=x))\n                android.title=String (USB hata ayıklama)\n  Snoozed notifications:\n    NotificationRecord(0x2: pkg=com.x key=0|com.x|1|x|1: Notification())\n                android.title=String (ertelendi)\n";

    #[test]
    fn bildirim_dokumu() {
        let l = bildirim_coz(DOKUM);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].paket, "org.adaway");
        assert_eq!(l[0].baslik, "Reklam engelleyici");
        assert_eq!(l[0].metin, "");
        assert_eq!(l[0].zaman, 1796369298503);
        assert_eq!(l[1].anahtar, "0|com.google|0|x|10105");
        assert_eq!(l[1].metin, "Bulutlu · 5°");
    }

    #[test]
    fn gecmis_tutulur_ve_gurultu_gizlenir() {
        let m = Mesajlar::default();
        m.birlestir(bildirim_coz(DOKUM));
        let (l, _) = m.bildirimler();
        assert_eq!(l.len(), 2, "android paketi gizlenmeli");
        assert_eq!(l[0].paket, "com.google.android.googlequicksearchbox");
        // Bildirimler kaybolunca geçmişte kalır, "duruyor" false olur.
        m.birlestir(Vec::new());
        let (l, _) = m.bildirimler();
        assert_eq!(l.len(), 2);
        assert!(l.iter().all(|b| !b.duruyor));
        // Aynısı tekrar gelince çoğalmaz.
        m.birlestir(bildirim_coz(DOKUM));
        assert_eq!(m.bildirimler().0.len(), 2);
    }
}
