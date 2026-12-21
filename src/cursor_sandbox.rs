//! Cursor CLI sandbox host check (SPEC-cursor-sandbox-workspace-guard FR-5050).
//!
//! Cursor `--sandbox enabled` uses Landlock on Linux (kernel 6.2+) and Seatbelt
//! on macOS. Static host facts can show that those facilities are missing, but
//! they cannot prove that a live Cursor process actually confined a command.
//! DmuxAI therefore never reports `enforced` from kernel/Landlock/userns or
//! `sandbox-exec` presence alone.

use std::sync::{Mutex, OnceLock};

/// Environment override for deterministic tests: `enforced`, `degraded`,
/// `unsupported`, or `unverified`.
pub const SANDBOX_OVERRIDE_ENV: &str = "DMUXAI_CURSOR_SANDBOX";

/// Host facts used to classify Cursor sandbox support.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSandboxFacts {
    pub os: String,
    pub kernel: Option<String>,
    pub landlock: Option<bool>,
    pub unprivileged_userns: Option<bool>,
    pub sandbox_exec: Option<bool>,
}

/// Classified Cursor sandbox status for this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorSandboxStatus {
    Enforced,
    Degraded,
    Unsupported,
    Unverified,
}

impl CursorSandboxStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Enforced => "enforced",
            Self::Degraded => "degraded",
            Self::Unsupported => "unsupported",
            Self::Unverified => "unverified",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "enforced" => Some(Self::Enforced),
            "degraded" => Some(Self::Degraded),
            "unsupported" => Some(Self::Unsupported),
            "unverified" => Some(Self::Unverified),
            _ => None,
        }
    }

    pub const fn is_enforced(self) -> bool {
        matches!(self, Self::Enforced)
    }
}

/// Cached or overridden sandbox report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorSandboxReport {
    pub status: CursorSandboxStatus,
    pub warning: Option<String>,
}

static HOST_CACHE: OnceLock<Mutex<Option<CursorSandboxReport>>> = OnceLock::new();

fn cache() -> &'static Mutex<Option<CursorSandboxReport>> {
    HOST_CACHE.get_or_init(|| Mutex::new(None))
}

/// Warning text when Cursor sandbox is not enforced (FR-5051).
pub fn warning_for(status: CursorSandboxStatus) -> Option<String> {
    if status.is_enforced() {
        None
    } else {
        Some(format!(
            "Cursor sandbox is not enforced on this host (status: {}); out-of-workspace writes may not be blocked. Destructive commands outside the workspace will still be refused.",
            status.as_str()
        ))
    }
}

/// Classify sandbox support from explicit host facts (TC-5050).
///
/// Passing static heuristics yield `unverified`, never `enforced`. `enforced`
/// is reserved for a live confinement check or the test override.
pub fn classify(facts: &HostSandboxFacts) -> CursorSandboxStatus {
    match facts.os.as_str() {
        "linux" => classify_linux(facts),
        "macos" => match facts.sandbox_exec {
            Some(true) => CursorSandboxStatus::Unverified,
            Some(false) => CursorSandboxStatus::Unsupported,
            None => CursorSandboxStatus::Unverified,
        },
        "" => CursorSandboxStatus::Unverified,
        _ => CursorSandboxStatus::Unsupported,
    }
}

fn classify_linux(facts: &HostSandboxFacts) -> CursorSandboxStatus {
    let Some(kernel) = facts.kernel.as_deref() else {
        return CursorSandboxStatus::Unverified;
    };
    let Some((major, minor)) = parse_kernel(kernel) else {
        return CursorSandboxStatus::Unverified;
    };
    if major < 6 || (major == 6 && minor < 2) {
        return CursorSandboxStatus::Unsupported;
    }
    match facts.landlock {
        None => CursorSandboxStatus::Unverified,
        Some(false) => CursorSandboxStatus::Degraded,
        Some(true) => {
            if facts.unprivileged_userns == Some(false) {
                CursorSandboxStatus::Degraded
            } else {
                // Kernel, Landlock, and userns look present, but issue #486
                // reproduced an outside-workspace delete on such a host.
                CursorSandboxStatus::Unverified
            }
        }
    }
}

fn parse_kernel(raw: &str) -> Option<(u32, u32)> {
    let mut parts = raw.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Read live host facts. Missing files become `None` fields, not a panic.
pub fn read_host_facts() -> HostSandboxFacts {
    let os = std::env::consts::OS.to_owned();
    if os == "linux" {
        HostSandboxFacts {
            os,
            kernel: read_linux_kernel(),
            landlock: read_linux_landlock(),
            unprivileged_userns: read_linux_userns(),
            sandbox_exec: None,
        }
    } else if os == "macos" {
        HostSandboxFacts {
            os,
            kernel: None,
            landlock: None,
            unprivileged_userns: None,
            sandbox_exec: Some(std::path::Path::new("/usr/bin/sandbox-exec").is_file()),
        }
    } else {
        HostSandboxFacts {
            os,
            kernel: None,
            landlock: None,
            unprivileged_userns: None,
            sandbox_exec: None,
        }
    }
}

fn read_linux_kernel() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn read_linux_landlock() -> Option<bool> {
    let lsm = std::fs::read_to_string("/sys/kernel/security/lsm").ok()?;
    Some(
        lsm.split(',')
            .any(|name| name.trim().eq_ignore_ascii_case("landlock")),
    )
}

fn read_linux_userns() -> Option<bool> {
    let raw = std::fs::read_to_string("/proc/sys/kernel/unprivileged_userns_clone").ok()?;
    match raw.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// Live Cursor confinement probe.
///
/// A model turn is required to exercise Cursor `--sandbox enabled`, and runner
/// status probes must not start one. Until a non-model live check exists, this
/// returns `None` and the host stays `unverified` when static facts pass.
fn live_confinement_status() -> Option<CursorSandboxStatus> {
    None
}

fn override_status() -> Option<CursorSandboxStatus> {
    std::env::var(SANDBOX_OVERRIDE_ENV)
        .ok()
        .and_then(|value| CursorSandboxStatus::parse(&value))
}

fn report_from_status(status: CursorSandboxStatus) -> CursorSandboxReport {
    CursorSandboxReport {
        warning: warning_for(status),
        status,
    }
}

fn host_status() -> CursorSandboxStatus {
    let classified = classify(&read_host_facts());
    if matches!(
        classified,
        CursorSandboxStatus::Unsupported | CursorSandboxStatus::Degraded
    ) {
        return classified;
    }
    live_confinement_status().unwrap_or(CursorSandboxStatus::Unverified)
}

/// Current Cursor sandbox report. Override env wins and is not cached.
/// Host probe results are cached for the process (FR-5050).
pub fn report() -> CursorSandboxReport {
    if let Some(status) = override_status() {
        return report_from_status(status);
    }
    let mut slot = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = slot.as_ref() {
        return cached.clone();
    }
    let computed = report_from_status(host_status());
    *slot = Some(computed.clone());
    computed
}

/// Drop the process cache. Tests that change host facts or the override use this.
pub fn reset_cache_for_tests() {
    let mut slot = cache().lock().unwrap_or_else(|e| e.into_inner());
    *slot = None;
}

/// Run-start warning for a Cursor write run, or `None` when enforced (FR-5051).
pub fn write_run_warning() -> Option<String> {
    report().warning
}

/// True when this runner id is the Cursor runner (`cursor-agent` / `cursor`).
pub fn is_cursor_runner(id: &str) -> bool {
    crate::runner_id::canonical_runner_id(id) == crate::runner_id::CURSOR_RUNNER_ID
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux(
        kernel: Option<&str>,
        landlock: Option<bool>,
        userns: Option<bool>,
    ) -> HostSandboxFacts {
        HostSandboxFacts {
            os: "linux".to_owned(),
            kernel: kernel.map(str::to_owned),
            landlock,
            unprivileged_userns: userns,
            sandbox_exec: None,
        }
    }

    // TC-5050 / FR-5050, NFR-5056
    #[test]
    fn tc_5050_cursor_sandbox_probe_classifies_host() {
        assert_eq!(
            classify(&linux(Some("6.12.120"), Some(true), Some(true))),
            CursorSandboxStatus::Unverified
        );
        assert_ne!(
            classify(&linux(Some("6.12.120"), Some(true), Some(true))),
            CursorSandboxStatus::Enforced
        );
        assert_eq!(
            classify(&linux(Some("6.1.0"), Some(true), Some(true))),
            CursorSandboxStatus::Unsupported
        );
        assert_eq!(
            classify(&linux(Some("6.12.0"), Some(false), Some(true))),
            CursorSandboxStatus::Degraded
        );
        assert_eq!(
            classify(&linux(Some("6.12.0"), Some(true), Some(false))),
            CursorSandboxStatus::Degraded
        );
        assert_eq!(
            classify(&linux(None, Some(true), Some(true))),
            CursorSandboxStatus::Unverified
        );
        assert_eq!(
            classify(&HostSandboxFacts {
                os: "macos".to_owned(),
                kernel: None,
                landlock: None,
                unprivileged_userns: None,
                sandbox_exec: Some(true),
            }),
            CursorSandboxStatus::Unverified
        );
        assert_eq!(
            classify(&HostSandboxFacts {
                os: "macos".to_owned(),
                kernel: None,
                landlock: None,
                unprivileged_userns: None,
                sandbox_exec: Some(false),
            }),
            CursorSandboxStatus::Unsupported
        );
        assert_eq!(
            classify(&HostSandboxFacts {
                os: "windows".to_owned(),
                kernel: None,
                landlock: None,
                unprivileged_userns: None,
                sandbox_exec: None,
            }),
            CursorSandboxStatus::Unsupported
        );

        let _guard = crate::state_path::test_env_lock();
        reset_cache_for_tests();
        unsafe {
            std::env::set_var(SANDBOX_OVERRIDE_ENV, "unsupported");
        }
        assert_eq!(report().status, CursorSandboxStatus::Unsupported);
        unsafe {
            std::env::remove_var(SANDBOX_OVERRIDE_ENV);
        }
        reset_cache_for_tests();
        let first = report();
        let second = report();
        assert_eq!(first, second);
        assert_ne!(first.status, CursorSandboxStatus::Enforced);
        assert!(first.warning.is_some());
        reset_cache_for_tests();
    }

    // TC-5051 / FR-5050, FR-5051
    #[test]
    fn tc_5051_write_run_warning_only_when_not_enforced() {
        let _guard = crate::state_path::test_env_lock();
        unsafe {
            std::env::set_var(SANDBOX_OVERRIDE_ENV, "unsupported");
        }
        let warning = write_run_warning().expect("warning");
        assert!(warning.contains("Cursor sandbox"), "{warning}");
        assert!(warning.contains("unsupported"), "{warning}");
        unsafe {
            std::env::set_var(SANDBOX_OVERRIDE_ENV, "unverified");
        }
        let unverified = write_run_warning().expect("unverified warning");
        assert!(unverified.contains("unverified"), "{unverified}");
        unsafe {
            std::env::set_var(SANDBOX_OVERRIDE_ENV, "enforced");
        }
        assert!(write_run_warning().is_none());
        unsafe {
            std::env::remove_var(SANDBOX_OVERRIDE_ENV);
        }
        reset_cache_for_tests();
        let live = report();
        assert_ne!(live.status, CursorSandboxStatus::Enforced);
        assert!(live.warning.is_some());
        reset_cache_for_tests();
    }
}
