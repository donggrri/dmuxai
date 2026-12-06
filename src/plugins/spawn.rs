//! Cleared child environment, output caps, and process-group shutdown.
//!
//! SPEC-plugins FR-4513, FR-4514, FR-4519, FR-4523, FR-4526, FR-4552.

use std::io::{Read, Write};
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
    /// Raw stderr exceeded the retained tail, before masking (FR-4556).
    pub stderr_truncated: bool,
    /// Retained stderr before masking. Display uses [`Captured::stderr`].
    pub stderr_raw: String,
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
///
/// Approved names cannot override the core ids. Those are applied last, and
/// every `DMUXAI_*` name is skipped even when the manifest lists it.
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
    for name in approved {
        if is_never_passed_env(name)
            || baseline_env_name(name)
            || name.to_ascii_uppercase().starts_with("DMUXAI_")
        {
            continue;
        }
        if let Some((_, value)) = parent.iter().find(|(key, _)| key == name) {
            push_unique(&mut out, name, value);
        }
    }
    push_unique(&mut out, "DMUXAI_PLUGIN_PROTOCOL", &ids.protocol);
    push_unique(&mut out, "DMUXAI_PLUGIN_NAME", &ids.name);
    push_unique(&mut out, "DMUXAI_PLUGIN_DIR", &ids.dir);
    push_unique(&mut out, "DMUXAI_WORKSPACE", &ids.workspace);
    push_unique(&mut out, "DMUXAI_BIN", &ids.bin);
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
        format!("{}{TRUNCATED}", cut_str_prefix(&masked, HOOK_PAYLOAD_CAP))
    }
}

/// Keeps a prefix of at most `cap` bytes, ending on a UTF-8 character boundary.
pub(super) fn cut_str_prefix(text: &str, cap: usize) -> &str {
    if text.len() <= cap {
        return text;
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn truncate_on_char_boundary(text: &mut String, cap: usize) {
    if text.len() <= cap {
        return;
    }
    let end = cut_str_prefix(text, cap).len();
    text.truncate(end);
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
/// The timeout clock starts before any stdin byte is written. Stdin is fed
/// from the same poll loop that drains stdout and stderr, so a child that
/// fills its output pipes without reading cannot stall the capture, and a
/// blocked write cannot sit outside the timeout (FR-4526). Closing the pipe
/// after the payload, or a broken pipe when the child exits without reading,
/// is not an error. There is no writer thread left behind when this returns.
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
    let pid = child.id();
    let mut stdin_pipe = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    if let Some(pipe) = stdin_pipe.as_ref()
        && !set_nonblocking(pipe)
    {
        drop(stdin_pipe);
        let _ = finish_group(&mut child, pid, limits.kill_grace);
        return Err(format!(
            "failed to set non-blocking stdin for {}",
            program.display()
        ));
    }
    if let Some(pipe) = stdout.as_ref() {
        let _ = set_nonblocking(pipe);
    }
    if let Some(pipe) = stderr.as_ref() {
        let _ = set_nonblocking(pipe);
    }
    // Clock first, then stdin. A full stdout pipe must not block this write.
    let started = Instant::now();
    let mut stdin_offset = 0usize;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut stdout_truncated = false;
    let mut line_truncated = false;
    let mut stderr_truncated = false;
    let mut line_len = 0usize;
    let mut timed_out = false;
    let mut exit_status = None;
    loop {
        let close_stdin = match (stdin_bytes, stdin_pipe.as_mut()) {
            (Some(bytes), Some(pipe)) => write_stdin(pipe, bytes, &mut stdin_offset),
            _ => false,
        };
        if close_stdin {
            // Drop the write end so the child sees EOF, or after a broken pipe.
            stdin_pipe = None;
        }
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
        if let Some(pipe) = stderr.as_mut()
            && read_tail(pipe, &mut err, limits.stderr_tail)
        {
            stderr_truncated = true;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                drain(
                    &mut stdout,
                    &mut out,
                    &mut line_len,
                    limits,
                    &mut stdout_truncated,
                    &mut line_truncated,
                );
                if let Some(pipe) = stderr.as_mut()
                    && read_tail(pipe, &mut err, limits.stderr_tail)
                {
                    stderr_truncated = true;
                }
                exit_status = Some(status);
                break;
            }
            Ok(None) => {}
            Err(error) => {
                drop(stdin_pipe);
                let _ = finish_group(&mut child, pid, limits.kill_grace);
                return Err(format!("failed to wait for plugin: {error}"));
            }
        }
        if limits
            .timeout
            .is_some_and(|timeout| started.elapsed() >= timeout)
        {
            timed_out = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    drop(stdin_pipe);
    let reaped = finish_group(&mut child, pid, limits.kill_grace);
    if exit_status.is_none() {
        exit_status = reaped;
    }
    align_utf8_edges(&mut out);
    align_utf8_edges(&mut err);
    if stdout_truncated || line_truncated {
        out.extend_from_slice(b"\n");
        out.extend_from_slice(TRUNCATED.as_bytes());
        out.extend_from_slice(b"\n");
    }
    let stdout_text = String::from_utf8_lossy(&out).into_owned();
    let stderr_text = String::from_utf8_lossy(&err).into_owned();
    Ok(Captured {
        exit_code: exit_status.and_then(|status| status.code()),
        timed_out,
        stdout: mask_text(&stdout_text),
        stderr: mask_text(&stderr_text),
        stdout_truncated,
        line_truncated,
        stderr_truncated,
        stderr_raw: stderr_text,
    })
}

/// Writes what the pipe will take. `true` means drop it: the payload is done,
/// or the child closed stdin. A broken pipe is not a capture error.
fn write_stdin(pipe: &mut impl Write, bytes: &[u8], offset: &mut usize) -> bool {
    while *offset < bytes.len() {
        match pipe.write(&bytes[*offset..]) {
            Ok(0) => return false,
            Ok(n) => *offset += n,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return false,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return true,
        }
    }
    true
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

/// Drops an incomplete UTF-8 sequence at the end of `buf[start..]`.
///
/// A line cut on a byte cap must not keep a partial code unit: lossy decoding
/// would turn it into U+FFFD. A complete invalid sequence is left as-is.
fn trim_incomplete_utf8_suffix(buf: &mut Vec<u8>, start: usize) {
    if start >= buf.len() {
        return;
    }
    if let Err(error) = std::str::from_utf8(&buf[start..])
        && error.error_len().is_none()
    {
        buf.truncate(start + error.valid_up_to());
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
                        // Drop a split multibyte character once, then keep
                        // `line_len` above the cap so the rest of the line is
                        // discarded instead of refilling those bytes.
                        if *line_len == limits.line_cap {
                            let start = out.len().saturating_sub(*line_len);
                            trim_incomplete_utf8_suffix(out, start);
                            *line_len = limits.line_cap.saturating_add(1);
                        }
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

/// Returns whether raw stderr grew past `cap` (bytes were dropped from the front).
fn read_tail(pipe: &mut impl Read, err: &mut Vec<u8>, cap: usize) -> bool {
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                err.extend_from_slice(&buf[..count]);
                if err.len() > cap {
                    truncated = true;
                    let mut skip = err.len() - cap;
                    while skip < err.len() && err[skip] & 0b1100_0000 == 0b1000_0000 {
                        skip += 1;
                    }
                    err.drain(..skip);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    truncated
}

/// SIGTERM the process group, wait out the grace while any member is still
/// alive, then SIGKILL the group. Reaping the direct child does not finish
/// the grace: a grandchild in the same group must not be left behind.
fn finish_group(child: &mut Child, pid: u32, grace: Duration) -> Option<std::process::ExitStatus> {
    signal_group(pid, SIGTERM);
    let started = Instant::now();
    let mut status = None;
    loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(exit)) => status = Some(exit),
                Ok(None) => {}
                Err(_) => {}
            }
        }
        if status.is_some() && !group_alive(pid) {
            break;
        }
        if started.elapsed() >= grace {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    if group_alive(pid) {
        signal_group(pid, SIGKILL);
    }
    if status.is_none() {
        status = child.wait().ok();
    }
    status
}

fn group_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    unsafe {
        if libc::kill(-(pid as i32), 0) == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Drops a leading or trailing partial UTF-8 sequence left by a byte cap.
fn align_utf8_edges(buf: &mut Vec<u8>) {
    let mut skip = 0usize;
    while skip < buf.len() && skip < 3 && buf[skip] & 0b1100_0000 == 0b1000_0000 {
        skip += 1;
    }
    if skip > 0 {
        buf.drain(..skip);
    }
    if let Err(error) = std::str::from_utf8(buf)
        && error.error_len().is_none()
    {
        buf.truncate(error.valid_up_to());
    }
}

struct GroupGuard {
    pid: u32,
}

impl GroupGuard {
    fn arm(pid: u32) -> Self {
        Self { pid }
    }

    fn disarm(&mut self) {
        self.pid = 0;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if self.pid != 0 && group_alive(self.pid) {
            signal_group(self.pid, SIGKILL);
        }
    }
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

fn set_nonblocking(pipe: &impl std::os::unix::io::AsRawFd) -> bool {
    #[cfg(unix)]
    unsafe {
        let fd = pipe.as_raw_fd();
        let flags = libc::fcntl(fd, libc::F_GETFL);
        flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0
    }
    #[cfg(not(unix))]
    {
        let _ = pipe;
        false
    }
}

/// SIGTERM a live process group, poll until it is gone or `grace` elapses, then
/// SIGKILL anything left. Returns as soon as the group is empty (FR-4526).
/// The direct child must already have been reaped: a zombie leader still counts
/// as a group member.
#[cfg(unix)]
async fn reap_lingering_group(pid: u32, grace: Duration) {
    if !group_alive(pid) {
        return;
    }
    signal_group(pid, SIGTERM);
    let started = Instant::now();
    while group_alive(pid) && started.elapsed() < grace {
        let slice = Duration::from_millis(20).min(grace.saturating_sub(started.elapsed()));
        tokio::time::sleep(slice).await;
    }
    if group_alive(pid) {
        signal_group(pid, SIGKILL);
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
    let mut guard = GroupGuard::arm(pid);
    #[cfg(unix)]
    {
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|error| format!("failed to watch SIGINT: {error}"))?;
        tokio::select! {
            status = child.wait() => {
                let code = status
                    .map(|status| status.code())
                    .map_err(|error| format!("failed to wait for plugin: {error}"))?;
                // The child can exit 0 while a grandchild ignores SIGTERM.
                // Stay armed until that reap finishes so abort still SIGKILLs.
                reap_lingering_group(pid, KILL_GRACE).await;
                guard.disarm();
                return Ok(code);
            }
            _ = sigint.recv() => {
                signal_group(pid, SIGTERM);
            }
        }
        let started = Instant::now();
        let status = tokio::select! {
            status = child.wait() => status,
            _ = tokio::time::sleep(KILL_GRACE) => {
                signal_group(pid, SIGKILL);
                child.wait().await
            }
        };
        // Same orphan reap as a normal exit, limited to the grace still left.
        reap_lingering_group(pid, KILL_GRACE.saturating_sub(started.elapsed())).await;
        guard.disarm();
        status
            .map(|status| status.code())
            .map_err(|error| format!("failed to wait for plugin: {error}"))
    }
    #[cfg(not(unix))]
    {
        guard.disarm();
        let _ = pid;
        child
            .wait()
            .await
            .map(|status| status.code())
            .map_err(|error| format!("failed to wait for plugin: {error}"))
    }
}
