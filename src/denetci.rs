//! Servis denetçisi: ayardaki [[servis]] programlarını başlatır, çökerse
//! artan bekleme süresiyle (2 sn → en fazla 60 sn) yeniden başlatır.

use crate::ayar::ServisAyar;
use crate::{bilgi, hata, uyari};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
pub struct ServisDurumu {
    pub ad: String,
    pub komut: String,
    pub calisiyor: bool,
    pub pid: Option<u32>,
    pub yeniden_baslatma: u32,
    pub son_hata: Option<String>,
    pub aktif: bool,
}

/// Program beklenmedik şekilde ölürse (kill -9, çökme) çocuk süreç de ölsün;
/// yoksa yeniden başlayınca aynı servisin ikinci kopyası açılır.
pub fn ebeveynle_olsun(komut: &mut tokio::process::Command) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        komut.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
            Ok(())
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = komut;
}

pub type PaylasilanServisler = Arc<Mutex<Vec<ServisDurumu>>>;

pub fn baslangic_listesi(servisler: &[ServisAyar]) -> PaylasilanServisler {
    Arc::new(Mutex::new(
        servisler
            .iter()
            .map(|s| ServisDurumu {
                ad: s.ad.clone(),
                komut: s.komut.clone(),
                calisiyor: false,
                pid: None,
                yeniden_baslatma: 0,
                son_hata: None,
                aktif: s.aktif,
            })
            .collect(),
    ))
}

fn guncelle(liste: &PaylasilanServisler, i: usize, f: impl FnOnce(&mut ServisDurumu)) {
    if let Some(d) = liste.lock().unwrap_or_else(|e| e.into_inner()).get_mut(i) {
        f(d);
    }
}

pub async fn calistir(
    i: usize,
    s: ServisAyar,
    liste: PaylasilanServisler,
    mut kapat: tokio::sync::watch::Receiver<bool>,
) {
    if !s.aktif {
        bilgi!("Servis '{}' ayarlarda kapalı, başlatılmadı.", s.ad);
        return;
    }
    let mut bekleme = Duration::from_secs(2);
    loop {
        if *kapat.borrow() {
            return;
        }
        let mut komut = tokio::process::Command::new(&s.komut);
        komut.args(&s.argumanlar).kill_on_drop(true);
        ebeveynle_olsun(&mut komut);
        if let Some(k) = &s.calisma_klasoru {
            komut.current_dir(k);
        }
        let baslama = std::time::Instant::now();
        match komut.spawn() {
            Ok(mut cocuk) => {
                let pid = cocuk.id();
                bilgi!("Servis '{}' başladı (pid {:?}).", s.ad, pid);
                guncelle(&liste, i, |d| {
                    d.calisiyor = true;
                    d.pid = pid;
                });
                tokio::select! {
                    sonuc = cocuk.wait() => {
                        let metin = match sonuc {
                            Ok(st) => tf!("çıktı: {st}", "output: {st}"),
                            Err(e) => tf!("beklenemedi: {e}", "could not wait: {e}"),
                        };
                        uyari!("Servis '{}' durdu ({metin}).", s.ad);
                        guncelle(&liste, i, |d| {
                            d.calisiyor = false;
                            d.pid = None;
                            d.son_hata = Some(metin);
                        });
                    }
                    _ = kapat.changed() => {
                        let _ = cocuk.kill().await;
                        bilgi!("Servis '{}' kapatıldı.", s.ad);
                        guncelle(&liste, i, |d| { d.calisiyor = false; d.pid = None; });
                        return;
                    }
                }
            }
            Err(e) => {
                hata!("Servis '{}' başlatılamadı: {e}", s.ad);
                guncelle(&liste, i, |d| d.son_hata = Some(tf!("başlatılamadı: {e}", "could not start: {e}")));
            }
        }
        // Bir dakikadan uzun çalıştıysa beklemeyi sıfırla.
        if baslama.elapsed() > Duration::from_secs(60) {
            bekleme = Duration::from_secs(2);
        }
        guncelle(&liste, i, |d| d.yeniden_baslatma += 1);
        tokio::select! {
            _ = tokio::time::sleep(bekleme) => {}
            _ = kapat.changed() => return,
        }
        bekleme = (bekleme * 2).min(Duration::from_secs(60));
    }
}

#[cfg(all(test, unix))]
mod testler {
    use super::*;

    #[tokio::test]
    async fn coken_servisi_yeniden_baslatir() {
        let s = ServisAyar {
            ad: "kisa".into(),
            komut: "/bin/sh".into(),
            argumanlar: vec!["-c".into(), "exit 1".into()],
            calisma_klasoru: None,
            aktif: true,
        };
        let liste = baslangic_listesi(std::slice::from_ref(&s));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let is = tokio::spawn(calistir(0, s, liste.clone(), rx));
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(liste.lock().unwrap()[0].yeniden_baslatma >= 1);
        tx.send(true).unwrap();
        is.await.unwrap();
    }

    #[tokio::test]
    async fn kapanista_servisi_oldurur() {
        let s = ServisAyar {
            ad: "uzun".into(),
            komut: "/bin/sleep".into(),
            argumanlar: vec!["100".into()],
            calisma_klasoru: None,
            aktif: true,
        };
        let liste = baslangic_listesi(std::slice::from_ref(&s));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let is = tokio::spawn(calistir(0, s, liste.clone(), rx));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(liste.lock().unwrap()[0].calisiyor);
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), is).await.unwrap().unwrap();
        assert!(!liste.lock().unwrap()[0].calisiyor);
    }
}
