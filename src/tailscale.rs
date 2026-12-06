//! Uzaktan erişim: Tailscale.
//!
//! Modülle gelen `tailscaled` programını başlatır, çökerse yeniden açar, durumunu
//! (`tailscale status --json`) düzenli okur. Giriş gerekiyorsa arka planda
//! `tailscale up` çalıştırıp giriş linkini panele verir.
//!
//! Varsayılan kip "userspace-networking": telefonun ağ ayarlarına (yönlendirme,
//! güvenlik duvarı) dokunmaz. Dışarıdan gelen bağlantılar telefondaki yerel
//! portlara (panel 8080, ADB 5555) iletilir.

use crate::ayar::TailscaleAyar;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::{Child, Command};

#[derive(Debug, Clone, Serialize, Default)]
pub struct UzakDurum {
    /// Tailscale ayarlarda açık mı.
    pub aktif: bool,
    /// kapali | baslatiliyor | giris_gerekli | bagli | durdu | hata
    pub durum: String,
    /// İnsanın okuyacağı kısa açıklama.
    pub aciklama: String,
    pub ipler: Vec<String>,
    pub ad: Option<String>,
    pub giris_linki: Option<String>,
    pub kip: String,
    pub surum: Option<String>,
    pub yeniden_baslatma: u32,
    pub son_hata: Option<String>,
}

pub type PaylasilanUzak = Arc<Mutex<UzakDurum>>;

fn guncelle(d: &PaylasilanUzak, f: impl FnOnce(&mut UzakDurum)) {
    f(&mut d.lock().unwrap_or_else(|e| e.into_inner()));
}

/// `tailscale status --json` çıktısından gerekenler.
#[derive(Debug, Default, PartialEq)]
pub struct Okunan {
    pub durum: String,
    pub giris_linki: Option<String>,
    pub ipler: Vec<String>,
    pub ad: Option<String>,
    pub surum: Option<String>,
}

pub fn durum_coz(json: &str) -> Option<Okunan> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let backend = v.get("BackendState")?.as_str()?.to_string();
    let metin = |x: Option<&serde_json::Value>| {
        x.and_then(|s| s.as_str())
            .map(|s| s.trim().trim_end_matches('.').to_string())
            .filter(|s| !s.is_empty())
    };
    let ipler = v
        .get("TailscaleIPs")
        .or_else(|| v.get("Self").and_then(|s| s.get("TailscaleIPs")))
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Some(Okunan {
        durum: backend,
        giris_linki: metin(v.get("AuthURL")),
        ipler,
        ad: metin(v.get("Self").and_then(|s| s.get("DNSName"))),
        surum: metin(v.get("Version")).map(|s| s.split('-').next().unwrap_or(&s).to_string()),
    })
}

fn turkce_durum(backend: &str, link_var: bool) -> (&'static str, &'static str) {
    match backend {
        "Running" => ("bagli", t!("Bağlı. Tailscale'e bağlı cihazlarından bu adreslerle erişebilirsin.", "Connected. You can reach it at these addresses from your devices on Tailscale.")),
        "NeedsLogin" if link_var => ("giris_gerekli", t!("Giriş gerekli: linki kendi tarayıcında aç ve Tailscale hesabınla onayla.", "Login required: open the link in your own browser and approve with your Tailscale account.")),
        "NeedsLogin" => ("baslatiliyor", t!("Giriş linki hazırlanıyor...", "Preparing the login link...")),
        "NeedsMachineAuth" => ("giris_gerekli", t!("Cihaz onayı bekleniyor: Tailscale yönetim sayfasında bu cihazı onayla.", "Waiting for device approval: approve this device on the Tailscale admin page.")),
        "Stopped" => ("durdu", t!("Tailscale durdurulmuş; yeniden bağlanılıyor...", "Tailscale was stopped; reconnecting...")),
        "Starting" | "NoState" | "" => ("baslatiliyor", t!("Başlatılıyor...", "Starting...")),
        _ => ("baslatiliyor", t!("Bekleniyor...", "Waiting...")),
    }
}

/// Program klasörü: ayarda yoksa bu programın bulunduğu klasör (modül klasörü).
fn program_klasoru(a: &TailscaleAyar) -> PathBuf {
    if let Some(k) = &a.program_klasoru {
        return k.clone();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Önceki çalıştırmadan kalmış tailscaled varsa kapat (program çökünce çocuk süreç yetim kalabilir).
fn eskiyi_kapat(pid_dosyasi: &Path) {
    let Ok(metin) = std::fs::read_to_string(pid_dosyasi) else { return };
    let Ok(pid) = metin.trim().parse::<i32>() else { return };
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    if String::from_utf8_lossy(&cmd).contains("tailscaled") {
        uyari!("Eski tailscaled (pid {pid}) kapatılıyor.");
        unsafe { libc::kill(pid, libc::SIGTERM) };
        for _ in 0..30 {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    let _ = std::fs::remove_file(pid_dosyasi);
}

struct Yollar {
    daemon: PathBuf,
    cli: PathBuf,
    klasor: PathBuf,
    soket: PathBuf,
    gunluk: PathBuf,
    pid: PathBuf,
}

fn yollar(a: &TailscaleAyar) -> Yollar {
    let pk = program_klasoru(a);
    Yollar {
        daemon: pk.join("tailscaled"),
        cli: pk.join("tailscale"),
        soket: a.durum_klasoru.join("tailscaled.sock"),
        gunluk: a.durum_klasoru.join("tailscaled.txt"),
        pid: a.durum_klasoru.join("tailscaled.pid"),
        klasor: a.durum_klasoru.clone(),
    }
}

/// Çalışan tailscaled'e komut gönderir (ör. Funnel ayarı). Dönen: (başarılı mı, stdout+stderr).
/// Zaman aşımında da o ana kadarki çıktı döner (Funnel izni yoksa komut izin linkini yazıp bekler).
pub async fn komut(a: &TailscaleAyar, argumanlar: &[&str], sure: Duration) -> (bool, String) {
    use tokio::io::AsyncReadExt;
    if !a.aktif {
        return (false, t!("Tailscale ayarlarda kapalı.", "Tailscale is turned off in the settings.").into());
    }
    let y = yollar(a);
    let mut k = Command::new(&y.cli);
    k.arg(format!("--socket={}", y.soket.display()))
        .args(argumanlar)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut c = match k.spawn() {
        Ok(c) => c,
        Err(e) => return (false, e.to_string()),
    };
    let tampon = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut okuyucular = Vec::new();
    if let Some(mut o) = c.stdout.take() {
        let t = tampon.clone();
        okuyucular.push(tokio::spawn(async move {
            let mut b = [0u8; 1024];
            while let Ok(n) = o.read(&mut b).await {
                if n == 0 { break; }
                t.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&b[..n]);
            }
        }));
    }
    if let Some(mut o) = c.stderr.take() {
        let t = tampon.clone();
        okuyucular.push(tokio::spawn(async move {
            let mut b = [0u8; 1024];
            while let Ok(n) = o.read(&mut b).await {
                if n == 0 { break; }
                t.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&b[..n]);
            }
        }));
    }
    let basarili = match tokio::time::timeout(sure, c.wait()).await {
        Ok(Ok(st)) => st.success(),
        _ => {
            let _ = c.kill().await;
            false
        }
    };
    for o in okuyucular {
        let _ = tokio::time::timeout(Duration::from_secs(1), o).await;
    }
    let cikti = String::from_utf8_lossy(&tampon.lock().unwrap_or_else(|e| e.into_inner())).trim().to_string();
    (basarili, cikti)
}

fn daemon_baslat(y: &Yollar, userspace: bool) -> std::io::Result<Child> {
    if std::fs::metadata(&y.gunluk).map(|m| m.len() > 1024 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&y.gunluk, y.gunluk.with_extension("eski.txt"));
    }
    let gunluk = std::fs::OpenOptions::new().create(true).append(true).open(&y.gunluk)?;
    let gunluk2 = gunluk.try_clone()?;
    let mut k = Command::new(&y.daemon);
    k.arg(format!("--statedir={}", y.klasor.display()))
        .arg(format!("--socket={}", y.soket.display()))
        .arg("--port=41641")
        // Açılışta (service.sh) HOME yok; tailscaled kayıt klasörü bulamayınca
        // "no safe place found to store log state" diye çöküyor. Klasörü açıkça ver.
        .env("TS_LOGS_DIR", &y.klasor);
    if userspace {
        k.arg("--tun=userspace-networking");
    }
    crate::denetci::ebeveynle_olsun(&mut k);
    k.stdin(Stdio::null())
        .stdout(gunluk)
        .stderr(gunluk2)
        .kill_on_drop(true);
    let c = k.spawn()?;
    if let Some(pid) = c.id() {
        let _ = std::fs::write(&y.pid, pid.to_string());
    }
    Ok(c)
}

async fn cli(y: &Yollar, argumanlar: &[&str], sure: Duration) -> Result<String, String> {
    let mut k = Command::new(&y.cli);
    k.arg(format!("--socket={}", y.soket.display()))
        .args(argumanlar)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(sure, k.output()).await {
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(Ok(o)) => Err(format!(
            "{} {}",
            String::from_utf8_lossy(&o.stdout).trim(),
            String::from_utf8_lossy(&o.stderr).trim()
        )
        .trim()
        .to_string()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(t!("zaman aşımı", "timed out").into()),
    }
}

fn up_baslat(y: &Yollar, makine_adi: &str) -> std::io::Result<Child> {
    Command::new(&y.cli)
        .arg(format!("--socket={}", y.soket.display()))
        .args(["up", "--accept-dns=false", "--accept-routes=false"])
        .arg(format!("--hostname={makine_adi}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
}

pub async fn dongu(a: TailscaleAyar, durum: PaylasilanUzak, mut kapat: tokio::sync::watch::Receiver<bool>) {
    if !a.aktif {
        guncelle(&durum, |d| {
            d.aktif = false;
            d.durum = "kapali".into();
            d.aciklama = t!("Uzaktan erişim ayarlarda kapalı.", "Remote access is turned off in the settings.").into();
        });
        bilgi!("Tailscale ayarlarda kapalı.");
        return;
    }
    let pk = program_klasoru(&a);
    let y = yollar(&a);
    if !y.daemon.is_file() || !y.cli.is_file() {
        let m = tf!("Tailscale programı bulunamadı ({})", "Tailscale program not found ({})", pk.display());
        hata!("{m}");
        guncelle(&durum, |d| {
            d.aktif = true;
            d.durum = "hata".into();
            d.aciklama = m.clone();
            d.son_hata = Some(m);
        });
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&y.klasor) {
        hata!("Tailscale klasörü oluşturulamadı: {e}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&y.klasor, std::fs::Permissions::from_mode(0o700));
    }
    eskiyi_kapat(&y.pid);

    // TUN istenmişse ve /dev/net/tun varsa TUN; yoksa userspace.
    let userspace = !(a.tun && Path::new("/dev/net/tun").exists());
    if a.tun && userspace {
        uyari!("Tailscale: TUN istendi ama /dev/net/tun yok; userspace kipine geçildi.");
    }
    let kip = if userspace { "userspace" } else { "tun" };
    guncelle(&durum, |d| {
        d.aktif = true;
        d.kip = kip.into();
        d.durum = "baslatiliyor".into();
        d.aciklama = t!("Başlatılıyor...", "Starting...").into();
    });

    let mut bekleme = Duration::from_secs(2);
    let mut daemon: Option<Child> = None;
    let mut up: Option<Child> = None;
    let mut son_durum = String::new();
    loop {
        if *kapat.borrow() {
            break;
        }
        // tailscaled çalışmıyorsa başlat.
        let olu = match daemon.as_mut() {
            None => true,
            Some(c) => match c.try_wait() {
                Ok(None) => false,
                Ok(Some(st)) => {
                    uyari!("tailscaled durdu ({st}); yeniden başlatılacak.");
                    guncelle(&durum, |d| {
                        d.yeniden_baslatma += 1;
                        d.son_hata = Some(tf!("tailscaled durdu ({st})", "tailscaled stopped ({st})"));
                    });
                    true
                }
                Err(_) => true,
            },
        };
        if olu {
            if daemon.is_some() {
                daemon = None;
                tokio::select! {
                    _ = tokio::time::sleep(bekleme) => {}
                    _ = kapat.changed() => break,
                }
                bekleme = (bekleme * 2).min(Duration::from_secs(60));
            }
            match daemon_baslat(&y, userspace) {
                Ok(c) => {
                    bilgi!("tailscaled başladı (pid {:?}, kip {kip}).", c.id());
                    daemon = Some(c);
                }
                Err(e) => {
                    hata!("tailscaled başlatılamadı: {e}");
                    guncelle(&durum, |d| {
                        d.durum = "hata".into();
                        d.aciklama = tf!("tailscaled başlatılamadı: {e}", "could not start tailscaled: {e}");
                        d.son_hata = Some(e.to_string());
                    });
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                        _ = kapat.changed() => break,
                    }
                    continue;
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                _ = kapat.changed() => break,
            }
        }

        // "up" bittiyse temizle.
        if let Some(c) = up.as_mut() {
            if !matches!(c.try_wait(), Ok(None)) {
                up = None;
            }
        }

        match cli(&y, &["status", "--json"], Duration::from_secs(10)).await {
            Ok(json) => {
                if let Some(o) = durum_coz(&json) {
                    let (tr, aciklama) = turkce_durum(&o.durum, o.giris_linki.is_some());
                    // Girişe ya da yeniden bağlanmaya ihtiyaç varsa "up" başlat.
                    if matches!(o.durum.as_str(), "NeedsLogin" | "Stopped") && up.is_none() {
                        match up_baslat(&y, &a.makine_adi) {
                            Ok(c) => up = Some(c),
                            Err(e) => hata!("tailscale up çalıştırılamadı: {e}"),
                        }
                    }
                    if o.durum == "Running" {
                        bekleme = Duration::from_secs(2);
                        if let Some(mut c) = up.take() {
                            let _ = c.kill().await;
                        }
                    }
                    if tr != son_durum {
                        match tr {
                            "bagli" => bilgi!("Tailscale bağlandı: {}", o.ipler.join(", ")),
                            "giris_gerekli" => bilgi!("Tailscale giriş bekliyor (panelde Uzaktan erişim kartında link var)."),
                            _ => bilgi!("Tailscale durumu: {}", o.durum),
                        }
                        son_durum = tr.to_string();
                    }
                    guncelle(&durum, |d| {
                        d.durum = tr.into();
                        d.aciklama = aciklama.into();
                        d.giris_linki = if tr == "giris_gerekli" { o.giris_linki.clone() } else { None };
                        d.ipler = if tr == "bagli" { o.ipler.clone() } else { Vec::new() };
                        d.ad = if tr == "bagli" { o.ad.clone() } else { None };
                        d.surum = o.surum.clone();
                    });
                }
            }
            Err(e) => {
                // Açılışın ilk saniyelerinde soket henüz hazır olmayabilir.
                guncelle(&durum, |d| d.son_hata = Some(tf!("durum okunamadı: {e}", "could not read the status: {e}")));
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            _ = kapat.changed() => break,
        }
    }

    // Kapanış
    if let Some(mut c) = up.take() {
        let _ = c.kill().await;
    }
    if let Some(mut c) = daemon.take() {
        if let Some(pid) = c.id() {
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
        if tokio::time::timeout(Duration::from_secs(3), c.wait()).await.is_err() {
            let _ = c.kill().await;
        }
        bilgi!("tailscaled kapatıldı.");
    }
    let _ = std::fs::remove_file(&y.pid);
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn giris_gerekli_cozulur() {
        let j = r#"{"Version":"1.104.7-tfb3b9b296-g0651cc45e","BackendState":"NeedsLogin",
            "AuthURL":"https://login.tailscale.com/a/abc","TailscaleIPs":null,
            "Self":{"DNSName":"","TailscaleIPs":null}}"#;
        let o = durum_coz(j).unwrap();
        assert_eq!(o.durum, "NeedsLogin");
        assert_eq!(o.giris_linki.as_deref(), Some("https://login.tailscale.com/a/abc"));
        assert!(o.ipler.is_empty());
        assert_eq!(o.surum.as_deref(), Some("1.104.7"));
        assert_eq!(turkce_durum(&o.durum, true).0, "giris_gerekli");
        assert_eq!(turkce_durum(&o.durum, false).0, "baslatiliyor");
    }

    #[test]
    fn bagli_cozulur() {
        let j = r#"{"BackendState":"Running","AuthURL":"",
            "TailscaleIPs":["100.101.102.103","fd7a:115c:a1e0::1"],
            "Self":{"DNSName":"redmi-sunucu.tail1234.ts.net."}}"#;
        let o = durum_coz(j).unwrap();
        assert_eq!(o.ipler, vec!["100.101.102.103", "fd7a:115c:a1e0::1"]);
        assert_eq!(o.ad.as_deref(), Some("redmi-sunucu.tail1234.ts.net"));
        assert_eq!(o.giris_linki, None);
        assert_eq!(turkce_durum(&o.durum, false).0, "bagli");
    }

    #[test]
    fn bozuk_json() {
        assert!(durum_coz("bozuk").is_none());
        assert!(durum_coz("{}").is_none());
    }
}
