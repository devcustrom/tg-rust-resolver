//! Конфигурация резолвера.
//!
//! Формат файла — простые строки `ключ = значение`, `#` начинает комментарий.
//! Значения по умолчанию подходят для типичной задачи «провайдер заблокировал
//! адрес, который выдаёт DNS на api.telegram.org».

use std::path::PathBuf;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/tg-resolver.conf";

/// Адреса Telegram API, которые пробуются, если DNS отдал заблокированный.
pub const DEFAULT_CANDIDATES: &[&str] = &[
    "149.154.167.220",
    "149.154.167.198",
    "149.154.167.222",
    "149.154.175.53",
    "149.154.175.100",
    "91.108.56.130",
];

#[derive(Clone, Debug)]
pub struct Config {
    /// Домены, для которых резолвим живой IP.
    pub domains: Vec<String>,
    /// Дополнительные кандидаты IP (сверх DNS-ответа).
    pub candidates: Vec<String>,
    /// Порт для TCP-проверки доступности.
    pub port: u16,
    /// Таймаут одной TCP-проверки, мс.
    pub probe_timeout_ms: u64,
    /// Файл hosts, который правим.
    pub hosts_file: PathBuf,
    /// Файл состояния (что записали last time).
    pub state_file: PathBuf,
    /// Адрес DNS-сервера в режиме `serve` (список через запятую).
    pub listen: String,
    /// Запускать ли DNS-сервер как отдельную systemd-службу.
    pub dns_enabled: bool,
    /// Апстримы для форвардинга в режиме `serve`.
    pub upstreams: Vec<String>,
    /// TTL ответов DNS-сервера, секунды.
    pub ttl: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            domains: vec!["api.telegram.org".to_string()],
            candidates: DEFAULT_CANDIDATES.iter().map(|s| s.to_string()).collect(),
            port: 443,
            probe_timeout_ms: 1500,
            hosts_file: PathBuf::from("/etc/hosts"),
            state_file: PathBuf::from("/var/lib/tg-resolver/state"),
            listen: "127.0.0.1:5353".to_string(),
            dns_enabled: false,
            upstreams: vec!["127.0.0.53".to_string()],
            ttl: 60,
        }
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split([',', ' ', '\t', ';'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut cfg = Config::default();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("строка {}: ожидается `ключ = значение`", n + 1))?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "domains" => cfg.domains = split_list(value),
                "candidates" => cfg.candidates = split_list(value),
                "port" => {
                    cfg.port = value
                        .parse()
                        .map_err(|_| format!("строка {}: port должен быть числом", n + 1))?
                }
                "probe_timeout_ms" => {
                    cfg.probe_timeout_ms = value
                        .parse()
                        .map_err(|_| format!("строка {}: probe_timeout_ms должен быть числом", n + 1))?
                }
                "hosts_file" => cfg.hosts_file = PathBuf::from(value),
                "state_file" => cfg.state_file = PathBuf::from(value),
                "listen" => cfg.listen = value.to_string(),
                "dns_enabled" => {
                    cfg.dns_enabled = matches!(
                        value.to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                }
                "upstreams" => cfg.upstreams = split_list(value),
                "ttl" => {
                    cfg.ttl = value
                        .parse()
                        .map_err(|_| format!("строка {}: ttl должен быть числом", n + 1))?
                }
                other => return Err(format!("строка {}: неизвестный ключ `{other}`", n + 1)),
            }
        }
        if cfg.domains.is_empty() {
            return Err("domains не может быть пустым".to_string());
        }
        Ok(cfg)
    }

    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("не удалось прочитать {}: {e}", path.display()))?;
        Config::parse(&text)
    }

    /// Текст конфига по умолчанию — используется при первой установке.
    pub fn default_text() -> String {
        let d = Config::default();
        format!(
            "# tg-resolver — домены, для которых резолвится живой IP\n\
             domains = {}\n\
             # дополнительные кандидаты IP (сверх того, что отдал DNS)\n\
             candidates = {}\n\
             port = {}\n\
             probe_timeout_ms = {}\n\
             hosts_file = {}\n\
             state_file = {}\n\
             # адрес DNS-сервера в режиме `serve` (список через запятую)\n\
             listen = {}\n\
             # запускать DNS-сервер отдельной службой\n\
             dns_enabled = {}\n\
             # куда форвардить всё, кроме наших доменов\n\
             upstreams = {}\n\
             ttl = {}\n",
            d.domains.join(", "),
            d.candidates.join(", "),
            d.port,
            d.probe_timeout_ms,
            d.hosts_file.display(),
            d.state_file.display(),
            d.listen,
            d.dns_enabled,
            d.upstreams.join(", "),
            d.ttl
        )
    }
}
