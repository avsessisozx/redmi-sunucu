//! Bağlantı katmanı.
//!
//! Şu an: ev ağı (LAN). Panel hem IPv4 hem IPv6 üzerinden dinler.
//! Sonra buraya eklenecek dış erişim yolları (iskelet değişmeden):
//!   - IPv6 ile doğrudan erişim
//!   - Gerçek IPv4 + WireGuard
//!   - Aracı sunucu (VPS) üzerinden WireGuard tüneli

use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv6Addr, SocketAddr};

#[derive(Debug, Clone, Serialize)]
pub struct Adres {
    pub arayuz: String,
    pub ip: String,
    pub tur: &'static str,
}

/// Önce çift yığın (IPv6 + IPv4) dinlemeyi dener; olmazsa sadece IPv4.
pub fn dinleyici(port: u16) -> std::io::Result<(tokio::net::TcpListener, &'static str)> {
    match cift_yigin(port) {
        Ok(l) => Ok((l, "IPv4 + IPv6")),
        Err(_) => {
            let l = std::net::TcpListener::bind(("0.0.0.0", port))?;
            l.set_nonblocking(true)?;
            Ok((tokio::net::TcpListener::from_std(l)?, t!("sadece IPv4", "IPv4 only")))
        }
    }
}

fn cift_yigin(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let s = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    s.set_only_v6(false)?;
    s.set_reuse_address(true)?;
    s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
    s.listen(128)?;
    s.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(s.into())
}

/// Telefonun ağ adresleri (panelde gösterilir).
pub fn adresler() -> Vec<Adres> {
    let Ok(liste) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut sonuc: Vec<Adres> = liste
        .into_iter()
        .filter(|a| !a.is_loopback())
        .map(|a| {
            let ip = a.ip();
            let tur = match ip {
                std::net::IpAddr::V4(v4) if v4.is_private() => t!("IPv4 yerel", "IPv4 local"),
                std::net::IpAddr::V4(v4) if (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1])) => "IPv4 CGNAT",
                std::net::IpAddr::V4(_) => t!("IPv4 genel", "IPv4 public"),
                std::net::IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => t!("IPv6 yerel-bağ", "IPv6 link-local"),
                std::net::IpAddr::V6(v6) if (v6.segments()[0] & 0xfe00) == 0xfc00 => t!("IPv6 yerel", "IPv6 local"),
                std::net::IpAddr::V6(_) => t!("IPv6 genel", "IPv6 public"),
            };
            Adres { arayuz: a.name, ip: ip.to_string(), tur }
        })
        .collect();
    sonuc.sort_by(|a, b| a.arayuz.cmp(&b.arayuz).then(a.ip.cmp(&b.ip)));
    sonuc
}
