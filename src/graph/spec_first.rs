//! Spec-first plan insertion, gates, and prompts (SPEC-spec-first-workflow FR-3503..FR-3512,
//! SPEC-test-gate-process-group FR-5040..FR-5044).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::run_journal::{mask_sensitive_tokens, truncate_tail_utf8};
use crate::settings::{SpecFirstMode, WorkflowSettings};

use super::plan_doc::{PLAN_PROMPT, PlanStep};
use super::replan::REPLAN_PROMPT;
use super::types::{GraphEdge, GraphNode, GraphNodeStatus, GraphPlan, NodeRole};

const SPEC_RULE: &str =
    "A plan that changes code starts with a spec step that writes or updates the spec under ";
const OLD_ALLOWED_ROLES: &str =
    "Allowed roles: research, explore, test, implement, draft, plan, route, review.";
const NEW_ALLOWED_ROLES: &str =
    "Allowed roles: spec, research, explore, test, implement, draft, plan, route, review.";

/// Default interval between progress heartbeats emitted while `test_command`
/// runs (FR-3517 / #378).
pub const TEST_GATE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

const TEST_GATE_TAIL_BYTES: usize = 8 * 1024;
const TEST_GATE_RAW_CAP_BYTES: usize = TEST_GATE_TAIL_BYTES * 2;
/// SIGTERM grace before the test-gate process group is SIGKILLed (FR-5040).
const TEST_GATE_KILL_GRACE: Duration = Duration::from_millis(200);
/// Upper bound on waiting for stdout/stderr reader threads after the command ends (FR-5042).
const TEST_GATE_JOIN_BOUND: Duration = Duration::from_secs(1);

/// Recorded test gate outcome (FR-3509/FR-3510).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestGate {
    pub source: String,
    pub command: String,
    pub exit: i32,
    pub duration_ms: u64,
    pub output_tail: String,
}

/// Recorded spec gate outcome (FR-3508/FR-3515).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecGate {
    /// `"changed"`, `"unchanged"`, or `"skipped"`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

/// Result of the spec diff gate (FR-3508/FR-3515).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecGateResult {
    Ok,
    Unchanged(Vec<String>),
    Skipped(&'static str),
    Failed(String),
}

fn is_write_role(role: NodeRole) -> bool {
    matches!(role, NodeRole::Implement | NodeRole::Draft)
}

fn node_index(plan: &GraphPlan) -> HashMap<&str, &GraphNode> {
    plan.nodes.iter().map(|n| (n.id.as_str(), n)).collect()
}

fn build_incoming(plan: &GraphPlan) -> HashMap<String, Vec<String>> {
    let mut incoming: HashMap<String, Vec<String>> = HashMap::new();
    for edge in &plan.edges {
        incoming
            .entry(edge.to.clone())
            .or_default()
            .push(edge.from.clone());
    }
    incoming
}

fn build_outgoing(plan: &GraphPlan) -> HashMap<String, Vec<String>> {
    let mut outgoing: HashMap<String, Vec<String>> = HashMap::new();
    for edge in &plan.edges {
        outgoing
            .entry(edge.from.clone())
            .or_default()
            .push(edge.to.clone());
    }
    outgoing
}

fn ancestors(plan: &GraphPlan, node_id: &str) -> HashSet<String> {
    let incoming = build_incoming(plan);
    let mut seen = HashSet::new();
    let mut stack = vec![node_id.to_owned()];
    while let Some(cur) = stack.pop() {
        if let Some(parents) = incoming.get(&cur) {
            for p in parents {
                if seen.insert(p.clone()) {
                    stack.push(p.clone());
                }
            }
        }
    }
    seen
}

fn is_ancestor(plan: &GraphPlan, from: &str, to: &str) -> bool {
    if from == to {
        return true;
    }
    let outgoing = build_outgoing(plan);
    let mut seen = HashSet::new();
    let mut stack = vec![from.to_owned()];
    while let Some(cur) = stack.pop() {
        if cur == to {
            return true;
        }
        if let Some(nexts) = outgoing.get(&cur) {
            for n in nexts {
                if seen.insert(n.clone()) {
                    stack.push(n.clone());
                }
            }
        }
    }
    false
}

pub fn node_has_spec_ancestor(plan: &GraphPlan, write_id: &str) -> bool {
    let index = node_index(plan);
    ancestors(plan, write_id).into_iter().any(|id| {
        index
            .get(id.as_str())
            .is_some_and(|n| n.role == NodeRole::Spec)
    })
}

fn write_step_ids(plan: &GraphPlan) -> Vec<String> {
    plan.nodes
        .iter()
        .filter(|n| is_write_role(n.role))
        .map(|n| n.id.clone())
        .collect()
}

fn plan_is_tested(plan: &GraphPlan, write_ids: &[String]) -> bool {
    if write_ids.is_empty() {
        return true;
    }
    plan.nodes
        .iter()
        .any(|n| n.role == NodeRole::Test && write_ids.iter().all(|w| is_ancestor(plan, w, &n.id)))
}

fn write_descendants(plan: &GraphPlan, write_id: &str) -> HashSet<String> {
    let index = node_index(plan);
    let outgoing = build_outgoing(plan);
    let mut seen = HashSet::new();
    let mut stack = vec![write_id.to_owned()];
    while let Some(cur) = stack.pop() {
        if let Some(nexts) = outgoing.get(&cur) {
            for n in nexts {
                if seen.insert(n.clone())
                    && index
                        .get(n.as_str())
                        .is_some_and(|node| is_write_role(node.role))
                {
                    stack.push(n.clone());
                }
            }
        }
    }
    seen
}

fn next_free_id(plan: &GraphPlan, prefix: &str) -> String {
    let mut n = 1u32;
    loop {
        let id = format!("{prefix}-{n}");
        if !plan.nodes.iter().any(|node| node.id == id) {
            return id;
        }
        n += 1;
    }
}

fn first_write_step(plan: &GraphPlan) -> Option<&GraphNode> {
    plan.nodes.iter().find(|n| is_write_role(n.role))
}

fn make_spec_node(id: &str, template: &GraphNode, user_prompt: &str, spec_dir: &str) -> GraphNode {
    GraphNode {
        id: id.to_owned(),
        role: NodeRole::Spec,
        job: format!("Write or update the spec under {spec_dir} for: {user_prompt}"),
        runner: template.runner.clone(),
        model_id: template.model_id.clone(),
        skill: template.skill.clone(),
        requires_gate: false,
        status: GraphNodeStatus::Pending,
        attempt: 0,
        task: template.task.clone(),
        started_at_ms: None,
        finished_at_ms: None,
        test_gate: None,
        spec_gate: None,
    }
}

fn make_test_node(id: &str, template: &GraphNode, user_prompt: &str) -> GraphNode {
    GraphNode {
        id: id.to_owned(),
        role: NodeRole::Test,
        job: format!("Run the tests for: {user_prompt}"),
        runner: template.runner.clone(),
        model_id: template.model_id.clone(),
        skill: template.skill.clone(),
        requires_gate: false,
        status: GraphNodeStatus::Pending,
        attempt: 0,
        task: template.task.clone(),
        started_at_ms: None,
        finished_at_ms: None,
        test_gate: None,
        spec_gate: None,
    }
}

/// Makes a plan covered and tested per FR-3503/FR-3504; idempotent.
pub fn apply_spec_first(plan: &mut GraphPlan, wf: &WorkflowSettings) -> Vec<String> {
    if wf.spec_first == SpecFirstMode::Off {
        return Vec::new();
    }
    let write_ids = write_step_ids(plan);
    if write_ids.is_empty() {
        return Vec::new();
    }

    let mut inserted = Vec::new();
    let spec_dir = wf.spec_dir.as_str();

    let uncovered: Vec<String> = write_ids
        .iter()
        .filter(|id| !node_has_spec_ancestor(plan, id))
        .cloned()
        .collect();

    let need_spec = !uncovered.is_empty();
    let need_test = wf.require_tests && !plan_is_tested(plan, &write_ids);

    if !need_spec && !need_test {
        return Vec::new();
    }

    let template = first_write_step(plan).expect("write step exists").clone();

    if need_spec {
        let spec_id = next_free_id(plan, "spec");
        let spec_node = make_spec_node(&spec_id, &template, &plan.user_prompt, spec_dir);
        let uncovered_roots: Vec<String> = uncovered
            .iter()
            .filter(|id| {
                !uncovered
                    .iter()
                    .any(|other| other.as_str() != id.as_str() && is_ancestor(plan, other, id))
            })
            .cloned()
            .collect();
        for to in uncovered_roots {
            plan.edges.push(GraphEdge {
                from: spec_id.clone(),
                to,
            });
        }
        plan.nodes.insert(0, spec_node);
        inserted.push(spec_id);
    }

    if need_test {
        let write_ids = write_step_ids(plan);
        let test_id = next_free_id(plan, "test");
        let test_node = make_test_node(&test_id, &template, &plan.user_prompt);
        for write_id in &write_ids {
            if write_descendants(plan, write_id).is_empty() {
                plan.edges.push(GraphEdge {
                    from: write_id.clone(),
                    to: test_id.clone(),
                });
            }
        }
        plan.nodes.push(test_node);
        inserted.push(test_id);
    }

    inserted
}

/// Expands plan steps the way [`apply_spec_first`] expands their graph
/// (FR-3503, FR-3715). `graph` must be the validated graph of `steps`.
/// Returns the steps a run executes and the ids of the inserted steps;
/// existing steps keep their fields and only gain the new dependencies.
pub fn expand_plan_steps(
    steps: &[PlanStep],
    graph: &GraphPlan,
    wf: &WorkflowSettings,
) -> (Vec<PlanStep>, Vec<String>) {
    let mut expanded = graph.clone();
    let inserted = apply_spec_first(&mut expanded, wf);
    if inserted.is_empty() {
        return (steps.to_vec(), inserted);
    }
    let template_step = first_write_step(graph)
        .and_then(|node| steps.iter().find(|step| step.id == node.id))
        .cloned()
        .unwrap_or_default();
    let incoming = build_incoming(&expanded);
    let out = expanded
        .nodes
        .iter()
        .filter_map(|node| {
            let deps = incoming.get(&node.id).cloned().unwrap_or_default();
            if let Some(step) = steps.iter().find(|step| step.id == node.id) {
                let mut step = step.clone();
                for dep in deps {
                    if !step.depends_on.contains(&dep) {
                        step.depends_on.push(dep);
                    }
                }
                Some(step)
            } else if inserted.contains(&node.id) {
                Some(PlanStep {
                    id: node.id.clone(),
                    role: node.role.to_string(),
                    job: node.job.clone(),
                    runner: template_step.runner.clone(),
                    model: template_step.model.clone(),
                    depends_on: deps,
                    sensitive: None,
                    task: template_step.task.clone(),
                    ..Default::default()
                })
            } else {
                None
            }
        })
        .collect();
    (out, inserted)
}

/// Whether a step carries the fixed job [`apply_spec_first`] gives the spec
/// and test steps it inserts for `user_prompt` (FR-3715).
pub fn is_spec_first_step(role: &str, job: &str, user_prompt: &str) -> bool {
    match role {
        "spec" => {
            job.starts_with("Write or update the spec under ")
                && job.ends_with(&format!(" for: {user_prompt}"))
        }
        "test" => job == format!("Run the tests for: {user_prompt}"),
        _ => false,
    }
}

/// Builds the spec → implement → test graph for simple runs (FR-3505).
pub fn three_step_plan(base: GraphPlan) -> GraphPlan {
    let wf = WorkflowSettings {
        require_tests: true,
        ..WorkflowSettings::default()
    };
    let mut plan = base;
    apply_spec_first(&mut plan, &wf);
    plan
}

pub fn plan_prompt_for(mode: SpecFirstMode, spec_dir: &str) -> String {
    if mode == SpecFirstMode::Off {
        return PLAN_PROMPT.to_owned();
    }
    let rule = format!(
        "{SPEC_RULE}{spec_dir}; every implement or draft step depends on it, and a test step depends on every implement or draft step. Other roles have no fixed order."
    );
    let mut out = PLAN_PROMPT.replace(OLD_ALLOWED_ROLES, NEW_ALLOWED_ROLES);
    out.push('\n');
    out.push_str(&rule);
    out
}

pub fn replan_prompt_for(mode: SpecFirstMode, spec_dir: &str) -> String {
    if mode == SpecFirstMode::Off {
        return REPLAN_PROMPT.to_owned();
    }
    let rule = format!(
        "{SPEC_RULE}{spec_dir}; every implement or draft step depends on it, and a test step depends on every implement or draft step. Other roles have no fixed order."
    );
    let mut out = REPLAN_PROMPT.replace(OLD_ALLOWED_ROLES, NEW_ALLOWED_ROLES);
    out.push('\n');
    out.push_str(&rule);
    out
}

pub fn spec_node_directive(spec_dir: &str) -> String {
    format!(
        "Write or update a spec under {spec_dir} with FR and TC rows for this request. Change no file outside {spec_dir}."
    )
}

/// Job prefix of the spec step that stands for the approved interview SPEC
/// (SPEC-grill-interview FR-3905, FR-3908).
pub const INTERVIEW_SPEC_JOB_PREFIX: &str = "Approved interview SPEC: ";

/// Display form of a step job. The stored interview spec job keeps its
/// binding prefix; the card shows only the confirmed path (UX-5144).
pub fn human_step_job(job: &str) -> String {
    let Some(rest) = job.trim().strip_prefix(INTERVIEW_SPEC_JOB_PREFIX) else {
        return job.trim().to_owned();
    };
    let path = rest
        .split(" (sha256 ")
        .next()
        .unwrap_or(rest)
        .trim()
        .trim_end_matches('.');
    if path.is_empty() {
        "Confirmed SPEC".to_owned()
    } else {
        format!("Confirmed SPEC {path}")
    }
}

pub fn interview_spec_job(spec_path: &str, spec_hash: &str) -> String {
    format!(
        "{INTERVIEW_SPEC_JOB_PREFIX}{spec_path} (sha256 {spec_hash}). Keep it as the spec of this run: if reviewer feedback is attached, revise that file to address it; otherwise do not rewrite it."
    )
}

/// `(node id, spec path, bound hash)` of a plan's interview spec step.
pub fn interview_spec_binding(plan: &GraphPlan) -> Option<(String, String, String)> {
    plan.nodes.iter().find_map(|node| {
        if node.role != NodeRole::Spec {
            return None;
        }
        let rest = node.job.strip_prefix(INTERVIEW_SPEC_JOB_PREFIX)?;
        let (path, tail) = rest.split_once(" (sha256 ")?;
        let (hash, _) = tail.split_once(')')?;
        Some((node.id.clone(), path.to_owned(), hash.to_owned()))
    })
}

/// Makes the already written and approved-to-be interview SPEC the plan's
/// spec step (FR-3905, FR-3515): a planner `spec` step (or a new one) becomes
/// a completed step with an `unchanged` spec gate that every write step
/// depends on, so no second "write the spec" step runs. Idempotent; returns
/// the id when a step was inserted.
pub fn apply_interview_spec(
    plan: &mut GraphPlan,
    spec_path: &str,
    spec_hash: &str,
) -> Option<String> {
    let job = interview_spec_job(spec_path, spec_hash);
    let existing = interview_spec_binding(plan)
        .map(|(id, _, _)| id)
        .or_else(|| {
            plan.nodes
                .iter()
                .find(|node| node.role == NodeRole::Spec)
                .map(|node| node.id.clone())
        });
    let mut inserted = None;
    let spec_id = match existing {
        Some(id) => id,
        None => {
            let template = first_write_step(plan).or(plan.nodes.first())?.clone();
            let id = next_free_id(plan, "spec");
            let uncovered: Vec<String> = write_step_ids(plan)
                .into_iter()
                .filter(|wid| !node_has_spec_ancestor(plan, wid))
                .collect();
            let roots: Vec<String> = uncovered
                .iter()
                .filter(|wid| {
                    !uncovered
                        .iter()
                        .any(|other| other != *wid && is_ancestor(plan, other, wid))
                })
                .cloned()
                .collect();
            for to in roots {
                plan.edges.push(GraphEdge {
                    from: id.clone(),
                    to,
                });
            }
            plan.nodes
                .insert(0, make_spec_node(&id, &template, &plan.user_prompt, ""));
            inserted = Some(id.clone());
            id
        }
    };
    if let Some(node) = plan.nodes.iter_mut().find(|node| node.id == spec_id) {
        node.job = job;
        node.status = GraphNodeStatus::Completed;
        node.spec_gate = Some(SpecGate {
            outcome: "unchanged".to_owned(),
            paths: vec![spec_path.to_owned()],
        });
    }
    inserted
}

/// Binds the interview spec step to `spec_hash` (after a spec review
/// approved that content, FR-3908).
pub fn rebind_interview_spec(plan: &mut GraphPlan, spec_hash: &str) -> bool {
    let Some((id, path, old)) = interview_spec_binding(plan) else {
        return false;
    };
    if old == spec_hash {
        return false;
    }
    if let Some(node) = plan.nodes.iter_mut().find(|node| node.id == id) {
        node.job = interview_spec_job(&path, spec_hash);
    }
    true
}

/// Current 16-hex hash of the interview SPEC of `plan`, when it has one.
pub fn interview_spec_current_hash(plan: &GraphPlan, workspace: &Path) -> Option<String> {
    let (_, path, _) = interview_spec_binding(plan)?;
    let bytes = std::fs::read(workspace.join(&path)).unwrap_or_default();
    Some(super::interview::doc_hash(&bytes))
}

/// FR-3908: an implement or draft step may start only while the SPEC on disk
/// still has the approved hash; otherwise it fails closed.
pub fn check_interview_spec_binding(plan: &GraphPlan, workspace: &Path) -> Result<(), String> {
    let Some((_, path, bound)) = interview_spec_binding(plan) else {
        return Ok(());
    };
    let current = interview_spec_current_hash(plan, workspace).unwrap_or_default();
    if current == bound {
        Ok(())
    } else {
        Err(format!(
            "the approved SPEC {path} changed outside the review (sha256 {bound} -> {current}); a new spec review is required before implementation"
        ))
    }
}

pub fn implement_after_spec_directive() -> String {
    "Follow the spec written by the earlier spec step.".to_owned()
}

pub fn test_node_directive(wf: &WorkflowSettings) -> String {
    if !wf.test_command.trim().is_empty() {
        format!(
            "After this step dmuxai runs `{}`; make sure it passes.",
            wf.test_command.trim()
        )
    } else {
        "Run the project's tests. End your reply with one line: DMUXAI_TESTS: {\"command\": \"<what you ran>\", \"exit\": <exit code>}".to_owned()
    }
}

pub fn lite_directive(spec_dir: &str, wf: &WorkflowSettings) -> String {
    let mut parts = vec![spec_node_directive(spec_dir)];
    parts.push(implement_after_spec_directive());
    parts.push(test_node_directive(wf));
    format!(
        "Spec first in one turn: {}\nThen implement.\n{}\n\n{}",
        parts[0],
        parts[2],
        crate::graph::WORKSPACE_BOUNDARY_RULE
    )
}

fn path_under_spec_dir(path: &str, spec_dir: &str) -> bool {
    let norm = path.replace('\\', "/");
    let dir = spec_dir.trim().trim_matches('/').replace('\\', "/");
    norm == dir || norm.starts_with(&format!("{dir}/"))
}

fn ignore_dmuxai_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    norm == ".dmuxai" || norm.starts_with(".dmuxai/")
}

/// Workspace git porcelain snapshot (FR-3508).
pub fn spec_snapshot(workspace: &Path) -> Option<BTreeMap<String, String>> {
    snapshot_impl(workspace, None)
}

/// Like [`spec_snapshot`], but entries under `spec_dir` also carry a size and
/// modification-time fingerprint, so a spec file that stays untracked or
/// modified between two snapshots still counts as changed when a step rewrites
/// it (a spec re-run after Request changes, SPEC-spec-review-gate FR-3705).
pub fn spec_snapshot_in(workspace: &Path, spec_dir: &str) -> Option<BTreeMap<String, String>> {
    snapshot_impl(workspace, Some(spec_dir))
}

fn file_fingerprint(workspace: &Path, path: &str) -> String {
    let Ok(meta) = std::fs::symlink_metadata(workspace.join(path)) else {
        return "|gone".to_owned();
    };
    let nanos = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("|{}:{nanos}", meta.len())
}

fn snapshot_impl(workspace: &Path, spec_dir: Option<&str>) -> Option<BTreeMap<String, String>> {
    if !workspace.join(".git").exists() {
        let output = Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(workspace)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
    }
    let output = Command::new("git")
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .current_dir(workspace)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut map = BTreeMap::new();
    let bytes = output.stdout;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 3 > bytes.len() {
            break;
        }
        let status = String::from_utf8_lossy(&bytes[i..i + 2]).to_string();
        i += 3;
        let start = i;
        while i < bytes.len() && bytes[i] != 0 {
            i += 1;
        }
        let path = String::from_utf8_lossy(&bytes[start..i]).to_string();
        i += 1;
        if status.starts_with('R') || status.starts_with('C') {
            let start2 = i;
            while i < bytes.len() && bytes[i] != 0 {
                i += 1;
            }
            let new_path = String::from_utf8_lossy(&bytes[start2..i]).to_string();
            i += 1;
            map.insert(new_path, status.clone());
        } else {
            map.insert(path, status);
        }
    }
    if let Some(dir) = spec_dir {
        for (path, status) in map.iter_mut() {
            if path_under_spec_dir(path, dir) {
                status.push_str(&file_fingerprint(workspace, path));
            }
        }
    }
    Some(map)
}

/// Like [`spec_snapshot`], with a size and mtime fingerprint on every listed
/// path, so a rewrite of an already changed file still counts (the grill
/// doc-write confinement, SPEC-grill-interview FR-3905).
pub(crate) fn fingerprint_snapshot(workspace: &Path) -> Option<BTreeMap<String, String>> {
    let mut map = snapshot_impl(workspace, None)?;
    for (path, status) in map.iter_mut() {
        status.push_str(&file_fingerprint(workspace, path));
    }
    Some(map)
}

/// Paths (outside `.dmuxai/`) whose entry differs between two snapshots,
/// including paths that went back to clean.
pub(crate) fn changed_paths_since(
    before: Option<&BTreeMap<String, String>>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed = changed_since(before, after);
    if let Some(before) = before {
        for path in before.keys() {
            if !after.contains_key(path) && !ignore_dmuxai_path(path) && !changed.contains(path) {
                changed.push(path.clone());
            }
        }
    }
    changed
}

pub fn ensure_spec_dir(workspace: &Path, spec_dir: &str) -> io::Result<()> {
    std::fs::create_dir_all(workspace.join(spec_dir))
}

fn changed_since(
    before: Option<&BTreeMap<String, String>>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (path, status) in after {
        if ignore_dmuxai_path(path) {
            continue;
        }
        let is_changed = match before {
            None => true,
            Some(prev) => prev.get(path) != Some(status),
        };
        if is_changed {
            changed.push(path.clone());
        }
    }
    changed
}

/// Workspace-relative paths under `spec_dir` that changed since `before`
/// (the paths a spec review shows, SPEC-spec-review-gate FR-3703). Sorted; never
/// contains a path outside `spec_dir` or one that escapes the workspace.
pub fn changed_spec_paths(
    before: Option<&BTreeMap<String, String>>,
    workspace: &Path,
    spec_dir: &str,
) -> Vec<String> {
    let Some(after) = snapshot_impl(workspace, Some(spec_dir)) else {
        return Vec::new();
    };
    changed_since(before, &after)
        .into_iter()
        .filter(|path| path_under_spec_dir(path, spec_dir) && !path.split('/').any(|c| c == ".."))
        .collect()
}

fn existing_spec_under_dir(
    workspace: &Path,
    spec_dir: &str,
    canon_spec_dir: &Path,
    candidate: &str,
) -> Option<String> {
    let dir = spec_dir.trim().trim_matches('/').replace('\\', "/");
    if dir.is_empty() {
        return None;
    }
    let rel = candidate.replace('\\', "/");
    let rel = rel.strip_prefix("./").unwrap_or(&rel);
    if rel.is_empty()
        || rel.starts_with('/')
        || rel == dir
        || !path_under_spec_dir(rel, &dir)
        || rel
            .split('/')
            .any(|comp| comp.is_empty() || comp == "." || comp == "..")
    {
        return None;
    }
    let full = workspace.join(rel);
    if !full.is_file() {
        return None;
    }
    let canon = std::fs::canonicalize(&full).ok()?;
    if !canon.starts_with(canon_spec_dir) {
        return None;
    }
    Some(rel.to_owned())
}

/// Existing regular files under `spec_dir` explicitly named in `texts`
/// (workspace-relative, sorted, deduplicated; rejects traversal or symlinks
/// outside `spec_dir`, FR-3515 / #376).
pub fn referenced_existing_specs<'a>(
    workspace: &Path,
    spec_dir: &str,
    texts: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let dir = spec_dir.trim().trim_matches('/').replace('\\', "/");
    if dir.is_empty() {
        return Vec::new();
    }
    let Ok(canon_spec_dir) = std::fs::canonicalize(workspace.join(&dir)) else {
        return Vec::new();
    };
    let dir_prefix = format!("{dir}/");
    let mut found = BTreeSet::new();

    for text in texts {
        for raw_token in text.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | ',' | ';'
                )
        }) {
            if raw_token.is_empty() {
                continue;
            }
            let without_fragment = raw_token.split_once('#').map_or(raw_token, |(p, _)| p);
            let normalized = without_fragment.replace('\\', "/");
            let trimmed = normalized
                .trim_end_matches(['.', ':', '?', '!'])
                .trim_start_matches([':', '?', '!']);
            let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
            if trimmed.is_empty() {
                continue;
            }
            if let Some(idx) = trimmed.find(&dir_prefix) {
                let slice = &trimmed[idx..];
                if let Some(valid) =
                    existing_spec_under_dir(workspace, &dir, &canon_spec_dir, slice)
                {
                    found.insert(valid);
                    continue;
                }
            }
            if !trimmed.contains('/') && trimmed.starts_with("SPEC-") && trimmed.ends_with(".md") {
                let joined = format!("{dir}/{trimmed}");
                if let Some(valid) =
                    existing_spec_under_dir(workspace, &dir, &canon_spec_dir, &joined)
                {
                    found.insert(valid);
                }
            }
        }
    }

    found.into_iter().collect()
}

/// Existing spec files under `spec_dir` named by a plan's user prompt, node
/// jobs, or tasks (FR-3515 / #376).
pub fn plan_spec_references(plan: &GraphPlan, workspace: &Path, spec_dir: &str) -> Vec<String> {
    let mut texts: Vec<&str> = Vec::with_capacity(1 + plan.nodes.len() + plan.tasks.len() * 2);
    texts.push(plan.user_prompt.as_str());
    for node in &plan.nodes {
        texts.push(node.job.as_str());
    }
    for task in &plan.tasks {
        texts.push(task.title.as_str());
        texts.push(task.done_check.as_str());
        for area in &task.areas {
            texts.push(area.as_str());
        }
    }
    referenced_existing_specs(workspace, spec_dir, texts)
}

pub fn check_spec_gate(
    before: Option<&BTreeMap<String, String>>,
    workspace: &Path,
    spec_dir: &str,
    lite: bool,
) -> SpecGateResult {
    check_spec_gate_with_refs(before, workspace, spec_dir, lite, &[])
}

/// Like [`check_spec_gate`], but allows an unchanged spec when `referenced_specs`
/// names one or more existing regular files under `spec_dir` (FR-3515 / #376).
pub fn check_spec_gate_with_refs(
    before: Option<&BTreeMap<String, String>>,
    workspace: &Path,
    spec_dir: &str,
    lite: bool,
    referenced_specs: &[String],
) -> SpecGateResult {
    let after = match snapshot_impl(workspace, Some(spec_dir)) {
        Some(map) => map,
        None => return SpecGateResult::Skipped("spec gate skipped (not a git workspace)"),
    };
    let changed = changed_since(before, &after);

    if !lite {
        let outside: Vec<String> = changed
            .iter()
            .filter(|p| !path_under_spec_dir(p, spec_dir))
            .cloned()
            .collect();
        if !outside.is_empty() {
            return SpecGateResult::Failed(format!(
                "spec step changed files outside {spec_dir}: {}",
                outside.join(", ")
            ));
        }
    }

    let under_spec: Vec<String> = changed
        .iter()
        .filter(|p| path_under_spec_dir(p, spec_dir))
        .cloned()
        .collect();

    if under_spec.is_empty() {
        if !referenced_specs.is_empty()
            && let Ok(canon_spec_dir) =
                std::fs::canonicalize(workspace.join(spec_dir.trim().trim_matches('/')))
        {
            let valid: Vec<String> = referenced_specs
                .iter()
                .filter_map(|p| existing_spec_under_dir(workspace, spec_dir, &canon_spec_dir, p))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if !valid.is_empty() {
                return SpecGateResult::Unchanged(valid);
            }
        }
        return SpecGateResult::Failed(format!("spec step did not write a spec under {spec_dir}"));
    }

    SpecGateResult::Ok
}

struct RollingTail {
    buf: VecDeque<u8>,
    cap: usize,
}

impl RollingTail {
    fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap),
            cap,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.cap == 0 || bytes.is_empty() {
            return;
        }
        if bytes.len() >= self.cap {
            self.buf.clear();
            self.buf.extend(&bytes[bytes.len() - self.cap..]);
            return;
        }
        let overflow = self
            .buf
            .len()
            .saturating_add(bytes.len())
            .saturating_sub(self.cap);
        if overflow > 0 {
            self.buf.drain(..overflow);
        }
        self.buf.extend(bytes);
    }

    fn to_lossy_string(&self) -> String {
        let (a, b) = self.buf.as_slices();
        let mut all = Vec::with_capacity(a.len() + b.len());
        all.extend_from_slice(a);
        all.extend_from_slice(b);
        String::from_utf8_lossy(&all).into_owned()
    }
}

fn drain_pipe(mut reader: impl io::Read, tail: Arc<Mutex<RollingTail>>) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Ok(mut guard) = tail.lock() {
                    guard.push(&buf[..n]);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // FR-5044: any other read error ends this drain instead of spinning.
            Err(_) => break,
        }
    }
}

fn collected_output_tail(tail: &Arc<Mutex<RollingTail>>) -> String {
    let raw = tail
        .lock()
        .map(|guard| guard.to_lossy_string())
        .unwrap_or_default();
    let masked = mask_sensitive_tokens(&raw);
    truncate_tail_utf8(&masked, TEST_GATE_TAIL_BYTES).to_owned()
}

fn join_reader_bounded(handle: std::thread::JoinHandle<()>, deadline: Instant) {
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            // Detach: dropping JoinHandle does not wait for the thread.
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = handle.join();
}

fn finish_output_tail(
    out_handle: Option<std::thread::JoinHandle<()>>,
    err_handle: Option<std::thread::JoinHandle<()>>,
    tail: &Arc<Mutex<RollingTail>>,
) -> String {
    let deadline = deadline_after(Instant::now(), TEST_GATE_JOIN_BOUND);
    if let Some(handle) = out_handle {
        join_reader_bounded(handle, deadline);
    }
    if let Some(handle) = err_handle {
        join_reader_bounded(handle, deadline);
    }
    collected_output_tail(tail)
}

fn deadline_after(start: Instant, timeout: Duration) -> Instant {
    start.checked_add(timeout).unwrap_or_else(|| {
        start
            .checked_add(Duration::from_secs(u64::MAX / 4))
            .unwrap_or(start)
    })
}

fn recorded_wait_error_tail(collected: String, err: &io::Error) -> String {
    if collected.is_empty() {
        mask_sensitive_tokens(&err.to_string())
    } else {
        collected
    }
}

#[cfg(unix)]
fn process_group_alive(pgid: i32) -> bool {
    pgid > 0 && unsafe { libc::killpg(pgid, 0) == 0 }
}

#[cfg(unix)]
fn kill_process_group(pgid: i32) {
    if pgid <= 0 {
        return;
    }
    // SAFETY: the test command is spawned with process_group(0), so pgid is that group.
    unsafe {
        libc::killpg(pgid, libc::SIGTERM);
    }
    let grace = deadline_after(Instant::now(), TEST_GATE_KILL_GRACE);
    while Instant::now() < grace {
        if !process_group_alive(pgid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Always SIGKILL remaining members, even if the leader already exited (FR-5040).
    unsafe {
        libc::killpg(pgid, libc::SIGKILL);
    }
}

#[cfg(unix)]
fn kill_child_process_group(child: &mut std::process::Child) {
    let pgid = child.id() as i32;
    kill_process_group(pgid);
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs `sh -c cmd` and records output (FR-3509, FR-3517).
pub fn run_test_command(
    workspace: &Path,
    cmd: &str,
    timeout: Duration,
) -> (TestGate, Result<(), String>) {
    run_test_command_with_heartbeat(workspace, cmd, timeout, Duration::ZERO, |_| {})
}

/// Runs `sh -c cmd`, draining stdout and stderr concurrently into a bounded
/// tail buffer while the child runs, and calling `on_heartbeat(elapsed)` every
/// `heartbeat_interval` (when non-zero) (FR-3509, FR-3517 / #378).
pub fn run_test_command_with_heartbeat<F>(
    workspace: &Path,
    cmd: &str,
    timeout: Duration,
    heartbeat_interval: Duration,
    mut on_heartbeat: F,
) -> (TestGate, Result<(), String>)
where
    F: FnMut(Duration),
{
    let start = Instant::now();
    let mut command = Command::new("sh");
    command.arg("-c").arg(cmd).current_dir(workspace);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            let gate = TestGate {
                source: "command".to_owned(),
                command: cmd.to_owned(),
                exit: 127,
                duration_ms: 0,
                output_tail: mask_sensitive_tokens(&e.to_string()),
            };
            return (gate, Err("test_command failed (exit 127)".to_owned()));
        }
    };
    #[cfg(unix)]
    let pgid = child.id() as i32;

    let tail_buf = Arc::new(Mutex::new(RollingTail::new(TEST_GATE_RAW_CAP_BYTES)));
    let out_handle = child.stdout.take().map(|out| {
        let buf = Arc::clone(&tail_buf);
        std::thread::spawn(move || drain_pipe(out, buf))
    });
    let err_handle = child.stderr.take().map(|err| {
        let buf = Arc::clone(&tail_buf);
        std::thread::spawn(move || drain_pipe(err, buf))
    });

    let deadline = deadline_after(start, timeout);
    let mut next_heartbeat =
        (!heartbeat_interval.is_zero()).then(|| deadline_after(start, heartbeat_interval));
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    #[cfg(unix)]
                    kill_child_process_group(&mut child);
                    #[cfg(not(unix))]
                    {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    let tail = finish_output_tail(out_handle, err_handle, &tail_buf);
                    let gate = TestGate {
                        source: "command".to_owned(),
                        command: cmd.to_owned(),
                        exit: 124,
                        duration_ms: start.elapsed().as_millis() as u64,
                        output_tail: tail,
                    };
                    let secs = timeout.as_secs();
                    return (gate, Err(format!("test_command timed out after {secs}s")));
                }
                if let Some(due) = next_heartbeat
                    && now >= due
                {
                    on_heartbeat(now.saturating_duration_since(start));
                    next_heartbeat = Some(deadline_after(now, heartbeat_interval));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                #[cfg(unix)]
                kill_child_process_group(&mut child);
                #[cfg(not(unix))]
                {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                let tail = finish_output_tail(out_handle, err_handle, &tail_buf);
                let gate = TestGate {
                    source: "command".to_owned(),
                    command: cmd.to_owned(),
                    exit: 1,
                    duration_ms: start.elapsed().as_millis() as u64,
                    output_tail: recorded_wait_error_tail(tail, &e),
                };
                return (gate, Err("test_command failed (exit 1)".to_owned()));
            }
        }
    };

    let exit = status.map(|s| s.code().unwrap_or(1)).unwrap_or(124);
    // Leader is reaped; leftover descendants can still hold the pipes (FR-5041).
    #[cfg(unix)]
    kill_process_group(pgid);
    let tail = finish_output_tail(out_handle, err_handle, &tail_buf);
    let gate = TestGate {
        source: "command".to_owned(),
        command: cmd.to_owned(),
        exit,
        duration_ms: start.elapsed().as_millis() as u64,
        output_tail: tail,
    };
    if exit == 0 {
        (gate, Ok(()))
    } else {
        (gate, Err(format!("test_command failed (exit {exit})")))
    }
}

pub fn parse_tests_marker(reply: &str) -> Option<TestGate> {
    let line = reply
        .lines()
        .find(|l| l.trim_start().starts_with("DMUXAI_TESTS:"))?;
    let json_part = line.split_once(':').map(|(_, j)| j.trim())?;
    let value: serde_json::Value = serde_json::from_str(json_part).ok()?;
    let command = value.get("command")?.as_str()?.to_owned();
    let exit = value.get("exit")?.as_i64()? as i32;
    Some(TestGate {
        source: "marker".to_owned(),
        command,
        exit,
        duration_ms: 0,
        output_tail: String::new(),
    })
}

pub fn check_marker_gate(reply: &str, require_tests: bool) -> Result<Option<TestGate>, String> {
    if !require_tests {
        return Ok(None);
    }
    match parse_tests_marker(reply) {
        Some(gate) if gate.exit == 0 => Ok(Some(gate)),
        Some(_) => Err("test step did not report a passing test run (DMUXAI_TESTS)".to_owned()),
        None => Err("test step did not report a passing test run (DMUXAI_TESTS)".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::WorkflowSettings;

    // TC-5144 / UX-5144: the stored spec job keeps its binding prefix, and the
    // card text drops the internal instruction.
    #[test]
    fn tc_5144_human_step_job_hides_internal_directive() {
        let job = interview_spec_job("docs/specs/SPEC-login.md", "abcdef1234567890");
        assert!(job.contains("Keep it as the spec of this run"));
        assert_eq!(
            human_step_job(&job),
            "Confirmed SPEC docs/specs/SPEC-login.md"
        );
        assert_eq!(human_step_job("ship the login page"), "ship the login page");
        let (id, path, hash) = interview_spec_binding(&{
            let mut plan = sample_write_plan();
            plan.nodes[0].role = NodeRole::Spec;
            plan.nodes[0].job = job;
            plan
        })
        .expect("binding still parses the stored job");
        assert_eq!(id, "step-1");
        assert_eq!(path, "docs/specs/SPEC-login.md");
        assert_eq!(hash, "abcdef1234567890");
    }

    fn sample_write_plan() -> GraphPlan {
        GraphPlan {
            schema: "cursor-agent-graph/v1".to_owned(),
            id: "p1".to_owned(),
            orchestrator_model: "composer-2.5".to_owned(),
            user_prompt: "fix bug".to_owned(),
            nodes: vec![GraphNode {
                id: "step-1".to_owned(),
                role: NodeRole::Implement,
                job: "fix".to_owned(),
                runner: "cursor".to_owned(),
                model_id: "composer-2.5".to_owned(),
                skill: None,
                requires_gate: false,
                status: GraphNodeStatus::Pending,
                attempt: 0,
                task: Some("task-1".to_owned()),
                started_at_ms: None,
                finished_at_ms: None,
                test_gate: None,
                spec_gate: None,
            }],
            edges: vec![],
            limits: Default::default(),
            tasks: vec![],
            dynamic_cap: None,
            workflow: None,
        }
    }

    // TC-3909 / FR-3908, FR-3515: an approved interview SPEC becomes the
    // completed spec step, so spec-first adds no second spec step; implement
    // may start only while the SPEC keeps the approved hash, and an
    // out-of-band edit fails closed until a review rebinds the new content.
    #[test]
    fn tc_3909_execution_bound_to_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::create_dir_all(ws.join("docs/specs")).unwrap();
        std::fs::write(
            ws.join("docs/specs/SPEC-audit.md"),
            "# SPEC: audit
",
        )
        .unwrap();
        let hash = super::super::interview::doc_hash(b"# SPEC: audit\n");
        let mut plan = sample_write_plan();
        let inserted = apply_interview_spec(&mut plan, "docs/specs/SPEC-audit.md", &hash);
        assert_eq!(inserted.as_deref(), Some("spec-1"));
        assert!(apply_interview_spec(&mut plan, "docs/specs/SPEC-audit.md", &hash).is_none());
        let wf = WorkflowSettings {
            require_tests: true,
            ..WorkflowSettings::default()
        };
        let added = apply_spec_first(&mut plan, &wf);
        assert_eq!(added, ["test-1"], "no second spec step");
        let specs: Vec<&GraphNode> = plan
            .nodes
            .iter()
            .filter(|n| n.role == NodeRole::Spec)
            .collect();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].status, GraphNodeStatus::Completed);
        assert_eq!(specs[0].spec_gate.as_ref().unwrap().outcome, "unchanged");
        assert!(node_has_spec_ancestor(&plan, "step-1"));
        let (_, path, bound) = interview_spec_binding(&plan).unwrap();
        assert_eq!(path, "docs/specs/SPEC-audit.md");
        assert_eq!(bound, hash);
        assert!(check_interview_spec_binding(&plan, ws).is_ok());

        std::fs::write(
            ws.join("docs/specs/SPEC-audit.md"),
            "# SPEC: audit (edited)\n",
        )
        .unwrap();
        let error = check_interview_spec_binding(&plan, ws).unwrap_err();
        assert!(error.contains("new spec review"), "{error}");
        let current = interview_spec_current_hash(&plan, ws).unwrap();
        assert!(rebind_interview_spec(&mut plan, &current));
        assert!(check_interview_spec_binding(&plan, ws).is_ok());

        // A rebuilt plan (approval replays the revision steps) is re-marked.
        let mut rebuilt = plan.clone();
        for node in &mut rebuilt.nodes {
            node.status = GraphNodeStatus::Pending;
        }
        assert!(apply_interview_spec(&mut rebuilt, "docs/specs/SPEC-audit.md", &current).is_none());
        assert_eq!(rebuilt.nodes[0].status, GraphNodeStatus::Completed);
    }

    #[test]
    fn tc_3502_plan_prompt_spec_rule() {
        let off = plan_prompt_for(SpecFirstMode::Off, "docs/specs");
        assert_eq!(off, PLAN_PROMPT);
        let full = plan_prompt_for(SpecFirstMode::Full, "docs/specs");
        assert!(full.contains("spec,"));
        assert!(full.contains("docs/specs"));
        let replan = replan_prompt_for(SpecFirstMode::Full, "docs/specs");
        assert!(replan.contains("spec,"));
    }

    #[test]
    fn tc_3503_auto_insert_cases() {
        let wf = WorkflowSettings::default();
        // research only — unchanged
        let mut research = GraphPlan {
            nodes: vec![GraphNode {
                id: "r1".to_owned(),
                role: NodeRole::Research,
                job: "look".to_owned(),
                runner: "cursor".to_owned(),
                model_id: "composer-2.5".to_owned(),
                skill: None,
                requires_gate: false,
                status: GraphNodeStatus::Pending,
                attempt: 0,
                task: None,
                started_at_ms: None,
                finished_at_ms: None,
                test_gate: None,
                spec_gate: None,
            }],
            ..sample_write_plan()
        };
        research.nodes = vec![research.nodes[0].clone()];
        assert!(apply_spec_first(&mut research, &wf).is_empty());

        // implement only
        let mut only_impl = sample_write_plan();
        let ids = apply_spec_first(&mut only_impl, &wf);
        assert_eq!(ids, vec!["spec-1", "test-1"]);
        assert!(
            only_impl
                .edges
                .iter()
                .any(|e| e.from == "spec-1" && e.to == "step-1")
        );
        assert!(
            only_impl
                .edges
                .iter()
                .any(|e| e.from == "step-1" && e.to == "test-1")
        );
        assert_eq!(only_impl.nodes.first().unwrap().role, NodeRole::Spec);
        assert!(apply_spec_first(&mut only_impl, &wf).is_empty());
    }

    #[test]
    fn tc_3504_replan_reinserts_test() {
        let wf = WorkflowSettings::default();
        let mut plan = sample_write_plan();
        plan.nodes.insert(
            0,
            GraphNode {
                id: "spec-1".to_owned(),
                role: NodeRole::Spec,
                job: "spec".to_owned(),
                runner: "cursor".to_owned(),
                model_id: "composer-2.5".to_owned(),
                skill: None,
                requires_gate: false,
                status: GraphNodeStatus::Completed,
                attempt: 1,
                task: None,
                started_at_ms: None,
                finished_at_ms: None,
                test_gate: None,
                spec_gate: None,
            },
        );
        plan.edges.push(GraphEdge {
            from: "spec-1".to_owned(),
            to: "step-1".to_owned(),
        });
        let ids = apply_spec_first(&mut plan, &wf);
        assert_eq!(ids, vec!["test-1"]);
    }

    #[test]
    fn tc_3508_spec_gate_cases() {
        let dir = tempfile::tempdir().unwrap();
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.email", "t@t.com"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.name", "t"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        let before = spec_snapshot(dir.path()).unwrap();
        let spec_path = dir.path().join("docs/specs/x.md");
        std::fs::create_dir_all(spec_path.parent().unwrap()).unwrap();
        std::fs::write(spec_path, "a").unwrap();
        match check_spec_gate(Some(&before), dir.path(), "docs/specs", false) {
            SpecGateResult::Ok => {}
            other => panic!("expected ok, got {other:?}"),
        }
        let before2 = spec_snapshot(dir.path()).unwrap();
        let src_path = dir.path().join("src/a.rs");
        std::fs::create_dir_all(src_path.parent().unwrap()).unwrap();
        std::fs::write(src_path, "b").unwrap();
        match check_spec_gate(Some(&before2), dir.path(), "docs/specs", false) {
            SpecGateResult::Failed(msg) => assert!(msg.contains("src/a.rs")),
            other => panic!("expected fail, got {other:?}"),
        }
        let no_git = std::env::temp_dir().join(format!("dmux-nogit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&no_git).unwrap();
        match check_spec_gate(None, &no_git, "docs/specs", false) {
            SpecGateResult::Skipped(_) => {}
            other => panic!("expected skip, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&no_git);
    }

    #[test]
    fn tc_3509_test_command_gate() {
        let dir = tempfile::tempdir().unwrap();
        let (gate, ok) = run_test_command(dir.path(), "exit 0", Duration::from_secs(5));
        assert!(ok.is_ok());
        assert_eq!(gate.exit, 0);
        let (_, err) = run_test_command(dir.path(), "exit 3", Duration::from_secs(5));
        assert!(err.unwrap_err().contains("exit 3"));
        let (_, tout) = run_test_command(dir.path(), "sleep 5", Duration::from_secs(1));
        assert!(tout.unwrap_err().contains("timed out"));
    }

    #[test]
    fn tc_3510_marker_gate() {
        let ok = "done\nDMUXAI_TESTS: {\"command\": \"cargo test\", \"exit\": 0}\n";
        assert!(check_marker_gate(ok, true).unwrap().is_some());
        let bad = "DMUXAI_TESTS: {\"command\": \"cargo test\", \"exit\": 1}\n";
        assert!(check_marker_gate(bad, true).is_err());
        assert!(check_marker_gate("nope", false).unwrap().is_none());
    }

    #[test]
    fn tc_3512_node_directives() {
        let wf = WorkflowSettings::default();
        assert!(spec_node_directive("docs/specs").contains("docs/specs"));
        assert!(implement_after_spec_directive().contains("earlier spec"));
        assert!(test_node_directive(&wf).contains("DMUXAI_TESTS"));
        let mut wf_cmd = wf.clone();
        wf_cmd.test_command = "cargo test".to_owned();
        assert!(test_node_directive(&wf_cmd).contains("cargo test"));
        assert!(lite_directive("docs/specs", &wf).contains("docs/specs"));
    }

    #[test]
    fn tc_3515_apply_spec_first_perf() {
        let wf = WorkflowSettings::default();
        let mut base = sample_write_plan();
        for i in 2..=8 {
            base.nodes.push(GraphNode {
                id: format!("step-{i}"),
                role: NodeRole::Implement,
                job: format!("job {i}"),
                runner: "cursor".to_owned(),
                model_id: "composer-2.5".to_owned(),
                skill: None,
                requires_gate: false,
                status: GraphNodeStatus::Pending,
                attempt: 0,
                task: None,
                started_at_ms: None,
                finished_at_ms: None,
                test_gate: None,
                spec_gate: None,
            });
        }
        let start = Instant::now();
        let n = 10_000usize;
        for _ in 0..n {
            let mut plan = base.clone();
            apply_spec_first(&mut plan, &wf);
        }
        let avg_ms = start.elapsed().as_micros() as f64 / n as f64 / 1000.0;
        eprintln!("tc_3515 apply_spec_first avg_ms={avg_ms}");
        assert!(avg_ms < 1.0, "avg {avg_ms} ms");
    }

    // TC-3516 / FR-3515 (#376): unchanged spec passes when prompt/plan names an
    // existing spec under spec_dir; unnamed/missing/traversal/outside edits fail.
    #[test]
    fn tc_3516_spec_gate_unchanged_when_existing_spec_named() {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "t@t.com"],
            vec!["config", "user.name", "t"],
        ] {
            assert!(
                Command::new("git")
                    .args(&args)
                    .current_dir(dir.path())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let existing = dir.path().join("docs/specs/SPEC-existing.md");
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, "# Existing spec\n").unwrap();
        std::fs::write(dir.path().join("README.md"), "# Readme\n").unwrap();
        assert!(
            Command::new("git")
                .args(["add", "."])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .args(["commit", "-q", "-m", "init"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );

        let before = spec_snapshot_in(dir.path(), "docs/specs").unwrap();

        // 1. Prompt names an existing spec path -> Unchanged
        let refs = referenced_existing_specs(
            dir.path(),
            "docs/specs",
            ["Implement FR-1 from `docs/specs/SPEC-existing.md`."],
        );
        assert_eq!(refs, vec!["docs/specs/SPEC-existing.md".to_owned()]);
        assert_eq!(
            check_spec_gate_with_refs(Some(&before), dir.path(), "docs/specs", false, &refs),
            SpecGateResult::Unchanged(vec!["docs/specs/SPEC-existing.md".to_owned()])
        );

        // 2. Bare SPEC-*.md filename resolves under spec_dir
        let bare_refs = referenced_existing_specs(
            dir.path(),
            "docs/specs",
            ["Already covered by SPEC-existing.md (section 4)."],
        );
        assert_eq!(bare_refs, vec!["docs/specs/SPEC-existing.md".to_owned()]);

        // 3. Plan node job names existing spec
        let mut plan = sample_write_plan();
        plan.user_prompt = "fix bug".to_owned();
        plan.nodes[0].job = "Follow docs/specs/SPEC-existing.md#4".to_owned();
        let plan_refs = plan_spec_references(&plan, dir.path(), "docs/specs");
        assert_eq!(plan_refs, vec!["docs/specs/SPEC-existing.md".to_owned()]);

        // 4. Nonexistent spec or traversal path -> still fails
        let missing_refs = referenced_existing_specs(
            dir.path(),
            "docs/specs",
            [
                "See docs/specs/SPEC-missing.md and docs/specs/../README.md",
                "Also SPEC-missing.md",
            ],
        );
        assert!(missing_refs.is_empty());
        assert!(matches!(
            check_spec_gate_with_refs(
                Some(&before),
                dir.path(),
                "docs/specs",
                false,
                &missing_refs,
            ),
            SpecGateResult::Failed(msg) if msg.contains("did not write a spec under docs/specs")
        ));

        // 5. Direct traversal passed to check_spec_gate_with_refs is rejected
        assert!(matches!(
            check_spec_gate_with_refs(
                Some(&before),
                dir.path(),
                "docs/specs",
                false,
                &["docs/specs/../README.md".to_owned()],
            ),
            SpecGateResult::Failed(_)
        ));

        // 6. Symlink escaping spec_dir is rejected
        #[cfg(unix)]
        {
            let link = dir.path().join("docs/specs/SPEC-escape.md");
            std::os::unix::fs::symlink(dir.path().join("README.md"), &link).unwrap();
            let esc_refs =
                referenced_existing_specs(dir.path(), "docs/specs", ["docs/specs/SPEC-escape.md"]);
            assert!(esc_refs.is_empty());
            std::fs::remove_file(&link).unwrap();
        }

        // 7. No spec named and nothing changed -> fails
        assert!(matches!(
            check_spec_gate_with_refs(Some(&before), dir.path(), "docs/specs", false, &[]),
            SpecGateResult::Failed(msg) if msg.contains("did not write a spec under docs/specs")
        ));

        // 8. Non-lite spec step editing outside spec_dir STILL fails even when existing spec named
        let src_path = dir.path().join("src/a.rs");
        std::fs::create_dir_all(src_path.parent().unwrap()).unwrap();
        std::fs::write(&src_path, "fn main() {}\n").unwrap();
        assert!(matches!(
            check_spec_gate_with_refs(Some(&before), dir.path(), "docs/specs", false, &refs),
            SpecGateResult::Failed(msg) if msg.contains("outside docs/specs") && msg.contains("src/a.rs")
        ));

        // 9. Lite mode editing src/a.rs without spec change passes as Unchanged when spec named
        assert_eq!(
            check_spec_gate_with_refs(Some(&before), dir.path(), "docs/specs", true, &refs),
            SpecGateResult::Unchanged(vec!["docs/specs/SPEC-existing.md".to_owned()])
        );
    }

    // TC-3518 / FR-3517 (#378): large stdout+stderr does not deadlock test gate;
    // failing command keeps non-empty capped tail; heartbeats fire while running.
    #[test]
    fn tc_3518_test_command_drains_large_output_and_emits_heartbeats() {
        let dir = tempfile::tempdir().unwrap();

        // Build ~1 MiB to stdout AND ~1 MiB to stderr using pure POSIX sh
        // (64-byte string doubled 8 times = 16 KiB; 64 iterations = 1 MiB each).
        // stdout and stderr share one RollingTail and their cross-stream order
        // is not guaranteed, so the marker is printed as the last line on both
        // streams; whichever pipe drains last still ends with the marker.
        let big_ok_cmd = "\
            s='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'; \
            s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; \
            s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; \
            i=0; while [ \"$i\" -lt 64 ]; do \
              printf 'O%s\\n' \"$s\"; \
              printf 'E%s\\n' \"$s\" >&2; \
              i=$((i + 1)); \
            done; \
            printf 'OK_TAIL_MARKER\\n'; printf 'OK_TAIL_MARKER\\n' >&2";
        let started = Instant::now();
        let (gate_ok, res_ok) = run_test_command(dir.path(), big_ok_cmd, Duration::from_secs(10));
        assert!(res_ok.is_ok(), "large output exit 0 failed: {res_ok:?}");
        assert_eq!(gate_ok.exit, 0);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "should complete well within timeout, took {:?}",
            started.elapsed()
        );
        assert!(!gate_ok.output_tail.is_empty());
        assert!(gate_ok.output_tail.len() <= TEST_GATE_TAIL_BYTES);
        assert!(gate_ok.output_tail.contains("OK_TAIL_MARKER"));

        // stdout and stderr share one RollingTail and their cross-stream order
        // is not guaranteed, so the marker is printed as the last line on both
        // streams; whichever pipe drains last still ends with the marker.
        let big_fail_cmd = "\
            s='0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'; \
            s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; \
            s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; s=\"$s$s\"; \
            i=0; while [ \"$i\" -lt 64 ]; do \
              printf 'O%s\\n' \"$s\"; \
              printf 'E%s\\n' \"$s\" >&2; \
              i=$((i + 1)); \
            done; \
            printf 'FAIL_TAIL_MARKER\\n'; printf 'FAIL_TAIL_MARKER\\n' >&2; exit 1";
        let (gate_fail, res_fail) =
            run_test_command(dir.path(), big_fail_cmd, Duration::from_secs(10));
        assert!(res_fail.is_err());
        assert_eq!(gate_fail.exit, 1);
        assert!(!gate_fail.output_tail.is_empty());
        assert!(gate_fail.output_tail.len() <= TEST_GATE_TAIL_BYTES);
        assert!(gate_fail.output_tail.contains("FAIL_TAIL_MARKER"));

        let mut beats: Vec<Duration> = Vec::new();
        let (gate_hb, res_hb) = run_test_command_with_heartbeat(
            dir.path(),
            "sleep 0.25",
            Duration::from_secs(5),
            Duration::from_millis(50),
            |elapsed| beats.push(elapsed),
        );
        assert!(res_hb.is_ok(), "heartbeat cmd failed: {res_hb:?}");
        assert_eq!(gate_hb.exit, 0);
        assert!(
            beats.len() >= 2,
            "expected at least 2 heartbeats, got {beats:?}"
        );
        assert!(beats.windows(2).all(|w| w[1] >= w[0]));
    }

    #[cfg(unix)]
    fn unix_pid_alive(pid: i32) -> bool {
        pid > 0 && Path::new(&format!("/proc/{pid}")).exists()
    }

    #[cfg(unix)]
    fn wait_for_pid_file(path: &Path) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(raw) = std::fs::read_to_string(path)
                && let Ok(pid) = raw.trim().parse::<i32>()
                && pid > 0
            {
                return pid;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("descendant pid file {} was not written", path.display());
    }

    #[cfg(unix)]
    fn kill_pid_if_alive(pid: i32) {
        if unix_pid_alive(pid) {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }

    // TC-5040 / FR-5040, FR-5042 (#465): timeout must SIGKILL a SIGTERM-ignoring
    // descendant that still holds the pipes, and return near the timeout.
    #[cfg(unix)]
    #[test]
    fn tc_5040_timeout_kills_sigterm_ignoring_descendant() {
        let dir = tempfile::tempdir().unwrap();
        let pid_path = dir.path().join("descendant.pid");
        let cmd = format!(
            "printf 'TIMEOUT_HOLD\\n'; \
             (trap '' TERM; echo $$ > '{}'; exec sleep 60) & \
             wait",
            pid_path.display()
        );
        let started = Instant::now();
        let (gate, res) = run_test_command(dir.path(), &cmd, Duration::from_secs(1));
        let elapsed = started.elapsed();
        let descendant = wait_for_pid_file(&pid_path);
        let descendant_alive = unix_pid_alive(descendant);
        kill_pid_if_alive(descendant);
        assert!(
            elapsed < Duration::from_secs(4),
            "timeout path hung or ran too long: {elapsed:?}"
        );
        assert_eq!(gate.exit, 124);
        assert!(
            res.unwrap_err().contains("timed out"),
            "expected timeout error"
        );
        assert!(gate.output_tail.contains("TIMEOUT_HOLD"));
        assert!(
            !descendant_alive,
            "SIGTERM-ignoring descendant {descendant} survived timeout cleanup"
        );
    }

    // TC-5041 / FR-5041, FR-5042 (#465): a normal leader exit must not stall
    // while a background descendant still holds stdout/stderr.
    #[cfg(unix)]
    #[test]
    fn tc_5041_normal_exit_cleans_pipe_holding_descendant() {
        let dir = tempfile::tempdir().unwrap();
        let pid_path = dir.path().join("descendant.pid");
        let cmd = format!(
            "printf 'EXIT_HOLD\\n'; \
             (trap '' TERM; echo $$ > '{}'; exec sleep 60) & \
             i=0; while [ ! -s '{}' ] && [ \"$i\" -lt 50 ]; do \
               i=$((i + 1)); sleep 0.01; \
             done; \
             exit 0",
            pid_path.display(),
            pid_path.display()
        );
        let started = Instant::now();
        let (gate, res) = run_test_command(dir.path(), &cmd, Duration::from_secs(5));
        let elapsed = started.elapsed();
        let descendant = wait_for_pid_file(&pid_path);
        let descendant_alive = unix_pid_alive(descendant);
        kill_pid_if_alive(descendant);
        assert!(
            res.is_ok(),
            "normal-exit command failed: {res:?} tail={}",
            gate.output_tail
        );
        assert_eq!(gate.exit, 0);
        assert!(
            elapsed < Duration::from_secs(3),
            "normal-exit path hung or ran too long: {elapsed:?}"
        );
        assert!(gate.output_tail.contains("EXIT_HOLD"));
        assert!(
            !descendant_alive,
            "pipe-holding descendant {descendant} survived normal-exit cleanup"
        );
    }

    // TC-5043 / FR-5043 (#465): a wait error keeps any collected output tail.
    #[test]
    fn tc_5043_wait_error_keeps_collected_tail() {
        let err = io::Error::other("wait failed");
        assert_eq!(
            recorded_wait_error_tail("kept-tail".to_owned(), &err),
            "kept-tail"
        );
        assert_eq!(recorded_wait_error_tail(String::new(), &err), "wait failed");
    }

    // TC-5044 / NFR-5040 (#465): a timeout that cannot be added to Instant
    // must not panic.
    #[test]
    fn tc_5044_timeout_deadline_saturates() {
        let start = Instant::now();
        let deadline = deadline_after(start, Duration::MAX);
        assert!(deadline >= start);
        let ordinary = deadline_after(start, Duration::from_secs(1));
        assert!(ordinary >= start);
    }

    // TC-5045 / FR-5044 (#465): drain retries Interrupted and stops on any
    // other read error instead of spinning.
    #[test]
    fn tc_5045_drain_pipe_stops_on_read_error() {
        struct ScriptedReader {
            steps: VecDeque<io::Result<Vec<u8>>>,
        }
        impl io::Read for ScriptedReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                match self.steps.pop_front() {
                    Some(Ok(data)) => {
                        let n = data.len().min(buf.len());
                        buf[..n].copy_from_slice(&data[..n]);
                        Ok(n)
                    }
                    Some(Err(e)) => Err(e),
                    None => Ok(0),
                }
            }
        }

        let tail = Arc::new(Mutex::new(RollingTail::new(TEST_GATE_RAW_CAP_BYTES)));
        let reader = ScriptedReader {
            steps: VecDeque::from([
                Err(io::Error::from(io::ErrorKind::Interrupted)),
                Ok(b"drain-data".to_vec()),
                Err(io::Error::other("pipe failed")),
                Ok(b"should-not-be-read".to_vec()),
            ]),
        };
        drain_pipe(reader, Arc::clone(&tail));
        let collected = tail.lock().unwrap().to_lossy_string();
        assert!(collected.contains("drain-data"));
        assert!(!collected.contains("should-not-be-read"));
    }
}
