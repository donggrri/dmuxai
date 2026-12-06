//! Cleared child environment, output caps, and process-group shutdown.
//!
//! SPEC-plugins FR-4513, FR-4514, FR-4519, FR-4523, FR-4526, FR-4552.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::manifest::{is_never_passed_env, is_secret_env_name};

pub const STDOUT_CAP: usize = 1024 * 1024;
pub const LINE_CAP: usize = 64 * 1024;
pub const STDERR_TAIL: usize = 64 * 1024;
pub const HOOK_PAYLOAD_CAP: usize = 8 * 1024;
/// Production grace between SIGTERM and SIGKILL (FR-4526).
pub const KILL_GRACE: Duration = Duration::from_secs(5);
pub const TRUNCATED: &str = "[truncated]";

#[derive(Debug, Clone)]
pub struct CaptureLimits {
    pub stdout_cap: usize,
    pub line_cap: usize,
    pub stderr_tail: usize,
    pub timeout: Option<Duration>,
    pub kill_grace: Duration,
}

impl Default for CaptureLimits {
    fn default() -> Self {
        Self {
            stdout_cap: STDOUT_CAP,
            line_cap: LINE_CAP,
            stderr_tail: STDERR_TAIL,
            timeout: None,
            kill_grace: KILL_GRACE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub line_truncated: bool,
}

#[derive(Debug, Clone)]
pub struct PluginIds {
    pub protocol: String,
    pub name: String,
    pub dir: String,
    pub workspace: String,
    pub bin: String,
}

pub fn baseline_env_name(name: &str) -> bool {
    matches!(
        name,
        "PATH" | "HOME" | "LANG" | "TZ" | "USER" | "LOGNAME" | "SHELL" | "TERM" | "TMPDIR"
    ) || name == "LC_ALL"
        || name.starts_with("LC_")
        || name.starts_with("XDG_")
}

/// Clears the parent environment and rebuilds the plugin allowlist.
pub fn plugin_child_env(
    parent: &[(String, String)],
    approved: &[String],
    ids: &PluginIds,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (key, value) in parent {
        if baseline_env_name(key) && !is_never_passed_env(key) {
            out.push((key.clone(), value.clone()));
        }
    }
    push_unique(&mut out, "DMUXAI_PLUGIN_PROTOCOL", &ids.protocol);
    push_unique(&mut out, "DMUXAI_PLUGIN_NAME", &ids.name);
    push_unique(&mut out, "DMUXAI_PLUGIN_DIR", &ids.dir);
    push_unique(&mut out, "DMUXAI_WORKSPACE", &ids.workspace);
    push_unique(&mut out, "DMUXAI_BIN", &ids.bin);
    for name in approved {
        if is_never_passed_env(name) || baseline_env_name(name) {
            continue;
        }
        if let Some((_, value)) = parent.iter().find(|(key, _)| key == name) {
            push_unique(&mut out, name, value);
        }
    }
    out
}

fn push_unique(out: &mut Vec<(String, String)>, key: &str, value: &str) {
    out.retain(|(existing, _)| existing != key);
    out.push((key.to_owned(), value.to_owned()));
}

pub fn secret_env_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| is_secret_env_name(name) && !is_never_passed_env(name))
        .cloned()
        .collect()
}

pub fn blocked_env_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| is_never_passed_env(name))
        .cloned()
        .collect()
}

pub fn mask_text(text: &str) -> String {
    crate::run_journal::mask_sensitive_tokens(text)
}

/// Masks and caps a future hook payload (FR-4526). Not used to launch hooks.
pub fn mask_outbound(text: &str) -> String {
    let masked = mask_text(text);
    if masked.len() <= HOOK_PAYLOAD_CAP {
        masked
    } else {
        format!("{}{TRUNCATED}", &masked[..HOOK_PAYLOAD_CAP])
    }
}

pub fn parent_env() -> Vec<(String, String)> {
    std::env::vars().collect()
}

/// Runs a plugin while the core captures stdout and stderr.
pub fn capture(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    limits: &CaptureLimits,
) -> Result<Captured, String> {
    capture_with_stdin(program, args, cwd, env, limits, None)
}

/// Like [`capture`], and writes `stdin_bytes` then closes stdin.
///
/// `plugin check --run` uses this to feed fixture hook events (FR-4556).
pub fn capture_with_stdin(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    limits: &CaptureLimits,
    stdin_bytes: Option<&[u8]>,
) -> Result<Captured, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("failed to spawn {}: {error}", program.display()))?;
    if let Some(bytes) = stdin_bytes
        && let Some(mut pipe) = child.stdin.take()
    {
        use std::io::Write;
        let _ = pipe.write_all(bytes);
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    if let Some(pipe) = stdout.as_ref() {
        set_nonblocking(pipe);
    }
    if let Some(pipe) = stderr.as_ref() {
        set_nonblocking(pipe);
    }
    let started = Instant::now();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut stdout_truncated = false;
    let mut line_truncated = false;
    let mut line_len = 0usize;
    let mut timed_out = false;
    let status = loop {
        if let Some(pipe) = stdout.as_mut() {
            read_stdout(
                pipe,
                &mut out,
                &mut line_len,
                limits,
                &mut stdout_truncated,
                &mut line_truncated,
            );
        }
        if let Some(pipe) = stderr.as_mut() {
            read_tail(pipe, &mut err, limits.stderr_tail);
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("failed to wait for plugin: {error}"))?
        {
            drain(
                &mut stdout,
                &mut out,
                &mut line_len,
                limits,
                &mut stdout_truncated,
                &mut line_truncated,
            );
            if let Some(pipe) = stderr.as_mut() {
                read_tail(pipe, &mut err, limits.stderr_tail);
            }
            break Some(status);
        }
        if limits
            .timeout
            .is_some_and(|timeout| started.elapsed() >= timeout)
        {
            timed_out = true;
            stop_group(&mut child, limits.kill_grace);
            break child
                .try_wait()
                .map_err(|error| format!("failed to wait for plugin: {error}"))?;
        }
        thread::sleep(Duration::from_millis(10));
    };
    if stdout_truncated || line_truncated {
        out.extend_from_slice(b"\n");
        out.extend_from_slice(TRUNCATED.as_bytes());
        out.extend_from_slice(b"\n");
    }
    let stdout_text = String::from_utf8_lossy(&out).into_owned();
    let stderr_text = String::from_utf8_lossy(&err).into_owned();
    Ok(Captured {
        exit_code: status.and_then(|status| status.code()),
        timed_out,
        stdout: mask_text(&stdout_text),
        stderr: mask_text(&stderr_text),
        stdout_truncated,
        line_truncated,
    })
}

fn drain(
    stdout: &mut Option<impl Read>,
    out: &mut Vec<u8>,
    line_len: &mut usize,
    limits: &CaptureLimits,
    stdout_truncated: &mut bool,
    line_truncated: &mut bool,
) {
    if let Some(pipe) = stdout.as_mut() {
        read_stdout(
            pipe,
            out,
            line_len,
            limits,
            stdout_truncated,
            line_truncated,
        );
    }
}

fn read_stdout(
    pipe: &mut impl Read,
    out: &mut Vec<u8>,
    line_len: &mut usize,
    limits: &CaptureLimits,
    stdout_truncated: &mut bool,
    line_truncated: &mut bool,
) {
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                for &byte in &buf[..count] {
                    if out.len() >= limits.stdout_cap {
                        *stdout_truncated = true;
                        continue;
                    }
                    if byte == b'\n' {
                        out.push(byte);
                        *line_len = 0;
                        continue;
                    }
                    if *line_len >= limits.line_cap {
                        *line_truncated = true;
                        continue;
                    }
                    out.push(byte);
                    *line_len += 1;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn read_tail(pipe: &mut impl Read, err: &mut Vec<u8>, cap: usize) {
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                err.extend_from_slice(&buf[..count]);
                if err.len() > cap {
                    let skip = err.len() - cap;
                    err.drain(..skip);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn stop_group(child: &mut Child, grace: Duration) {
    let pid = child.id();
    signal_group(pid, SIGTERM);
    let started = Instant::now();
    while started.elapsed() < grace {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    signal_group(pid, SIGKILL);
    let _ = child.wait();
}

#[cfg(unix)]
const SIGTERM: i32 = libc::SIGTERM;
#[cfg(unix)]
const SIGKILL: i32 = libc::SIGKILL;
#[cfg(not(unix))]
const SIGTERM: i32 = 15;
#[cfg(not(unix))]
const SIGKILL: i32 = 9;

pub fn signal_group(pid: u32, signal: i32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
    }
}

fn set_nonblocking(pipe: &impl std::os::unix::io::AsRawFd) {
    #[cfg(unix)]
    unsafe {
        let fd = pipe.as_raw_fd();
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pipe;
    }
}

/// Foreground plugin command: inherit stdio, own process group, forward SIGINT.
pub async fn run_inherit(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> Result<Option<i32>, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .kill_on_drop(true)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    for (key, value) in env {
        command.env(key, value);
    }
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("failed to spawn {}: {error}", program.display()))?;
    let pid = child.id().unwrap_or(0);
    #[cfg(unix)]
    {
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|error| format!("failed to watch SIGINT: {error}"))?;
        tokio::select! {
            status = child.wait() => {
                return status
                    .map(|status| status.code())
                    .map_err(|error| format!("failed to wait for plugin: {error}"));
            }
            _ = sigint.recv() => {
                signal_group(pid, SIGTERM);
            }
        }
        tokio::select! {
            status = child.wait() => {
                status
                    .map(|status| status.code())
                    .map_err(|error| format!("failed to wait for plugin: {error}"))
            }
            _ = tokio::time::sleep(KILL_GRACE) => {
                signal_group(pid, SIGKILL);
                child
                    .wait()
                    .await
                    .map(|status| status.code())
                    .map_err(|error| format!("failed to wait for plugin: {error}"))
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        child
            .wait()
            .await
            .map(|status| status.code())
            .map_err(|error| format!("failed to wait for plugin: {error}"))
    }
}
