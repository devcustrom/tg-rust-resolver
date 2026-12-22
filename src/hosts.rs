//! Правка `/etc/hosts`: добавляем/обновляем записи для наших доменов.
//!
//! Файл правится атомарно (temp + rename) и перед этим бэкапится,
//! чтобы `tg-resolver uninstall` мог вернуть всё как было.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const BEGIN_MARKER: &str = "# >>> tg-resolver managed >>>";
pub const END_MARKER: &str = "# <<< tg-resolver managed <<<";

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tg-resolver.bak");
    path.with_file_name(name)
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tg-resolver.{}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// Читает текущие записи из управляемого блока: (ip, host).
pub fn managed_entries(path: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == BEGIN_MARKER {
            inside = true;
            continue;
        }
        if trimmed == END_MARKER {
            inside = false;
            continue;
        }
        if !inside || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(ip), Some(host)) = (parts.next(), parts.next()) {
            out.push((ip.to_string(), host.to_string()));
        }
    }
    out
}

/// Перезаписывает управляемый блок указанными записями.
/// Возвращает `true`, если содержимое файла изменилось.
pub fn apply(path: &Path, entries: &[(String, String)]) -> Result<bool, String> {
    let original = fs::read_to_string(path).unwrap_or_default();

    let mut out = String::new();
    let mut inside = false;
    for line in original.lines() {
        let trimmed = line.trim();
        if trimmed == BEGIN_MARKER {
            inside = true;
            continue;
        }
        if trimmed == END_MARKER {
            inside = false;
            continue;
        }
        if inside {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    while out.ends_with("\n\n") {
        out.pop();
    }

    if !entries.is_empty() {
        out.push_str(BEGIN_MARKER);
        out.push('\n');
        for (ip, host) in entries {
            out.push_str(ip);
            out.push(' ');
            out.push_str(host);
            out.push('\n');
        }
        out.push_str(END_MARKER);
        out.push('\n');
    }

    if out == original {
        return Ok(false);
    }

    // Бэкап оригинала — по нему делается откат.
    let _ = fs::write(backup_path(path), &original);

    let tmp = temp_path(path);
    {
        let mut file = fs::File::create(&tmp)
            .map_err(|e| format!("не удалось создать {}: {e}", tmp.display()))?;
        file.write_all(out.as_bytes())
            .map_err(|e| format!("не удалось записать {}: {e}", tmp.display()))?;
        let _ = file.sync_all();
    }
    if let Ok(meta) = fs::metadata(path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    fs::rename(&tmp, path).map_err(|e| format!("не удалось заменить {}: {e}", path.display()))?;
    Ok(true)
}

/// Возвращает hosts-файл из бэкапа (для uninstall).
pub fn restore(path: &Path) -> Result<bool, String> {
    let backup = backup_path(path);
    if !backup.exists() {
        return Ok(false);
    }
    let original = fs::read(&backup).map_err(|e| format!("не удалось прочитать {}: {e}", backup.display()))?;
    fs::write(path, original).map_err(|e| format!("не удалось записать {}: {e}", path.display()))?;
    let _ = fs::remove_file(&backup);
    Ok(true)
}
