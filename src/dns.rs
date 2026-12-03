//! Yerel DNS aktarıcısı (127.0.0.1:53 ve [::1]:53, UDP).
//!
//! Android'de /etc/resolv.conf yok. Go ile yazılmış programlar (Syncthing) bu dosya
//! yokken DNS sorgularını localhost:53'e gönderir ve kimse dinlemediği için alan adı
//! çözemez. Bu aktarıcı o sorguları ayardaki DNS sunucularına iletip yanıtı geri verir.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;

/// Sunucu adreslerini "1.1.1.1" ya da "1.1.1.1:53" biçiminden çevirir.
pub fn sunucular(liste: &[String]) -> Vec<SocketAddr> {
    liste
        .iter()
        .filter_map(|s| {
            let s = s.trim();
            s.parse::<SocketAddr>().ok().or_else(|| s.parse::<std::net::IpAddr>().ok().map(|ip| SocketAddr::new(ip, 53)))
        })
        .collect()
}

/// Bir sorguyu sırayla sunuculara sorar; ilk geçerli yanıtı döner.
pub async fn sor(sorgu: &[u8], sunucular: &[SocketAddr], sure: Duration) -> Option<Vec<u8>> {
    if sorgu.len() < 12 {
        return None;
    }
    for s in sunucular {
        let yerel: SocketAddr = if s.is_ipv4() { "0.0.0.0:0".parse().ok()? } else { "[::]:0".parse().ok()? };
        let Ok(sok) = UdpSocket::bind(yerel).await else { continue };
        if sok.send_to(sorgu, s).await.is_err() {
            continue;
        }
        let mut tampon = vec![0u8; 4096];
        let son = tokio::time::Instant::now() + sure;
        loop {
            match tokio::time::timeout_at(son, sok.recv_from(&mut tampon)).await {
                Ok(Ok((n, kimden))) if kimden == *s && n >= 12 && tampon[..2] == sorgu[..2] => {
                    tampon.truncate(n);
                    return Some(tampon);
                }
                Ok(Ok(_)) => continue, // başka yerden ya da başka sorgunun yanıtı
                _ => break,
            }
        }
    }
    None
}

static HAZIR: tokio::sync::Mutex<bool> = tokio::sync::Mutex::const_new(false);

/// Aktarıcıyı bir kez başlatır (köprü ve bulut paylaşır); başlamışsa hemen true döner.
pub async fn hazirla(liste: Vec<String>, adresler: &[&str]) -> bool {
    let mut h = HAZIR.lock().await;
    if !*h {
        *h = baslat(liste, adresler).await;
    }
    *h
}

/// Aktarıcıyı başlatır; adreslerden en az biri dinlenebilirse true döner.
pub async fn baslat(liste: Vec<String>, adresler: &[&str]) -> bool {
    let hedefler = Arc::new(sunucular(&liste));
    if hedefler.is_empty() {
        uyari!("DNS aktarıcısı: geçerli DNS sunucusu yok, başlatılmadı.");
        return false;
    }
    let mut biri = false;
    for a in adresler {
        let sok = match UdpSocket::bind(a).await {
            Ok(s) => Arc::new(s),
            Err(e) => {
                uyari!("DNS aktarıcısı {a} dinlenemedi: {e}");
                continue;
            }
        };
        biri = true;
        let hedefler = hedefler.clone();
        tokio::spawn(async move {
            let mut tampon = vec![0u8; 4096];
            loop {
                let Ok((n, istemci)) = sok.recv_from(&mut tampon).await else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let sorgu = tampon[..n].to_vec();
                let (sok, hedefler) = (sok.clone(), hedefler.clone());
                tokio::spawn(async move {
                    if let Some(yanit) = sor(&sorgu, &hedefler, Duration::from_secs(3)).await {
                        let _ = sok.send_to(&yanit, istemci).await;
                    }
                });
            }
        });
    }
    if biri {
        bilgi!("DNS aktarıcısı hazır ({}) → {}", adresler.join(", "), liste.join(", "));
    }
    biri
}

#[cfg(test)]
mod testler {
    use super::*;

    #[test]
    fn sunucu_cozumu() {
        let s = sunucular(&["1.1.1.1".into(), "8.8.8.8:5353".into(), "kotu".into(), "2606:4700::1111".into()]);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].port(), 53);
        assert_eq!(s[1].port(), 5353);
        assert!(s[2].is_ipv6());
    }

    #[tokio::test]
    async fn aktarma() {
        // Sahte üst sunucu: sorguyu alır, ilk iki baytı (kimlik) koruyup sabit yanıt verir.
        let ust = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ust_adres = ust.local_addr().unwrap();
        tokio::spawn(async move {
            let mut t = [0u8; 512];
            let (n, k) = ust.recv_from(&mut t).await.unwrap();
            let mut y = t[..n].to_vec();
            y[2] |= 0x80; // yanıt biti
            y.extend_from_slice(b"YANIT");
            ust.send_to(&y, k).await.unwrap();
        });
        let mut sorgu = vec![0xab, 0xcd, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        sorgu.extend_from_slice(b"\x07example\x03com\x00\x00\x01\x00\x01");
        let y = sor(&sorgu, &[ust_adres], Duration::from_secs(2)).await.unwrap();
        assert_eq!(&y[..2], &[0xab, 0xcd]);
        assert!(y.ends_with(b"YANIT"));
        // Kısa (bozuk) sorgu yanıtlanmaz
        assert!(sor(&[1, 2, 3], &[ust_adres], Duration::from_millis(100)).await.is_none());
    }
}
