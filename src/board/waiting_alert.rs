//! Periodic `waiting_decision` alerts (SPEC-board-waiting-alert).

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::notify::{BoardNotifyEvent, spawn_waiting_decision, workspace_relative_spec_paths};
use super::store::{BoardStore, ListFilter};
use super::{BoardItem, Kind, Lane, Source, WorkspaceRef, valid_item_id};
use crate::graph::interview::{InterviewRecord, InterviewStore, NextStep};
use crate::graph::spec_review::{
    ReviewError, ReviewStatus, SpecReviewRecord, SpecReviewStore, valid_review_id,
};
use crate::notify::append_log;
use crate::run_journal::mask_sensitive_tokens;
use crate::settings::BoardSettings;

pub(crate) const WAITING_ALERT_SCAN_INTERVAL: Duration = Duration::from_secs(60);
const EVENT: &str = "waiting_decision";
const EXCERPT_CHARS: usize = 240;
const MINUTE_MS: u64 = 60_000;
const FIRED_FILE: &str = "waiting-alerts.json";

pub(crate) fn waiting_alert_loop_runs(discovery_mode: &str) -> bool {
    discovery_mode == "web"
}

/// Spawn the production scan when `discovery_mode` is `web` (FR-4572).
/// `serve` returns `None`. `start_server` calls this only after the real
/// `dmuxai --web` launch sets `waiting_alert_loop`.
///
/// One scan, then 60 seconds after that scan finishes. Unit-test builds park
/// instead of scanning, so `cargo test` cannot read the process user config.
/// Injected ticks stay on `scan_waiting_alerts` and `run_waiting_alert_ticks`.
pub(crate) fn spawn_waiting_alert_loop(
    discovery_mode: &str,
) -> Option<tokio::task::JoinHandle<()>> {
    if !waiting_alert_loop_runs(discovery_mode) {
        return None;
    }
    Some(tokio::spawn(waiting_alert_loop()))
}

#[cfg(test)]
async fn waiting_alert_loop() {
    std::future::pending::<()>().await;
}

#[cfg(not(test))]
async fn waiting_alert_loop() {
    loop {
        scan_waiting_alerts(now_ms());
        tokio::time::sleep(WAITING_ALERT_SCAN_INTERVAL).await;
    }
}

#[cfg(test)]
fn run_waiting_alert_ticks(discovery_mode: &str, interval: Duration, ticks: u32, now_ms: u64) {
    if !waiting_alert_loop_runs(discovery_mode) {
        return;
    }
    for n in 0..ticks {
        scan_waiting_alerts(now_ms);
        if n + 1 < ticks {
            std::thread::sleep(interval);
        }
    }
}

/// One scan at `now_ms`. Reloads user `[board]` settings. Returns without
/// reading the board, interviews, or spec reviews when the feature is off
/// (FR-4572).
pub(crate) fn scan_waiting_alerts(now_ms: u64) {
    let settings = BoardSettings::load_user_only();
    let minutes = settings.resolved_waiting_alert_minutes();
    if minutes == 0 || !settings.has_notify_target() || !settings.allows_event(EVENT) {
        return;
    }
    let Ok(state) = crate::state_path::state_base() else {
        return;
    };
    let board_base = state.join("board");
    scan_board(&board_base, now_ms, minutes, &settings);
}

fn scan_board(board_base: &Path, now_ms: u64, minutes: u64, settings: &BoardSettings) {
    let fired_path = board_base.join(FIRED_FILE);
    let (mut fired, rewrite) = read_fired(&fired_path, board_base);
    let original = fired.clone();

    let items = match load_waiting_candidates(board_base) {
        Ok(items) => Some(items),
        Err(err) => {
            log_waiting(board_base, &format!("read items: {err}"));
            None
        }
    };
    let interviews = match load_interviews() {
        Ok(records) => Some(records),
        Err(err) => {
            log_waiting(board_base, &format!("read interviews: {err}"));
            None
        }
    };
    let spec_reviews = match load_spec_reviews() {
        Ok(records) => Some(records),
        Err(err) => {
            log_waiting(board_base, &format!("read spec reviews: {err}"));
            None
        }
    };

    if let Some(items) = &items {
        let waiting: HashSet<(String, u32)> = items
            .iter()
            .filter(|item| is_waiting_item(item))
            .map(|item| (item.id.clone(), item.version))
            .collect();
        fired
            .items
            .retain(|entry| waiting.contains(&(entry.id.clone(), entry.version)));
        for item in items {
            if !is_waiting_item(item) {
                continue;
            }
            if !waited_long_enough(now_ms, item.updated_ms, minutes) {
                continue;
            }
            if fired
                .items
                .iter()
                .any(|entry| entry.id == item.id && entry.version == item.version)
            {
                continue;
            }
            let excerpt = clip_excerpt(item_excerpt(item));
            let dashboard = dashboard_path(&item.id);
            let mut payload = BoardNotifyEvent::from_item(item, EVENT, "dmuxai", now_ms);
            payload.waited_minutes = Some(elapsed_minutes(now_ms, item.updated_ms));
            payload.excerpt = Some(excerpt);
            payload.dashboard_path = dashboard;
            spawn_waiting_decision(board_base, item, &payload, settings);
            fired.items.push(FiredItem {
                id: item.id.clone(),
                version: item.version,
            });
        }
    }

    if let Some(loaded) = &interviews {
        // A file that failed to parse is not a successful read of that round.
        // Prune interview keys only when every file parsed (FR-4574), the same
        // conservative rule as a failed directory read.
        if let Some(err) = &loaded.parse_error {
            log_waiting(board_base, &format!("read interviews: {err}"));
        } else {
            let waiting: HashSet<(String, u32)> = loaded
                .records
                .iter()
                .filter_map(|record| {
                    waiting_round(record).map(|(round, _)| (record.interview_id.clone(), round))
                })
                .collect();
            fired
                .interviews
                .retain(|entry| waiting.contains(&(entry.id.clone(), entry.round)));
        }
        for record in &loaded.records {
            let Some((round, asked_ms)) = waiting_round(record) else {
                continue;
            };
            if !waited_long_enough(now_ms, asked_ms, minutes) {
                continue;
            }
            if fired
                .interviews
                .iter()
                .any(|entry| entry.id == record.interview_id && entry.round == round)
            {
                continue;
            }
            deliver_interview(board_base, record, round, asked_ms, now_ms, settings);
            fired.interviews.push(FiredInterview {
                id: record.interview_id.clone(),
                round,
            });
        }
    }

    if let Some(loaded) = &spec_reviews {
        // list(false) is status pending. A file that failed to parse is absent
        // from that list. Prune spec-review keys only when every file parsed
        // (FR-4574), the same conservative rule as interviews.
        if let Some(err) = &loaded.parse_error {
            log_waiting(board_base, &format!("read spec reviews: {err}"));
        } else {
            let waiting: HashSet<(String, u32)> = loaded
                .records
                .iter()
                .filter(|record| record.status == ReviewStatus::Pending)
                .map(|record| (record.review_id.clone(), record.round))
                .collect();
            fired
                .spec_reviews
                .retain(|entry| waiting.contains(&(entry.id.clone(), entry.round)));
        }
        for record in &loaded.records {
            if record.status != ReviewStatus::Pending {
                continue;
            }
            if !waited_long_enough(now_ms, record.updated_ms, minutes) {
                continue;
            }
            if fired
                .spec_reviews
                .iter()
                .any(|entry| entry.id == record.review_id && entry.round == record.round)
            {
                continue;
            }
            deliver_spec_review(board_base, record, now_ms, settings);
            fired.spec_reviews.push(FiredSpecReview {
                id: record.review_id.clone(),
                round: record.round,
            });
        }
    }

    normalize_fired(&mut fired);
    if (rewrite || fired != original)
        && let Err(err) = write_fired(&fired_path, &fired)
    {
        log_waiting(board_base, &format!("write {FIRED_FILE}: {err}"));
    }
}

fn deliver_interview(
    board_base: &Path,
    record: &InterviewRecord,
    round: u32,
    asked_ms: u64,
    now_ms: u64,
    settings: &BoardSettings,
) {
    let excerpt = clip_excerpt(&interview_excerpt(record));
    let (item, dashboard) = linked_item(board_base, record, &excerpt);
    let mut payload = BoardNotifyEvent::from_item(&item, EVENT, "dmuxai", now_ms);
    if dashboard.is_none() {
        payload.item_id.clear();
        payload.lane.clear();
        payload.kind.clear();
        payload.title = excerpt.clone();
        payload.bot = None;
        payload.plan_hash = None;
        payload.workspace_path = Some(mask_sensitive_tokens(&record.workspace));
    }
    payload.interview_id = Some(record.interview_id.clone());
    payload.round = Some(round);
    payload.waited_minutes = Some(elapsed_minutes(now_ms, asked_ms));
    payload.excerpt = Some(excerpt);
    payload.dashboard_path = dashboard;
    spawn_waiting_decision(board_base, &item, &payload, settings);
}

fn deliver_spec_review(
    board_base: &Path,
    record: &SpecReviewRecord,
    now_ms: u64,
    settings: &BoardSettings,
) {
    let excerpt = clip_excerpt(&record.prompt_summary);
    let linked = linked_spec_review(board_base, record);
    let shell = review_shell(record, &excerpt);
    let item = linked.as_ref().map(|(item, _)| item).unwrap_or(&shell);
    let mut payload = BoardNotifyEvent::from_item(item, EVENT, "dmuxai", now_ms);
    payload.kind = "spec_review".to_owned();
    payload.title = excerpt.clone();
    payload.bot = None;
    payload.plan_hash = None;
    payload.verdict = None;
    payload.interview_id = None;
    payload.hint = None;
    payload.questions.clear();
    payload.review_id = Some(mask_sensitive_tokens(&record.review_id));
    payload.round = Some(record.round);
    payload.waited_minutes = Some(elapsed_minutes(now_ms, record.updated_ms));
    payload.excerpt = Some(excerpt);
    payload.workspace_path = Some(mask_sensitive_tokens(&record.workspace));
    payload.spec_paths = spec_review_paths(record);
    if let Some((linked_item, dashboard)) = &linked {
        payload.item_id = linked_item.id.clone();
        payload.lane = linked_item.lane.as_str().to_owned();
        payload.dashboard_path = Some(dashboard.clone());
    } else {
        payload.item_id = record
            .board_item_id
            .as_deref()
            .filter(|id| valid_item_id(id))
            .unwrap_or("")
            .to_owned();
        payload.lane.clear();
        payload.dashboard_path = None;
    }
    spawn_waiting_decision(board_base, item, &payload, settings);
}

fn spec_review_paths(record: &SpecReviewRecord) -> Option<Vec<String>> {
    let paths = workspace_relative_spec_paths(Path::new(&record.workspace), &record.spec_paths);
    if paths.is_empty() {
        None
    } else {
        Some(
            paths
                .into_iter()
                .map(|path| mask_sensitive_tokens(&path))
                .collect(),
        )
    }
}

fn linked_spec_review(board_base: &Path, record: &SpecReviewRecord) -> Option<(BoardItem, String)> {
    let id = record
        .board_item_id
        .as_deref()
        .filter(|id| valid_item_id(id))?;
    let store = BoardStore::open(board_base.to_path_buf()).ok()?;
    let item = store.get(id).ok()?;
    let path = dashboard_path(id)?;
    Some((item, path))
}

fn review_shell(record: &SpecReviewRecord, title: &str) -> BoardItem {
    BoardItem {
        id: String::new(),
        title: title.to_owned(),
        summary: String::new(),
        kind: Kind::Question,
        grade: None,
        lane: Lane::NeedsDecision,
        source: Source::default(),
        workspace: WorkspaceRef {
            path: Some(record.workspace.clone()),
            repo_key: None,
        },
        recommendation: None,
        options: Vec::new(),
        plan: None,
        decision: None,
        checked: None,
        thread: Vec::new(),
        run_ids: Vec::new(),
        sessions: Vec::new(),
        key: None,
        spec_review: None,
        awaiting_approval_revision: None,
        planning: None,
        created_ms: 0,
        updated_ms: 0,
        version: 0,
    }
}

fn linked_item(
    board_base: &Path,
    record: &InterviewRecord,
    excerpt: &str,
) -> (BoardItem, Option<String>) {
    let Some(id) = record
        .board_item_id
        .as_deref()
        .filter(|id| valid_item_id(id))
    else {
        return (shell_item(record, excerpt), None);
    };
    let Ok(store) = BoardStore::open(board_base.to_path_buf()) else {
        return (shell_item(record, excerpt), None);
    };
    match store.get(id) {
        Ok(item) => {
            let path = dashboard_path(id);
            (item, path)
        }
        Err(_) => (shell_item(record, excerpt), None),
    }
}

fn shell_item(record: &InterviewRecord, title: &str) -> BoardItem {
    BoardItem {
        id: String::new(),
        title: title.to_owned(),
        summary: String::new(),
        kind: Kind::Question,
        grade: None,
        lane: Lane::NeedsDecision,
        source: Source::default(),
        workspace: WorkspaceRef {
            path: Some(record.workspace.clone()),
            repo_key: None,
        },
        recommendation: None,
        options: Vec::new(),
        plan: None,
        decision: None,
        checked: None,
        thread: Vec::new(),
        run_ids: Vec::new(),
        sessions: Vec::new(),
        key: None,
        spec_review: None,
        awaiting_approval_revision: None,
        planning: None,
        created_ms: 0,
        updated_ms: 0,
        version: 0,
    }
}

fn is_waiting_item(item: &BoardItem) -> bool {
    item.lane == Lane::NeedsDecision && item.decision.is_none()
}

fn waiting_round(record: &InterviewRecord) -> Option<(u32, u64)> {
    if record.next_step() != NextStep::AwaitAnswers {
        return None;
    }
    let round = record.current_round()?;
    Some((round.round, round.asked_ms))
}

fn waited_long_enough(now_ms: u64, start_ms: u64, minutes: u64) -> bool {
    now_ms.saturating_sub(start_ms) >= minutes.saturating_mul(MINUTE_MS)
}

fn elapsed_minutes(now_ms: u64, start_ms: u64) -> u64 {
    now_ms.saturating_sub(start_ms) / MINUTE_MS
}

fn item_excerpt(item: &BoardItem) -> &str {
    if item.summary.chars().any(|ch| !ch.is_whitespace()) {
        item.summary.as_str()
    } else {
        item.title.as_str()
    }
}

fn interview_excerpt(record: &InterviewRecord) -> String {
    if let Some(round) = record.current_round()
        && let Some(question) = round
            .questions
            .iter()
            .find(|question| !question.ungrillable)
    {
        if question.title.chars().any(|ch| !ch.is_whitespace()) {
            return question.title.clone();
        }
        if question.body.chars().any(|ch| !ch.is_whitespace()) {
            return question.body.clone();
        }
    }
    record.prompt.clone()
}

fn clip_excerpt(text: &str) -> String {
    mask_sensitive_tokens(text)
        .chars()
        .take(EXCERPT_CHARS)
        .collect()
}

fn dashboard_path(id: &str) -> Option<String> {
    valid_item_id(id).then(|| format!("/api/board/{id}"))
}

fn load_waiting_candidates(board_base: &Path) -> Result<Vec<BoardItem>, String> {
    if !board_base.exists() {
        return Ok(Vec::new());
    }
    let store = BoardStore::open(board_base.to_path_buf()).map_err(|err| err.to_string())?;
    store
        .list(&ListFilter {
            lanes: vec![Lane::NeedsDecision],
            workspace: None,
            include_all: true,
        })
        .map_err(|err| err.to_string())
}

struct LoadedInterviews {
    records: Vec<InterviewRecord>,
    /// Set when a `*.json` file could not be parsed. Interview fired-set keys
    /// are pruned only when this is `None`.
    parse_error: Option<String>,
}

fn load_interviews() -> Result<LoadedInterviews, String> {
    let store = InterviewStore::open_default().map_err(|err| err.to_string())?;
    let dir = store.dir();
    if !dir.exists() {
        return Ok(LoadedInterviews {
            records: Vec::new(),
            parse_error: None,
        });
    }
    let entries = fs::read_dir(dir).map_err(|err| err.to_string())?;
    let mut records = Vec::new();
    let mut parse_error = None;
    for entry in entries {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let bytes = fs::read(&path).map_err(|err| err.to_string())?;
        match serde_json::from_slice::<InterviewRecord>(&bytes) {
            Ok(record) => records.push(record),
            Err(err) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("interview.json");
                let detail = format!("parse {name}: {err}");
                parse_error = Some(match parse_error.take() {
                    Some(prev) => format!("{prev}; {detail}"),
                    None => detail,
                });
            }
        }
    }
    Ok(LoadedInterviews {
        records,
        parse_error,
    })
}

struct LoadedSpecReviews {
    records: Vec<SpecReviewRecord>,
    /// Set when a review file could not be parsed. Spec-review fired-set keys
    /// are pruned only when this is `None`.
    parse_error: Option<String>,
}

/// Pending reviews from `SpecReviewStore::list(false)`. A corrupt file is not
/// in that list; it is reported here so the fired set is not pruned.
fn load_spec_reviews() -> Result<LoadedSpecReviews, String> {
    let store = SpecReviewStore::open_default().map_err(|err| err.to_string())?;
    let dir = store.dir();
    if !dir.exists() {
        return Ok(LoadedSpecReviews {
            records: Vec::new(),
            parse_error: None,
        });
    }
    let entries = fs::read_dir(dir).map_err(|err| err.to_string())?;
    let mut parse_error = None;
    for entry in entries {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if !valid_review_id(id) {
            continue;
        }
        match store.load(id) {
            Ok(_) => {}
            Err(ReviewError::Corrupt(detail)) => {
                let detail = format!("parse {name}: {detail}");
                parse_error = Some(match parse_error.take() {
                    Some(prev) => format!("{prev}; {detail}"),
                    None => detail,
                });
            }
            Err(err) => return Err(format!("read {name}: {err}")),
        }
    }
    Ok(LoadedSpecReviews {
        records: store.list(false),
        parse_error,
    })
}

fn log_waiting(board_base: &Path, detail: &str) {
    append_log(&board_base.join("notify.log"), &format!("{EVENT} {detail}"));
}

// Production loop only. Tests pass an injected clock and do not spawn a live scan.
#[cfg_attr(test, allow(dead_code))]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FiredItem {
    id: String,
    version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FiredInterview {
    id: String,
    round: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FiredSpecReview {
    id: String,
    round: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct FiredSet {
    #[serde(default)]
    items: Vec<FiredItem>,
    #[serde(default)]
    interviews: Vec<FiredInterview>,
    /// Absent on files written before spec-review alerts. Empty stays omitted
    /// so older readers keep seeing the same shape.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spec_reviews: Vec<FiredSpecReview>,
}

fn normalize_fired(set: &mut FiredSet) {
    set.items
        .sort_by(|left, right| (&left.id, left.version).cmp(&(&right.id, right.version)));
    set.items.dedup();
    set.interviews
        .sort_by(|left, right| (&left.id, left.round).cmp(&(&right.id, right.round)));
    set.interviews.dedup();
    set.spec_reviews
        .sort_by(|left, right| (&left.id, left.round).cmp(&(&right.id, right.round)));
    set.spec_reviews.dedup();
}

/// `rewrite` is true when the file existed but could not be parsed, so the
/// tick replaces it (FR-4574).
fn read_fired(path: &Path, board_base: &Path) -> (FiredSet, bool) {
    if !path.exists() {
        return (FiredSet::default(), false);
    }
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<FiredSet>(&bytes) {
            Ok(mut set) => {
                normalize_fired(&mut set);
                (set, false)
            }
            Err(err) => {
                log_waiting(board_base, &format!("read {FIRED_FILE}: {err}"));
                (FiredSet::default(), true)
            }
        },
        Err(err) => {
            log_waiting(board_base, &format!("read {FIRED_FILE}: {err}"));
            (FiredSet::default(), true)
        }
    }
}

fn write_fired(path: &Path, set: &FiredSet) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(set).map_err(|err| err.to_string())?;
    crate::board::store::atomic_write(path, &bytes).map_err(|err| err.to_string())
}

#[cfg(test)]
struct TokenRestore(Option<std::ffi::OsString>);

#[cfg(test)]
impl TokenRestore {
    fn set(value: &str) -> Self {
        let prev = std::env::var_os("DMUXAI_WEB_TOKEN");
        unsafe { std::env::set_var("DMUXAI_WEB_TOKEN", value) };
        Self(prev)
    }
}

#[cfg(test)]
impl Drop for TokenRestore {
    fn drop(&mut self) {
        unsafe {
            match self.0.take() {
                Some(value) => std::env::set_var("DMUXAI_WEB_TOKEN", value),
                None => std::env::remove_var("DMUXAI_WEB_TOKEN"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TokenRestore, *};
    use crate::board::notify::BOARD_NOTIFY_THREAD_SPAWNS;
    use crate::board::{Decision, Verdict};
    use crate::graph::interview::{
        INTERVIEW_SCHEMA, InterviewQuestion, InterviewRound, InterviewStatus,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::MutexGuard;
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    struct EnvRestore {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
        _guard: MutexGuard<'static, ()>,
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (key, value) in self.saved.drain(..) {
                unsafe {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    fn lock_state(state: &Path, xdg: &Path) -> EnvRestore {
        let guard = crate::state_path::test_env_lock();
        let saved = ["DMUXAI_STATE_DIR", "XDG_CONFIG_HOME", "DMUXAI_CONFIG"]
            .into_iter()
            .map(|key| (key, std::env::var_os(key)))
            .collect();
        unsafe {
            std::env::set_var("DMUXAI_STATE_DIR", state);
            std::env::set_var("XDG_CONFIG_HOME", xdg);
            std::env::remove_var("DMUXAI_CONFIG");
        }
        EnvRestore {
            saved,
            _guard: guard,
        }
    }

    fn write_config(xdg: &Path, body: &str) {
        let dir = xdg.join("dmuxai");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("dmuxai.toml"), body).unwrap();
    }

    fn hook_script(dir: &Path) -> (PathBuf, PathBuf) {
        let out = dir.join("hook-out.jsonl");
        let script = dir.join("hook.sh");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nbody=$(cat)\nprintf '%s\\n' \"$body\" >> \"{}\"\n",
                out.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
        (script, out)
    }

    fn config_with_command(script: &Path, extra: &str) -> String {
        format!(
            "[board]\nwaiting_alert_minutes = 10\nnotify_command = [\"{}\"]\n{extra}",
            script.display()
        )
    }

    fn sample_item(
        id: &str,
        summary: &str,
        created_ms: u64,
        updated_ms: u64,
        version: u32,
    ) -> BoardItem {
        BoardItem {
            id: id.to_owned(),
            title: "Ship the export".to_owned(),
            summary: summary.to_owned(),
            kind: Kind::Feature,
            grade: None,
            lane: Lane::NeedsDecision,
            source: Source {
                bot: Some("coordinator".to_owned()),
                channel: None,
                ref_url: None,
            },
            workspace: WorkspaceRef {
                path: Some("/home/me/repo".to_owned()),
                repo_key: None,
            },
            recommendation: None,
            options: Vec::new(),
            plan: None,
            decision: None,
            checked: None,
            thread: Vec::new(),
            run_ids: Vec::new(),
            sessions: Vec::new(),
            key: None,
            spec_review: None,
            awaiting_approval_revision: None,
            planning: None,
            created_ms,
            updated_ms,
            version,
        }
    }

    fn write_item(board: &Path, item: &BoardItem) {
        let dir = board.join("items");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(format!("{}.json", item.id)),
            serde_json::to_vec_pretty(item).unwrap(),
        )
        .unwrap();
    }

    fn hook_events(path: &Path) -> Vec<serde_json::Value> {
        if !path.exists() {
            return Vec::new();
        }
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line.trim()).ok())
            .collect()
    }

    /// `waiting_decision` rows for this test's item, interview, or review.
    /// Other tests can dispatch into the hook while the temp config is visible.
    fn own_events(path: &Path, field: &str, id: &str) -> Vec<serde_json::Value> {
        hook_events(path)
            .into_iter()
            .filter(|event| event["event"] == EVENT && event[field] == id)
            .collect()
    }

    fn note_spawns(before: u64) -> bool {
        BOARD_NOTIFY_THREAD_SPAWNS.load(Ordering::Relaxed) > before
    }

    /// Hold the env override only for the scan. Delivery threads already copied
    /// the command path, so the override must not stay set while we wait.
    fn scan_at(state: &Path, xdg: &Path, now: u64) -> bool {
        let _env = lock_state(state, xdg);
        let before = BOARD_NOTIFY_THREAD_SPAWNS.load(Ordering::Relaxed);
        scan_waiting_alerts(now);
        note_spawns(before)
    }

    fn scan_at_with_token(state: &Path, xdg: &Path, now: u64, token: &str) -> bool {
        let _env = lock_state(state, xdg);
        let _token = TokenRestore::set(token);
        let before = BOARD_NOTIFY_THREAD_SPAWNS.load(Ordering::Relaxed);
        scan_waiting_alerts(now);
        note_spawns(before)
    }

    fn ticks_at(state: &Path, xdg: &Path, mode: &str, now: u64) -> bool {
        let _env = lock_state(state, xdg);
        let before = BOARD_NOTIFY_THREAD_SPAWNS.load(Ordering::Relaxed);
        run_waiting_alert_ticks(mode, Duration::from_millis(1), 1, now);
        note_spawns(before)
    }

    /// Wait until this id has `expected` alerts. Does not call `wait_for_pending`.
    /// When this scan spawned and the count is already `expected`, wait briefly
    /// so a duplicate write is visible before the assertion.
    fn await_own(
        path: &Path,
        field: &str,
        id: &str,
        expected: usize,
        spawned: bool,
    ) -> Vec<serde_json::Value> {
        let started = own_events(path, field, id).len();
        let deadline = Instant::now()
            + if spawned && started >= expected {
                Duration::from_secs(1)
            } else {
                Duration::from_secs(5)
            };
        loop {
            let events = own_events(path, field, id);
            let grew = events.len() > started;
            if events.len() > expected || (events.len() == expected && (grew || !spawned)) {
                return events;
            }
            if Instant::now() >= deadline {
                return events;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // TC-4571 / FR-4572, FR-4573: fire at N minutes from updated_ms, not before, and not from created_ms.
    #[test]
    fn tc_4571_waiting_item_fires_at_threshold_not_before() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let updated = 5_000_000_000u64;
        let created = updated - 3 * 3_600_000;
        let item = sample_item("b0123456789ab", "Which format?", created, updated, 2);
        write_item(&state.join("board"), &item);

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS - 1);
        assert!(
            await_own(&out, "item_id", &item.id, 0, spawned).is_empty(),
            "created_ms must not start the clock"
        );
        assert!(
            !state.join("board").join(FIRED_FILE).exists(),
            "an early tick does not record a firing"
        );

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS);
        let events = await_own(&out, "item_id", &item.id, 1, spawned);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], EVENT);
        assert_eq!(events[0]["waited_minutes"], 10);
    }

    // TC-4572 / FR-4571, FR-4572, FR-4576, NFR-4570
    #[test]
    fn tc_4572_no_scan_when_disabled_filtered_or_no_target() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        let board = state.join("board");
        let updated = 5_000_000_000u64;
        let item = sample_item("b0123456789ab", "Waiting", updated, updated, 1);
        write_item(&board, &item);
        let now = updated + 10 * MINUTE_MS;
        let fired = board.join(FIRED_FILE);

        write_config(
            &xdg,
            &format!(
                "[board]\nwaiting_alert_minutes = 0\nnotify_command = [\"{}\"]\n",
                script.display()
            ),
        );
        let spawned = ticks_at(&state, &xdg, "web", now);
        assert!(await_own(&out, "item_id", &item.id, 0, spawned).is_empty());
        assert!(!fired.exists());

        write_config(&xdg, "[board]\nwaiting_alert_minutes = 10\n");
        let spawned = ticks_at(&state, &xdg, "web", now);
        assert!(await_own(&out, "item_id", &item.id, 0, spawned).is_empty());
        assert!(!fired.exists());

        write_config(
            &xdg,
            &format!(
                "[board]\nwaiting_alert_minutes = 10\nnotify_command = [\"{}\"]\nnotify_events = [\"needs_decision\"]\n",
                script.display()
            ),
        );
        let spawned = ticks_at(&state, &xdg, "web", now);
        assert!(await_own(&out, "item_id", &item.id, 0, spawned).is_empty());
        assert!(!fired.exists());

        write_config(&xdg, &config_with_command(&script, ""));
        let spawned = ticks_at(&state, &xdg, "serve", now);
        assert!(
            await_own(&out, "item_id", &item.id, 0, spawned).is_empty(),
            "serve must not scan"
        );
        assert!(!fired.exists());

        let spawned = ticks_at(&state, &xdg, "web", now);
        let events = await_own(&out, "item_id", &item.id, 1, spawned);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], EVENT);
        assert_eq!(WAITING_ALERT_SCAN_INTERVAL, Duration::from_secs(60));
    }

    // TC-4573 / FR-4574
    #[test]
    fn tc_4573_fires_once_per_version_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let board = state.join("board");
        let updated = 8_000_000_000u64;
        let mut item = sample_item("b0123456789ab", "Question", updated, updated, 4);
        write_item(&board, &item);

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS);
        assert_eq!(await_own(&out, "item_id", &item.id, 1, spawned).len(), 1);
        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS + 3_600_000);
        assert_eq!(
            await_own(&out, "item_id", &item.id, 1, spawned).len(),
            1,
            "a fresh call must not repeat"
        );

        item.version = 5;
        item.updated_ms = updated + 20 * MINUTE_MS;
        write_item(&board, &item);
        let spawned = scan_at(&state, &xdg, item.updated_ms + 10 * MINUTE_MS);
        assert_eq!(await_own(&out, "item_id", &item.id, 2, spawned).len(), 2);

        item.decision = Some(Decision {
            verdict: Verdict::Answer,
            text: Some("csv".to_owned()),
            option: None,
            plan_hash: None,
            by: "owner".to_owned(),
            at_ms: item.updated_ms,
        });
        write_item(&board, &item);
        let spawned = scan_at(&state, &xdg, item.updated_ms + 30 * MINUTE_MS);
        assert_eq!(await_own(&out, "item_id", &item.id, 2, spawned).len(), 2);

        let fired: FiredSet =
            serde_json::from_slice(&fs::read(board.join(FIRED_FILE)).unwrap()).unwrap();
        assert!(
            fired.items.iter().all(|entry| entry.id != item.id),
            "decided item keys are pruned: {fired:?}"
        );
        #[cfg(unix)]
        {
            let mode = fs::metadata(board.join(FIRED_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    // TC-4574 / FR-4575, FR-4576
    #[test]
    fn tc_4574_waiting_decision_payload_masked_truncated_no_url() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx_req, rx_req) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = tx_req.send(req);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });

        write_config(
            &xdg,
            &format!(
                "[board]\nwaiting_alert_minutes = 10\nnotify_command = [\"{}\"]\nnotify_webhook_url = \"http://{addr}/hook\"\n",
                script.display()
            ),
        );
        let secret = ["sk", "-1234567890", "abcdefghij"].concat();
        let token_value = ["secret", "token", "999"].concat();
        let summary = format!(
            "{secret} https://example.test/hook?token={token_value} {}",
            "y".repeat(300)
        );
        let updated = 6_000_000_000u64;
        let item = sample_item("b0123456789ab", &summary, updated - 9_000_000, updated, 3);
        let board = state.join("board");
        write_item(&board, &item);
        let item_bytes = fs::read(board.join("items").join(format!("{}.json", item.id))).unwrap();
        let events_path = board.join("events.jsonl");
        fs::write(&events_path, "marker\n").unwrap();

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS);
        let events = await_own(&out, "item_id", &item.id, 1, spawned);
        assert_eq!(events.len(), 1);
        let payload = &events[0];
        let raw = fs::read_to_string(&out).unwrap();
        assert_eq!(payload["schema"], "dmuxai.board.event.v1");
        assert_eq!(payload["event"], EVENT);
        assert_eq!(payload["by"], "dmuxai");
        assert_eq!(payload["item_id"], item.id);
        assert_eq!(payload["title"], "Ship the export");
        assert_eq!(payload["lane"], "needs_decision");
        assert_eq!(payload["kind"], "feature");
        assert_eq!(payload["bot"], "coordinator");
        assert_eq!(payload["at_ms"], updated + 10 * MINUTE_MS);
        assert_eq!(payload["waited_minutes"], 10);
        let excerpt = payload["excerpt"].as_str().unwrap();
        assert_eq!(excerpt.chars().count(), EXCERPT_CHARS);
        assert!(excerpt.contains("[REDACTED]"));
        assert!(!raw.contains(secret.as_str()), "{raw}");
        assert!(!raw.contains(token_value.as_str()), "{raw}");
        assert!(payload.get("interview_id").is_none());
        assert!(payload.get("round").is_none());
        assert!(payload.get("questions").is_none());
        let path = payload["dashboard_path"].as_str().unwrap();
        assert_eq!(path, format!("/api/board/{}", item.id));
        assert!(!path.contains("://"));
        assert!(!path.contains('?'));
        assert!(!path.contains('#'));
        assert_eq!(
            fs::read(board.join("items").join(format!("{}.json", item.id))).unwrap(),
            item_bytes
        );
        assert_eq!(fs::read_to_string(&events_path).unwrap(), "marker\n");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut matched = None;
        while Instant::now() < deadline {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Ok(webhook) = rx_req.recv_timeout(remaining) else {
                break;
            };
            let body = webhook.split("\r\n\r\n").nth(1).unwrap_or("");
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(body.trim())
                && value["item_id"] == item.id
                && value["event"] == EVENT
            {
                matched = Some(value);
                break;
            }
        }
        let webhook_json = matched.expect("webhook");
        assert_eq!(&webhook_json, payload);
    }

    fn interview_record(
        id: &str,
        item_id: Option<&str>,
        round: u32,
        asked_ms: u64,
        title: &str,
        confirmation: bool,
    ) -> InterviewRecord {
        InterviewRecord {
            schema: INTERVIEW_SCHEMA.to_owned(),
            interview_id: id.to_owned(),
            run_id: "r".to_owned(),
            conversation_id: "c".to_owned(),
            board_item_id: item_id.map(str::to_owned),
            workspace: "/home/me/repo".to_owned(),
            prompt: "fallback prompt".to_owned(),
            language: "en".to_owned(),
            runner: "codex".to_owned(),
            round,
            max_rounds: 5,
            status: InterviewStatus::AwaitingInterview,
            confirmation_due: confirmation,
            rounds: vec![InterviewRound {
                round,
                questions: vec![InterviewQuestion {
                    n: 1,
                    title: title.to_owned(),
                    body: "body".to_owned(),
                    recommended: None,
                    ungrillable: false,
                }],
                answers: Vec::new(),
                raw_answer: None,
                asked_ms,
                answered_ms: confirmation.then_some(asked_ms),
                answered_by: None,
                source_ref: None,
            }],
            ungrillable: Vec::new(),
            summary: None,
            proposed_slug: None,
            docs: None,
            plan_hash: None,
            error: None,
            wrap_up: false,
            confirmed_by: None,
            confirmed_ms: None,
            strict_review: false,
            revision_note: None,
            created_ms: asked_ms.saturating_sub(3_600_000),
            updated_ms: asked_ms,
        }
    }

    // TC-4575 / FR-4573, FR-4575
    #[test]
    fn tc_4575_interview_round_alerts_once_per_round() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let now = 9_000_000_000u64;
        let board = state.join("board");
        let mut linked = sample_item("b0123456789ab", "item", now, now, 1);
        linked.lane = Lane::InProgress;
        write_item(&board, &linked);

        let store = InterviewStore::new(&state);
        let mut due = interview_record(
            "0123456789abcdef",
            Some(&linked.id),
            1,
            now - 10 * MINUTE_MS,
            "Pick the export format",
            false,
        );
        due.updated_ms = now;
        due.created_ms = now;
        let confirm = interview_record(
            "abcdef0123456789",
            None,
            1,
            now - 10 * MINUTE_MS,
            "Confirm this",
            true,
        );
        let young = interview_record(
            "0011223344556677",
            None,
            1,
            now - 10 * MINUTE_MS + 1,
            "Too soon",
            false,
        );
        young_created_old(&store, &due, &confirm, &young);
        let paths = [
            store.path(&due.interview_id).unwrap(),
            store.path(&confirm.interview_id).unwrap(),
            store.path(&young.interview_id).unwrap(),
        ];
        let before: Vec<Vec<u8>> = paths.iter().map(|path| fs::read(path).unwrap()).collect();

        let spawned = scan_at(&state, &xdg, now);
        let _first = await_own(&out, "interview_id", &due.interview_id, 1, spawned);
        let spawned = scan_at(&state, &xdg, now);
        let first = await_own(&out, "interview_id", &due.interview_id, 1, spawned);
        let after: Vec<Vec<u8>> = paths.iter().map(|path| fs::read(path).unwrap()).collect();
        assert_eq!(before, after, "the scan must not rewrite interview records");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["interview_id"], due.interview_id);
        assert_eq!(first[0]["round"], 1);
        assert_eq!(first[0]["excerpt"], "Pick the export format");
        assert_eq!(
            first[0]["dashboard_path"],
            format!("/api/board/{}", linked.id)
        );
        assert_eq!(first[0]["item_id"], linked.id);

        let mut next = due.clone();
        next.round = 2;
        next.rounds[0].answered_ms = Some(now);
        next.rounds.push(InterviewRound {
            round: 2,
            questions: vec![InterviewQuestion {
                n: 1,
                title: "Second question".to_owned(),
                body: String::new(),
                recommended: None,
                ungrillable: false,
            }],
            answers: Vec::new(),
            raw_answer: None,
            asked_ms: now - 10 * MINUTE_MS,
            answered_ms: None,
            answered_by: None,
            source_ref: None,
        });
        store.save(&next).unwrap();
        let saved = fs::read(store.path(&next.interview_id).unwrap()).unwrap();
        let spawned = scan_at(&state, &xdg, now);
        assert_eq!(
            fs::read(store.path(&next.interview_id).unwrap()).unwrap(),
            saved
        );
        let alerts = await_own(&out, "interview_id", &due.interview_id, 2, spawned);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[1]["round"], 2);
        assert_eq!(alerts[1]["excerpt"], "Second question");
        let others: Vec<_> = own_events(&out, "interview_id", &confirm.interview_id)
            .into_iter()
            .chain(own_events(&out, "interview_id", &young.interview_id))
            .collect::<Vec<_>>();
        assert!(
            others.is_empty(),
            "confirmation and the young round stay quiet: {others:?}"
        );
    }

    fn young_created_old(
        store: &InterviewStore,
        due: &InterviewRecord,
        confirm: &InterviewRecord,
        young: &InterviewRecord,
    ) {
        let mut young = young.clone();
        let asked_ms = young.rounds[0].asked_ms;
        young.created_ms = asked_ms.saturating_sub(2 * 3_600_000);
        young.updated_ms = asked_ms.saturating_sub(MINUTE_MS);
        store.save(due).unwrap();
        store.save(confirm).unwrap();
        store.save(&young).unwrap();
    }

    // TC-4576 / FR-4574, FR-4576, NFR-4570
    #[test]
    fn tc_4576_fired_set_io_failure_does_not_fail_scan() {
        let fixture = "fixture-token-not-in-output";
        invalid_fired_set_still_delivers(fixture);
        directory_fired_set_logs_write_failure(fixture);
    }

    fn invalid_fired_set_still_delivers(fixture: &str) {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let updated = 4_000_000_000u64;
        let item = sample_item("b0123456789ab", "Question", updated, updated, 1);
        let board = state.join("board");
        write_item(&board, &item);
        let item_bytes = fs::read(board.join("items").join(format!("{}.json", item.id))).unwrap();
        fs::write(board.join(FIRED_FILE), b"{").unwrap();

        let spawned = scan_at_with_token(&state, &xdg, updated + 10 * MINUTE_MS, fixture);
        assert_eq!(await_own(&out, "item_id", &item.id, 1, spawned).len(), 1);
        let log = fs::read_to_string(board.join("notify.log")).unwrap();
        assert!(log.contains(EVENT), "{log}");
        assert!(!log.contains(fixture), "{log}");
        assert!(!fs::read_to_string(&out).unwrap().contains(fixture));
        assert_eq!(
            fs::read(board.join("items").join(format!("{}.json", item.id))).unwrap(),
            item_bytes
        );
    }

    fn directory_fired_set_logs_write_failure(fixture: &str) {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let updated = 4_000_000_000u64;
        let item = sample_item("b0123456789ab", "Question", updated, updated, 1);
        let board = state.join("board");
        write_item(&board, &item);
        let item_bytes = fs::read(board.join("items").join(format!("{}.json", item.id))).unwrap();
        fs::create_dir(board.join(FIRED_FILE)).unwrap();

        let spawned = scan_at_with_token(&state, &xdg, updated + 10 * MINUTE_MS, fixture);

        let log = fs::read_to_string(board.join("notify.log")).unwrap_or_default();
        assert!(log.contains(EVENT), "{log}");
        assert!(log.contains("write"), "{log}");
        assert!(!log.contains(fixture));
        assert_eq!(
            fs::read(board.join("items").join(format!("{}.json", item.id))).unwrap(),
            item_bytes
        );
        assert_eq!(await_own(&out, "item_id", &item.id, 1, spawned).len(), 1);
        assert!(!fs::read_to_string(&out).unwrap().contains(fixture));
    }

    // TC-4576 / FR-4574: an unparseable interview file must not drop fired keys.
    #[test]
    fn tc_4576_unparsed_interview_file_does_not_prune_fired_keys() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, _out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));

        let bad_id = "0123456789abcdef";
        let done_id = "abcdef0123456789";
        let board = state.join("board");
        fs::create_dir_all(&board).unwrap();
        let fired = serde_json::json!({
            "items": [],
            "interviews": [
                {"id": bad_id, "round": 1},
                {"id": done_id, "round": 2}
            ]
        });
        fs::write(
            board.join(FIRED_FILE),
            serde_json::to_vec_pretty(&fired).unwrap(),
        )
        .unwrap();

        let store = InterviewStore::new(&state);
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(store.path(bad_id).unwrap(), b"{").unwrap();
        let confirm = interview_record(done_id, None, 2, 1_000, "Confirm this", true);
        store.save(&confirm).unwrap();

        let keys = |board: &Path| -> Vec<(String, u64)> {
            let value: serde_json::Value =
                serde_json::from_slice(&fs::read(board.join(FIRED_FILE)).unwrap()).unwrap();
            value["interviews"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    (
                        entry["id"].as_str().unwrap().to_owned(),
                        entry["round"].as_u64().unwrap(),
                    )
                })
                .collect()
        };

        let now = 1_000 + 10 * MINUTE_MS;
        scan_at(&state, &xdg, now);
        let kept = keys(&board);
        assert_eq!(kept.len(), 2, "unparsed file blocks prune: {kept:?}");
        assert!(kept.iter().any(|(id, round)| id == bad_id && *round == 1));
        assert!(kept.iter().any(|(id, round)| id == done_id && *round == 2));
        let log = fs::read_to_string(board.join("notify.log")).unwrap();
        assert!(log.contains(EVENT), "{log}");
        assert!(log.contains(bad_id), "{log}");

        fs::remove_file(store.path(bad_id).unwrap()).unwrap();
        scan_at(&state, &xdg, now);
        let pruned = keys(&board);
        assert!(
            pruned.is_empty(),
            "every file parsed, so a round that is no longer waiting is pruned: {pruned:?}"
        );
    }

    fn spec_review_record(
        id: &str,
        status: ReviewStatus,
        round: u32,
        created_ms: u64,
        updated_ms: u64,
        prompt: &str,
        item_id: Option<&str>,
    ) -> SpecReviewRecord {
        SpecReviewRecord {
            review_id: id.to_owned(),
            graph_id: id.to_owned(),
            run_id: "run-1".to_owned(),
            workspace: "/home/me/repo".to_owned(),
            prompt_summary: prompt.to_owned(),
            spec_paths: vec!["docs/specs/SPEC-example.md".to_owned()],
            spec_digest: "digest".to_owned(),
            round,
            max_rounds: 3,
            status,
            created_ms,
            updated_ms,
            board_item_id: item_id.map(str::to_owned),
            verdict: None,
            by: None,
            feedback: None,
            decided_ms: None,
            owner_pid: None,
            owner_pid_start_time: None,
        }
    }

    fn write_spec_review(state: &Path, record: &SpecReviewRecord) {
        SpecReviewStore::new(state).create(record).unwrap();
    }

    // TC-4578 / FR-4573, FR-4574: threshold from updated_ms, once per round, again
    // for a new round, persisted, and quiet when status is not pending.
    #[test]
    fn tc_4578_spec_review_fires_once_per_round() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let updated = 7_000_000_000u64;
        let created = updated - 3 * 3_600_000;
        let board = state.join("board");
        let item = sample_item("b0123456789ab", "Already sent", created, updated, 1);
        write_item(&board, &item);
        fs::write(
            board.join(FIRED_FILE),
            serde_json::to_vec_pretty(&FiredSet {
                items: vec![FiredItem {
                    id: item.id.clone(),
                    version: item.version,
                }],
                interviews: Vec::new(),
                spec_reviews: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();

        let mut pending = spec_review_record(
            "rev-pending",
            ReviewStatus::Pending,
            1,
            created,
            updated,
            "Which export boundary?",
            None,
        );
        let approved = spec_review_record(
            "rev-approved",
            ReviewStatus::Approved,
            1,
            created,
            created,
            "not-pending-body",
            None,
        );
        write_spec_review(&state, &pending);
        write_spec_review(&state, &approved);
        let pending_path = SpecReviewStore::new(&state).dir().join("rev-pending.json");
        let before = fs::read(&pending_path).unwrap();

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS - 1);
        assert!(
            await_own(&out, "review_id", "rev-pending", 0, spawned).is_empty(),
            "created_ms must not start the spec-review clock"
        );
        assert!(own_events(&out, "item_id", &item.id).is_empty());
        let early: serde_json::Value =
            serde_json::from_slice(&fs::read(board.join(FIRED_FILE)).unwrap()).unwrap();
        assert!(
            early.get("spec_reviews").is_none(),
            "an early tick does not record a spec review: {early}"
        );
        assert_eq!(early["items"][0]["id"], item.id);

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS);
        let _first = await_own(&out, "review_id", "rev-pending", 1, spawned);
        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS + 3_600_000);
        let first = await_own(&out, "review_id", "rev-pending", 1, spawned);
        assert_eq!(fs::read(&pending_path).unwrap(), before);
        assert_eq!(first.len(), 1, "a fresh call must not repeat");
        assert_eq!(first[0]["review_id"], "rev-pending");
        assert_eq!(first[0]["round"], 1);
        assert_eq!(first[0]["kind"], "spec_review");
        assert_eq!(first[0]["waited_minutes"], 10);
        assert_eq!(first[0]["lane"], "");
        assert_eq!(first[0]["item_id"], "");
        assert!(first[0].get("dashboard_path").is_none());
        assert!(
            !fs::read_to_string(&out)
                .unwrap()
                .contains("not-pending-body")
        );
        let fired: FiredSet =
            serde_json::from_slice(&fs::read(board.join(FIRED_FILE)).unwrap()).unwrap();
        assert!(
            fired
                .spec_reviews
                .iter()
                .any(|entry| { entry.id == "rev-pending" && entry.round == 1 })
        );
        assert!(fired.items.iter().any(|entry| entry.id == item.id));
        assert!(
            fired
                .spec_reviews
                .iter()
                .all(|entry| entry.id != "rev-approved")
        );

        let updated2 = updated + 30 * MINUTE_MS;
        pending.round = 2;
        pending.updated_ms = updated2;
        pending.status = ReviewStatus::Pending;
        pending.feedback = None;
        write_spec_review(&state, &pending);
        let spawned = scan_at(&state, &xdg, updated2 + 10 * MINUTE_MS - 1);
        assert_eq!(
            await_own(&out, "review_id", "rev-pending", 1, spawned).len(),
            1,
            "the new round waits from its own updated_ms"
        );
        let spawned = scan_at(&state, &xdg, updated2 + 10 * MINUTE_MS);
        let _ = await_own(&out, "review_id", "rev-pending", 2, spawned);
        let spawned = scan_at(&state, &xdg, updated2 + 20 * MINUTE_MS);
        let rounds: Vec<_> = await_own(&out, "review_id", "rev-pending", 2, spawned)
            .iter()
            .map(|event| event["round"].as_u64().unwrap())
            .collect();
        assert_eq!(rounds, vec![1, 2]);
        assert_eq!(
            own_events(&out, "review_id", "rev-pending")
                .iter()
                .find(|event| event["round"] == 2)
                .unwrap()["waited_minutes"],
            10
        );

        pending.status = ReviewStatus::Approved;
        write_spec_review(&state, &pending);
        let spawned = scan_at(&state, &xdg, updated2 + 40 * MINUTE_MS);
        assert_eq!(
            await_own(&out, "review_id", "rev-pending", 2, spawned).len(),
            2
        );
        let fired: FiredSet =
            serde_json::from_slice(&fs::read(board.join(FIRED_FILE)).unwrap()).unwrap();
        assert!(
            fired
                .spec_reviews
                .iter()
                .all(|entry| entry.id != "rev-pending"),
            "a review that is no longer pending is pruned: {fired:?}"
        );
        assert!(fired.items.iter().any(|entry| entry.id == item.id));
    }

    // TC-4579 / FR-4574, NFR-4570: a corrupt spec-review file does not prune.
    #[test]
    fn tc_4579_unparsed_spec_review_does_not_prune_fired_keys() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let board = state.join("board");
        fs::create_dir_all(&board).unwrap();
        let bad_id = "bad-review";
        let done_id = "done-review";
        let live_id = "rev-still";
        let fired = serde_json::json!({
            "items": [],
            "interviews": [],
            "spec_reviews": [
                {"id": bad_id, "round": 1},
                {"id": done_id, "round": 2}
            ]
        });
        fs::write(
            board.join(FIRED_FILE),
            serde_json::to_vec_pretty(&fired).unwrap(),
        )
        .unwrap();

        let updated = 3_000_000_000u64;
        let store = SpecReviewStore::new(&state);
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(store.dir().join(format!("{bad_id}.json")), b"{").unwrap();
        let done = spec_review_record(
            done_id,
            ReviewStatus::Approved,
            2,
            updated,
            updated,
            "already decided",
            None,
        );
        let live = spec_review_record(
            live_id,
            ReviewStatus::Pending,
            1,
            updated,
            updated,
            "still waiting",
            None,
        );
        store.create(&done).unwrap();
        store.create(&live).unwrap();

        let keys = |board: &Path| -> Vec<(String, u64)> {
            let value: serde_json::Value =
                serde_json::from_slice(&fs::read(board.join(FIRED_FILE)).unwrap()).unwrap();
            value["spec_reviews"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    (
                        entry["id"].as_str().unwrap().to_owned(),
                        entry["round"].as_u64().unwrap(),
                    )
                })
                .collect()
        };

        let now = updated + 10 * MINUTE_MS;
        let spawned = scan_at(&state, &xdg, now);
        let kept = keys(&board);
        assert!(
            kept.iter().any(|(id, round)| id == bad_id && *round == 1),
            "unparsed file blocks prune: {kept:?}"
        );
        assert!(
            kept.iter().any(|(id, round)| id == done_id && *round == 2),
            "unparsed file blocks prune: {kept:?}"
        );
        assert!(kept.iter().any(|(id, round)| id == live_id && *round == 1));
        let log = fs::read_to_string(board.join("notify.log")).unwrap();
        assert!(log.contains(EVENT), "{log}");
        assert!(log.contains(bad_id), "{log}");
        let alerts = await_own(&out, "review_id", live_id, 1, spawned);
        assert_eq!(alerts.len(), 1);
        assert!(own_events(&out, "review_id", done_id).is_empty());

        fs::remove_file(store.dir().join(format!("{bad_id}.json"))).unwrap();
        let spawned = scan_at(&state, &xdg, now);
        let pruned = keys(&board);
        assert_eq!(
            pruned,
            vec![(live_id.to_owned(), 1)],
            "parsed reviews that are no longer pending are pruned: {pruned:?}"
        );
        assert_eq!(await_own(&out, "review_id", live_id, 1, spawned).len(), 1);
    }

    // TC-4585 / FR-4575, FR-4576: payload omits feedback and tokens.
    #[test]
    fn tc_4585_spec_review_payload_omits_feedback_and_token() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let xdg = dir.path().join("xdg");
        let (script, out) = hook_script(dir.path());
        write_config(&xdg, &config_with_command(&script, ""));
        let workspace = dir.path().join("repo");
        fs::create_dir_all(workspace.join("docs/specs")).unwrap();
        let secret = ["sk", "-1234567890", "abcdefghij"].concat();
        let token_value = ["secret", "token", "999"].concat();
        let feedback = "feedback-do-not-leak-please";
        let summary = format!(
            "{secret} https://example.test/hook?token={token_value} {}",
            "y".repeat(300)
        );
        let updated = 6_500_000_000u64;
        let mut paths = vec![
            "/etc/passwd".to_owned(),
            "../outside-spec.md".to_owned(),
            workspace
                .join("docs/specs/SPEC-abs.md")
                .display()
                .to_string(),
        ];
        for n in 0..22 {
            paths.push(format!("docs/specs/SPEC-{n}.md"));
        }
        let mut linked = spec_review_record(
            "rev-linked",
            ReviewStatus::Pending,
            2,
            updated - 3_600_000,
            updated,
            &summary,
            Some("b0123456789ab"),
        );
        linked.workspace = workspace.display().to_string();
        linked.spec_paths = paths;
        linked.feedback = Some(feedback.to_owned());
        let mut missing = spec_review_record(
            "rev-unlinked",
            ReviewStatus::Pending,
            1,
            updated - 3_600_000,
            updated,
            "unlinked summary",
            Some("bdeadbeef0000"),
        );
        missing.workspace = workspace.display().to_string();
        write_spec_review(&state, &linked);
        write_spec_review(&state, &missing);

        let board = state.join("board");
        let mut item = sample_item("b0123456789ab", "item summary", updated, updated, 1);
        item.lane = Lane::InProgress;
        item.title = "Ship the export".to_owned();
        item.workspace.path = Some(workspace.display().to_string());
        item.source.bot = Some("coordinator".to_owned());
        write_item(&board, &item);
        let review_paths = [
            SpecReviewStore::new(&state).dir().join("rev-linked.json"),
            SpecReviewStore::new(&state).dir().join("rev-unlinked.json"),
        ];
        let before: Vec<Vec<u8>> = review_paths
            .iter()
            .map(|path| fs::read(path).unwrap())
            .collect();
        let events_path = board.join("events.jsonl");
        fs::write(&events_path, "marker\n").unwrap();

        let spawned = scan_at(&state, &xdg, updated + 10 * MINUTE_MS);
        let after: Vec<Vec<u8>> = review_paths
            .iter()
            .map(|path| fs::read(path).unwrap())
            .collect();
        assert_eq!(before, after, "the scan must not rewrite spec reviews");
        assert_eq!(fs::read_to_string(&events_path).unwrap(), "marker\n");

        let linked_events = await_own(&out, "review_id", "rev-linked", 1, spawned);
        let unlinked_pending = own_events(&out, "review_id", "rev-unlinked").is_empty();
        let unlinked_events = await_own(
            &out,
            "review_id",
            "rev-unlinked",
            1,
            spawned && unlinked_pending,
        );
        assert_eq!(linked_events.len(), 1);
        assert_eq!(unlinked_events.len(), 1);
        let payload = &linked_events[0];
        let raw = format!(
            "{}{}",
            serde_json::to_string(&linked_events).unwrap(),
            serde_json::to_string(&unlinked_events).unwrap()
        );
        assert_eq!(payload["schema"], "dmuxai.board.event.v1");
        assert_eq!(payload["event"], EVENT);
        assert_eq!(payload["by"], "dmuxai");
        assert_eq!(payload["kind"], "spec_review");
        assert_eq!(payload["round"], 2);
        assert_eq!(payload["lane"], "in_progress");
        assert_eq!(payload["item_id"], item.id);
        assert_eq!(payload["waited_minutes"], 10);
        assert_eq!(payload["dashboard_path"], format!("/api/board/{}", item.id));
        assert!(payload.get("bot").is_none());
        assert!(payload.get("interview_id").is_none());
        assert!(payload.get("questions").is_none());
        assert!(payload.get("feedback").is_none());
        let excerpt = payload["excerpt"].as_str().unwrap();
        assert_eq!(excerpt.chars().count(), EXCERPT_CHARS);
        assert_eq!(payload["title"], excerpt);
        assert!(excerpt.contains("[REDACTED]"));
        assert!(!raw.contains(secret.as_str()), "{raw}");
        assert!(!raw.contains(token_value.as_str()), "{raw}");
        assert!(!raw.contains(feedback), "{raw}");
        assert!(!raw.contains("/etc/passwd"), "{raw}");
        assert!(!raw.contains("outside-spec.md"), "{raw}");
        let spec_paths = payload["spec_paths"].as_array().unwrap();
        assert_eq!(spec_paths.len(), crate::board::notify::SPEC_PATHS_MAX);
        assert_eq!(spec_paths[0], "docs/specs/SPEC-abs.md");
        assert_eq!(spec_paths[1], "docs/specs/SPEC-0.md");
        assert_eq!(spec_paths[19], "docs/specs/SPEC-18.md");
        assert!(
            spec_paths
                .iter()
                .all(|path| !path.as_str().unwrap().contains("://"))
        );
        let path = payload["dashboard_path"].as_str().unwrap();
        assert!(!path.contains("://"));
        assert!(!path.contains('?'));
        assert!(!path.contains('#'));

        let unlinked = &unlinked_events[0];
        assert_eq!(unlinked["kind"], "spec_review");
        assert_eq!(unlinked["item_id"], "bdeadbeef0000");
        assert_eq!(unlinked["lane"], "");
        assert!(unlinked.get("dashboard_path").is_none());
        assert_eq!(unlinked["workspace_path"], workspace.display().to_string());
    }
}
