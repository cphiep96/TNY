//! Chặn các tổ chức (tenant) khiến máy chủ gọi vào mạng nội bộ.
//!
//! Địa chỉ dịch vụ AI và issuer SSO do quản trị viên của từng tổ chức nhập, nên có thể trỏ tới máy này,
//! mạng LAN hoặc dịch vụ metadata của nhà cung cấp đám mây (169.254.169.254). Địa chỉ được kiểm tra trên chính
//! các IP sắp kết nối tới, nên tên miền đổi IP giữa chừng (DNS rebinding) cũng không qua được.

use anthropic::transport::{AttemptOptions, Body, HttpClient, ReqwestClient, TransportError, http};
use reqwest::{
    ClientBuilder, Url,
    dns::{Addrs, Name, Resolve, Resolving},
};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

pub const BLOCKED: &str = "Địa chỉ này thuộc mạng nội bộ nên không được phép. Hãy dùng địa chỉ công khai trên Internet.";

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        // "Mạng này", multicast và dải dành riêng (gồm cả broadcast).
        || a == 0
        || a >= 224
        // CGNAT: nhiều nhà cung cấp đám mây và VPN (Tailscale) dùng cho mạng nội bộ.
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (18..20).contains(&b)))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let last = Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32);
    if ip.to_ipv4_mapped().is_some() || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        // ::ffff:a.b.c.d và NAT64 thực chất là kết nối IPv4.
        return public_v4(last);
    }
    // Chỉ 2000::/3 là địa chỉ toàn cầu; trong đó bỏ dải của IETF (gồm Teredo), tài liệu và 6to4.
    s[0] & 0xe000 == 0x2000 && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8)) && s[0] != 0x2002 && !(s[0] == 0x3fff && s[1] < 0x1000)
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

/// Thư viện HTTP không hỏi DNS khi địa chỉ là IP viết thẳng, nên trường hợp đó phải kiểm tra ở đây.
pub fn check(url: &str) -> io::Result<()> {
    let url = Url::parse(url).map_err(io::Error::other)?;
    let host = url.host_str().unwrap_or_default();
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(ip) if !is_public(ip) => Err(io::Error::other(BLOCKED)),
        _ => Ok(()),
    }
}

struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| is_public(a.ip())).collect();
            if found.is_empty() {
                return Err(BLOCKED.into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// `guarded`: chỉ cho kết nối tới địa chỉ công khai. Nơi gọi vẫn phải gọi [`check`] cho từng yêu cầu.
pub fn client(b: ClientBuilder, guarded: bool) -> ClientBuilder {
    if guarded {
        // Qua proxy thì proxy mới là nơi phân giải tên miền, việc kiểm tra IP mất tác dụng.
        b.dns_resolver(PublicOnly).no_proxy()
    } else {
        b
    }
}

/// Lớp truyền tải cho SDK Anthropic. SDK tự theo chuyển hướng và gửi từng chặng qua đây, nên chặng nào cũng được kiểm tra.
pub struct Guarded(ReqwestClient);

impl Guarded {
    pub fn new() -> Result<Self, anthropic::error::ConfigError> {
        ReqwestClient::configure(|b| client(b, true)).map(Self)
    }
}

impl HttpClient for Guarded {
    async fn send(&self, req: http::Request<Body>, options: AttemptOptions) -> Result<http::Response<Body>, TransportError> {
        check(&req.uri().to_string()).map_err(TransportError::other)?;
        self.0.send(req, options).await
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn only_public_addresses_pass() {
        for ip in [
            "127.0.0.1", "127.9.9.9", "0.0.0.0", "0.1.2.3", "10.0.0.1", "172.16.0.1", "172.31.255.255", "192.168.1.1", "169.254.169.254", "100.64.0.1",
            "100.127.255.255", "192.0.0.1", "192.0.2.1", "198.18.0.1", "198.51.100.1", "203.0.113.1", "224.0.0.1", "239.1.1.1", "240.0.0.1", "255.255.255.255",
            "::", "::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1", "::ffff:169.254.169.254", "::127.0.0.1", "64:ff9b::7f00:1", "64:ff9b::a00:1", "64:ff9b:1::1",
            "fc00::1", "fd00:ec2::254", "fe80::1", "fec0::1", "ff02::1", "2001::1", "2001:db8::1", "2002:7f00:1::", "3fff::1", "100::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip} phải bị chặn");
        }
        for ip in ["1.1.1.1", "8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1", "198.20.0.1", "2606:4700::1111", "2001:4860:4860::8888", "::ffff:8.8.8.8", "64:ff9b::808:808"] {
            assert!(is_public(ip.parse().unwrap()), "{ip} phải được phép");
        }
    }

    #[test]
    fn literal_addresses_are_caught_in_every_spelling() {
        for url in ["http://127.0.0.1/", "http://2130706433/", "http://0x7f.1/", "http://127.1:8080/v1", "http://[::1]/", "http://[::ffff:10.0.0.1]/", "http://017700000001/", "http://169.254.169.254/latest"] {
            assert!(check(url).is_err(), "{url}");
        }
        assert!(check("https://api.anthropic.com/v1").is_ok());
        assert!(check("https://1.1.1.1/").is_ok());
    }

    /// Máy chủ công khai trả lời bằng chuyển hướng vào mạng nội bộ: chặng thứ hai phải bị chặn.
    #[tokio::test]
    async fn redirect_into_the_private_network_is_blocked() {
        use axum::{Router, http::header, routing::any};
        use std::sync::{Arc, Mutex};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hosts = Arc::new(Mutex::new(Vec::new()));
        let seen = hosts.clone();
        let app = Router::new().fallback(any(move |h: axum::http::HeaderMap| async move {
            seen.lock().unwrap().push(h[header::HOST].to_str().unwrap().to_owned());
            (axum::http::StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, format!("http://{addr}/noi-bo"))])
        }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // Ghi đè DNS của một tên giả để đóng vai máy chủ công khai.
        let http = Guarded(ReqwestClient::configure(|b| client(b, true).resolve("cong-khai.test", addr)).unwrap());
        let ai = anthropic::Client::builder().api_key("k").base_url(format!("http://cong-khai.test:{}", addr.port())).max_retries(0).http_client(http).build().unwrap();
        let p = anthropic::types::beta::messages::MessageCreateParams::new("m", vec![anthropic::types::beta::messages::BetaMessageParam::user("x")], 10);
        assert!(ai.beta().messages().create(p).await.is_err());
        assert_eq!(*hosts.lock().unwrap(), [format!("cong-khai.test:{}", addr.port())]);
    }
}
