//! Documentation contract for the install steps (SPEC-first-run TC-815,
//! FR-815, FR-816): the README matches the release archive layout.

use std::path::Path;

fn read(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

// TC-4477 / FR-4477
#[test]
fn tc_4477_abandoned_compat_documented() {
    let changelog = read("CHANGELOG.md");
    let api = read("docs/API.md");
    for doc in [&changelog, &api] {
        assert!(
            doc.contains("abandoned"),
            "doc must mention abandoned status"
        );
        assert!(
            doc.contains("invalid run status"),
            "doc must mention invalid run status for older binaries"
        );
    }
}

#[test]
fn tc_815_readme_matches_release_layout() {
    let readme = read("README.md");

    // The README documents the real bare release binaries and SHA256SUMS (FR-816, #320).
    assert!(
        !readme.contains("dmuxai-linux-x86_64.tar.gz"),
        "README must not reference removed 404 tarball dmuxai-linux-x86_64.tar.gz"
    );
    for step in [
        "## First run",
        "dmuxai init",
        "dmuxai-<version>-x86_64-linux-musl",
        "dmuxai-<version>-x86_64-linux-gnu",
        "SHA256SUMS",
        "VERSION=0.5.1",
        "curl -LO \"https://github.com/donggrri/dmuxai/releases/download/v${VERSION}/dmuxai-${VERSION}-x86_64-linux-musl\"",
        "curl -LO \"https://github.com/donggrri/dmuxai/releases/download/v${VERSION}/SHA256SUMS\"",
        "sha256sum -c --ignore-missing SHA256SUMS",
        "mkdir -p ~/.local/bin",
        "install -m 0755 \"dmuxai-${VERSION}-x86_64-linux-musl\" ~/.local/bin/dmuxai",
        "export PATH=\"$HOME/.local/bin:$PATH\"",
        "dmuxai --version",
    ] {
        assert!(readme.contains(step), "README is missing: {step}");
    }
    // Release assets have no `v`; the tag in the download path does (FR-816).
    assert!(
        !readme.contains("dmuxai-v0."),
        "README must not use a v-prefixed asset name"
    );
}

// TC-4409 / FR-4409 (SPEC-self-update): README and CHANGELOG document `dmuxai self-update`.
#[test]
fn tc_4409_readme_and_changelog_document_self_update() {
    let readme = read("README.md");
    let section = readme
        .split("## Linux / WSL release binary")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("Linux / WSL release binary section");
    for needle in [
        "dmuxai self-update",
        "--check",
        "`10`",
        "VERSION=0.5.1",
        "download/v${VERSION}/dmuxai-${VERSION}-",
        "download/v${VERSION}/SHA256SUMS",
    ] {
        assert!(
            section.contains(needle),
            "README release binary section is missing {needle}: {section}"
        );
    }

    let changelog = read("CHANGELOG.md");
    assert!(
        changelog.contains("self-update"),
        "CHANGELOG must mention self-update (Unreleased or the version that shipped it)"
    );
}

// TC-2508 / FR-2504 (SPEC-workspace-state-gitignore): README documents the
// self-ignoring state directory and untouched project root `.gitignore`.
#[test]
fn tc_2508_readme_documents_workspace_state_gitignore() {
    let readme = read("README.md");
    for needle in [
        ".dmuxai/.gitignore",
        "containing `*`",
        "does not edit your project root `.gitignore`",
        "never overwrites an",
        "existing `.dmuxai/.gitignore`",
    ] {
        assert!(
            readme.contains(needle),
            "README must document workspace state gitignore (missing {needle})"
        );
    }
}

// TC-905 / FR-900
#[test]
fn tc_905_readme_and_changelog_mention_builtin_grok() {
    let readme = read("README.md");
    let first_run = readme
        .split("## First run")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("First run section");
    for needle in [
        "DMUXAI_GROK_BIN",
        "~/.grok/bin/grok",
        "grok-4.7",
        "fast",
        "grok login",
        "builtin_grok",
        "allowed_runners",
    ] {
        assert!(
            first_run.contains(needle),
            "First run is missing {needle}: {first_run}"
        );
    }
    let changelog = read("CHANGELOG.md");
    // The runner shipped in v0.2.2; its release section must keep stating it,
    // however many newer releases follow.
    let release = changelog
        .split("\n## [0.2.2]")
        .nth(1)
        .and_then(|rest| rest.split("\n## [").next())
        .expect("CHANGELOG [0.2.2] section");
    assert!(
        release.contains("Built-in grok runner") && release.contains("builtin_grok"),
        "CHANGELOG [0.2.2] must state the built-in grok runner: {release}"
    );
    assert!(
        release.to_ascii_lowercase().contains("graph"),
        "CHANGELOG [0.2.2] must state the graph exception: {release}"
    );
}

// TC-1312 / FR-1309: ACP runners are documented as Linux-only.
#[test]
fn tc_1312_acp_runners_are_documented_as_linux_only() {
    let spec = read("docs/specs/SPEC-acp-runners.md");
    assert!(
        spec.contains("Behavior in this spec is supported on **Linux only**")
            || spec.contains("**Linux only**"),
        "SPEC-acp-runners must state Linux-only support"
    );

    let readme = read("README.md");
    assert!(
        readme.contains("ACP is\nsupported on Linux only")
            || readme.contains("ACP is supported on Linux only")
            || readme.contains("supported on Linux only"),
        "README must state ACP is supported on Linux only"
    );
}

// TC-3884 / FR-3884 (#215): README safety table matches AGY write-turn flags and rationale.
#[test]
fn tc_3884_readme_safety_table_matches_agy_flags() {
    let readme = read("README.md");
    let section = readme
        .split("## Safety and platform behavior")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("Safety and platform behavior section");

    let user_row = section
        .lines()
        .find(|line| line.starts_with("| User (agent) |"))
        .expect("User (agent) row in safety table");
    assert!(
        user_row.contains("--mode accept-edits --dangerously-skip-permissions")
            && user_row.contains("no `--sandbox`"),
        "User (agent) AGY cell must list --dangerously-skip-permissions and no --sandbox: {user_row}"
    );
    for needle in ["run_command", "cargo", "--mode plan --sandbox"] {
        assert!(
            section.contains(needle),
            "Safety section must explain {needle}: {section}"
        );
    }
}

// TC-3885 / FR-3885 (#217): README swimlane wording, root --help env vars,
// docs/API.md `run` flags, and docs/ROADMAP.md post-v0.3.0 note.
#[test]
fn tc_3885_docs_and_help_match_current_code() {
    let readme = read("README.md");
    assert!(
        !readme.to_ascii_lowercase().contains("subway map"),
        "README must not describe the graph view as a subway map"
    );
    assert!(
        readme.contains("horizontal swimlane timeline"),
        "README must describe the graph view as a horizontal swimlane timeline"
    );
    assert!(
        readme.contains("docs/images/graph-swimlane-dark.png"),
        "README must use the swimlane graph screenshot"
    );

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_dmuxai"))
        .arg("--help")
        .output()
        .expect("run dmuxai --help");
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    for needle in ["DMUXAI_STATE_DIR", "DMUXAI_CONFIG", "XDG_STATE_HOME"] {
        assert!(
            help.contains(needle),
            "dmuxai --help must list {needle}:\n{help}"
        );
    }

    let api = read("docs/API.md");
    let run_row = api
        .lines()
        .find(|line| line.starts_with("| `dmuxai run <prompt"))
        .expect("docs/API.md dmuxai run table row");
    assert!(
        !run_row.contains("--graph` (no-op)"),
        "docs/API.md must not say --graph is a no-op: {run_row}"
    );
    for flag in [
        "--agent ID",
        "--conversation ID",
        "--agents RUNNERS",
        "--write",
        "--keep-worktrees",
        "--judge RUNNER",
        "--min-ok N",
        "--model M",
        "--approve-plan",
        "--no-spec-first",
        "--no-spec-review",
        "--approve-plan-id HASH",
        "--allow-sensitive",
        "--graph",
        "--plan-only",
        "--progress",
        "--json",
        "--trust-workspace-config",
    ] {
        assert!(
            run_row.contains(flag),
            "docs/API.md dmuxai run row missing {flag}: {run_row}"
        );
    }
    assert!(
        run_row.contains("stderr"),
        "docs/API.md dmuxai run row must describe --progress output: {run_row}"
    );

    let roadmap = read("docs/ROADMAP.md");
    let top: String = roadmap.lines().take(10).collect::<Vec<_>>().join("\n");
    assert!(
        top.contains("v0.3.0") && top.contains("CHANGELOG.md") && top.contains("issues"),
        "docs/ROADMAP.md top note must point to CHANGELOG and GitHub issues for post-v0.3.0 releases:\n{top}"
    );
}

// TC-3886 / FR-3886 (#218): Cargo.toml metadata and MSRV in README and CONTRIBUTING.
#[test]
fn tc_3886_cargo_metadata_and_msrv_docs() {
    let cargo_toml = read("Cargo.toml");
    let parsed: toml::Value = toml::from_str(&cargo_toml).expect("valid Cargo.toml");
    let pkg = parsed["package"].as_table().expect("[package] table");
    assert_eq!(
        pkg.get("rust-version").and_then(|v| v.as_str()),
        Some("1.89")
    );
    assert_eq!(
        pkg.get("repository").and_then(|v| v.as_str()),
        Some("https://github.com/donggrri/dmuxai")
    );
    assert_eq!(
        pkg.get("homepage").and_then(|v| v.as_str()),
        Some("https://github.com/donggrri/dmuxai#readme")
    );
    assert_eq!(
        pkg.get("readme").and_then(|v| v.as_str()),
        Some("README.md")
    );

    let readme = read("README.md");
    assert!(readme.contains("1.89"), "README must state Rust 1.89+ MSRV");
    let contributing = read("CONTRIBUTING.md");
    assert!(
        contributing.contains("1.89"),
        "CONTRIBUTING.md must state Rust 1.89+ MSRV"
    );
}
