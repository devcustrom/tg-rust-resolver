//! Установка и снятие systemd-юнитов.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const UNIT_DIR: &str = "/etc/systemd/system";
pub const SERVICE_NAME: &str = "tg-resolver.service";
pub const TIMER_NAME: &str = "tg-resolver.timer";
pub const DNS_SERVICE_NAME: &str = "tg-resolver-dns.service";

pub const SERVICE_UNIT: &str = r#"[Unit]
Description=Telegram API resolver (hosts mode)
Documentation=https://github.com/devcustrom/tg-rust-resolver
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=/usr/local/bin/tg-resolver run
"#;

pub const TIMER_UNIT: &str = r#"[Unit]
Description=Refresh Telegram API resolver entries

[Timer]
OnBootSec=1min
OnUnitActiveSec=5min
AccuracySec=30s
Unit=tg-resolver.service

[Install]
WantedBy=timers.target
"#;

pub const DNS_SERVICE_UNIT: &str = r#"[Unit]
Description=Telegram API resolver (DNS mode)
Documentation=https://github.com/devcustrom/tg-rust-resolver
After=network-online.target docker.service
Wants=network-online.target

[Service]
Type=simple
ExecStart=/usr/local/bin/tg-resolver serve
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
"#;

fn unit_path(name: &str) -> PathBuf {
    Path::new(UNIT_DIR).join(name)
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let status = Command::new("systemctl")
        .args(args)
        .status()
        .map_err(|e| format!("не удалось запустить systemctl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "systemctl {} завершился с кодом {}",
            args.join(" "),
            status.code().unwrap_or(-1)
        ))
    }
}

/// Ставит юниты и включает таймер.
pub fn install(dns_enabled: bool) -> Result<(), String> {
    fs::write(unit_path(SERVICE_NAME), SERVICE_UNIT)
        .map_err(|e| format!("не удалось записать {SERVICE_NAME}: {e}"))?;
    fs::write(unit_path(TIMER_NAME), TIMER_UNIT)
        .map_err(|e| format!("не удалось записать {TIMER_NAME}: {e}"))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", TIMER_NAME])?;

    let dns_unit = unit_path(DNS_SERVICE_NAME);
    if dns_enabled {
        fs::write(&dns_unit, DNS_SERVICE_UNIT)
            .map_err(|e| format!("не удалось записать {DNS_SERVICE_NAME}: {e}"))?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "--now", DNS_SERVICE_NAME])?;
    } else if dns_unit.exists() {
        let _ = systemctl(&["disable", "--now", DNS_SERVICE_NAME]);
        let _ = fs::remove_file(&dns_unit);
        systemctl(&["daemon-reload"])?;
    }
    Ok(())
}

/// Снимает юниты и останавливает таймер.
pub fn uninstall() -> Result<(), String> {
    let _ = systemctl(&["disable", "--now", TIMER_NAME]);
    let dns_unit = unit_path(DNS_SERVICE_NAME);
    if dns_unit.exists() {
        let _ = systemctl(&["disable", "--now", DNS_SERVICE_NAME]);
        let _ = fs::remove_file(&dns_unit);
    }
    let _ = fs::remove_file(unit_path(TIMER_NAME));
    let _ = fs::remove_file(unit_path(SERVICE_NAME));
    systemctl(&["daemon-reload"])?;
    Ok(())
}

/// Статус таймера (для `status`).
pub fn timer_active() -> bool {
    Command::new("systemctl")
        .args(["is-active", TIMER_NAME])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
        .unwrap_or(false)
}
