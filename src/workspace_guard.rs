//! Workspace-boundary guard for destructive runner commands
//! (SPEC-cursor-sandbox-workspace-guard FR-5044).

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// Why a command was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardHit {
    pub command: String,
    pub reason: String,
}

impl GuardHit {
    pub fn policy_message(&self) -> String {
        format!(
            "blocked destructive command outside workspace: {} ({})",
            self.command, self.reason
        )
    }
}

/// Classify a shell command against the workspace root (TC-5045).
pub fn check_command(command: &str, workspace: &Path) -> Option<GuardHit> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    for segment in split_commands(command) {
        if let Some(hit) = check_segment(&segment, workspace, command) {
            return Some(hit);
        }
    }
    None
}

/// Inspect a provider JSON event for command strings and apply [`check_command`].
pub fn check_event(message: &Value, workspace: &Path) -> Option<GuardHit> {
    for command in extract_commands(message) {
        if let Some(hit) = check_command(&command, workspace) {
            return Some(hit);
        }
    }
    None
}

/// Collect likely shell command strings from a JSON value.
pub fn extract_commands(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    collect_commands(value, &mut out);
    out
}

fn collect_commands(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_commands(item, out);
            }
        }
        Value::Object(map) => {
            for (key, val) in map {
                if is_command_key(key)
                    && let Some(text) = command_text(val)
                    && !text.trim().is_empty()
                {
                    out.push(text);
                }
                collect_commands(val, out);
            }
        }
        _ => {}
    }
}

fn is_command_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "command" | "cmd" | "shellcommand" | "shell_command" | "script"
    )
}

fn command_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" "))
            }
        }
        Value::Object(map) => map
            .get("command")
            .or_else(|| map.get("cmd"))
            .and_then(command_text),
        _ => None,
    }
}

fn split_commands(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == ';' || ch == '\n' {
            if !current.trim().is_empty() {
                parts.push(current.trim().to_owned());
            }
            current.clear();
            continue;
        }
        if ch == '&' && chars.peek() == Some(&'&') {
            chars.next();
            if !current.trim().is_empty() {
                parts.push(current.trim().to_owned());
            }
            current.clear();
            continue;
        }
        if ch == '|' && chars.peek() == Some(&'|') {
            chars.next();
            if !current.trim().is_empty() {
                parts.push(current.trim().to_owned());
            }
            current.clear();
            continue;
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_owned());
    }
    parts
}

fn check_segment(segment: &str, workspace: &Path, original: &str) -> Option<GuardHit> {
    let tokens = tokenize(segment);
    if tokens.is_empty() {
        return None;
    }
    let mut idx = 0;
    while idx < tokens.len() && is_env_assign(&tokens[idx]) {
        idx += 1;
    }
    if idx < tokens.len() && tokens[idx] == "sudo" {
        idx += 1;
        while idx < tokens.len() && tokens[idx].starts_with('-') {
            idx += 1;
        }
    }
    let cmd = tokens.get(idx)?.as_str();
    let cmd_name = Path::new(cmd)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(cmd);
    if cmd_name == "mount" || cmd_name == "umount" {
        return Some(GuardHit {
            command: original.to_owned(),
            reason: format!("{cmd_name} is not allowed"),
        });
    }
    if cmd_name != "rm" {
        return None;
    }
    let args = &tokens[idx + 1..];
    let mut targets = Vec::new();
    let mut after_ddash = false;
    for arg in args {
        if !after_ddash && arg == "--" {
            after_ddash = true;
            continue;
        }
        if !after_ddash && arg.starts_with('-') {
            continue;
        }
        targets.push(arg.as_str());
    }
    if targets.is_empty() {
        return None;
    }
    let workspace = normalize_path(workspace);
    for target in targets {
        if target_outside_workspace(target, &workspace) {
            return Some(GuardHit {
                command: original.to_owned(),
                reason: format!("rm target '{target}' is outside the workspace"),
            });
        }
    }
    None
}

fn target_outside_workspace(target: &str, workspace: &Path) -> bool {
    if target == "/" || target == "/*" {
        return true;
    }
    let path = Path::new(target);
    let resolved = if path.is_absolute() {
        normalize_path(path)
    } else {
        normalize_path(&workspace.join(path))
    };
    !(resolved == *workspace || resolved.starts_with(workspace))
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn is_env_assign(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn tokenize(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = segment.chars().peekable();
    let mut quote: Option<char> = None;
    for ch in chars.by_ref() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // TC-5045 / FR-5044, NFR-5046
    #[test]
    fn tc_5045_destructive_outside_commands_are_blocked() {
        let workspace = Path::new("/tmp/ws");
        assert!(check_command("rm -rf /tmp/other/target", workspace).is_some());
        assert!(check_command("rm -rf ../sibling/target", workspace).is_some());
        assert!(check_command("mount --bind /tmp/x /tmp/ws/target", workspace).is_some());
        assert!(check_command("rm -rf target", workspace).is_none());
        assert!(check_command("ls", workspace).is_none());
        assert!(check_command("rm -rf /tmp/ws/target", workspace).is_none());
        let event = json!({
            "type": "tool_call",
            "subtype": "started",
            "command": "rm -rf /outside/target"
        });
        assert!(check_event(&event, workspace).is_some());
        let empty = json!({"type": "tool_call", "subtype": "started"});
        assert!(check_event(&empty, workspace).is_none());
    }
}
