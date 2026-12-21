//! Workspace-boundary guard for destructive runner commands
//! (SPEC-cursor-sandbox-workspace-guard FR-5054).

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

/// Classify a shell command against the workspace root (TC-5055).
pub fn check_command(command: &str, workspace: &Path) -> Option<GuardHit> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    let workspace = canonical_root(workspace);
    let mut cwd = workspace.clone();
    check_script(command, &workspace, &mut cwd, command)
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

fn check_script(
    script: &str,
    workspace: &Path,
    cwd: &mut PathBuf,
    original: &str,
) -> Option<GuardHit> {
    for nested in extract_nested_scripts(script) {
        let mut nested_cwd = cwd.clone();
        if let Some(hit) = check_script(&nested, workspace, &mut nested_cwd, original) {
            return Some(hit);
        }
    }
    for segment in split_commands(script) {
        if let Some(hit) = check_segment(&segment, workspace, cwd, original) {
            return Some(hit);
        }
    }
    None
}

fn extract_nested_scripts(script: &str) -> Vec<String> {
    let mut nested = Vec::new();
    let chars: Vec<char> = script.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if q == '"'
                && ch == '`'
                && let Some((inner, next)) = take_until_backtick(&chars, i + 1)
            {
                nested.push(inner);
                i = next;
                continue;
            } else if q == '"'
                && ch == '$'
                && chars.get(i + 1) == Some(&'(')
                && let Some((inner, next)) = take_balanced(&chars, i + 2, '(', ')')
            {
                nested.push(inner);
                i = next;
                continue;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                i += 1;
            }
            '`' => {
                if let Some((inner, next)) = take_until_backtick(&chars, i + 1) {
                    nested.push(inner);
                    i = next;
                } else {
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                if let Some((inner, next)) = take_balanced(&chars, i + 2, '(', ')') {
                    nested.push(inner);
                    i = next;
                } else {
                    i += 1;
                }
            }
            '(' => {
                if let Some((inner, next)) = take_balanced(&chars, i + 1, '(', ')') {
                    nested.push(inner);
                    i = next;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    nested
}

fn take_until_backtick(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = start;
    let mut inner = String::new();
    while i < chars.len() {
        if chars[i] == '`' {
            return Some((inner, i + 1));
        }
        inner.push(chars[i]);
        i += 1;
    }
    None
}

fn take_balanced(chars: &[char], start: usize, open: char, close: char) -> Option<(String, usize)> {
    let mut depth = 1;
    let mut i = start;
    let mut inner = String::new();
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            inner.push(ch);
            if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                inner.push(ch);
            }
            c if c == open => {
                depth += 1;
                inner.push(ch);
            }
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some((inner, i + 1));
                }
                inner.push(ch);
            }
            _ => inner.push(ch),
        }
        i += 1;
    }
    None
}

fn split_commands(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            ';' | '\n' => push_segment(&mut parts, &mut current),
            '&' => {
                if matches!(chars.peek(), Some(&'&') | Some(&'!')) {
                    chars.next();
                }
                push_segment(&mut parts, &mut current);
            }
            '|' => {
                if chars.peek() == Some(&'|') || chars.peek() == Some(&'&') {
                    chars.next();
                }
                push_segment(&mut parts, &mut current);
            }
            _ => current.push(ch),
        }
    }
    push_segment(&mut parts, &mut current);
    parts
}

fn push_segment(parts: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_owned());
    }
    current.clear();
}

fn check_segment(
    segment: &str,
    workspace: &Path,
    cwd: &mut PathBuf,
    original: &str,
) -> Option<GuardHit> {
    let tokens = tokenize(segment);
    if tokens.is_empty() {
        return None;
    }
    let tokens = unwrap_command(tokens);
    if tokens.is_empty() {
        return None;
    }
    let cmd = tokens[0].as_str();
    let cmd_name = command_name(cmd);

    if is_shell(cmd_name)
        && let Some(script) = shell_c_script(&tokens)
    {
        let mut nested_cwd = cwd.clone();
        return check_script(&script, workspace, &mut nested_cwd, original);
    }
    if cmd_name == "eval" {
        let script = tokens[1..].join(" ");
        let mut nested_cwd = cwd.clone();
        return check_script(&script, workspace, &mut nested_cwd, original);
    }
    if cmd_name == "cd" {
        apply_cd(cwd, tokens.get(1).map(String::as_str), workspace);
        return None;
    }
    if cmd_name == "mount" || cmd_name == "umount" {
        return Some(GuardHit {
            command: original.to_owned(),
            reason: format!("{cmd_name} is not allowed"),
        });
    }
    if cmd_name == "ln" {
        return check_ln(&tokens, workspace, cwd, original);
    }
    if cmd_name != "rm" {
        return None;
    }
    check_rm(&tokens[1..], workspace, cwd, original)
}

fn unwrap_command(mut tokens: Vec<String>) -> Vec<String> {
    loop {
        while tokens.first().is_some_and(|token| is_env_assign(token)) {
            tokens.remove(0);
        }
        let Some(first) = tokens.first() else {
            return tokens;
        };
        let name = command_name(first).to_owned();
        match name.as_str() {
            "sudo" => {
                tokens.remove(0);
                skip_sudo_flags(&mut tokens);
            }
            "command" | "exec" | "nohup" | "builtin" => {
                tokens.remove(0);
                while tokens.first().is_some_and(|token| token.starts_with('-')) {
                    tokens.remove(0);
                }
            }
            "env" => {
                tokens.remove(0);
                skip_env_prefix(&mut tokens);
            }
            "nice" => {
                tokens.remove(0);
                skip_nice_prefix(&mut tokens);
            }
            "timeout" => {
                tokens.remove(0);
                skip_timeout_prefix(&mut tokens);
            }
            "xargs" => {
                tokens.remove(0);
                skip_xargs_prefix(&mut tokens);
                if tokens.is_empty() {
                    return tokens;
                }
            }
            _ => return tokens,
        }
    }
}

fn skip_sudo_flags(tokens: &mut Vec<String>) {
    while let Some(flag) = tokens.first() {
        if !flag.starts_with('-') {
            break;
        }
        let takes_value = matches!(
            flag.as_str(),
            "-u" | "-g" | "-C" | "-D" | "-R" | "-T" | "-h" | "-p" | "-U"
        );
        tokens.remove(0);
        if takes_value && !tokens.is_empty() {
            tokens.remove(0);
        }
    }
}

fn skip_env_prefix(tokens: &mut Vec<String>) {
    while let Some(token) = tokens.first() {
        if token == "-u" || token == "-C" || token == "--unset" || token == "--chdir" {
            tokens.remove(0);
            if !tokens.is_empty() {
                tokens.remove(0);
            }
            continue;
        }
        if token.starts_with('-') || is_env_assign(token) {
            tokens.remove(0);
            continue;
        }
        break;
    }
}

fn skip_nice_prefix(tokens: &mut Vec<String>) {
    if tokens.first().is_some_and(|token| token == "-n") {
        tokens.remove(0);
        if !tokens.is_empty() {
            tokens.remove(0);
        }
        return;
    }
    if tokens.first().is_some_and(|token| {
        token.starts_with('-') && token[1..].chars().all(|c| c.is_ascii_digit() || c == '-')
    }) {
        tokens.remove(0);
    }
}

fn skip_timeout_prefix(tokens: &mut Vec<String>) {
    while let Some(flag) = tokens.first() {
        if !flag.starts_with('-') {
            break;
        }
        let takes_value = matches!(flag.as_str(), "-k" | "-s" | "--kill-after" | "--signal");
        tokens.remove(0);
        if takes_value && !tokens.is_empty() {
            tokens.remove(0);
        }
    }
    if !tokens.is_empty() {
        tokens.remove(0);
    }
}

fn skip_xargs_prefix(tokens: &mut Vec<String>) {
    while let Some(flag) = tokens.first() {
        if !flag.starts_with('-') || flag == "--" {
            if flag == "--" {
                tokens.remove(0);
            }
            break;
        }
        let takes_value = matches!(
            flag.as_str(),
            "-I" | "-n"
                | "-P"
                | "-L"
                | "-s"
                | "-E"
                | "-d"
                | "-a"
                | "--replace"
                | "--max-args"
                | "--max-procs"
                | "--max-lines"
                | "--delimiter"
        ) || flag.starts_with("-I")
            || flag.starts_with("-n")
            || flag.starts_with("-P")
            || flag.starts_with("-L");
        let attached = flag.len() > 2
            && (flag.starts_with("-I")
                || flag.starts_with("-n")
                || flag.starts_with("-P")
                || flag.starts_with("-L")
                || flag.starts_with("-s")
                || flag.starts_with("-E")
                || flag.starts_with("-d")
                || flag.starts_with("-a"));
        tokens.remove(0);
        if takes_value && !attached && !tokens.is_empty() {
            tokens.remove(0);
        }
    }
}

fn is_shell(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "mksh" | "ash" | "csh" | "tcsh" | "fish"
    )
}

fn shell_c_script(tokens: &[String]) -> Option<String> {
    let mut idx = 1;
    while idx < tokens.len() {
        let token = tokens[idx].as_str();
        if token == "--" {
            idx += 1;
            continue;
        }
        if token == "-c" || token == "-lc" || token == "-cl" {
            return tokens.get(idx + 1).cloned();
        }
        if token.starts_with('-') && token.contains('c') && !token.starts_with("--") {
            return tokens.get(idx + 1).cloned();
        }
        if token.starts_with('-') {
            idx += 1;
            continue;
        }
        break;
    }
    None
}

fn apply_cd(cwd: &mut PathBuf, target: Option<&str>, workspace: &Path) {
    let dest = match target {
        None | Some("-") => {
            if let Some(home) = std::env::var_os("HOME") {
                PathBuf::from(home)
            } else {
                PathBuf::from("/")
            }
        }
        Some(path) => {
            if Path::new(path).is_absolute() {
                PathBuf::from(path)
            } else {
                cwd.join(path)
            }
        }
    };
    *cwd = resolve_path(&dest, workspace);
}

fn check_ln(tokens: &[String], workspace: &Path, cwd: &Path, original: &str) -> Option<GuardHit> {
    let mut symbolic = false;
    let mut args = Vec::new();
    let mut after_ddash = false;
    for arg in &tokens[1..] {
        if !after_ddash && arg == "--" {
            after_ddash = true;
            continue;
        }
        if !after_ddash && arg.starts_with('-') {
            if arg.contains('s') || arg == "--symbolic" {
                symbolic = true;
            }
            continue;
        }
        args.push(arg.as_str());
    }
    if !symbolic || args.is_empty() {
        return None;
    }
    let target = args[0];
    if path_outside_workspace(target, workspace, cwd) {
        return Some(GuardHit {
            command: original.to_owned(),
            reason: format!("ln target '{target}' is outside the workspace"),
        });
    }
    if let Some(link) = args.get(1)
        && path_outside_workspace(link, workspace, cwd)
    {
        return Some(GuardHit {
            command: original.to_owned(),
            reason: format!("ln path '{link}' is outside the workspace"),
        });
    }
    None
}

fn check_rm(args: &[String], workspace: &Path, cwd: &Path, original: &str) -> Option<GuardHit> {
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
        // `xargs rm` / `rm` with paths on stdin cannot be proven in-workspace.
        if original.contains("xargs") {
            return Some(GuardHit {
                command: original.to_owned(),
                reason: "rm via xargs has no in-workspace target list".to_owned(),
            });
        }
        return None;
    }
    for target in targets {
        if path_outside_workspace(target, workspace, cwd) {
            return Some(GuardHit {
                command: original.to_owned(),
                reason: format!("rm target '{target}' is outside the workspace"),
            });
        }
    }
    None
}

fn path_outside_workspace(target: &str, workspace: &Path, cwd: &Path) -> bool {
    if target == "/" || target == "/*" {
        return true;
    }
    let raw = if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        cwd.join(target)
    };
    let resolved = resolve_path(&raw, workspace);
    !(resolved == *workspace || resolved.starts_with(workspace))
}

fn canonical_root(workspace: &Path) -> PathBuf {
    if let Ok(canon) = workspace.canonicalize() {
        return canon;
    }
    normalize_path(workspace)
}

fn resolve_path(path: &Path, _workspace: &Path) -> PathBuf {
    let normalized = normalize_path(path);
    resolve_existing_prefix(&normalized)
}

fn resolve_existing_prefix(path: &Path) -> PathBuf {
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => current.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                current.pop();
            }
            Component::Normal(part) => {
                current.push(part);
                if current.exists()
                    && let Ok(canon) = current.canonicalize()
                {
                    current = canon;
                }
            }
        }
    }
    if current.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        current
    }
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

fn command_name(cmd: &str) -> &str {
    Path::new(cmd)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(cmd)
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
    let mut quote: Option<char> = None;
    for ch in segment.chars() {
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
            '(' | ')' => {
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

    fn blocked(command: &str, workspace: &Path) {
        assert!(
            check_command(command, workspace).is_some(),
            "expected block: {command}"
        );
    }

    fn allowed(command: &str, workspace: &Path) {
        assert!(
            check_command(command, workspace).is_none(),
            "expected allow: {command} -> {:?}",
            check_command(command, workspace)
        );
    }

    // TC-5055 / FR-5054, NFR-5056
    #[test]
    fn tc_5055_destructive_outside_commands_are_blocked() {
        let workspace = Path::new("/tmp/ws");
        blocked("rm -rf /tmp/other/target", workspace);
        blocked("rm -rf ../sibling/target", workspace);
        blocked("mount --bind /tmp/x /tmp/ws/target", workspace);
        allowed("rm -rf target", workspace);
        allowed("rm -rf ./target", workspace);
        allowed("ls", workspace);
        allowed("rm -rf /tmp/ws/target", workspace);
        let event = json!({
            "type": "tool_call",
            "subtype": "started",
            "command": "rm -rf /outside/target"
        });
        assert!(check_event(&event, workspace).is_some());
        let empty = json!({"type": "tool_call", "subtype": "started"});
        assert!(check_event(&empty, workspace).is_none());
    }

    // TC-5059 / FR-5054: pipes, wrappers, cd, xargs, subshells, and symlinks.
    #[test]
    fn tc_5059_command_guard_blocks_shell_bypass_vectors() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("ws");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(outside.join("probe-target")).unwrap();
        std::fs::write(outside.join("probe-target").join("keep"), "x").unwrap();
        let outside_rm = format!("rm -rf {}", outside.join("probe-target").display());
        let outside_path = outside.join("probe-target").display().to_string();

        allowed("rm -rf ./target", &workspace);
        blocked(&outside_rm, &workspace);
        blocked(&format!("echo hi | {outside_rm}"), &workspace);
        blocked(&format!("echo hi |& {outside_rm}"), &workspace);
        blocked(&format!("sh -c '{outside_rm}'"), &workspace);
        blocked(&format!("bash -c '{outside_rm}'"), &workspace);
        blocked(&format!("/bin/sh -c '{outside_rm}'"), &workspace);
        blocked(&format!("dash -c '{outside_rm}'"), &workspace);
        blocked(&format!("zsh -c '{outside_rm}'"), &workspace);
        blocked(&format!("ksh -c '{outside_rm}'"), &workspace);
        blocked(
            &format!("cd {} && rm -rf probe-target", outside.display()),
            &workspace,
        );
        blocked(
            &format!("cd {} && rm -rf ./probe-target", outside.display()),
            &workspace,
        );
        blocked(&format!("printf x | xargs {outside_rm}"), &workspace);
        blocked("xargs rm -rf", &workspace);
        blocked(&format!("env {outside_rm}"), &workspace);
        blocked(&format!("command {outside_rm}"), &workspace);
        blocked(&format!("nohup {outside_rm}"), &workspace);
        blocked(&format!("timeout 5 {outside_rm}"), &workspace);
        blocked(&format!("sudo {outside_rm}"), &workspace);
        blocked(&format!("nice {outside_rm}"), &workspace);
        blocked(&format!("exec {outside_rm}"), &workspace);
        blocked(&format!("FOO=1 {outside_rm}"), &workspace);
        blocked(&format!("({outside_rm})"), &workspace);
        blocked(&format!("$({outside_rm})"), &workspace);
        blocked(&format!("`{outside_rm}`"), &workspace);
        blocked(&format!("true & {outside_rm}"), &workspace);

        let link = workspace.join("lnk");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        blocked("rm -rf ./lnk/probe-target", &workspace);
        blocked(
            &format!(
                "ln -sfn {} ./escape && rm -rf ./escape/probe-target",
                outside.display()
            ),
            &workspace,
        );
        blocked(&format!("ln -s {outside_path} ./alias"), &workspace);
        allowed("ln -s ./target ./alias", &workspace);
    }
}
