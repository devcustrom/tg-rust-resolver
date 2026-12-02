//! Проверка достижимости IP: обычный TCP-connect на порт 443.
//!
//! Провайдер может отдавать в DNS адрес, до которого SYN не доходит —
//! мы это выясняем единственным способом: пробуем соединиться.

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::str::FromStr;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Probe {
    pub ip: String,
    pub reachable: bool,
    pub rtt_ms: Option<u128>,
    pub error: Option<String>,
}

impl Probe {
    pub fn status(&self) -> String {
        if self.reachable {
            match self.rtt_ms {
                Some(ms) => format!("ok ({ms} мс)"),
                None => "ok".to_string(),
            }
        } else {
            match &self.error {
                Some(e) => format!("недоступен ({e})"),
                None => "недоступен".to_string(),
            }
        }
    }
}

/// TCP-connect к конкретному IP.
pub fn probe_one(ip: &str, port: u16, timeout: Duration) -> Probe {
    let parsed = match IpAddr::from_str(ip.trim()) {
        Ok(v) => v,
        Err(e) => {
            return Probe {
                ip: ip.to_string(),
                reachable: false,
                rtt_ms: None,
                error: Some(format!("некорректный адрес: {e}")),
            }
        }
    };
    if parsed.is_ipv6() {
        return Probe {
            ip: ip.to_string(),
            reachable: false,
            rtt_ms: None,
            error: Some("IPv6 пропускается".to_string()),
        };
    }
    let addr = SocketAddr::new(parsed, port);
    let started = Instant::now();
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => {
            let _ = stream.set_nodelay(true);
            Probe {
                ip: ip.to_string(),
                reachable: true,
                rtt_ms: Some(started.elapsed().as_millis()),
                error: None,
            }
        }
        Err(e) => Probe {
            ip: ip.to_string(),
            reachable: false,
            rtt_ms: None,
            error: Some(e.to_string()),
        },
    }
}

/// Параллельная проба списка адресов. Порядок результатов совпадает с порядком `ips`.
pub fn probe_all(ips: &[String], port: u16, timeout: Duration) -> Vec<Probe> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = ips
            .iter()
            .map(|ip| scope.spawn(move || probe_one(ip, port, timeout)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Probe {
                ip: String::new(),
                reachable: false,
                rtt_ms: None,
                error: Some("поток пробки упал".to_string()),
            }))
            .collect()
    })
}

/// Что отдал системный резолвер для домена (для сравнения с ручными кандидатами).
pub fn resolve_ips(domain: &str) -> Vec<String> {
    match (domain, 443u16).to_socket_addrs() {
        Ok(addrs) => {
            let mut out: Vec<String> = Vec::new();
            for addr in addrs {
                let ip = addr.ip().to_string();
                if !out.contains(&ip) {
                    out.push(ip);
                }
            }
            out
        }
        Err(_) => Vec::new(),
    }
}

/// Полный набор кандидатов: сначала то, что отдал DNS, затем ручной список.
pub fn candidates_for(domain: &str, extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ip in resolve_ips(domain) {
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    for ip in extra {
        let ip = ip.trim();
        if !ip.is_empty() && !out.contains(&ip.to_string()) {
            out.push(ip.to_string());
        }
    }
    out
}

/// Первый живой адрес из списка проб.
pub fn first_reachable(probes: &[Probe]) -> Option<&Probe> {
    probes.iter().find(|p| p.reachable)
}
