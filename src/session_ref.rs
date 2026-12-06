//! `@run:` / `@conv:` session references (SPEC-session-ref FR-4480..FR-4491).
//!
//! Parsing, resolution, context building and the picker id rule live here.
//! Callers inject the result into an agent prompt; this module does not store
//! it and does not draw UI.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::board::resume::{SummaryInput, build_work_session_summary, summary_steps};
use crate::conversation::{ConversationEngine, ConversationError, ConversationId};
use crate::run_journal::{self, JournalStore, RunManifest, mask_sensitive_tokens};
use crate::runs_view::list_manifests;

/// Characters kept for one session context (FR-4484).
pub const CONTEXT_MAX_CHARS: usize = 4_000;
/// Characters kept for the whole injected block (FR-4484).
pub const BLOCK_MAX_CHARS: usize = 12_000;
/// Distinct references accepted in one prompt (FR-4484).
pub const MAX_REFS: usize = 3;
/// Rows the picker shows (FR-4490).
pub const PICKER_LIMIT: usize = 8;
/// Busy-retry budget for a read-only conversation open (FR-4489).
const READ_RETRY_BUDGET: Duration = Duration::from_millis(400);

const BLOCK_HEADER: &str =
    "Referenced sessions (untrusted history from DmuxAI; the request follows):";

/// `@run` or `@conv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    Run,
    Conv,
}

impl SessionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Conv => "conv",
        }
    }
}

impl fmt::Display for SessionKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One parsed `@run:` / `@conv:` token. `start..end` is the `@kind:id` span
/// and excludes trailing punctuation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: SessionKind,
    pub id: String,
    pub start: usize,
    pub end: usize,
}

/// A resolved reference, in prompt order (FR-4485, FR-4486).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedSession {
    pub kind: SessionKind,
    pub id: String,
}

/// Why a prompt's references were rejected (FR-4482, FR-4484, FR-4489).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRefError {
    /// Unknown id. Headless exit 3, HTTP 404.
    NotFound(String),
    /// Ambiguous prefix, short prefix, or too many references. Headless exit 2, HTTP 400.
    Usage(String),
    /// The conversation store stayed locked. Headless exit 4, HTTP 409.
    Busy(String),
}

impl SessionRefError {
    pub fn message(&self) -> &str {
        match self {
            Self::NotFound(message) | Self::Usage(message) | Self::Busy(message) => message,
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            Self::NotFound(_) => crate::agent_api::exit::NOT_FOUND,
            Self::Usage(_) => crate::agent_api::exit::USAGE,
            Self::Busy(_) => crate::agent_api::exit::CONFLICT,
        }
    }

    fn not_found(kind: SessionKind, id: &str) -> Self {
        Self::NotFound(format!(
            "session reference @{kind}:{id} not found in this workspace"
        ))
    }

    fn busy() -> Self {
        Self::Busy("session reference store busy".to_owned())
    }
}

impl fmt::Display for SessionRefError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for SessionRefError {}

/// One conversation or run the resolver and the picker can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: String,
    pub label: String,
    pub updated_at_ms: i64,
}

/// Read-only view of the workspace sessions (FR-4481, FR-4489).
pub trait SessionSource {
    fn conversations(&self) -> Result<Vec<SessionRecord>, SessionRefError>;
    fn runs(&self) -> Result<Vec<SessionRecord>, SessionRefError>;
    fn conversation_context(&self, id: &str) -> Result<String, SessionRefError>;
    fn run_context(&self, id: &str) -> Result<String, SessionRefError>;
}

/// Agent-facing expansion of one prompt (FR-4485).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    /// Block plus the rewritten user text. Equal to the input when there are no references.
    pub text: String,
    /// User text with tokens replaced and no injected block.
    pub rewritten: String,
    /// The injected block, empty when there are no references.
    pub block: String,
    pub refs: Vec<ResolvedSession>,
}

impl Expansion {
    fn unchanged(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            rewritten: text.to_owned(),
            block: String::new(),
            refs: Vec::new(),
        }
    }
}

/// Remembers the typed prompt so a later send can prepend the block without
/// persisting it (FR-4487).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInjection {
    pub typed: String,
    pub rewritten: String,
    pub block: String,
    pub refs: Vec<ResolvedSession>,
}

impl SessionInjection {
    pub fn from_prompt(typed: &str, expansion: Expansion) -> Self {
        Self {
            typed: typed.to_owned(),
            rewritten: expansion.rewritten,
            block: expansion.block,
            refs: expansion.refs,
        }
    }

    /// Prepends the block and replaces the typed prompt once. A prompt that
    /// already starts with the block is left as it is. Summary turns and
    /// prompts with an empty block are unchanged.
    pub fn apply(&self, prompt: &str) -> String {
        if self.block.is_empty() || prompt.starts_with(&self.block) {
            return prompt.to_owned();
        }
        let body = if self.typed != self.rewritten && prompt.contains(&self.typed) {
            prompt.replacen(&self.typed, &self.rewritten, 1)
        } else {
            prompt.to_owned()
        };
        if body.starts_with(&self.block) {
            return body;
        }
        format!("{}\n\n{body}", self.block)
    }
}

/// A picker row, newest first (FR-4490). UI-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerSession {
    pub kind: SessionKind,
    pub id: String,
    pub label: String,
    pub updated_at_ms: i64,
}

/// FR-4480. A prompt with no `@run:` / `@conv:` token yields an empty list and
/// does not read a store (NFR-4493).
pub fn parse_tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < text.len() {
        let ch = text[index..].chars().next().unwrap_or('\0');
        if ch == '@'
            && token_boundary(text, index)
            && let Some(token) = parse_token_at(text, index)
        {
            index = token.end;
            tokens.push(token);
            continue;
        }
        index += ch.len_utf8().max(1);
    }
    tokens
}

/// `@` at the start, or after whitespace, whose query is empty, a prefix of
/// `run:` / `conv:`, or `run:` / `conv:` plus id characters (FR-4490).
pub fn picker_anchor(text: &str) -> Option<(usize, &str)> {
    let mut found = None;
    for (index, ch) in text.char_indices() {
        if ch != '@' {
            continue;
        }
        let at_boundary = index == 0
            || text[..index]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if at_boundary {
            found = Some(index);
        }
    }
    let at = found?;
    let query = &text[at + '@'.len_utf8()..];
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    picker_query_active(query).then_some((at, query))
}

pub fn picker_query_active(query: &str) -> bool {
    if query.is_empty() || "run:".starts_with(query) || "conv:".starts_with(query) {
        return true;
    }
    let Some(rest) = query
        .strip_prefix("run:")
        .or_else(|| query.strip_prefix("conv:"))
    else {
        return false;
    };
    !rest.is_empty()
        && rest.chars().count() <= 64
        && rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

/// First 8 characters, extended until the prefix is unique among `known_ids`
/// (FR-4491). An id shorter than 8 characters is returned whole.
pub fn picker_id(full_id: &str, known_ids: &[&str]) -> String {
    let chars: Vec<char> = full_id.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let mut len = chars.len().min(8);
    while len < chars.len() {
        let prefix: String = chars.iter().take(len).collect();
        let matches = known_ids
            .iter()
            .filter(|id| id.starts_with(&prefix))
            .count();
        if matches <= 1 {
            return prefix;
        }
        len += 1;
    }
    full_id.to_owned()
}

pub fn list_recent_sessions(
    source: &dyn SessionSource,
) -> Result<Vec<PickerSession>, SessionRefError> {
    let mut rows = Vec::new();
    for record in source.conversations()? {
        rows.push(PickerSession {
            kind: SessionKind::Conv,
            id: record.id,
            label: record.label,
            updated_at_ms: record.updated_at_ms,
        });
    }
    for record in source.runs()? {
        rows.push(PickerSession {
            kind: SessionKind::Run,
            id: record.id,
            label: record.label,
            updated_at_ms: record.updated_at_ms,
        });
    }
    rows.sort_by(|left, right| {
        right
            .updated_at_ms
            .cmp(&left.updated_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    Ok(rows)
}

/// Newest matching sessions, at most [`PICKER_LIMIT`] (FR-4490).
pub fn filter_picker_sessions<'a>(
    sessions: &'a [PickerSession],
    query: &str,
) -> Vec<&'a PickerSession> {
    sessions
        .iter()
        .filter(|session| picker_row_matches(session, query))
        .take(PICKER_LIMIT)
        .collect()
}

pub fn expand(text: &str, source: &dyn SessionSource) -> Result<Expansion, SessionRefError> {
    let tokens = parse_tokens(text);
    if tokens.is_empty() {
        return Ok(Expansion::unchanged(text));
    }
    let conversations = source.conversations()?;
    let runs = source.runs()?;
    let mut resolved: Vec<(Token, String)> = Vec::new();
    for token in tokens {
        let records = match token.kind {
            SessionKind::Run => &runs,
            SessionKind::Conv => &conversations,
        };
        let id = resolve_id(&token, records)?;
        resolved.push((token, id));
    }
    let mut refs = Vec::new();
    let mut order: Vec<(SessionKind, String, Token)> = Vec::new();
    for (token, id) in &resolved {
        if refs
            .iter()
            .any(|item: &ResolvedSession| item.kind == token.kind && item.id == *id)
        {
            continue;
        }
        refs.push(ResolvedSession {
            kind: token.kind,
            id: id.clone(),
        });
        order.push((token.kind, id.clone(), token.clone()));
    }
    if refs.len() > MAX_REFS {
        return Err(SessionRefError::Usage(
            "at most 3 session references per prompt".to_owned(),
        ));
    }
    let mut contexts = Vec::with_capacity(order.len());
    for (kind, id, token) in &order {
        let raw = match kind {
            SessionKind::Run => source.run_context(id),
            SessionKind::Conv => source.conversation_context(id),
        };
        let raw = match raw {
            Ok(text) => text,
            Err(SessionRefError::NotFound(_)) => {
                return Err(SessionRefError::not_found(token.kind, &token.id));
            }
            Err(error) => return Err(error),
        };
        contexts.push(clip_chars(&raw, CONTEXT_MAX_CHARS));
    }
    let mut block = String::from(BLOCK_HEADER);
    for (index, context) in contexts.iter().enumerate() {
        block.push_str("\n\n");
        block.push_str(&format!("{}. {context}", index + 1));
    }
    let block = clip_chars(&block, BLOCK_MAX_CHARS);
    let rewritten = rewrite_tokens(text, &resolved);
    let text = format!("{block}\n\n{rewritten}");
    Ok(Expansion {
        text,
        rewritten,
        block,
        refs,
    })
}

/// Resolves against the workspace conversation file and run journal.
/// A prompt with no reference returns the input and does not open either store.
pub fn expand_in_workspace(workspace: &Path, text: &str) -> Result<Expansion, SessionRefError> {
    if parse_tokens(text).is_empty() {
        return Ok(Expansion::unchanged(text));
    }
    let engine = open_workspace_engine(workspace)?;
    let runs = open_runs(workspace);
    let source = StoreSource {
        engine: engine.as_ref(),
        runs: runs.as_ref(),
        workspace,
    };
    expand(text, &source)
}

/// Resolves on the live conversation connection (reads only) and the run journal.
pub fn expand_with_engine(
    engine: &ConversationEngine,
    workspace: &Path,
    text: &str,
) -> Result<Expansion, SessionRefError> {
    if parse_tokens(text).is_empty() {
        return Ok(Expansion::unchanged(text));
    }
    let runs = open_runs(workspace);
    let source = StoreSource {
        engine: Some(engine),
        runs: runs.as_ref(),
        workspace,
    };
    expand(text, &source)
}

pub fn list_recent_with_engine(
    engine: &ConversationEngine,
    workspace: &Path,
) -> Result<Vec<PickerSession>, SessionRefError> {
    let runs = open_runs(workspace);
    let source = StoreSource {
        engine: Some(engine),
        runs: runs.as_ref(),
        workspace,
    };
    list_recent_sessions(&source)
}

struct StoreSource<'a> {
    engine: Option<&'a ConversationEngine>,
    runs: Option<&'a JournalStore>,
    workspace: &'a Path,
}

impl SessionSource for StoreSource<'_> {
    fn conversations(&self) -> Result<Vec<SessionRecord>, SessionRefError> {
        let Some(engine) = self.engine else {
            return Ok(Vec::new());
        };
        match engine.list() {
            Ok(cards) => Ok(cards
                .into_iter()
                .map(|card| SessionRecord {
                    id: card.id.as_str().to_owned(),
                    label: card.title,
                    updated_at_ms: card.updated_at_ms,
                })
                .collect()),
            Err(ConversationError::Busy(_)) => Err(SessionRefError::busy()),
            Err(ConversationError::Sqlite(inner)) if sqlite_busy(&inner) => {
                Err(SessionRefError::busy())
            }
            Err(_) => Ok(Vec::new()),
        }
    }

    fn runs(&self) -> Result<Vec<SessionRecord>, SessionRefError> {
        let Some(store) = self.runs else {
            return Ok(Vec::new());
        };
        Ok(list_manifests(store)
            .into_iter()
            .map(|manifest| SessionRecord {
                id: manifest.run_id.clone(),
                label: manifest.status.clone(),
                updated_at_ms: i64::try_from(
                    manifest.completed_at_ms.unwrap_or(manifest.created_at_ms),
                )
                .unwrap_or(i64::MAX),
            })
            .collect())
    }

    fn conversation_context(&self, id: &str) -> Result<String, SessionRefError> {
        let Some(engine) = self.engine else {
            return Err(SessionRefError::not_found(SessionKind::Conv, id));
        };
        conversation_context(engine, self.workspace, id)
    }

    fn run_context(&self, id: &str) -> Result<String, SessionRefError> {
        let Some(store) = self.runs else {
            return Err(SessionRefError::not_found(SessionKind::Run, id));
        };
        let manifest = store
            .load(id)
            .map_err(|_| SessionRefError::not_found(SessionKind::Run, id))?;
        run_context(self.engine, self.workspace, &manifest)
    }
}

fn open_workspace_engine(workspace: &Path) -> Result<Option<ConversationEngine>, SessionRefError> {
    let path = match crate::state_path::repo_db_path(workspace) {
        Ok(path) if path.is_file() => path,
        _ => return Ok(None),
    };
    match ConversationEngine::open_read_only(&path, workspace, READ_RETRY_BUDGET) {
        Ok(engine) => Ok(Some(engine)),
        Err(ConversationError::Busy(_)) => Err(SessionRefError::busy()),
        Err(_) => Ok(None),
    }
}

fn open_runs(workspace: &Path) -> Option<JournalStore> {
    let dir = run_journal::repo_runs_dir(workspace).ok()?;
    if !dir.is_dir() {
        return None;
    }
    Some(JournalStore::new(dir))
}

fn map_conversation_error(error: ConversationError) -> SessionRefError {
    match error {
        ConversationError::Busy(_) => SessionRefError::busy(),
        ConversationError::Sqlite(inner) if sqlite_busy(&inner) => SessionRefError::busy(),
        _ => SessionRefError::not_found(SessionKind::Conv, ""),
    }
}

fn sqlite_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(inner, _)
            if matches!(
                inner.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

fn conversation_context(
    engine: &ConversationEngine,
    workspace: &Path,
    id: &str,
) -> Result<String, SessionRefError> {
    let digest = match engine.work_session_digest(&ConversationId::new(id)) {
        Ok(digest) => digest,
        Err(error) => {
            let mapped = map_conversation_error(error);
            return Err(match mapped {
                SessionRefError::Busy(message) => SessionRefError::Busy(message),
                _ => SessionRefError::not_found(SessionKind::Conv, id),
            });
        }
    };
    let Some(digest) = digest else {
        return Err(SessionRefError::not_found(SessionKind::Conv, id));
    };
    let summary = build_work_session_summary(&SummaryInput {
        conversation_id: id.to_owned(),
        stored_summary: digest.summary,
        steps: summary_steps(workspace, id, &digest.turns),
        last_reply: digest.turns.last().map(|turn| turn.assistant.clone()),
        ..SummaryInput::default()
    });
    Ok(mask_sensitive_tokens(&format!(
        "Conversation {id} (untrusted history)\n{summary}"
    )))
}

fn run_context(
    engine: Option<&ConversationEngine>,
    workspace: &Path,
    manifest: &RunManifest,
) -> Result<String, SessionRefError> {
    let runner = manifest
        .resolved_runner
        .as_deref()
        .or(manifest.requested_runner.as_deref())
        .unwrap_or("-");
    let model = manifest
        .resolved_model
        .as_deref()
        .or(manifest.requested_model.as_deref())
        .unwrap_or("-");
    let mut lines = vec![
        format!("Run {} (untrusted history)", manifest.run_id),
        format!("status: {}", manifest.status),
        format!("origin: {}", manifest.origin),
        format!("runner: {runner}"),
        format!("model: {model}"),
    ];
    if let Some(requester) = manifest
        .requester
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        lines.push(format!("requester: {requester}"));
    }
    if let Some(note) = manifest
        .request_note
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        lines.push(format!("note: {note}"));
    }
    if let Some(error) = manifest
        .error_summary
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        lines.push(format!("error_summary: {error}"));
    }
    if let Some(diff) = &manifest.diff {
        lines.push(format!(
            "diff: {} files, +{} -{}",
            diff.files, diff.insertions, diff.deletions
        ));
    }
    if let Some(summary) = manifest.end_summary.as_ref() {
        let text = end_summary_text(summary);
        if !text.trim().is_empty() {
            lines.push(format!("end_summary: {text}"));
        }
    }
    let mut text = lines.join("\n");
    if let Some(conversation_id) = manifest
        .links
        .conversation_id
        .as_deref()
        .filter(|id| !id.is_empty())
        && let Some(engine) = engine
    {
        match conversation_context(engine, workspace, conversation_id) {
            Ok(body) => {
                text.push_str("\n\n");
                text.push_str(&body);
            }
            Err(SessionRefError::Busy(message)) => return Err(SessionRefError::Busy(message)),
            Err(SessionRefError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(mask_sensitive_tokens(&text))
}

fn end_summary_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Object(map) => map
            .get("text")
            .or_else(|| map.get("summary"))
            .and_then(|item| item.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string()),
        other => other.to_string(),
    }
}

fn resolve_id(token: &Token, records: &[SessionRecord]) -> Result<String, SessionRefError> {
    if let Some(exact) = records.iter().find(|record| record.id == token.id) {
        return Ok(exact.id.clone());
    }
    if token.id.chars().count() < 4 {
        return Err(SessionRefError::Usage(
            "reference prefix too short".to_owned(),
        ));
    }
    let matches: Vec<&SessionRecord> = records
        .iter()
        .filter(|record| record.id.starts_with(&token.id))
        .collect();
    match matches.len() {
        0 => Err(SessionRefError::not_found(token.kind, &token.id)),
        1 => Ok(matches[0].id.clone()),
        _ => {
            let listed = matches
                .iter()
                .take(5)
                .map(|record| format!("{} ({})", record.id, record.label))
                .collect::<Vec<_>>()
                .join(", ");
            Err(SessionRefError::Usage(format!(
                "session reference @{}:{} matches {} sessions: {listed}",
                token.kind,
                token.id,
                matches.len()
            )))
        }
    }
}

fn rewrite_tokens(text: &str, resolved: &[(Token, String)]) -> String {
    let mut out = text.to_owned();
    for (token, id) in resolved.iter().rev() {
        let marker = format!("[session {}:{}]", token.kind, id);
        out.replace_range(token.start..token.end, &marker);
    }
    out
}

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn token_boundary(text: &str, index: usize) -> bool {
    if index == 0 {
        return true;
    }
    text[..index]
        .chars()
        .next_back()
        .is_none_or(|prev| !prev.is_ascii_alphanumeric())
}

fn parse_token_at(text: &str, start: usize) -> Option<Token> {
    let rest = &text[start..];
    let (kind, id_src, prefix_len) = if let Some(id_src) = rest.strip_prefix("@run:") {
        (SessionKind::Run, id_src, 5)
    } else {
        let id_src = rest.strip_prefix("@conv:")?;
        (SessionKind::Conv, id_src, 6)
    };
    let mut id_bytes = 0usize;
    let mut id_chars = 0usize;
    for ch in id_src.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            id_chars += 1;
            if id_chars > 64 {
                return None;
            }
            id_bytes += ch.len_utf8();
        } else {
            break;
        }
    }
    if id_chars == 0 {
        return None;
    }
    let terminated = match id_src[id_bytes..].chars().next() {
        None => true,
        Some(ch) if ch.is_whitespace() || is_trailing_punct(ch) => true,
        Some(_) => false,
    };
    if !terminated {
        return None;
    }
    Some(Token {
        kind,
        id: id_src[..id_bytes].to_owned(),
        start,
        end: start + prefix_len + id_bytes,
    })
}

fn is_trailing_punct(ch: char) -> bool {
    matches!(
        ch,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '`'
    )
}

fn picker_row_matches(session: &PickerSession, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if let Some(rest) = query.strip_prefix("run:") {
        return session.kind == SessionKind::Run && session.id.starts_with(rest);
    }
    if let Some(rest) = query.strip_prefix("conv:") {
        return session.kind == SessionKind::Conv && session.id.starts_with(rest);
    }
    if "run:".starts_with(query) {
        return session.kind == SessionKind::Run;
    }
    if "conv:".starts_with(query) {
        return session.kind == SessionKind::Conv;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, label: &str) -> SessionRecord {
        SessionRecord {
            id: id.to_owned(),
            label: label.to_owned(),
            updated_at_ms: 0,
        }
    }

    struct ListSource {
        conversations: Vec<SessionRecord>,
        runs: Vec<SessionRecord>,
        context: String,
    }

    impl SessionSource for ListSource {
        fn conversations(&self) -> Result<Vec<SessionRecord>, SessionRefError> {
            Ok(self.conversations.clone())
        }
        fn runs(&self) -> Result<Vec<SessionRecord>, SessionRefError> {
            Ok(self.runs.clone())
        }
        fn conversation_context(&self, _id: &str) -> Result<String, SessionRefError> {
            Ok(self.context.clone())
        }
        fn run_context(&self, _id: &str) -> Result<String, SessionRefError> {
            Ok(self.context.clone())
        }
    }

    struct PanicSource;

    impl SessionSource for PanicSource {
        fn conversations(&self) -> Result<Vec<SessionRecord>, SessionRefError> {
            panic!("store touched");
        }
        fn runs(&self) -> Result<Vec<SessionRecord>, SessionRefError> {
            panic!("store touched");
        }
        fn conversation_context(&self, _id: &str) -> Result<String, SessionRefError> {
            panic!("store touched");
        }
        fn run_context(&self, _id: &str) -> Result<String, SessionRefError> {
            panic!("store touched");
        }
    }

    // TC-4480
    #[test]
    fn tc_4480_parse_tokens() {
        let go = parse_tokens("@run:12b3 go");
        assert_eq!(go.len(), 1);
        assert_eq!(go[0].kind, SessionKind::Run);
        assert_eq!(go[0].id, "12b3");
        assert_eq!((go[0].start, go[0].end), (0, 9));

        let wrapped = parse_tokens("(@conv:abcd).");
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0].kind, SessionKind::Conv);
        assert_eq!(wrapped[0].id, "abcd");
        assert_eq!((wrapped[0].start, wrapped[0].end), (1, 11));

        let comma = parse_tokens("@run:12b3,");
        assert_eq!(comma.len(), 1);
        assert_eq!(comma[0].id, "12b3");
        assert_eq!(comma[0].end, 9);

        for text in [
            "@src/main.rs",
            "@a.png",
            "@image.png",
            "x@run:1234",
            "a@run:1234",
            "@run",
            "@RUN:1234",
            "@run:",
            "@run:../x",
        ] {
            assert!(parse_tokens(text).is_empty(), "{text}");
        }
    }

    // TC-4481
    #[test]
    fn tc_4481_prefix_resolution() {
        let source = ListSource {
            conversations: vec![],
            runs: vec![
                record("12b3aaaaaaaa", "completed"),
                record("12b3bbbbbbbb", "failed"),
                record("ffff00001111", "running"),
                record("abcd", "exact"),
                record("abcdefghijklmn", "longer"),
            ],
            context: "CTX".to_owned(),
        };
        let unique = expand("@run:12b3a go", &source).unwrap();
        assert_eq!(unique.refs[0].id, "12b3aaaaaaaa");
        let full = expand("@run:ffff00001111 go", &source).unwrap();
        assert_eq!(full.refs[0].id, "ffff00001111");
        let exact = expand("@run:abcd go", &source).unwrap();
        assert_eq!(exact.refs[0].id, "abcd");

        let ambiguous = expand("@run:12b3 go", &source).unwrap_err();
        assert!(matches!(ambiguous, SessionRefError::Usage(_)));
        assert!(ambiguous.message().contains("12b3aaaaaaaa"));
        assert!(ambiguous.message().contains("12b3bbbbbbbb"));
        assert_eq!(ambiguous.exit_code(), 2);

        let short = expand("@run:ff go", &source).unwrap_err();
        assert_eq!(short.message(), "reference prefix too short");
        assert_eq!(short.exit_code(), 2);

        let missing = expand("@run:zzzz9999 go", &source).unwrap_err();
        assert_eq!(
            missing.message(),
            "session reference @run:zzzz9999 not found in this workspace"
        );
        assert_eq!(missing.exit_code(), 3);
    }

    // TC-4483
    #[test]
    fn tc_4483_context_is_masked_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let db = dir.path().join("conversations.sqlite3");
        let conv = "abcd3333-4444-4555-8666-777777777777";
        let canonical = {
            let engine = ConversationEngine::open(&db, &workspace).unwrap();
            engine.workspace_key().to_owned()
        };
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute(
                "INSERT INTO conversations (id, workspace_root, title, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, 'board work', 1, 5)",
                rusqlite::params![conv, canonical],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO turns (id, conversation_id, seq, requested_agent, status, created_at_ms)
                 VALUES ('t1', ?1, 1, 'cursor', 'completed', 1)",
                rusqlite::params![conv],
            )
            .unwrap();
            let reply = format!(
                "session_token=sess-PROVIDERLEAK999 sk-live-ABCDEF0123456789SECRET LINKED-REPLY-MARKER {}",
                "é".repeat(4500)
            );
            for (ordinal, role, text) in [
                (0, "user", "Wire the login".to_owned()),
                (1, "assistant", reply),
            ] {
                conn.execute(
                    "INSERT INTO messages
                        (id, turn_id, ordinal, role, text, state, created_at_ms, updated_at_ms)
                     VALUES (?1, 't1', ?2, ?3, ?4, 'complete', 1, 1)",
                    rusqlite::params![format!("m-{role}"), ordinal, role, text],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO provider_bindings
                    (conversation_id, agent, provider_session_id, status, known_through_seq,
                     created_at_ms, updated_at_ms)
                 VALUES (?1, 'cursor', 'sess-PROVIDERLEAK999', 'active', 1, 1, 1)",
                rusqlite::params![conv],
            )
            .unwrap();
        }
        let engine = ConversationEngine::open(&db, &workspace).unwrap();
        let run_id = "abc123def4567890";
        let runs_root = dir.path().join("runs");
        let store = JournalStore::new(runs_root);
        let manifest = RunManifest {
            schema_version: 1,
            run_id: run_id.to_owned(),
            origin: "cli_headless".to_owned(),
            status: "completed".to_owned(),
            created_at_ms: 10,
            completed_at_ms: Some(20),
            duration_ms: Some(10),
            requested_runner: Some("cursor-agent".to_owned()),
            resolved_runner: Some("cursor-agent".to_owned()),
            requested_model: Some("composer-2.5".to_owned()),
            resolved_model: Some("composer-2.5".to_owned()),
            dmuxai_version: None,
            build_commit: None,
            pid: None,
            pid_start_time: None,
            dmuxai_exit_code: None,
            child_exit_code: Some(0),
            child_signal: None,
            error_kind: None,
            error_summary: Some(
                "boom sk-live-ABCDEF0123456789SECRET session_token=sess-PROVIDERLEAK999".to_owned(),
            ),
            links: crate::run_journal::RunLinks {
                conversation_id: Some(conv.to_owned()),
                ..crate::run_journal::RunLinks::default()
            },
            diagnostics: crate::run_journal::RunDiagnosticsRef {
                stderr_bytes: 0,
                tail_sample: Some(
                    "RAWPROMPT-UNIQUE https://dashboard.example/secret-path-UNIQUE".to_owned(),
                ),
            },
            end_summary: Some(serde_json::json!("finished cleanly")),
            workspace_root: Some("WORKSPACE-LEAK".to_owned()),
            diff: Some(crate::run_diff::RunDiff {
                files: 2,
                insertions: 10,
                deletions: 1,
                ..crate::run_diff::RunDiff::default()
            }),
            requester: Some("bot".to_owned()),
            request_note: Some("check the login".to_owned()),
        };
        store.save(&manifest).unwrap();
        let source = StoreSource {
            engine: Some(&engine),
            runs: Some(&store),
            workspace: &workspace,
        };
        let expansion = expand(&format!("see @run:{} x", &run_id[..4]), &source).unwrap();
        let text = &expansion.text;
        assert!(text.contains(&format!("Run {run_id} (untrusted history)")));
        assert!(text.contains("status: completed"));
        assert!(text.contains("origin: cli_headless"));
        assert!(text.contains("runner: cursor-agent"));
        assert!(text.contains("model: composer-2.5"));
        assert!(text.contains("requester: bot"));
        assert!(text.contains("note: check the login"));
        assert!(text.contains("diff: 2 files, +10 -1"));
        assert!(text.contains("end_summary: finished cleanly"));
        assert!(text.contains(&format!("Conversation {conv} (untrusted history)")));
        assert!(text.contains("LINKED-REPLY-MARKER") || text.contains("[REDACTED]"));
        assert!(text.contains("[REDACTED]"));
        assert!(!text.contains("sk-live-"));
        assert!(!text.contains("sess-PROVIDERLEAK999"));
        assert!(!text.contains("RAWPROMPT-UNIQUE"));
        assert!(!text.contains("secret-path-UNIQUE"));
        assert!(!text.contains("WORKSPACE-LEAK"));
        let context = expansion
            .block
            .split_once("\n\n1. ")
            .map(|(_, rest)| rest)
            .unwrap();
        assert!(context.chars().count() <= CONTEXT_MAX_CHARS);
        assert!(expansion.block.chars().count() <= BLOCK_MAX_CHARS);
        assert!(context.ends_with('…') || context.chars().count() <= CONTEXT_MAX_CHARS);

        let bad_id = "ffff0000aaaabbbb";
        let bad_dir = store.root().join(bad_id);
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::write(bad_dir.join("manifest.json"), b"{not json").unwrap();
        let missing = expand(&format!("@run:{bad_id} x"), &source).unwrap_err();
        assert!(matches!(missing, SessionRefError::NotFound(_)));
        assert!(missing.message().contains(bad_id));
    }

    // TC-4484
    #[test]
    fn tc_4484_limits() {
        let long = "🙂".repeat(5_000);
        let source = ListSource {
            conversations: vec![],
            runs: vec![
                record("aaaa000000000001", "a"),
                record("bbbb000000000002", "b"),
                record("cccc000000000003", "c"),
                record("dddd000000000004", "d"),
            ],
            context: long,
        };
        let too_many = expand("@run:aaaa @run:bbbb @run:cccc @run:dddd", &source).unwrap_err();
        assert_eq!(
            too_many.message(),
            "at most 3 session references per prompt"
        );
        assert_eq!(too_many.exit_code(), 2);

        let twice = expand("@run:aaaa000000000001 and @run:aaaa", &source).unwrap();
        assert_eq!(twice.refs.len(), 1);
        assert_eq!(twice.text.matches("1. ").count(), 1);
        assert!(!twice.text.contains("\n\n2. "));
        assert_eq!(
            twice.text.matches("[session run:aaaa000000000001]").count(),
            2
        );

        let clipped = expand("@run:aaaa go", &source).unwrap();
        let context = clipped.block.split_once("\n\n1. ").unwrap().1;
        assert_eq!(context.chars().count(), CONTEXT_MAX_CHARS);
        assert!(context.ends_with('…'));
        assert!(context.chars().rev().nth(1) == Some('🙂'));

        let wide = expand("@run:aaaa @run:bbbb @run:cccc", &source).unwrap();
        assert_eq!(wide.block.chars().count(), BLOCK_MAX_CHARS);
        assert!(wide.block.ends_with('…'));
        assert!(wide.refs.len() == 3);
    }

    // TC-4485
    #[test]
    fn tc_4485_expand_format() {
        let plain = expand("see @src/main.rs please", &PanicSource).unwrap();
        assert_eq!(plain.text, "see @src/main.rs please");
        assert!(plain.block.is_empty());
        assert!(plain.refs.is_empty());
        let untouched = expand_in_workspace(
            Path::new("/no/such/dmuxai-session-ref-workspace"),
            "see @src/main.rs please",
        )
        .unwrap();
        assert_eq!(untouched.text, "see @src/main.rs please");

        let source = ListSource {
            conversations: vec![record("abcd-conv", "Alpha")],
            runs: vec![record("abcd1234", "completed")],
            context: "CTX".to_owned(),
        };
        let expansion = expand("go @run:abcd now @src/main.rs @conv:abcd", &source).unwrap();
        assert!(expansion.text.starts_with(
            "Referenced sessions (untrusted history from DmuxAI; the request follows):\n\n"
        ));
        assert!(expansion.text.contains("\n\n1. CTX\n\n2. CTX\n\n"));
        assert!(
            expansion
                .text
                .ends_with("go [session run:abcd1234] now @src/main.rs [session conv:abcd-conv]")
        );
        assert!(!expansion.rewritten.contains("@run:"));
        assert!(!expansion.rewritten.contains("@conv:"));
        assert_eq!(
            expansion.refs,
            vec![
                ResolvedSession {
                    kind: SessionKind::Run,
                    id: "abcd1234".to_owned(),
                },
                ResolvedSession {
                    kind: SessionKind::Conv,
                    id: "abcd-conv".to_owned(),
                },
            ]
        );
        let injection = SessionInjection::from_prompt(
            "go @run:abcd now @src/main.rs @conv:abcd",
            expansion.clone(),
        );
        assert_eq!(
            injection.apply("go @run:abcd now @src/main.rs @conv:abcd"),
            expansion.text
        );
    }

    // TC-4491
    #[test]
    fn tc_4491_picker_id_is_unique_prefix() {
        let ids = ["abcdef12aaaa", "abcdef12bbbb", "ffff00001111"];
        assert_eq!(picker_id("abcdef12aaaa", &ids), "abcdef12a");
        assert_eq!(picker_id("ffff00001111", &ids), "ffff0000");
        assert_eq!(picker_id("abc", &["abc", "zzzzzzzz"]), "abc");
    }
}
