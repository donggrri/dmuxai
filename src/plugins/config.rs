//! Comment-preserving edits of `[plugins.<name>]` in the user `dmuxai.toml`.
//!
//! SPEC-plugins FR-4505. The workspace file is never written.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use super::manifest::valid_plugin_name;

/// Sets `enabled` under `[plugins.<name>]`, keeping the rest of the file.
pub fn set_plugin_enabled_in_text(text: &str, name: &str, enabled: bool) -> Result<String, String> {
    if !valid_plugin_name(name) {
        return Err(format!("invalid plugin name '{name}'"));
    }
    if !text.trim().is_empty() {
        let parsed: toml::Value = toml::from_str(text)
            .map_err(|error| format!("user config is not valid TOML: {error}"))?;
        if let Some(plugins) = parsed.get("plugins")
            && !plugins.is_table()
        {
            return Err("`plugins` in user config is not a table".to_owned());
        }
    }

    let flag = if enabled { "true" } else { "false" };
    let header = format!("[plugins.{name}]");
    let mut lines: Vec<String> = if text.is_empty() {
        Vec::new()
    } else {
        text.lines().map(str::to_owned).collect()
    };
    let mut in_target = false;
    let mut header_at = None;
    let mut enabled_at = None;
    let mut next_header = None;
    for (idx, line) in lines.iter().enumerate() {
        let code = strip_code(line);
        if code.starts_with('[') && code.ends_with(']') {
            if in_target {
                next_header = Some(idx);
                break;
            }
            in_target = code == header;
            if in_target {
                header_at = Some(idx);
            }
            continue;
        }
        if in_target && code.starts_with("enabled") && code[7..].trim_start().starts_with('=') {
            enabled_at = Some(idx);
        }
    }

    if let Some(idx) = enabled_at {
        lines[idx] = format!("enabled = {flag}");
    } else if header_at.is_some() {
        let at = next_header.unwrap_or(lines.len());
        lines.insert(at, format!("enabled = {flag}"));
    } else {
        if lines.last().is_some_and(|line| !line.is_empty()) {
            lines.push(String::new());
        }
        lines.push(header);
        lines.push(format!("enabled = {flag}"));
    }

    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let parsed: toml::Value = toml::from_str(&out)
        .map_err(|error| format!("edited user config is not valid TOML: {error}"))?;
    let got = parsed
        .get("plugins")
        .and_then(|plugins| plugins.get(name))
        .and_then(|table| table.get("enabled"))
        .and_then(toml::Value::as_bool);
    if got != Some(enabled) {
        return Err("failed to set the plugin enabled flag".to_owned());
    }
    Ok(out)
}

pub fn enabled_map(text: &str) -> BTreeMap<String, bool> {
    let Ok(value) = toml::from_str::<toml::Value>(text) else {
        return BTreeMap::new();
    };
    let Some(plugins) = value.get("plugins").and_then(toml::Value::as_table) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    for (name, table) in plugins {
        if let Some(flag) = table.get("enabled").and_then(toml::Value::as_bool) {
            map.insert(name.clone(), flag);
        }
    }
    map
}

pub fn enabled_from_file(path: &Path) -> BTreeMap<String, bool> {
    match fs::read_to_string(path) {
        Ok(text) => enabled_map(&text),
        Err(_) => BTreeMap::new(),
    }
}

/// Removes `[plugins.<name>]`, keeping every other line and comment.
pub fn remove_plugin_in_text(text: &str, name: &str) -> Result<String, String> {
    if !valid_plugin_name(name) {
        return Err(format!("invalid plugin name '{name}'"));
    }
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    let header = format!("[plugins.{name}]");
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut kept = Vec::new();
    let mut index = 0;
    let mut removed = false;
    while index < lines.len() {
        if strip_code(&lines[index]) == header {
            removed = true;
            if kept.last().is_some_and(|line: &String| line.is_empty()) {
                kept.pop();
            }
            index += 1;
            while index < lines.len() {
                let code = strip_code(&lines[index]);
                if code.starts_with('[') && code.ends_with(']') {
                    break;
                }
                index += 1;
            }
            continue;
        }
        kept.push(lines[index].clone());
        index += 1;
    }
    if !removed {
        return Ok(text.to_owned());
    }
    let mut out = kept.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if out.trim().is_empty() {
        return Ok(String::new());
    }
    toml::from_str::<toml::Value>(&out)
        .map_err(|error| format!("edited user config is not valid TOML: {error}"))?;
    Ok(out)
}

pub fn remove_plugin_table(path: &Path, name: &str) -> Result<(), String> {
    let existing = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
    };
    let updated = remove_plugin_in_text(&existing, name)?;
    if updated == existing {
        return Ok(());
    }
    atomic_write(path, &updated)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}

pub fn set_plugin_enabled(path: &Path, name: &str, enabled: bool) -> Result<(), String> {
    let existing = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
    };
    let updated = set_plugin_enabled_in_text(&existing, name, enabled)?;
    atomic_write(path, &updated)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}

fn atomic_write(path: &Path, contents: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(
        ".dmuxai-plugins.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn strip_code(line: &str) -> String {
    let mut out = String::new();
    let mut in_string = false;
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'"' && (index == 0 || bytes[index - 1] != b'\\') {
            in_string = !in_string;
        }
        if byte == b'#' && !in_string {
            break;
        }
        out.push(byte as char);
        index += 1;
    }
    out.trim().to_owned()
}
