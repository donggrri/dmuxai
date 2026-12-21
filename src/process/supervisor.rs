//! Shared runner process supervisor (PR-5).
//!
//! Spawns runner children in isolated process groups, watches their stdout/stderr
//! with idle and total timeout watchdogs, drains stderr without blocking, and ensures
//! clean group termination.

use std::time::Duration;

#[cfg(unix)]
pub use tokio::process::ChildStdin;

/// Signal to send to a process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupSignal {
    Term,
    Kill,
    Int,
}

/// Identifier for the owner of a supervised process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupOwner(pub u64);

impl GroupOwner {
    pub const DEFAULT: GroupOwner = GroupOwner(0);
}

/// Options for configuring a spawned child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChildOptions {
    /// Whether to configure `PR_SET_PDEATHSIG` on Linux so the child receives `SIGTERM`
    /// when the supervisor dies. Default is `true`.
    pub parent_death_signal: bool,
}

impl Default for ChildOptions {
    fn default() -> Self {
        Self {
            parent_death_signal: true,
        }
    }
}

/// Configuration for child process supervision and watchdogs.
#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub label: String,
    pub idle_timeout: Option<Duration>,
    pub total_timeout: Option<Duration>,
    pub stderr_tail_bytes: usize,
    pub term_grace: Duration,
    pub stderr_drain_grace: Duration,
    pub child_options: ChildOptions,
    pub owner: GroupOwner,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            label: String::new(),
            idle_timeout: None,
            total_timeout: None,
            stderr_tail_bytes: 64 * 1024,
            term_grace: Duration::from_secs(2),
            stderr_drain_grace: Duration::from_secs(2),
            child_options: ChildOptions::default(),
            owner: GroupOwner::DEFAULT,
        }
    }
}

impl SupervisorConfig {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }
}

/// Event yielded by line-oriented stdout streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineEvent {
    Line(String),
    Eof,
    Idle(Duration),
    Timeout(Duration),
    Tick,
}

/// Formats the standard idle watchdog error message.
pub fn idle_error_message(label: &str, secs: u64) -> String {
    format!(
        "{label} produced no output for {secs}s; the provider may be stuck (for example a usage limit). Check the provider, or raise idle_timeout_secs (0 disables it)."
    )
}

/// Formats the standard total timeout error message.
pub fn timeout_error_message(label: &str, secs: u64) -> String {
    format!("{label} timed out after {secs}s")
}

/// Returns the last `max_lines` non-empty lines of a stderr tail string, joined with `" | "`.
pub fn tail_lines(tail: &str, max_lines: usize) -> String {
    if max_lines == 0 {
        return String::new();
    }
    let lines: Vec<&str> = tail.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join(" | ")
}

#[cfg(unix)]
static LIVE_GROUPS: std::sync::Mutex<std::collections::BTreeMap<u32, GroupOwner>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(unix)]
fn register_group(pgid: u32, owner: GroupOwner) {
    if pgid > 1 {
        let mut groups = LIVE_GROUPS.lock().unwrap_or_else(|e| e.into_inner());
        groups.insert(pgid, owner);
    }
}

#[cfg(unix)]
fn unregister_group(pgid: u32) {
    let mut groups = LIVE_GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    groups.remove(&pgid);
}

/// Returns the process group IDs of all currently live supervised children.
#[cfg(unix)]
pub fn live_groups() -> Vec<u32> {
    let groups = LIVE_GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    groups.keys().copied().collect()
}

/// Returns the process group IDs of all currently live supervised children belonging to `owner`.
#[cfg(unix)]
pub fn live_groups_of(owner: GroupOwner) -> Vec<u32> {
    let groups = LIVE_GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    groups
        .iter()
        .filter_map(|(&pgid, &o)| if o == owner { Some(pgid) } else { None })
        .collect()
}

#[cfg(unix)]
fn stop_groups(groups: Vec<u32>, grace: Duration) {
    for &pgid in &groups {
        signal_group(pgid, GroupSignal::Term);
    }

    if !grace.is_zero() {
        let start = std::time::Instant::now();
        let poll_interval = Duration::from_millis(20);
        while start.elapsed() < grace {
            let any_alive = groups.iter().any(|&pgid| is_process_alive(pgid));
            if !any_alive {
                break;
            }
            std::thread::sleep(poll_interval.min(grace.saturating_sub(start.elapsed())));
        }
    }

    for &pgid in &groups {
        if is_process_alive(pgid) {
            signal_group(pgid, GroupSignal::Kill);
        }
    }
}

/// Signals every registered process group with `SIGTERM`, waits up to `grace`
/// for group leaders to exit, then sends `SIGKILL` to groups whose leader is still alive.
#[cfg(unix)]
pub fn stop_all_live_groups(grace: Duration) {
    stop_groups(live_groups(), grace);
}

/// Signals registered process groups belonging to `owner` with `SIGTERM`, waits up to `grace`
/// for group leaders to exit, then sends `SIGKILL` to groups whose leader is still alive.
#[cfg(unix)]
pub fn stop_live_groups_of(owner: GroupOwner, grace: Duration) {
    stop_groups(live_groups_of(owner), grace);
}

#[cfg(unix)]
fn is_process_alive(pid: u32) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: libc::kill with signal 0 checks for process existence without sending a signal.
    let res = unsafe { libc::kill(pid as i32, 0) };
    if res == 0 {
        #[cfg(target_os = "linux")]
        if let Ok(content) = std::fs::read_to_string(format!("/proc/{pid}/status"))
            && content.lines().any(|l| l.starts_with("State:\tZ"))
        {
            return false;
        }
        true
    } else {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        errno != libc::ESRCH
    }
}

/// Sends a signal to a process group via `libc::killpg`.
///
/// Returns `false` and does nothing when `pgid` is 0 or 1, exceeds `i32::MAX`,
/// or equals the supervisor's own process group (`libc::getpgrp()`).
/// Returns `true` when `libc::killpg` returns 0.
#[cfg(unix)]
pub fn signal_group(pgid: u32, signal: GroupSignal) -> bool {
    if pgid <= 1 || pgid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: libc::getpgrp is an async-signal-safe POSIX function that gets the caller process group.
    let own_pgid = unsafe { libc::getpgrp() };
    if pgid as i32 == own_pgid {
        return false;
    }

    let sig = match signal {
        GroupSignal::Term => libc::SIGTERM,
        GroupSignal::Kill => libc::SIGKILL,
        GroupSignal::Int => libc::SIGINT,
    };

    // SAFETY: libc::killpg sends the signal to the specified process group.
    // We validated pgid > 1, pgid <= i32::MAX, and pgid != own_pgid, preventing accidental suicide
    // or broadcast signaling across the system.
    let res = unsafe { libc::killpg(pgid as i32, sig) };
    res == 0
}

/// Returns `true` if any process in the process group `pgid` is still alive.
#[cfg(unix)]
pub fn group_alive(pgid: u32) -> bool {
    if pgid <= 1 || pgid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: getpgrp returns caller process group.
    let own_pgid = unsafe { libc::getpgrp() };
    if pgid as i32 == own_pgid {
        return false;
    }
    // SAFETY: killpg with signal 0 probes for any live process in the group.
    unsafe { libc::killpg(pgid as i32, 0) == 0 }
}

/// Signals a process group with `SIGTERM`, waits up to `grace` polling every 25 ms
/// until no process remains in the group, then escalates with `SIGKILL`.
///
/// Returns immediately without waiting if `signal_group(pgid, GroupSignal::Term)`
/// returns `false` (e.g. invalid `pgid`, own process group, or group already gone).
#[cfg(unix)]
pub async fn terminate_group(pgid: u32, grace: Duration) {
    if !signal_group(pgid, GroupSignal::Term) {
        return;
    }
    let deadline = std::time::Instant::now() + grace;
    while std::time::Instant::now() < deadline {
        if !group_alive(pgid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = signal_group(pgid, GroupSignal::Kill);
}

/// Recorded process entry in a process tree snapshot.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub pgid: u32,
    pub start_time: u64,
}

/// Snapshot of a process tree rooted at `root_pgid`.
#[cfg(unix)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeSnapshot {
    pub root_pgid: u32,
    pub processes: Vec<ProcessEntry>,
}

#[cfg(all(unix, target_os = "linux"))]
fn read_proc_stat(pid: u32) -> Option<(u32, u32, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let rest = &stat[rparen + 1..];
    let mut fields = rest.split_whitespace();
    // field 3: state
    let _state = fields.next()?;
    // field 4: ppid
    let ppid: u32 = fields.next()?.parse().ok()?;
    // field 5: pgid
    let pgid: u32 = fields.next()?.parse().ok()?;
    // fields 6..=21: 16 items
    for _ in 6..=21 {
        fields.next()?;
    }
    // field 22: starttime
    let start_time: u64 = fields.next()?.parse().ok()?;
    Some((ppid, pgid, start_time))
}

#[cfg(all(unix, target_os = "linux"))]
fn process_start_time(pid: u32) -> Option<u64> {
    read_proc_stat(pid).map(|(_, _, start_time)| start_time)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

/// Walks `/proc` once and collects every live process that is a descendant
/// (transitively via ppid) of the process `root_pgid` OR is a member of process group `root_pgid`.
///
/// Never includes our own pid, pid 0/1, or anything in our own process group (`libc::getpgrp()`).
#[cfg(unix)]
pub fn snapshot_tree(root_pgid: u32) -> TreeSnapshot {
    if root_pgid <= 1 || root_pgid > i32::MAX as u32 {
        return TreeSnapshot {
            root_pgid,
            processes: Vec::new(),
        };
    }

    // SAFETY: getpid and getpgrp are async-signal-safe POSIX calls.
    let own_pid = unsafe { libc::getpid() as u32 };
    let own_pgid = unsafe { libc::getpgrp() as u32 };

    if root_pgid == own_pgid {
        return TreeSnapshot {
            root_pgid,
            processes: Vec::new(),
        };
    }

    #[cfg(target_os = "linux")]
    {
        use std::collections::{HashMap, HashSet};

        struct RawProc {
            pid: u32,
            pgid: u32,
            start_time: u64,
        }

        let mut all_procs = HashMap::new();
        let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();

        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some(name_str) = file_name.to_str() else {
                    continue;
                };
                let Ok(pid) = name_str.parse::<u32>() else {
                    continue;
                };
                if pid <= 1 || pid > i32::MAX as u32 || pid == own_pid {
                    continue;
                }
                if let Some((ppid, pgid, start_time)) = read_proc_stat(pid) {
                    if pgid == own_pgid {
                        continue;
                    }
                    all_procs.insert(
                        pid,
                        RawProc {
                            pid,
                            pgid,
                            start_time,
                        },
                    );
                    children_map.entry(ppid).or_default().push(pid);
                }
            }
        }

        // Descendant traversal starting from root_pgid
        let mut matching_pids = HashSet::new();
        let mut stack = vec![root_pgid];

        // Also check if root_pgid itself is in all_procs
        if all_procs.contains_key(&root_pgid) {
            matching_pids.insert(root_pgid);
        }

        while let Some(parent) = stack.pop() {
            if let Some(children) = children_map.get(&parent) {
                for &child_pid in children {
                    if matching_pids.insert(child_pid) {
                        stack.push(child_pid);
                    }
                }
            }
        }

        // Also include any process whose pgid == root_pgid
        for (&pid, proc_info) in &all_procs {
            if proc_info.pgid == root_pgid {
                matching_pids.insert(pid);
            }
        }

        let mut processes = Vec::new();
        for &pid in &matching_pids {
            if let Some(p) = all_procs.get(&pid) {
                processes.push(ProcessEntry {
                    pid: p.pid,
                    pgid: p.pgid,
                    start_time: p.start_time,
                });
            }
        }

        TreeSnapshot {
            root_pgid,
            processes,
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        TreeSnapshot {
            root_pgid,
            processes: Vec::new(),
        }
    }
}

/// Terminates an escaped descendant or process group according to `snapshot`.
///
/// Signals `root_pgid` and any escaped descendant processes / process groups
/// (e.g. processes detached via `setsid`), polling every 25ms up to `grace`
/// before escalating to `SIGKILL`.
#[cfg(unix)]
pub async fn terminate_snapshot(snapshot: &TreeSnapshot, root_pgid: u32, grace: Duration) {
    if root_pgid <= 1 || root_pgid > i32::MAX as u32 {
        return;
    }
    // SAFETY: getpgrp returns caller process group.
    let own_pgid = unsafe { libc::getpgrp() as u32 };
    if root_pgid == own_pgid {
        return;
    }

    use std::collections::{HashMap, HashSet};

    let snapshot_pids: HashSet<u32> = snapshot.processes.iter().map(|p| p.pid).collect();
    let mut escaped_groups: HashSet<u32> = HashSet::new();
    let mut escaped_single_pids: HashMap<u32, u64> = HashMap::new();

    for p in &snapshot.processes {
        if p.pgid != root_pgid && p.pgid > 1 && p.pgid <= i32::MAX as u32 && p.pgid != own_pgid {
            if snapshot_pids.contains(&p.pgid) {
                escaped_groups.insert(p.pgid);
            } else if p.pid > 1 && p.pid <= i32::MAX as u32 && p.pid != own_pgid {
                escaped_single_pids.insert(p.pid, p.start_time);
            }
        }
    }

    let signal_all = |sig: GroupSignal| {
        signal_group(root_pgid, sig);
        for &pgid in &escaped_groups {
            signal_group(pgid, sig);
        }
        for (&pid, &expected_start) in &escaped_single_pids {
            #[cfg(target_os = "linux")]
            if process_start_time(pid) != Some(expected_start) {
                continue;
            }
            #[cfg(not(target_os = "linux"))]
            let _ = expected_start;

            let lsig = match sig {
                GroupSignal::Term => libc::SIGTERM,
                GroupSignal::Kill => libc::SIGKILL,
                GroupSignal::Int => libc::SIGINT,
            };
            // SAFETY: pid has been validated to be > 1, <= i32::MAX, != own_pgid,
            // and start_time matches on Linux.
            unsafe {
                libc::kill(pid as i32, lsig);
            }
        }
    };

    let check_any_alive = || -> bool {
        if group_alive(root_pgid) {
            return true;
        }
        for &pgid in &escaped_groups {
            if group_alive(pgid) {
                return true;
            }
        }
        for (&pid, &expected_start) in &escaped_single_pids {
            #[cfg(target_os = "linux")]
            if process_start_time(pid) != Some(expected_start) {
                continue;
            }
            #[cfg(not(target_os = "linux"))]
            let _ = expected_start;

            if is_process_alive(pid) {
                return true;
            }
        }
        false
    };

    signal_all(GroupSignal::Term);

    let deadline = std::time::Instant::now() + grace;
    while std::time::Instant::now() < deadline {
        if !check_any_alive() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    if check_any_alive() {
        signal_all(GroupSignal::Kill);
    }
}

/// Takes a snapshot of the process tree rooted at `root_pgid` while the root
/// is still alive, then terminates the snapshot using `terminate_snapshot`.
#[cfg(unix)]
pub async fn terminate_tree(root_pgid: u32, grace: Duration) {
    let snapshot = snapshot_tree(root_pgid);
    terminate_snapshot(&snapshot, root_pgid, grace).await;
}

/// Guard that keeps a runner's process group registered in the live-group registry
/// for as long as it is alive. Runners that keep their own `tokio::process::Child`
/// (agy, cursor legacy, ACP) register on spawn and unregister on drop.
#[cfg(unix)]
pub struct GroupGuard(u32);

#[cfg(unix)]
impl GroupGuard {
    pub fn register(pgid: u32) -> Self {
        Self::register_for(pgid, GroupOwner::DEFAULT)
    }

    pub fn register_for(pgid: u32, owner: GroupOwner) -> Self {
        register_group(pgid, owner);
        Self(pgid)
    }
}

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        unregister_group(self.0);
    }
}

/// Configures a Tokio process command for supervised execution:
/// puts the child into its own process group (`process_group(0)`, so child pgid == child pid),
/// sets `kill_on_drop(true)`, and on Linux when `opts.parent_death_signal` is enabled,
/// installs a `pre_exec` hook that calls `libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM)`
/// and verifies the parent process is still alive.
///
/// **Important:** Spawn commands configured with `parent_death_signal` from an async task,
/// NOT from `tokio::task::spawn_blocking` (PDEATHSIG fires when the spawning thread exits).
#[cfg(unix)]
pub fn configure_child(cmd: &mut tokio::process::Command, opts: &ChildOptions) {
    cmd.process_group(0);
    cmd.kill_on_drop(true);

    #[cfg(target_os = "linux")]
    if opts.parent_death_signal {
        use std::os::unix::process::CommandExt;

        // SAFETY: libc::getpid is an async-signal-safe POSIX call that returns the calling PID.
        let parent_pid = unsafe { libc::getpid() };

        // SAFETY: pre_exec runs between fork and exec in the child process.
        // We only invoke async-signal-safe functions (prctl, getppid, _exit) without
        // memory allocations or locking.
        unsafe {
            cmd.as_std_mut().pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    libc::_exit(1);
                }
                if libc::getppid() != parent_pid {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
}

/// A supervised runner process owning the child, stdout reader, and stderr drain buffer.
#[cfg(unix)]
pub struct Supervised {
    child: tokio::process::Child,
    pgid: u32,
    reader: tokio::io::BufReader<tokio::process::ChildStdout>,
    line_buf: Vec<u8>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    stderr_abort: tokio::task::AbortHandle,
    stderr_tail_buf: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<u8>>>,
    config: SupervisorConfig,
    spawn_time: std::time::Instant,
    last_activity: std::time::Instant,
    leader_exit_status: Option<std::process::ExitStatus>,
    reaped_status: Option<std::process::ExitStatus>,
}

#[cfg(unix)]
impl Supervised {
    /// Returns the process group ID of the child.
    pub fn pgid(&self) -> u32 {
        self.pgid
    }

    /// Returns the process ID of the child leader, if still available from Tokio.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// Takes the child's stdin handle if it was configured as piped.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    /// Reads the next stdout line or watchdog event.
    ///
    /// Yields `LineEvent::Idle` if no line arrives within `idle_timeout` since spawn
    /// or since the last line. Each line resets the idle timer.
    /// Yields `LineEvent::Timeout` if the child's total lifetime exceeds `total_timeout`.
    pub async fn next_line(&mut self) -> std::io::Result<LineEvent> {
        self.next_line_internal(None).await
    }

    /// Reads the next stdout line, watchdog event, or tick event.
    ///
    /// Behaves exactly like `next_line` but yields `LineEvent::Tick` if no line, exit,
    /// or timeout event occurs within `tick`. Partially read line bytes are preserved
    /// across ticks without loss.
    pub async fn next_line_with_tick(
        &mut self,
        tick: std::time::Duration,
    ) -> std::io::Result<LineEvent> {
        self.next_line_internal(Some(tick)).await
    }

    async fn next_line_internal(
        &mut self,
        tick: Option<std::time::Duration>,
    ) -> std::io::Result<LineEvent> {
        let now = std::time::Instant::now();

        if let Some(dur) = self.config.total_timeout
            && now >= self.spawn_time + dur
        {
            return Ok(LineEvent::Timeout(dur));
        }

        if let Some(dur) = self.config.idle_timeout
            && now >= self.last_activity + dur
        {
            return Ok(LineEvent::Idle(dur));
        }

        if self.leader_exit_status.is_none()
            && let Ok(Some(st)) = self.child.try_wait()
        {
            self.leader_exit_status = Some(st);
        }

        if self.leader_exit_status.is_some() && !self.has_unread_stdout() {
            return Ok(LineEvent::Eof);
        }

        let total_sleep = async {
            match self.config.total_timeout {
                Some(dur) => {
                    tokio::time::sleep_until((self.spawn_time + dur).into()).await;
                    dur
                }
                None => std::future::pending().await,
            }
        };
        let idle_sleep = async {
            match self.config.idle_timeout {
                Some(dur) => {
                    tokio::time::sleep_until((self.last_activity + dur).into()).await;
                    dur
                }
                None => std::future::pending().await,
            }
        };
        let tick_sleep = async {
            match tick {
                Some(dur) => {
                    tokio::time::sleep(dur).await;
                }
                None => std::future::pending().await,
            }
        };

        tokio::select! {
            biased;
            dur = total_sleep => Ok(LineEvent::Timeout(dur)),
            dur = idle_sleep => Ok(LineEvent::Idle(dur)),
            res = read_one_line(&mut self.reader, &mut self.line_buf) => {
                self.handle_line_read(res)
            }
            child_res = self.child.wait() => {
                let st = match child_res {
                    Ok(s) => s,
                    Err(_) => exit_status_from_raw(0),
                };
                self.leader_exit_status = Some(st);
                if self.has_unread_stdout() {
                    let res = read_one_line(&mut self.reader, &mut self.line_buf).await;
                    self.handle_line_read(res)
                } else {
                    Ok(LineEvent::Eof)
                }
            }
            _ = tick_sleep => Ok(LineEvent::Tick),
        }
    }

    fn has_unread_stdout(&self) -> bool {
        if !self.line_buf.is_empty() {
            return true;
        }
        if !self.reader.buffer().is_empty() {
            return true;
        }
        use std::os::unix::io::AsRawFd;
        let fd = self.reader.get_ref().as_raw_fd();
        let mut bytes: libc::c_int = 0;
        // SAFETY: FIONREAD is a standard POSIX query on pipes returning readable byte count.
        if unsafe { libc::ioctl(fd, libc::FIONREAD, &mut bytes) } == 0 {
            bytes > 0
        } else {
            false
        }
    }

    fn handle_line_read(&mut self, res: std::io::Result<usize>) -> std::io::Result<LineEvent> {
        let n = res?;
        if n == 0 && self.line_buf.is_empty() {
            return Ok(LineEvent::Eof);
        }
        if self.line_buf.ends_with(b"\n") {
            self.line_buf.pop();
            if self.line_buf.ends_with(b"\r") {
                self.line_buf.pop();
            }
        }
        let bytes = std::mem::take(&mut self.line_buf);
        let line = String::from_utf8_lossy(&bytes).into_owned();
        self.last_activity = std::time::Instant::now();
        Ok(LineEvent::Line(line))
    }

    /// Waits up to `timeout` for the leader process to exit on its own without sending signals.
    ///
    /// Records the status in `leader_exit_status` upon exit so that subsequent calls to
    /// [`stop`](Self::stop) or [`finish`](Self::finish) reuse it without waiting.
    /// Returns `None` if the child does not exit before `timeout` elapses.
    pub async fn wait_exit(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        if let Some(status) = self.reaped_status {
            return Some(status);
        }
        if let Some(status) = self.leader_exit_status {
            return Some(status);
        }
        match tokio::time::timeout(timeout, self.child.wait()).await {
            Ok(Ok(st)) => {
                self.leader_exit_status = Some(st);
                Some(st)
            }
            _ => None,
        }
    }

    /// Stops the child process group: sends `SIGTERM` to the group, waits up to `term_grace`
    /// for the child leader, then escalates with `SIGKILL` to the group and kills the leader,
    /// then reaps. Idempotent.
    pub async fn stop(&mut self) -> std::process::ExitStatus {
        if let Some(status) = self.reaped_status {
            return status;
        }

        signal_group(self.pgid, GroupSignal::Term);

        let status = if let Some(st) = self.leader_exit_status {
            st
        } else {
            let wait_res = tokio::time::timeout(self.config.term_grace, self.child.wait()).await;
            match wait_res {
                Ok(Ok(st)) => st,
                _ => {
                    signal_group(self.pgid, GroupSignal::Kill);
                    let _ = self.child.start_kill();
                    match self.child.wait().await {
                        Ok(st) => st,
                        Err(_) => exit_status_from_raw(0),
                    }
                }
            }
        };

        // Leader reaped: if a grandchild ignored SIGTERM, escalate to SIGKILL.
        if group_alive(self.pgid) {
            let start = std::time::Instant::now();
            let poll = Duration::from_millis(20);
            while start.elapsed() < self.config.term_grace && group_alive(self.pgid) {
                tokio::time::sleep(
                    poll.min(self.config.term_grace.saturating_sub(start.elapsed())),
                )
                .await;
            }
            if group_alive(self.pgid) {
                signal_group(self.pgid, GroupSignal::Kill);
                let _ = self.child.start_kill();
            }
        }

        unregister_group(self.pgid);
        self.reaped_status = Some(status);
        status
    }

    /// Waits up to `exit_grace` for the leader to exit on its own, then always sends `SIGTERM`
    /// to the group to reap leftovers (grandchildren holding stdout/stderr), then escalates like `stop`.
    pub async fn finish(&mut self, exit_grace: Duration) -> std::process::ExitStatus {
        if let Some(status) = self.reaped_status {
            return status;
        }

        let leader_status = if let Some(st) = self.leader_exit_status {
            Some(st)
        } else {
            match tokio::time::timeout(exit_grace, self.child.wait()).await {
                Ok(Ok(st)) => Some(st),
                _ => None,
            }
        };

        signal_group(self.pgid, GroupSignal::Term);

        let status = if let Some(st) = leader_status {
            st
        } else {
            match tokio::time::timeout(self.config.term_grace, self.child.wait()).await {
                Ok(Ok(st)) => st,
                _ => {
                    signal_group(self.pgid, GroupSignal::Kill);
                    let _ = self.child.start_kill();
                    match self.child.wait().await {
                        Ok(st) => st,
                        Err(_) => exit_status_from_raw(0),
                    }
                }
            }
        };

        // Leader reaped: if a grandchild ignored SIGTERM, wait up to term_grace then SIGKILL.
        if group_alive(self.pgid) {
            let start = std::time::Instant::now();
            let poll = Duration::from_millis(20);
            while start.elapsed() < self.config.term_grace && group_alive(self.pgid) {
                tokio::time::sleep(
                    poll.min(self.config.term_grace.saturating_sub(start.elapsed())),
                )
                .await;
            }
            if group_alive(self.pgid) {
                signal_group(self.pgid, GroupSignal::Kill);
                let _ = self.child.start_kill();
            }
        }

        unregister_group(self.pgid);
        self.reaped_status = Some(status);
        status
    }

    /// Current stderr tail without waiting for the drain task to finish.
    pub fn stderr_snapshot(&self) -> String {
        let buf = self
            .stderr_tail_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (s1, s2) = buf.as_slices();
        let mut bytes = Vec::with_capacity(buf.len());
        bytes.extend_from_slice(s1);
        bytes.extend_from_slice(s2);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Waits at most `stderr_drain_grace` for the stderr drain task to complete,
    /// and returns the lossy UTF-8 tail string.
    pub async fn stderr_tail(&mut self) -> String {
        if let Some(mut task) = self.stderr_task.take() {
            let _ = tokio::time::timeout(self.config.stderr_drain_grace, &mut task).await;
        }
        let buf = self
            .stderr_tail_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (s1, s2) = buf.as_slices();
        let mut bytes = Vec::with_capacity(buf.len());
        bytes.extend_from_slice(s1);
        bytes.extend_from_slice(s2);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(unix)]
impl Drop for Supervised {
    fn drop(&mut self) {
        if self.reaped_status.is_none() {
            signal_group(self.pgid, GroupSignal::Term);
            signal_group(self.pgid, GroupSignal::Kill);
            let _ = self.child.start_kill();
            unregister_group(self.pgid);
        }
        self.stderr_abort.abort();
    }
}

async fn read_one_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<usize> {
    use tokio::io::AsyncBufReadExt;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(buf.len());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos + 1);
            return Ok(buf.len());
        } else {
            let len = available.len();
            buf.extend_from_slice(available);
            reader.consume(len);
        }
    }
}

/// Wraps an already-spawned child process into a [`Supervised`] handle.
///
/// The child must have been configured with [`configure_child`] and spawned with
/// piped `stdout` and `stderr` handles. Registers the process group in the
/// live-group registry, starts the non-blocking stderr drain task, and initializes
/// watchdog timers.
#[cfg(unix)]
pub fn adopt(
    mut child: tokio::process::Child,
    config: SupervisorConfig,
) -> std::io::Result<Supervised> {
    let pid = child
        .id()
        .ok_or_else(|| std::io::Error::other("spawned child did not return a pid"))?;
    let pgid = pid;
    register_group(pgid, config.owner);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("failed to capture child stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("failed to capture child stderr"))?;

    let tail_limit = config.stderr_tail_bytes;
    let stderr_tail_buf = std::sync::Arc::new(std::sync::Mutex::new(
        std::collections::VecDeque::with_capacity(tail_limit.min(64 * 1024)),
    ));
    let buf_clone = std::sync::Arc::clone(&stderr_tail_buf);

    let stderr_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut chunk = [0u8; 8192];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tail_limit > 0 {
                        let to_add = &chunk[..n];
                        let mut buf = buf_clone.lock().unwrap_or_else(|e| e.into_inner());
                        if to_add.len() >= tail_limit {
                            buf.clear();
                            buf.extend(&to_add[to_add.len() - tail_limit..]);
                        } else {
                            let overflow = (buf.len() + to_add.len()).saturating_sub(tail_limit);
                            for _ in 0..overflow {
                                buf.pop_front();
                            }
                            buf.extend(to_add);
                        }
                    }
                }
            }
        }
    });

    let stderr_abort = stderr_task.abort_handle();
    let now = std::time::Instant::now();
    Ok(Supervised {
        child,
        pgid,
        reader: tokio::io::BufReader::new(stdout),
        line_buf: Vec::new(),
        stderr_task: Some(stderr_task),
        stderr_abort,
        stderr_tail_buf,
        config,
        spawn_time: now,
        last_activity: now,
        leader_exit_status: None,
        reaped_status: None,
    })
}

/// Spawns a supervised child process with isolated process group, piped stdout/stderr,
/// and background stderr draining.
#[cfg(unix)]
pub fn spawn(
    mut cmd: tokio::process::Command,
    config: SupervisorConfig,
) -> std::io::Result<Supervised> {
    configure_child(&mut cmd, &config.child_options);
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let child = cmd.spawn()?;
    adopt(child, config)
}

#[cfg(unix)]
fn exit_status_from_raw(code: i32) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(code)
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Instant;

    use super::*;

    async fn wait_pid_gone(pid: u32, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            // SAFETY: libc::kill with signal 0 checks process existence.
            let res = unsafe { libc::kill(pid as i32, 0) };
            if res != 0 {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                if err == libc::ESRCH {
                    return true;
                }
            } else {
                #[cfg(target_os = "linux")]
                if let Ok(content) = std::fs::read_to_string(format!("/proc/{pid}/status"))
                    && content.lines().any(|l| l.starts_with("State:\tZ"))
                {
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // SAFETY: final existence check.
        if unsafe { libc::kill(pid as i32, 0) != 0 }
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        #[cfg(target_os = "linux")]
        if let Ok(content) = std::fs::read_to_string(format!("/proc/{pid}/status"))
            && content.lines().any(|l| l.starts_with("State:\tZ"))
        {
            return true;
        }
        false
    }

    #[tokio::test]
    async fn tc_1779_signal_group_refuses_zero_one_and_own_group() {
        assert!(!signal_group(0, GroupSignal::Term));
        assert!(!signal_group(0, GroupSignal::Kill));
        assert!(!signal_group(0, GroupSignal::Int));
        assert!(!signal_group(1, GroupSignal::Term));
        assert!(!signal_group(1, GroupSignal::Kill));
        assert!(!signal_group(1, GroupSignal::Int));

        // SAFETY: getpgrp returns current process group.
        let own_pgid = unsafe { libc::getpgrp() } as u32;
        assert!(!signal_group(own_pgid, GroupSignal::Term));
        assert!(!signal_group(own_pgid, GroupSignal::Kill));
        assert!(!signal_group(own_pgid, GroupSignal::Int));
    }

    #[tokio::test]
    async fn tc_1780_spawn_puts_child_in_own_group_and_registers_it() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "sleep 30"]);
        let config = SupervisorConfig::new("tc_1780");
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        let child_pid = supervised.pid().expect("pid exists");
        let pgid = supervised.pgid();
        assert_eq!(pgid, child_pid);

        // SAFETY: getpgrp returns caller process group.
        let our_pgrp = unsafe { libc::getpgrp() } as u32;
        assert_ne!(pgid, our_pgrp);

        assert!(live_groups().contains(&pgid));

        let _status = supervised.stop().await;
        assert!(!live_groups().contains(&pgid));
        assert!(wait_pid_gone(child_pid, Duration::from_secs(3)).await);
    }

    #[tokio::test]
    async fn tc_1781_next_line_streams_lines_then_eof() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "echo hello; echo world"]);
        let config = SupervisorConfig::new("tc_1781");
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        match supervised.next_line().await.expect("line 1") {
            LineEvent::Line(l) => assert_eq!(l, "hello"),
            other => panic!("expected Line, got {:?}", other),
        }
        match supervised.next_line().await.expect("line 2") {
            LineEvent::Line(l) => assert_eq!(l, "world"),
            other => panic!("expected Line, got {:?}", other),
        }
        match supervised.next_line().await.expect("eof") {
            LineEvent::Eof => {}
            other => panic!("expected Eof, got {:?}", other),
        }

        supervised.stop().await;
    }

    #[tokio::test]
    async fn tc_1782_idle_watchdog_fires_for_silent_child() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "sleep 30"]);
        let mut config = SupervisorConfig::new("tc_1782");
        config.idle_timeout = Some(Duration::from_secs(1));
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");
        let pid = supervised.pid().expect("pid exists");

        let start = Instant::now();
        let event = tokio::time::timeout(Duration::from_secs(5), supervised.next_line())
            .await
            .expect("did not timeout before 5s")
            .expect("next_line io ok");

        match event {
            LineEvent::Idle(d) => assert_eq!(d, Duration::from_secs(1)),
            other => panic!("expected Idle(1s), got {:?}", other),
        }
        assert!(start.elapsed() >= Duration::from_millis(900));

        let _status = supervised.stop().await;
        assert!(wait_pid_gone(pid, Duration::from_secs(3)).await);
    }

    #[tokio::test]
    async fn tc_1783_each_line_resets_idle_timer() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args([
            "-c",
            "for i in 1 2 3 4 5; do sleep 0.3; echo \"line $i\"; done",
        ]);
        let mut config = SupervisorConfig::new("tc_1783");
        config.idle_timeout = Some(Duration::from_secs(1));
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        for i in 1..=5 {
            match supervised.next_line().await.expect("read line") {
                LineEvent::Line(l) => assert_eq!(l, format!("line {i}")),
                other => panic!("expected Line, got {:?}", other),
            }
        }
        match supervised.next_line().await.expect("read eof") {
            LineEvent::Eof => {}
            other => panic!("expected Eof, got {:?}", other),
        }

        supervised.stop().await;
    }

    #[tokio::test]
    async fn tc_1784_total_timeout_fires() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "while true; do echo ping; sleep 0.2; done"]);
        let mut config = SupervisorConfig::new("tc_1784");
        config.idle_timeout = Some(Duration::from_secs(5));
        config.total_timeout = Some(Duration::from_secs(1));
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        let mut got_timeout = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            match supervised.next_line().await.expect("read event") {
                LineEvent::Line(l) => assert_eq!(l, "ping"),
                LineEvent::Timeout(d) => {
                    assert_eq!(d, Duration::from_secs(1));
                    got_timeout = true;
                    break;
                }
                LineEvent::Idle(_) => panic!("unexpected Idle event"),
                LineEvent::Eof => panic!("unexpected Eof"),
                LineEvent::Tick => panic!("unexpected Tick event"),
            }
        }
        assert!(got_timeout, "expected LineEvent::Timeout");

        supervised.stop().await;
    }

    #[tokio::test]
    async fn tc_1785_finish_reaps_grandchild_holding_stdout() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let pid_file = tmp.path().join("child.pid");
        let pid_path_str = pid_file.to_str().expect("valid path");

        let mut cmd = tokio::process::Command::new("sh");
        cmd.args([
            "-c",
            &format!("sleep 30 & echo $! > '{pid_path_str}'; echo done"),
        ]);
        let config = SupervisorConfig::new("tc_1785");
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        match supervised.next_line().await.expect("read done") {
            LineEvent::Line(l) => assert_eq!(l, "done"),
            other => panic!("expected Line(done), got {:?}", other),
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut grandchild_pid = None;
        while Instant::now() < deadline {
            if let Ok(content) = std::fs::read_to_string(&pid_file) {
                let trimmed = content.trim();
                if let Ok(pid) = trimmed.parse::<u32>() {
                    grandchild_pid = Some(pid);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let grandchild_pid = grandchild_pid.expect("grandchild pid file was not written in time");

        let start = Instant::now();
        let _status = supervised.finish(Duration::from_millis(500)).await;
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(6),
            "finish took too long: {elapsed:?}"
        );

        assert!(
            wait_pid_gone(grandchild_pid, Duration::from_secs(5)).await,
            "grandchild pid {grandchild_pid} should be gone"
        );
    }

    #[tokio::test]
    async fn tc_1786_stderr_tail_keeps_last_bytes() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args([
            "-c",
            "head -c 204800 /dev/zero | tr '\\0' 'x' >&2; printf 'TAIL-MARK' >&2; echo done",
        ]);
        let mut config = SupervisorConfig::new("tc_1786");
        config.stderr_tail_bytes = 1024;
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        match supervised.next_line().await.expect("read done") {
            LineEvent::Line(l) => assert_eq!(l, "done"),
            other => panic!("expected Line(done), got {:?}", other),
        }

        let _status = tokio::time::timeout(
            Duration::from_secs(5),
            supervised.finish(Duration::from_millis(500)),
        )
        .await
        .expect("finish did not hang (child was not blocked)");

        let tail = supervised.stderr_tail().await;
        assert!(tail.len() <= 1024, "tail len {} > 1024", tail.len());
        assert!(
            tail.ends_with("TAIL-MARK"),
            "tail should end with TAIL-MARK, got: {:?}",
            &tail[tail.len().saturating_sub(20)..]
        );
    }

    #[tokio::test]
    async fn tc_1787_stop_escalates_to_kill() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "trap '' TERM; echo ready; sleep 30"]);
        let mut config = SupervisorConfig::new("tc_1787");
        config.term_grace = Duration::from_millis(300);
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");
        let pid = supervised.pid().expect("pid exists");

        match supervised.next_line().await.expect("ready") {
            LineEvent::Line(l) => assert_eq!(l, "ready"),
            other => panic!("expected Line(ready), got {:?}", other),
        }

        let start = Instant::now();
        let _status = tokio::time::timeout(Duration::from_secs(5), supervised.stop())
            .await
            .expect("stop within 5 s");
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(250),
            "stop returned too quickly: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "stop took too long: {elapsed:?}"
        );

        assert!(wait_pid_gone(pid, Duration::from_secs(3)).await);
    }

    #[tokio::test]
    async fn tc_1788_drop_kills_group() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "sleep 30"]);
        let config = SupervisorConfig::new("tc_1788");
        let supervised = spawn(cmd, config).expect("spawn succeeds");
        let pid = supervised.pid().expect("pid exists");
        let pgid = supervised.pgid();

        assert!(live_groups().contains(&pgid));

        drop(supervised);

        assert!(wait_pid_gone(pid, Duration::from_secs(3)).await);
        assert!(!live_groups().contains(&pgid));
    }

    #[tokio::test]
    async fn tc_1789_child_options_parent_death_signal_spawns() {
        let mut cmd_true = tokio::process::Command::new("sh");
        cmd_true.args(["-c", "echo hello_true"]);
        let mut cfg_true = SupervisorConfig::new("tc_1789_true");
        cfg_true.child_options.parent_death_signal = true;
        let mut sup_true = spawn(cmd_true, cfg_true).expect("spawn true succeeds");
        match sup_true.next_line().await.expect("read true") {
            LineEvent::Line(l) => assert_eq!(l, "hello_true"),
            other => panic!("expected Line, got {:?}", other),
        }
        sup_true.stop().await;

        let mut cmd_false = tokio::process::Command::new("sh");
        cmd_false.args(["-c", "echo hello_false"]);
        let mut cfg_false = SupervisorConfig::new("tc_1789_false");
        cfg_false.child_options.parent_death_signal = false;
        let mut sup_false = spawn(cmd_false, cfg_false).expect("spawn false succeeds");
        match sup_false.next_line().await.expect("read false") {
            LineEvent::Line(l) => assert_eq!(l, "hello_false"),
            other => panic!("expected Line, got {:?}", other),
        }
        sup_false.stop().await;
    }

    #[tokio::test]
    async fn tc_1798_group_alive_and_guard_registry() {
        use std::process::Stdio;

        // Single-process group: killing the child must not leave a grandchild
        // (e.g. `sh -c "sleep …"`) running in the same pgid.
        let mut cmd = tokio::process::Command::new("sleep");
        cmd.arg("30");
        let opts = ChildOptions::default();
        configure_child(&mut cmd, &opts);
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());
        let mut child = cmd.spawn().expect("spawn");
        let pid = child.id().expect("pid");
        let pgid = pid;

        assert!(group_alive(pgid));

        {
            let _guard = GroupGuard::register(pgid);
            assert!(live_groups().contains(&pgid));
        }
        assert!(!live_groups().contains(&pgid));

        let _ = child.start_kill();
        let _ = child.wait().await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && group_alive(pgid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            !group_alive(pgid),
            "process group should be dead after kill and wait"
        );
    }

    #[tokio::test]
    async fn tc_1798_finish_kills_grandchild_ignoring_term() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let pid_file = tmp.path().join("child.pid");
        let pid_path_str = pid_file.to_str().expect("valid path");

        let mut cmd = tokio::process::Command::new("sh");
        cmd.args([
            "-c",
            &format!("sh -c \"trap '' TERM; sleep 60\" & echo $! > '{pid_path_str}'; echo done"),
        ]);
        let config = SupervisorConfig::new("tc_1798_finish");
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        match supervised.next_line().await.expect("read done") {
            LineEvent::Line(l) => assert_eq!(l, "done"),
            other => panic!("expected Line(done), got {:?}", other),
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut grandchild_pid = None;
        while std::time::Instant::now() < deadline {
            if let Ok(content) = std::fs::read_to_string(&pid_file) {
                let trimmed = content.trim();
                if let Ok(pid) = trimmed.parse::<u32>() {
                    grandchild_pid = Some(pid);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let grandchild_pid = grandchild_pid.expect("grandchild pid file was not written in time");

        let start = std::time::Instant::now();
        let _status = supervised.finish(Duration::from_millis(500)).await;
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(6),
            "finish took too long: {elapsed:?}"
        );

        assert!(
            wait_pid_gone(grandchild_pid, Duration::from_secs(5)).await,
            "grandchild pid {grandchild_pid} should be gone"
        );
    }

    #[test]
    fn error_messages_format_correctly() {
        assert_eq!(
            idle_error_message("opencode", 300),
            "opencode produced no output for 300s; the provider may be stuck (for example a usage limit). Check the provider, or raise idle_timeout_secs (0 disables it)."
        );
        assert_eq!(
            timeout_error_message("opencode", 300),
            "opencode timed out after 300s"
        );
    }

    #[tokio::test]
    async fn tc_1960_adopt_spawns_child_yields_lines_and_stop_kills_group() {
        // TC-1960 / FR-1960: adopt wraps a child spawned with configure_child and piped stdio;
        // yields Line("a"), registers pgid in live_groups(), and stop() kills the group and unregisters.
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "echo a; sleep 30"]);
        configure_child(&mut cmd, &ChildOptions::default());
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());

        let child = cmd.spawn().expect("spawn child");
        let config = SupervisorConfig::new("tc_1960");
        let mut supervised = adopt(child, config).expect("adopt child");
        let pgid = supervised.pgid();

        assert!(
            live_groups().contains(&pgid),
            "live_groups should contain pgid while alive"
        );

        let event = supervised.next_line().await.expect("read line");
        assert_eq!(event, LineEvent::Line("a".to_string()));

        let _status = supervised.stop().await;

        assert!(
            !live_groups().contains(&pgid),
            "live_groups should not contain pgid after stop"
        );
        assert!(
            wait_pid_gone(pgid, Duration::from_secs(3)).await,
            "process group should be dead after stop"
        );
    }

    #[tokio::test]
    async fn tc_1961_terminate_group_escalates_to_kill_and_handles_dead_group() {
        // TC-1961 / FR-1961: terminate_group returns quickly for a dead group,
        // and for a group with a child that traps TERM, escalates to SIGKILL after grace.
        let start = std::time::Instant::now();
        terminate_group(999_999, Duration::from_millis(500)).await;
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "dead group returns quickly"
        );

        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "trap '' TERM; sleep 30"]);
        configure_child(&mut cmd, &ChildOptions::default());
        let child = cmd.spawn().expect("spawn stubborn child");
        let pgid = child.id().expect("pid");

        assert!(group_alive(pgid), "stubborn child group should be alive");

        terminate_group(pgid, Duration::from_millis(300)).await;

        assert!(
            wait_pid_gone(pgid, Duration::from_secs(3)).await,
            "stubborn child should be dead after terminate_group escalation"
        );
    }

    #[tokio::test]
    async fn tc_1962_wait_exit_waits_without_signals_and_records_status() {
        // TC-1962 / FR-1962: wait_exit returns Some for an exiting child, None for one that sleeps,
        // does not send signals, and records leader_exit_status for later reuse.
        let mut cmd_exit = tokio::process::Command::new("sh");
        cmd_exit.args(["-c", "exit 0"]);
        let mut sup_exit =
            spawn(cmd_exit, SupervisorConfig::new("tc_1962_exit")).expect("spawn exit");
        let status = sup_exit
            .wait_exit(Duration::from_secs(3))
            .await
            .expect("should return Some status");
        assert!(status.success());
        let stop_status = sup_exit.stop().await;
        assert_eq!(stop_status, status);

        let mut cmd_sleep = tokio::process::Command::new("sh");
        cmd_sleep.args(["-c", "sleep 30"]);
        let mut sup_sleep =
            spawn(cmd_sleep, SupervisorConfig::new("tc_1962_sleep")).expect("spawn sleep");
        let pgid = sup_sleep.pgid();
        let res = sup_sleep.wait_exit(Duration::from_millis(100)).await;
        assert!(res.is_none(), "should time out and return None");
        assert!(
            group_alive(pgid),
            "child should not have been signaled by wait_exit"
        );
        sup_sleep.stop().await;
    }

    #[test]
    fn tc_1963_tail_lines_formats_last_non_empty_lines() {
        // TC-1963 / FR-1963: tail_lines formats the last max_lines non-empty lines joined with " | ".
        assert_eq!(tail_lines("", 5), "");
        assert_eq!(tail_lines("   \n\n\r\n", 5), "");
        assert_eq!(tail_lines("line1\nline2\nline3", 0), "");

        let sample = "line 1\n\nline 2\n  \nline 3\nline 4\nline 5\n";
        assert_eq!(tail_lines(sample, 2), "line 4 | line 5");
        assert_eq!(tail_lines(sample, 3), "line 3 | line 4 | line 5");
        assert_eq!(
            tail_lines(sample, 10),
            "line 1 | line 2 | line 3 | line 4 | line 5"
        );
    }

    // TC-2115 / FR-2115: next_line_with_tick yields Tick without losing partial line bytes.
    #[tokio::test]
    async fn tc_2115_next_line_with_tick_keeps_partial_line() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "printf 'par'; sleep 0.3; printf 'tial\n'"]);
        let config = SupervisorConfig::new("tc_2115");
        let mut supervised = spawn(cmd, config).expect("spawn succeeds");

        let mut tick_count = 0;
        let mut line_received = None;

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match supervised
                .next_line_with_tick(Duration::from_millis(50))
                .await
                .expect("read event")
            {
                LineEvent::Tick => {
                    tick_count += 1;
                }
                LineEvent::Line(line) => {
                    line_received = Some(line);
                    break;
                }
                other => panic!("unexpected event: {:?}", other),
            }
        }

        assert!(
            tick_count > 0,
            "expected at least one Tick, got {tick_count}"
        );
        assert_eq!(line_received.as_deref(), Some("partial"));
        supervised.stop().await;
    }

    #[tokio::test]
    async fn test_group_owner_filtering_and_stop_live_groups_of() {
        let owner1 = GroupOwner(900_101);
        let owner2 = GroupOwner(900_102);

        let mut cmd1 = tokio::process::Command::new("sh");
        cmd1.args(["-c", "sleep 30"]);
        let mut cfg1 = SupervisorConfig::new("owner1_child");
        cfg1.owner = owner1;
        let mut sup1 = spawn(cmd1, cfg1).expect("spawn sup1");
        let pgid1 = sup1.pgid();

        let mut cmd2 = tokio::process::Command::new("sh");
        cmd2.args(["-c", "sleep 30"]);
        let mut cfg2 = SupervisorConfig::new("owner2_child");
        cfg2.owner = owner2;
        let mut sup2 = spawn(cmd2, cfg2).expect("spawn sup2");
        let pgid2 = sup2.pgid();

        assert_eq!(live_groups_of(owner1), vec![pgid1]);
        assert_eq!(live_groups_of(owner2), vec![pgid2]);

        stop_live_groups_of(owner1, Duration::from_millis(50));

        assert!(
            wait_pid_gone(pgid1, Duration::from_secs(3)).await,
            "owner1 child should be dead"
        );
        let _ = sup1.stop().await;
        assert!(!group_alive(pgid1), "owner1 group should be dead");
        assert!(group_alive(pgid2), "owner2 group should still be alive");

        sup2.stop().await;
        assert!(!group_alive(pgid2), "owner2 group should now be dead");
    }

    // TC-2270: terminate_tree kills setsid descendants while terminate_group leaves them alive.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_2270_terminate_tree_kills_setsid_descendants() {
        let tmp = tempfile::tempdir().expect("tempdir");

        // 1. First demonstrate the bug with terminate_group:
        // Spawn setsid child, call terminate_group, assert setsid shell survives, then clean it up.
        let pid_file_legacy = tmp.path().join("child_legacy.pid");
        let mut cmd_legacy = tokio::process::Command::new("sh");
        cmd_legacy.args([
            "-c",
            &format!(
                "setsid sh -c 'echo $$ > \"{}\"; while :; do sleep 1; done' & sleep 300",
                pid_file_legacy.display()
            ),
        ]);
        configure_child(&mut cmd_legacy, &ChildOptions::default());
        let mut child_legacy = cmd_legacy.spawn().expect("spawn legacy child");
        let root_pgid_legacy = child_legacy.id().expect("legacy child pid");

        // Wait for pid file
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut setsid_pid_legacy = None;
        while Instant::now() < deadline {
            if let Ok(content) = std::fs::read_to_string(&pid_file_legacy)
                && let Ok(pid) = content.trim().parse::<u32>()
            {
                setsid_pid_legacy = Some(pid);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let setsid_pid_legacy = setsid_pid_legacy.expect("legacy setsid pid written");

        // Calling terminate_group on the root group:
        terminate_group(root_pgid_legacy, Duration::from_millis(300)).await;
        let _ = child_legacy.wait().await;
        // Root group should be gone
        assert!(wait_pid_gone(root_pgid_legacy, Duration::from_secs(3)).await);
        // But the setsid shell is STILL ALIVE (documents the bug #230)
        assert!(
            unsafe { libc::kill(setsid_pid_legacy as i32, 0) == 0 },
            "setsid shell survived terminate_group (bug #230)"
        );
        // Clean up legacy setsid process and its group
        signal_group(setsid_pid_legacy, GroupSignal::Kill);
        unsafe {
            libc::kill(setsid_pid_legacy as i32, libc::SIGKILL);
        }
        assert!(wait_pid_gone(setsid_pid_legacy, Duration::from_secs(3)).await);

        // 2. Now verify terminate_tree terminates setsid descendants cleanly:
        let pid_file = tmp.path().join("child_tree.pid");
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args([
            "-c",
            &format!(
                "setsid sh -c 'echo $$ > \"{}\"; while :; do sleep 1; done' & sleep 300",
                pid_file.display()
            ),
        ]);
        configure_child(&mut cmd, &ChildOptions::default());
        let mut child = cmd.spawn().expect("spawn tree child");
        let root_pgid = child.id().expect("child pid");

        // Wait for pid file
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut setsid_pid = None;
        while Instant::now() < deadline {
            if let Ok(content) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = content.trim().parse::<u32>()
            {
                setsid_pid = Some(pid);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let setsid_pid = setsid_pid.expect("setsid pid written");

        // Verify it is alive before terminate_tree
        assert!(unsafe { libc::kill(setsid_pid as i32, 0) == 0 });

        terminate_tree(root_pgid, Duration::from_millis(300)).await;
        let _ = child.wait().await;

        // Assert root group is gone
        assert!(
            wait_pid_gone(root_pgid, Duration::from_secs(3)).await,
            "root group should be gone"
        );
        // Assert the setsid shell pid and its group are gone
        assert!(
            wait_pid_gone(setsid_pid, Duration::from_secs(3)).await,
            "setsid pid should be gone"
        );
        assert!(!group_alive(setsid_pid), "setsid group should not be alive");
        assert!(
            unsafe { libc::kill(setsid_pid as i32, 0) != 0 },
            "setsid pid kill 0 probe should fail"
        );
    }

    // TC-2271: terminate_tree terminates the tree root and descendants but leaves unrelated processes untouched.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tc_2271_terminate_tree_leaves_unrelated_processes() {
        // Spawn an unrelated sleep 300 in its own process group
        let mut unrelated_cmd = tokio::process::Command::new("sh");
        unrelated_cmd.args(["-c", "sleep 300"]);
        configure_child(&mut unrelated_cmd, &ChildOptions::default());
        let mut unrelated_child = unrelated_cmd.spawn().expect("spawn unrelated");
        let unrelated_pid = unrelated_child.id().expect("unrelated pid");

        // Spawn a tree root
        let mut tree_cmd = tokio::process::Command::new("sh");
        tree_cmd.args(["-c", "sleep 300"]);
        configure_child(&mut tree_cmd, &ChildOptions::default());
        let mut tree_child = tree_cmd.spawn().expect("spawn tree child");
        let tree_pid = tree_child.id().expect("tree pid");

        assert!(group_alive(unrelated_pid));
        assert!(group_alive(tree_pid));

        terminate_tree(tree_pid, Duration::from_millis(300)).await;

        // Reap the child so zombie does not keep group entry in kernel table
        let _ = tree_child.wait().await;

        // Tree root should be gone
        assert!(wait_pid_gone(tree_pid, Duration::from_secs(3)).await);
        assert!(!group_alive(tree_pid));

        // Unrelated process should still be alive
        assert!(
            group_alive(unrelated_pid),
            "unrelated process group should still be alive"
        );
        assert!(
            unsafe { libc::kill(unrelated_pid as i32, 0) == 0 },
            "unrelated process pid should still be alive"
        );

        // Reap/kill spawned children at test end so no process leaks
        terminate_group(unrelated_pid, Duration::from_millis(100)).await;
        signal_group(unrelated_pid, GroupSignal::Kill);
        let _ = unrelated_child.wait().await;
        assert!(wait_pid_gone(unrelated_pid, Duration::from_secs(3)).await);
    }
}
