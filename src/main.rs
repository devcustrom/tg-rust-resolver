//! tg-resolver — машинный резолвер для Telegram API.
//!
//! Задача: некоторые хостинг-провайдеры (или фильтры между ними и Telegram)
//! отдают в DNS адрес, до которого не доходит TCP. Инструмент находит живой
//! адрес и делает так, чтобы имя резолвилось в него для всех клиентов машины.
//!
//! Режимы:
//!   * `run`     — проба + правка /etc/hosts (по умолчанию, его же дёргает таймер);
//!   * `serve`   — DNS-сервер на 127.0.0.1:5353 для клиентов, которым /etc/hosts недоступен;
//!   * `install` — разовая установка: юниты systemd + первый прогон.

mod config;
mod dns;
mod hosts;
mod probe;
mod systemd;

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use config::Config;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("help");
    let rest: Vec<String> = args.iter().skip(2).cloned().collect();
    let opts = match parse_options(&rest) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("tg-resolver: {e}");
            return ExitCode::FAILURE;
        }
    };

    let result = match command {
        "install" => cmd_install(&opts),
        "uninstall" => cmd_uninstall(&opts),
        "run" => cmd_run(&opts),
        "probe" => cmd_probe(&opts),
        "status" => cmd_status(&opts),
        "serve" => cmd_serve(&opts),
        "version" | "--version" | "-V" => {
            println!("tg-resolver {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => Err(format!("неизвестная команда `{other}` (см. `tg-resolver help`)")),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tg-resolver: {e}");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        r#"tg-resolver {} — чинит доступ к Telegram API, когда DNS отдаёт заблокированный адрес

ИСПОЛЬЗОВАНИЕ:
  tg-resolver <команда> [опции]

КОМАНДЫ:
  install      установить systemd-юниты, сделать первый прогон (нужен root)
  uninstall    снять юниты и вернуть /etc/hosts как было (нужен root)
  run          проба кандидатов + обновление /etc/hosts (его же дёргает таймер)
  probe        показать, какие адреса Telegram сейчас отвечают
  status       текущее состояние: записи hosts, таймер, последняя проба
  serve        DNS-сервер (UDP+TCP) на 127.0.0.1:5353

ОПЦИИ:
  --config <путь>   файл конфигурации (по умолчанию /etc/tg-resolver.conf)
  --listen <addr>   адрес DNS-сервера в режиме serve
  --timeout <мс>    таймаут TCP-проверки
  --json            машинный вывод (для probe и status)

ПРИМЕРЫ:
  sudo tg-resolver install
  tg-resolver probe
  sudo tg-resolver serve --listen 127.0.0.1:5353"#,
        env!("CARGO_PKG_VERSION")
    );
}

struct Options {
    config_path: Option<PathBuf>,
    listen: Option<String>,
    timeout_ms: Option<u64>,
    json: bool,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut opts = Options {
        config_path: None,
        listen: None,
        timeout_ms: None,
        json: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--config требует путь".to_string())?;
                opts.config_path = Some(PathBuf::from(v));
            }
            "--listen" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--listen требует адрес".to_string())?;
                opts.listen = Some(v.clone());
            }
            "--timeout" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--timeout требует число".to_string())?;
                opts.timeout_ms = Some(
                    v.parse()
                        .map_err(|_| format!("--timeout: не число ({v})"))?,
                );
            }
            "--json" => opts.json = true,
            other => return Err(format!("неизвестная опция `{other}`")),
        }
        i += 1;
    }
    Ok(opts)
}

fn config_path(opts: &Options) -> PathBuf {
    if let Some(path) = &opts.config_path {
        return path.clone();
    }
    if let Ok(env_path) = std::env::var("TG_RESOLVER_CONFIG") {
        return PathBuf::from(env_path);
    }
    PathBuf::from(config::DEFAULT_CONFIG_PATH)
}

fn load_config(opts: &Options) -> Result<Config, String> {
    let path = config_path(opts);
    let mut cfg = if path.exists() {
        Config::load(&path)?
    } else {
        Config::default()
    };
    if let Some(listen) = &opts.listen {
        cfg.listen = listen.clone();
    }
    if let Some(timeout) = opts.timeout_ms {
        cfg.probe_timeout_ms = timeout;
    }
    Ok(cfg)
}

fn is_root() -> bool {
    match fs::read_to_string("/proc/self/status") {
        Ok(text) => text
            .lines()
            .find(|l| l.starts_with("Uid:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .map(|uid| uid == "0")
            .unwrap_or(false),
        // не unix — проверку пропускаем
        Err(_) => true,
    }
}

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Прогон проб и запись найденных адресов. Возвращает список (ip, домен).
fn resolve_all(cfg: &Config) -> Vec<(String, String)> {
    let timeout = Duration::from_millis(cfg.probe_timeout_ms);
    let mut entries = Vec::new();

    for domain in &cfg.domains {
        let candidates = probe::candidates_for(domain, &cfg.candidates);
        let probes = probe::probe_all(&candidates, cfg.port, timeout);

        for p in &probes {
            if p.reachable {
                println!(
                    "  {} — {}",
                    p.ip,
                    match p.rtt_ms {
                        Some(ms) => format!("живой ({ms} мс)"),
                        None => "живой".to_string(),
                    }
                );
            }
        }

        match probe::first_reachable(&probes) {
            Some(p) => {
                println!("  => {domain} -> {}", p.ip);
                entries.push((p.ip.clone(), domain.clone()));
            }
            None => {
                println!("  => {domain}: живых адресов не найдено, запись не меняется");
            }
        }
    }

    entries
}

fn save_state(cfg: &Config, entries: &[(String, String)], ts: u64) {
    if let Some(parent) = cfg.state_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut text = format!("updated_at = {ts}\n");
    for (ip, domain) in entries {
        text.push_str(&format!("{domain} = {ip}\n"));
    }
    let _ = fs::write(&cfg.state_file, text);
}

fn cmd_run(opts: &Options) -> Result<(), String> {
    let cfg = load_config(opts)?;
    println!("tg-resolver: проба кандидатов…");
    let entries = resolve_all(&cfg);
    let changed = hosts::apply(&cfg.hosts_file, &entries)?;
    save_state(&cfg, &entries, now_ts());
    if changed {
        println!("tg-resolver: {} обновлён", cfg.hosts_file.display());
    } else {
        println!("tg-resolver: {} уже актуален", cfg.hosts_file.display());
    }
    Ok(())
}

fn cmd_probe(opts: &Options) -> Result<(), String> {
    let cfg = load_config(opts)?;
    let timeout = Duration::from_millis(cfg.probe_timeout_ms);
    let mut report: Vec<(String, Vec<probe::Probe>)> = Vec::new();

    for domain in &cfg.domains {
        let candidates = probe::candidates_for(domain, &cfg.candidates);
        let probes = probe::probe_all(&candidates, cfg.port, timeout);
        report.push((domain.clone(), probes));
    }

    if opts.json {
        let mut items = Vec::new();
        for (domain, probes) in &report {
            for p in probes {
                items.push(format!(
                    r#"{{"domain":"{}","ip":"{}","reachable":{},"rtt_ms":{},"error":{}}}"#,
                    domain,
                    p.ip,
                    p.reachable,
                    p.rtt_ms.map(|v| v.to_string()).unwrap_or_else(|| "null".to_string()),
                    match &p.error {
                        Some(e) => format!("\"{}\"", e.replace('"', "'")),
                        None => "null".to_string(),
                    }
                ));
            }
        }
        println!("[{}]", items.join(","));
        return Ok(());
    }

    for (domain, probes) in &report {
        println!("{domain}");
        for p in probes {
            println!("  {:<16} {}", p.ip, p.status());
        }
    }
    Ok(())
}

fn cmd_status(opts: &Options) -> Result<(), String> {
    let cfg = load_config(opts)?;
    let entries = hosts::managed_entries(&cfg.hosts_file);
    let state = fs::read_to_string(&cfg.state_file).unwrap_or_default();
    let timer = systemd::timer_active();

    if opts.json {
        let items: Vec<String> = entries
            .iter()
            .map(|(ip, host)| format!(r#"{{"ip":"{ip}","host":"{host}"}}"#))
            .collect();
        println!(
            r#"{{"entries":[{}],"timer_active":{timer},"state":"{}"}}"#,
            items.join(","),
            state.replace('\n', "\\n").replace('"', "'")
        );
        return Ok(());
    }

    println!("hosts ({})", cfg.hosts_file.display());
    if entries.is_empty() {
        println!("  (управляемых записей нет)");
    }
    for (ip, host) in &entries {
        println!("  {ip} {host}");
    }
    println!("таймер systemd: {}", if timer { "активен" } else { "не активен" });
    print!("{state}");
    Ok(())
}

fn cmd_install(opts: &Options) -> Result<(), String> {
    if !is_root() {
        return Err("install требует прав root".to_string());
    }
    let path = config_path(opts);
    let cfg = if path.exists() {
        Config::load(&path)?
    } else {
        let cfg = Config::default();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&path, Config::default_text())
            .map_err(|e| format!("не удалось записать {}: {e}", path.display()))?;
        println!("tg-resolver: создан конфиг {}", path.display());
        cfg
    };

    systemd::install(cfg.dns_enabled)?;

    println!("tg-resolver: первый прогон…");
    let entries = resolve_all(&cfg);
    let changed = hosts::apply(&cfg.hosts_file, &entries)?;
    save_state(&cfg, &entries, now_ts());
    if changed {
        println!("tg-resolver: {} обновлён", cfg.hosts_file.display());
    }

    println!();
    println!("Готово. Проверка:");
    for domain in &cfg.domains {
        println!("  getent hosts {domain}");
    }
    if cfg.dns_enabled {
        println!(
            "DNS-сервер включён на {} — контейнеры должны резолвиться через него",
            cfg.listen
        );
    }
    println!("Откат: sudo tg-resolver uninstall");
    Ok(())
}

fn cmd_uninstall(opts: &Options) -> Result<(), String> {
    if !is_root() {
        return Err("uninstall требует прав root".to_string());
    }
    let cfg = load_config(opts)?;
    systemd::uninstall()?;
    let restored = hosts::restore(&cfg.hosts_file)?;
    if restored {
        println!("tg-resolver: {} восстановлен из бэкапа", cfg.hosts_file.display());
    } else {
        println!("tg-resolver: бэкапа hosts не было, управляемый блок не трогаем");
    }
    Ok(())
}

fn cmd_serve(opts: &Options) -> Result<(), String> {
    let cfg = load_config(opts)?;
    let listen: Vec<SocketAddr> = cfg
        .listen
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<SocketAddr>()
                .map_err(|_| format!("некорректный адрес прослушивания: {s}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if listen.is_empty() {
        return Err("не задан ни один адрес прослушивания".to_string());
    }

    let upstreams: Vec<SocketAddr> = cfg
        .upstreams
        .iter()
        .filter_map(|u| {
            let addr = if u.contains(':') {
                u.clone()
            } else {
                format!("{u}:53")
            };
            addr.parse().ok()
        })
        .collect();
    if upstreams.is_empty() {
        return Err("не задано ни одного апстрима".to_string());
    }

    let overrides: Arc<RwLock<HashMap<String, Vec<Ipv4Addr>>>> =
        Arc::new(RwLock::new(HashMap::new()));

    // Фоновая задача: держит карту в актуальном состоянии.
    {
        let overrides = Arc::clone(&overrides);
        let cfg = cfg.clone();
        std::thread::spawn(move || loop {
            let timeout = Duration::from_millis(cfg.probe_timeout_ms);
            let mut map: HashMap<String, Vec<Ipv4Addr>> = HashMap::new();
            for domain in &cfg.domains {
                let candidates = probe::candidates_for(domain, &cfg.candidates);
                let probes = probe::probe_all(&candidates, cfg.port, timeout);
                let ips: Vec<Ipv4Addr> = probes
                    .iter()
                    .filter(|p| p.reachable)
                    .filter_map(|p| p.ip.parse::<IpAddr>().ok())
                    .filter(|ip| ip.is_ipv4())
                    .map(|ip| match ip {
                        IpAddr::V4(v4) => v4,
                        _ => unreachable!(),
                    })
                    .collect();
                if !ips.is_empty() {
                    println!("tg-resolver: {domain} -> {:?}", ips);
                    map.insert(domain.clone(), ips);
                }
            }
            if let Ok(mut guard) = overrides.write() {
                *guard = map;
            }
            std::thread::sleep(Duration::from_secs(60));
        });
    }

    dns::serve(
        &listen,
        overrides,
        upstreams,
        cfg.ttl,
        Duration::from_millis(cfg.probe_timeout_ms),
    )
}
