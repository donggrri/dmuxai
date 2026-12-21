use std::collections::{HashMap, HashSet};

use crate::settings::WorkflowSettings;

use super::replan::node_send_prompt;
use super::spec_first::{
    implement_after_spec_directive, node_has_spec_ancestor, spec_node_directive,
    test_node_directive,
};
use super::types::{GraphNode, GraphNodeStatus, GraphPlan, GraphRun, GraphRunPhase, NodeRole};

/// FR-2421: test and verify nodes must confirm external acceptance and bound waits.
pub const TEST_NODE_WAIT_GUARD: &str = "\
Test and verify waits
- Before waiting on external work, confirm it was accepted by reading the job id or queue response.
- Bound every wait or poll loop to about 10 minutes; never wait forever.
- If the job was not accepted or a wait exceeds the bound, fail with a clear message naming the job and the timeout.";

/// FR-5055: default workspace boundary for spec, implement, and test nodes.
pub const WORKSPACE_BOUNDARY_RULE: &str = "Never delete or modify anything outside this workspace/worktree. On disk-full or link errors, stop and report; do not clean up outside the workspace.";

/// Drop the default boundary suffix so question/display checks see the job text.
pub fn strip_workspace_boundary_rule(prompt: &str) -> &str {
    prompt
        .trim_end()
        .strip_suffix(WORKSPACE_BOUNDARY_RULE)
        .map(str::trim_end)
        .unwrap_or(prompt)
}

fn workflow_settings_from_snapshot(snap: &super::types::WorkflowSnapshot) -> WorkflowSettings {
    WorkflowSettings {
        spec_dir: snap.spec_dir.clone(),
        test_command: snap.test_command.clone(),
        require_tests: snap.require_tests,
        ..WorkflowSettings::default()
    }
}

fn node_prompt(
    job: &str,
    plan: &GraphPlan,
    role: NodeRole,
    node_id: &str,
    spec_feedback: Option<&str>,
) -> String {
    let mut prompt = node_send_prompt(job, plan);
    if matches!(role, NodeRole::Implement | NodeRole::Draft)
        && let Some((_, path, hash)) = super::spec_first::interview_spec_binding(plan)
    {
        prompt.push_str(&format!(
            "\n\nFollow the approved SPEC {path} (sha256 {hash}) and the approved plan; do not change the SPEC."
        ));
    }
    if let Some(snap) = plan.workflow.as_ref() {
        match role {
            NodeRole::Spec => {
                prompt.push_str("\n\n");
                prompt.push_str(&spec_node_directive(&snap.spec_dir));
                if let Some(block) = spec_feedback {
                    prompt.push_str("\n\n");
                    prompt.push_str(block);
                }
            }
            NodeRole::Implement | NodeRole::Draft if node_has_spec_ancestor(plan, node_id) => {
                prompt.push_str("\n\n");
                prompt.push_str(&implement_after_spec_directive());
            }
            NodeRole::Test => {
                let wf = workflow_settings_from_snapshot(snap);
                prompt.push_str("\n\n");
                prompt.push_str(&test_node_directive(&wf));
            }
            _ => {}
        }
    }
    if matches!(
        role,
        NodeRole::Spec | NodeRole::Implement | NodeRole::Draft | NodeRole::Test
    ) {
        prompt.push_str("\n\n");
        prompt.push_str(WORKSPACE_BOUNDARY_RULE);
    }
    if role == NodeRole::Test {
        format!("{prompt}\n\n{TEST_NODE_WAIT_GUARD}")
    } else {
        prompt
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAssignment {
    pub node_id: String,
    pub runner: String,
    pub model_id: String,
    pub prompt: String,
    pub role: NodeRole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphStopReason {
    Failed(String),
    Cancelled(String),
}

impl GraphStopReason {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Failed(msg) | Self::Cancelled(msg) => msg,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphAction {
    StartNode(NodeAssignment),
    PauseForGate(NodeAssignment),
    Completed,
    Failed(String),
    Cancelled(String),
}

pub struct GraphRunSession {
    run: GraphRun,
    active: HashSet<String>,
    node_turns: HashMap<String, String>,
    /// Ready nodes waiting on adapter availability (FR-976); skip in [`schedule`].
    deferred_ready: HashSet<String>,
    /// Human spec review hold (SPEC-spec-review-gate FR-3702).
    spec_review: SpecReviewHold,
}

/// While `enabled` and not `released`, no step that depends on a spec step starts.
#[derive(Debug, Clone, Default)]
struct SpecReviewHold {
    enabled: bool,
    released: bool,
    /// Rendered reviewer-feedback DATA block for the spec step re-run (FR-3705).
    feedback_block: Option<String>,
    /// Status-line hint while a review is pending (FR-3702).
    wait_hint: Option<String>,
}

pub type GraphSession = GraphRunSession;

impl GraphRunSession {
    pub fn new(run: GraphRun) -> Self {
        Self {
            run,
            active: HashSet::new(),
            node_turns: HashMap::new(),
            deferred_ready: HashSet::new(),
            spec_review: SpecReviewHold::default(),
        }
    }

    /// Arms the human spec review hold when the plan has a spec step
    /// (SPEC-spec-review-gate FR-3702). Returns whether the hold is armed.
    pub fn enable_spec_review(&mut self) -> bool {
        let has_spec = self
            .run
            .plan
            .nodes
            .iter()
            .any(|node| node.role == NodeRole::Spec);
        if !has_spec {
            return false;
        }
        self.spec_review.enabled = true;
        self.spec_review.released = false;
        true
    }

    pub fn spec_review_enabled(&self) -> bool {
        self.spec_review.enabled
    }

    fn spec_review_holds(&self, plan: &GraphPlan, node_id: &str, role: NodeRole) -> bool {
        self.spec_review.enabled
            && !self.spec_review.released
            && role != NodeRole::Spec
            && node_has_spec_ancestor(plan, node_id)
    }

    /// Spec steps awaiting a human check: every spec ancestor of a not-yet-started
    /// write step has completed, the hold is armed and no review released it yet.
    pub fn spec_review_due(&self) -> Option<Vec<String>> {
        if !self.spec_review.enabled || self.spec_review.released {
            return None;
        }
        let plan = &self.run.plan;
        let mut spec_ids: Vec<String> = Vec::new();
        for node in &plan.nodes {
            let write = matches!(node.role, NodeRole::Implement | NodeRole::Draft);
            let pending = matches!(
                node.status,
                GraphNodeStatus::Pending | GraphNodeStatus::Ready
            );
            if !write || !pending {
                continue;
            }
            for ancestor in spec_ancestors(plan, &node.id) {
                if !spec_ids.contains(&ancestor) {
                    spec_ids.push(ancestor);
                }
            }
        }
        if spec_ids.is_empty() {
            return None;
        }
        let all_done = spec_ids.iter().all(|id| {
            plan.nodes
                .iter()
                .find(|node| &node.id == id)
                .is_some_and(|node| node.status == GraphNodeStatus::Completed)
        });
        if !all_done {
            return None;
        }
        spec_ids.sort();
        Some(spec_ids)
    }

    /// Marks the run as waiting for a spec review and sets the status-line hint.
    pub fn begin_spec_review_wait(&mut self, hint: String) {
        self.spec_review.wait_hint = Some(hint);
        if matches!(
            self.run.phase,
            GraphRunPhase::Active | GraphRunPhase::AwaitingSpecReview
        ) {
            self.run.phase = GraphRunPhase::AwaitingSpecReview;
        }
    }

    fn end_spec_review_wait(&mut self) {
        self.spec_review.wait_hint = None;
        if self.run.phase == GraphRunPhase::AwaitingSpecReview {
            self.run.phase = GraphRunPhase::Active;
        }
    }

    /// SPEC-grill-interview FR-3908: the approved interview SPEC changed before
    /// implementation, so dependent steps wait for a new review round.
    pub fn hold_spec_review(&mut self) {
        if self.spec_review.enabled {
            self.spec_review.released = false;
        }
    }

    /// The reviewer approved: dependent steps may start now.
    pub fn release_spec_review(&mut self) -> Vec<GraphAction> {
        self.spec_review.released = true;
        self.spec_review.feedback_block = None;
        self.end_spec_review_wait();
        self.schedule()
    }

    /// The reviewer asked for changes: the spec steps run again with the
    /// feedback block in their prompt, then the run pauses for review again
    /// (SPEC-spec-review-gate FR-3705).
    pub fn reopen_spec_steps(
        &mut self,
        spec_ids: &[String],
        feedback_block: String,
    ) -> Vec<GraphAction> {
        for node in &mut self.run.plan.nodes {
            if spec_ids.contains(&node.id) && node.role == NodeRole::Spec {
                node.status = GraphNodeStatus::Ready;
                node.attempt = 0;
                node.finished_at_ms = None;
                self.deferred_ready.remove(&node.id);
            }
        }
        self.spec_review.released = false;
        self.spec_review.feedback_block = Some(feedback_block);
        self.end_spec_review_wait();
        self.schedule()
    }

    /// The spec review ended without approval: unstarted steps are skipped.
    pub fn skip_unstarted_steps(&mut self) {
        for node in &mut self.run.plan.nodes {
            if matches!(
                node.status,
                GraphNodeStatus::Pending | GraphNodeStatus::Ready | GraphNodeStatus::WaitingGate
            ) && node.role != NodeRole::Orchestrate
            {
                node.status = GraphNodeStatus::Skipped;
            }
        }
        self.spec_review.wait_hint = None;
    }

    pub fn mark_node_deferred(&mut self, node_id: &str) {
        self.deferred_ready.insert(node_id.to_owned());
    }

    pub fn clear_node_deferred(&mut self, node_id: &str) {
        self.deferred_ready.remove(node_id);
    }

    pub fn run(&self) -> &GraphRun {
        &self.run
    }

    pub fn run_mut(&mut self) -> &mut GraphRun {
        &mut self.run
    }

    pub fn register_turn(&mut self, node_id: &str, turn_id: &str) {
        self.node_turns
            .insert(node_id.to_owned(), turn_id.to_owned());
    }

    pub fn turn_for_node(&self, node_id: &str) -> Option<&str> {
        self.node_turns.get(node_id).map(String::as_str)
    }

    pub fn acknowledge_gate(&mut self) -> Vec<GraphAction> {
        if self.run.phase != GraphRunPhase::WaitingGate {
            return Vec::new();
        }
        if let Some(node_id) = self.run.waiting_gate_node.clone() {
            if let Some(node) = self.run.plan.nodes.iter_mut().find(|n| n.id == node_id) {
                node.status = GraphNodeStatus::Ready;
                node.requires_gate = false;
            }
            self.run.waiting_gate_node = None;
            self.run.phase = GraphRunPhase::Active;
        }
        self.schedule()
    }

    pub fn assignment_for_node(&self, node_id: &str) -> Option<NodeAssignment> {
        let node = self.run.plan.nodes.iter().find(|node| node.id == node_id)?;
        if node.role == NodeRole::Orchestrate {
            return None;
        }
        Some(NodeAssignment {
            node_id: node.id.clone(),
            runner: node.runner.clone(),
            model_id: node.model_id.clone(),
            prompt: node_prompt(
                &node.job,
                &self.run.plan,
                node.role,
                &node.id,
                self.spec_review.feedback_block.as_deref(),
            ),
            role: node.role,
        })
    }

    /// Undo a [`GraphAction::StartNode`] held for a pending replan turn (FR-956).
    /// Unlike [`revert_node_start`], the node stays eligible on the next [`schedule`].
    pub fn undo_replan_held_start(&mut self, node_id: &str) {
        self.active.remove(node_id);
        if let Some(node) = self
            .run
            .plan
            .nodes
            .iter_mut()
            .find(|node| node.id == node_id)
        {
            if node.status == GraphNodeStatus::Running {
                node.status = GraphNodeStatus::Ready;
            }
            if node.attempt == 0 {
                node.started_at_ms = None;
            }
        }
    }

    pub fn revert_node_start(&mut self, node_id: &str) {
        self.deferred_ready.insert(node_id.to_owned());
        self.active.remove(node_id);
        if let Some(node) = self
            .run
            .plan
            .nodes
            .iter_mut()
            .find(|node| node.id == node_id)
        {
            if node.status == GraphNodeStatus::Running {
                node.status = GraphNodeStatus::Ready;
            }
            if node.attempt == 0 {
                node.started_at_ms = None;
            }
        }
    }

    /// Mark a ready node running again after a deferred start (FR-976).
    pub fn ensure_node_running(&mut self, node_id: &str) {
        if self.active.contains(node_id) {
            return;
        }
        if let Some(node) = self.run.plan.nodes.iter_mut().find(|node| {
            node.id == node_id
                && (node.status == GraphNodeStatus::Ready
                    || node.status == GraphNodeStatus::Pending)
        }) {
            node.status = GraphNodeStatus::Running;
            if node.started_at_ms.is_none() {
                node.started_at_ms = Some(unix_now_ms());
            }
            node.finished_at_ms = None;
            self.active.insert(node_id.to_owned());
            self.deferred_ready.remove(node_id);
        }
    }

    /// Terminal failure: no node stays running in the persisted run (FR-977).
    pub fn finalize_failure(&mut self) {
        if self.run.phase != GraphRunPhase::Failed {
            self.run.phase = GraphRunPhase::Failed;
        }
        self.active.clear();
        for node in &mut self.run.plan.nodes {
            if node.status == GraphNodeStatus::Running {
                node.status = GraphNodeStatus::Skipped;
            }
        }
    }

    pub fn on_node_finished(&mut self, node_id: &str, success: bool) -> Vec<GraphAction> {
        self.active.remove(node_id);
        if let Some(node) = self.run.plan.nodes.iter_mut().find(|n| n.id == node_id) {
            if success {
                node.status = GraphNodeStatus::Completed;
                node.finished_at_ms = Some(unix_now_ms());
            } else if node.attempt + 1 < self.run.plan.limits.max_retries {
                node.attempt += 1;
                node.status = GraphNodeStatus::Ready;
                // Keep the first attempt's start so the card spans every try.
                node.finished_at_ms = None;
                return self.schedule();
            } else {
                node.status = GraphNodeStatus::Failed;
                node.finished_at_ms = Some(unix_now_ms());
            }
        }
        if !success {
            self.run.phase = GraphRunPhase::Failed;
            return vec![GraphAction::Failed(format!("graph node {node_id} failed"))];
        }
        self.schedule()
    }

    pub fn schedule(&mut self) -> Vec<GraphAction> {
        if self.run.phase == GraphRunPhase::Completed || self.run.phase == GraphRunPhase::Failed {
            return Vec::new();
        }
        if self.run.phase == GraphRunPhase::WaitingGate {
            return Vec::new();
        }

        let mut actions = Vec::new();
        let max_parallel = self.run.plan.limits.max_parallel;
        let running = self.active.len();
        if running >= max_parallel {
            return actions;
        }

        let plan = self.run.plan.clone();
        let completed: HashSet<String> = plan
            .nodes
            .iter()
            .filter(|node| node.status == GraphNodeStatus::Completed)
            .map(|node| node.id.clone())
            .collect();
        // FR-949 / OQ-934: one turn per runner, so a ready step waits while
        // another step of this run is running on the same runner.
        let mut active_runners: HashSet<String> = plan
            .nodes
            .iter()
            .filter(|node| self.active.contains(&node.id))
            .map(|node| node.runner.clone())
            .collect();

        let mut index = 0usize;
        while index < self.run.plan.nodes.len() {
            let node_id = self.run.plan.nodes[index].id.clone();
            let role = self.run.plan.nodes[index].role;
            let status = self.run.plan.nodes[index].status;
            let requires_gate = self.run.plan.nodes[index].requires_gate;
            if status != GraphNodeStatus::Pending && status != GraphNodeStatus::Ready {
                index += 1;
                continue;
            }
            if self.deferred_ready.contains(&node_id) {
                index += 1;
                continue;
            }
            if self.spec_review_holds(&plan, &node_id, role) {
                index += 1;
                continue;
            }
            if role == NodeRole::Orchestrate {
                index += 1;
                continue;
            }
            if !dependencies_met(&plan, &node_id, &completed) {
                index += 1;
                continue;
            }
            if active_runners.contains(&self.run.plan.nodes[index].runner) {
                index += 1;
                continue;
            }
            if running + actions.len() >= max_parallel {
                break;
            }

            let job = self.run.plan.nodes[index].job.clone();
            let assignment = NodeAssignment {
                node_id: node_id.clone(),
                runner: self.run.plan.nodes[index].runner.clone(),
                model_id: self.run.plan.nodes[index].model_id.clone(),
                prompt: node_prompt(
                    &job,
                    &self.run.plan,
                    role,
                    &node_id,
                    self.spec_review.feedback_block.as_deref(),
                ),
                role,
            };

            if requires_gate {
                self.run.plan.nodes[index].status = GraphNodeStatus::WaitingGate;
                self.run.phase = GraphRunPhase::WaitingGate;
                self.run.waiting_gate_node = Some(node_id);
                actions.push(GraphAction::PauseForGate(assignment));
                return actions;
            }

            self.run.plan.nodes[index].status = GraphNodeStatus::Running;
            // SPEC-graph-swimlane FR-881: persisted start time for the timeline.
            if self.run.plan.nodes[index].started_at_ms.is_none() {
                self.run.plan.nodes[index].started_at_ms = Some(unix_now_ms());
            }
            self.run.plan.nodes[index].finished_at_ms = None;
            self.active.insert(node_id);
            active_runners.insert(self.run.plan.nodes[index].runner.clone());
            actions.push(GraphAction::StartNode(assignment));
            index += 1;
        }

        if actions.is_empty() && self.active.is_empty() && all_work_done(&self.run.plan) {
            self.run.phase = GraphRunPhase::Completed;
            actions.push(GraphAction::Completed);
        }
        actions
    }

    pub fn assignment_line(&self) -> String {
        self.assignment_line_with(|_runner, model| model.to_owned())
    }

    /// Rendered assignment line with each node's effective model resolved per
    /// runner. `resolve` receives `(runner, planned_model)` and must return the
    /// effective model the node will run on.
    pub fn assignment_line_with<F>(&self, mut resolve: F) -> String
    where
        F: FnMut(&str, &str) -> String,
    {
        self.run
            .plan
            .nodes
            .iter()
            .filter(|node| node.role != NodeRole::Orchestrate)
            .map(|node| {
                format!(
                    "{}:{}→{}:{}",
                    node.id,
                    node.role_short(),
                    node.runner,
                    resolve(&node.runner, &node.model_id)
                )
            })
            .collect::<Vec<_>>()
            .join(" | ")
    }

    pub fn status_line(&self) -> Option<String> {
        self.status_line_with(|_runner, model| model.to_owned())
    }

    pub fn status_line_with<F>(&self, mut resolve_model: F) -> Option<String>
    where
        F: FnMut(&str, &str) -> String,
    {
        let non_orch: Vec<&GraphNode> = self
            .run
            .plan
            .nodes
            .iter()
            .filter(|node| node.role != NodeRole::Orchestrate)
            .collect();
        if non_orch.is_empty() {
            return None;
        }
        let m = non_orch.len();

        if let Some(hint) = self.spec_review.wait_hint.as_ref() {
            return Some(hint.clone());
        }

        if let Some(pos) = non_orch
            .iter()
            .position(|n| self.active.contains(&n.id) || n.status == GraphNodeStatus::Running)
        {
            let current_node = non_orch[pos];
            let n = pos + 1;
            let model = resolve_model(&current_node.runner, &current_node.model_id);
            return Some(format!(
                "Graph {n}/{m} · {} {} · {} {model} · running",
                current_node.id, current_node.role, current_node.runner
            ));
        }

        if let Some(pos) = non_orch
            .iter()
            .position(|n| n.status == GraphNodeStatus::Failed)
        {
            let current_node = non_orch[pos];
            let n = pos + 1;
            let model = resolve_model(&current_node.runner, &current_node.model_id);
            return Some(format!(
                "Graph {n}/{m} · {} {} · {} {model} · failed",
                current_node.id, current_node.role, current_node.runner
            ));
        }

        if non_orch.iter().all(|n| {
            matches!(
                n.status,
                GraphNodeStatus::Completed | GraphNodeStatus::Skipped
            )
        }) {
            let current_node = non_orch.last().unwrap();
            let n = m;
            let model = resolve_model(&current_node.runner, &current_node.model_id);
            return Some(format!(
                "Graph {n}/{m} · {} {} · {} {model} · done",
                current_node.id, current_node.role, current_node.runner
            ));
        }

        let pos = non_orch
            .iter()
            .position(|n| {
                !matches!(
                    n.status,
                    GraphNodeStatus::Completed | GraphNodeStatus::Skipped
                )
            })
            .unwrap_or(0);
        let current_node = non_orch[pos];
        let n = pos + 1;
        let model = resolve_model(&current_node.runner, &current_node.model_id);
        Some(format!(
            "Graph {n}/{m} · {} {} · {} {model} · pending",
            current_node.id, current_node.role, current_node.runner
        ))
    }
}

/// Spec-role ancestors of `node_id`.
fn spec_ancestors(plan: &GraphPlan, node_id: &str) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut stack = vec![node_id.to_owned()];
    let mut out = Vec::new();
    while let Some(current) = stack.pop() {
        for edge in plan.edges.iter().filter(|edge| edge.to == current) {
            if seen.insert(edge.from.clone()) {
                stack.push(edge.from.clone());
                if plan
                    .nodes
                    .iter()
                    .any(|node| node.id == edge.from && node.role == NodeRole::Spec)
                {
                    out.push(edge.from.clone());
                }
            }
        }
    }
    out
}

fn dependencies_met(plan: &GraphPlan, node_id: &str, completed: &HashSet<String>) -> bool {
    let parents = plan
        .edges
        .iter()
        .filter(|edge| edge.to == node_id)
        .map(|edge| edge.from.clone())
        .collect::<Vec<_>>();
    if parents.is_empty() {
        return true;
    }
    parents.iter().all(|parent| completed.contains(parent))
}

fn all_work_done(plan: &GraphPlan) -> bool {
    plan.nodes
        .iter()
        .filter(|node| node.role != NodeRole::Orchestrate)
        .all(|node| {
            matches!(
                node.status,
                GraphNodeStatus::Completed | GraphNodeStatus::Skipped | GraphNodeStatus::Failed
            )
        })
}

trait RoleShort {
    fn role_short(&self) -> &'static str;
}

impl RoleShort for GraphNode {
    fn role_short(&self) -> &'static str {
        match self.role {
            NodeRole::Orchestrate => "orch",
            NodeRole::Research => "research",
            NodeRole::Explore => "explore",
            NodeRole::Test => "test",
            NodeRole::Implement => "impl",
            NodeRole::Draft => "draft",
            NodeRole::Plan => "plan",
            NodeRole::Route => "route",
            NodeRole::Review => "review",
            NodeRole::Spec => "spec",
        }
    }
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::types::{GraphEdge, GraphLimits};

    #[test]
    fn graph_status_line_updates_across_node_lifecycle_states() {
        let plan = GraphPlan {
            schema: "cursor-agent-graph/v1".to_owned(),
            id: "test-run".to_owned(),
            orchestrator_model: "composer-2.5".to_owned(),
            user_prompt: "multi step prompt".to_owned(),
            nodes: vec![
                GraphNode {
                    id: "orchestrate".to_owned(),
                    role: NodeRole::Orchestrate,
                    job: "Build execution graph".to_owned(),
                    runner: "cursor".to_owned(),
                    model_id: "composer-2.5".to_owned(),
                    skill: None,
                    requires_gate: false,
                    status: GraphNodeStatus::Completed,
                    attempt: 0,
                    task: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                    test_gate: None,
                    spec_gate: None,
                },
                GraphNode {
                    id: "step-1".to_owned(),
                    role: NodeRole::Research,
                    job: "Research task".to_owned(),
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
                },
                GraphNode {
                    id: "step-2".to_owned(),
                    role: NodeRole::Implement,
                    job: "Implement task".to_owned(),
                    runner: "agy".to_owned(),
                    model_id: "gemini-3.8-flash-medium".to_owned(),
                    skill: None,
                    requires_gate: false,
                    status: GraphNodeStatus::Pending,
                    attempt: 0,
                    task: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                    test_gate: None,
                    spec_gate: None,
                },
                GraphNode {
                    id: "step-3".to_owned(),
                    role: NodeRole::Test,
                    job: "Test task".to_owned(),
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
                },
                GraphNode {
                    id: "step-4".to_owned(),
                    role: NodeRole::Review,
                    job: "Review task".to_owned(),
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
                },
            ],
            edges: vec![
                GraphEdge {
                    from: "step-1".to_owned(),
                    to: "step-2".to_owned(),
                },
                GraphEdge {
                    from: "step-2".to_owned(),
                    to: "step-3".to_owned(),
                },
                GraphEdge {
                    from: "step-3".to_owned(),
                    to: "step-4".to_owned(),
                },
            ],
            limits: GraphLimits {
                max_parallel: 1,
                max_retries: 1,
                ..GraphLimits::default()
            },
            tasks: Vec::new(),
            dynamic_cap: None,
            workflow: None,
        };

        let run = GraphRun {
            plan,
            conversation_id: "conv-1".to_owned(),
            phase: GraphRunPhase::Active,
            waiting_gate_node: None,
            ..Default::default()
        };
        let mut session = GraphRunSession::new(run);

        // 1. Pending step-1
        assert_eq!(
            session.status_line().as_deref(),
            Some("Graph 1/4 · step-1 research · cursor composer-2.5 · pending")
        );

        // 2. Schedule step-1 -> Running
        let actions = session.schedule();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            session.status_line().as_deref(),
            Some("Graph 1/4 · step-1 research · cursor composer-2.5 · running")
        );

        // 3. Complete step-1 -> step-2 is scheduled and Running
        let actions = session.on_node_finished("step-1", true);
        assert_eq!(actions.len(), 1);
        assert_eq!(
            session.status_line().as_deref(),
            Some("Graph 2/4 · step-2 implement · agy gemini-3.8-flash-medium · running")
        );

        // 4. Fail step-2 with max_retries = 1 -> Failed
        let _ = session.on_node_finished("step-2", false);
        assert_eq!(
            session.status_line().as_deref(),
            Some("Graph 2/4 · step-2 implement · agy gemini-3.8-flash-medium · failed")
        );
        // SPEC-graph-swimlane FR-881: start/finish times are recorded.
        let node = |id: &str| {
            session
                .run()
                .plan
                .nodes
                .iter()
                .find(|n| n.id == id)
                .cloned()
                .unwrap()
        };
        let step1 = node("step-1");
        let (s1, f1) = (step1.started_at_ms.unwrap(), step1.finished_at_ms.unwrap());
        assert!(s1 > 0 && f1 >= s1);
        let step2 = node("step-2");
        assert!(step2.started_at_ms.unwrap() >= s1);
        assert!(
            step2.finished_at_ms.is_some(),
            "failed node gets a finish time"
        );
        assert_eq!(node("step-3").started_at_ms, None);
    }

    #[test]
    // TC-460 / FR-460 / FR-462: `assignment_line_with` renders
    // `<id>:<role>→<runner>:<model>`, calls `resolve(runner, planned)` per node,
    // and keeps orchestrate nodes out of the line.
    fn tc_460_assignment_line_uses_resolver_per_runner() {
        let plan = GraphPlan {
            schema: "cursor-agent-graph/v1".to_owned(),
            id: "test-assignment".to_owned(),
            orchestrator_model: "composer-2.5".to_owned(),
            user_prompt: "multi step prompt".to_owned(),
            nodes: vec![
                GraphNode {
                    id: "orchestrate".to_owned(),
                    role: NodeRole::Orchestrate,
                    job: "Build execution graph".to_owned(),
                    runner: "cursor".to_owned(),
                    model_id: "composer-2.5".to_owned(),
                    skill: None,
                    requires_gate: false,
                    status: GraphNodeStatus::Completed,
                    attempt: 0,
                    task: None,
                    started_at_ms: None,
                    finished_at_ms: None,
                    test_gate: None,
                    spec_gate: None,
                },
                GraphNode {
                    id: "impl-1".to_owned(),
                    role: NodeRole::Implement,
                    job: "Implement task".to_owned(),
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
                },
                GraphNode {
                    id: "research-1".to_owned(),
                    role: NodeRole::Research,
                    job: "Research task".to_owned(),
                    runner: "agy".to_owned(),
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
                },
            ],
            edges: vec![],
            limits: GraphLimits {
                max_parallel: 1,
                max_retries: 1,
                ..GraphLimits::default()
            },
            tasks: Vec::new(),
            dynamic_cap: None,
            workflow: None,
        };

        let run = GraphRun {
            plan,
            conversation_id: "conv-1".to_owned(),
            phase: GraphRunPhase::Active,
            waiting_gate_node: None,
            ..Default::default()
        };
        let session = GraphRunSession::new(run);

        // FR-460: the resolver receives (runner, planned) per node and the
        // rendered segment is `<id>:<role>→<runner>:<model>`.
        let resolved = session.assignment_line_with(|runner, planned| {
            if runner == "agy" {
                "gemini-3.8-flash-medium".to_owned()
            } else if runner == "codex" {
                "default".to_owned()
            } else {
                planned.to_owned()
            }
        });
        assert_eq!(
            resolved,
            "impl-1:impl→cursor:composer-2.5 | research-1:research→agy:gemini-3.8-flash-medium"
        );

        // Without a resolver the planned model is shown as before.
        assert_eq!(
            session.assignment_line(),
            "impl-1:impl→cursor:composer-2.5 | research-1:research→agy:composer-2.5"
        );
    }

    struct PlanCtx {
        available: Vec<String>,
    }

    impl PlanCtx {
        fn new(runners: &[&str]) -> Self {
            Self {
                available: runners.iter().map(|name| (*name).to_owned()).collect(),
            }
        }

        fn context<'a>(&'a self, prompt: &'a str) -> crate::graph::PlanContext<'a> {
            crate::graph::PlanContext {
                user_prompt: prompt,
                available_runners: &self.available,
                runner_allowed: &|_runner| true,
                effective_model: &|runner: &str| match runner {
                    "grok" => Some("grok-4.7".to_owned()),
                    "opencode" => Some("opencode/glm-5.3-flash-free".to_owned()),
                    _ => Some(crate::model_policy::default_model().to_owned()),
                },
                validate_model: &crate::model_policy::validate_model_for_runner,
            }
        }
    }

    fn plan_from_json(json: &str, max_parallel: usize) -> GraphPlan {
        let doc = crate::graph::parse_plan(json).unwrap();
        let ctx = PlanCtx::new(&["grok", "opencode"]);
        let mut plan = crate::graph::validate_plan(&doc, &ctx.context("parallel work")).unwrap();
        plan.limits.max_parallel = max_parallel;
        plan
    }

    fn session_for(plan: GraphPlan) -> GraphRunSession {
        GraphRunSession::new(GraphRun {
            plan,
            conversation_id: "conv-1".to_owned(),
            phase: GraphRunPhase::Active,
            waiting_gate_node: None,
            ..Default::default()
        })
    }

    fn started_ids(actions: &[GraphAction]) -> Vec<String> {
        actions
            .iter()
            .filter_map(|action| match action {
                GraphAction::StartNode(assignment) => Some(assignment.node_id.clone()),
                _ => None,
            })
            .collect()
    }

    fn node_status(session: &GraphRunSession, id: &str) -> GraphNodeStatus {
        session
            .run()
            .plan
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap()
            .status
    }

    // TC-965 / FR-949: independent roots start together up to max_parallel,
    // and a join step starts only after all its parents complete.
    #[test]
    fn tc_965_schedule_runs_independent_steps_in_parallel() {
        let json = r#"{"tasks":[
            {"id":"task-1","title":"a","done_check":"d","size":"small"},
            {"id":"task-2","title":"b","done_check":"d","size":"small"},
            {"id":"task-3","title":"c","done_check":"d","size":"small","depends_on":["task-1","task-2"]}
        ],"steps":[
            {"id":"a","role":"research","job":"root a","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-1"},
            {"id":"b","role":"research","job":"root b","runner":"opencode","model":"opencode/glm-5.3-flash-free","depends_on":[],"task":"task-2"},
            {"id":"c","role":"test","job":"join c","runner":"grok","model":"grok-4.7","depends_on":["a","b"],"task":"task-3"}
        ]}"#;

        let mut session = session_for(plan_from_json(json, 2));
        assert_eq!(
            session.run().plan.edges,
            vec![
                GraphEdge {
                    from: "a".to_owned(),
                    to: "c".to_owned(),
                },
                GraphEdge {
                    from: "b".to_owned(),
                    to: "c".to_owned(),
                },
            ]
        );

        let actions = session.schedule();
        assert_eq!(started_ids(&actions), vec!["a", "b"]);
        assert_eq!(node_status(&session, "c"), GraphNodeStatus::Pending);

        let actions = session.on_node_finished("a", true);
        assert!(started_ids(&actions).is_empty(), "c waits for b");
        assert_eq!(node_status(&session, "c"), GraphNodeStatus::Pending);

        let actions = session.on_node_finished("b", true);
        assert_eq!(started_ids(&actions), vec!["c"]);

        // max_parallel = 1 runs the same DAG one step at a time.
        let mut serial = session_for(plan_from_json(json, 1));
        assert_eq!(started_ids(&serial.schedule()), vec!["a"]);
        assert_eq!(started_ids(&serial.on_node_finished("a", true)), vec!["b"]);
        assert_eq!(started_ids(&serial.on_node_finished("b", true)), vec!["c"]);
    }

    // TC-966 / FR-949 / OQ-934: one turn per runner, so a ready step on a busy
    // runner waits instead of failing.
    #[test]
    fn tc_966_same_runner_steps_wait_for_runner() {
        let json = r#"{"tasks":[
            {"id":"task-1","title":"a","done_check":"d","size":"small"},
            {"id":"task-2","title":"b","done_check":"d","size":"small"}
        ],"steps":[
            {"id":"a","role":"research","job":"first","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-1"},
            {"id":"b","role":"research","job":"second","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-2"}
        ]}"#;

        let mut session = session_for(plan_from_json(json, 2));
        assert_eq!(started_ids(&session.schedule()), vec!["a"]);
        assert_eq!(node_status(&session, "b"), GraphNodeStatus::Pending);

        let actions = session.on_node_finished("a", true);
        assert_eq!(started_ids(&actions), vec!["b"]);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, GraphAction::Failed(_))),
            "waiting is not a failure"
        );
    }

    // TC-2421 / FR-2421: test/verify nodes get the wait guard in their prompt,
    // while other roles do not.
    #[test]
    fn tc_2421_test_node_prompt_has_wait_guard() {
        let json = r#"{"tasks":[
            {"id":"task-1","title":"work","done_check":"d","size":"small"}
        ],"steps":[
            {"id":"verify-step","role":"test","job":"verify the external job","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-1"},
            {"id":"impl-step","role":"implement","job":"write the code","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-1"}
        ]}"#;
        let session = session_for(plan_from_json(json, 2));

        let test_prompt = session
            .assignment_for_node("verify-step")
            .expect("test assignment")
            .prompt;
        assert!(test_prompt.contains(TEST_NODE_WAIT_GUARD));
        for needle in [
            "job id or queue response",
            "wait or poll loop",
            "10 minutes",
            "fail with a clear message",
        ] {
            assert!(test_prompt.contains(needle), "missing {needle:?}");
        }

        let impl_prompt = session
            .assignment_for_node("impl-step")
            .expect("implement assignment")
            .prompt;
        assert!(!impl_prompt.contains(TEST_NODE_WAIT_GUARD));

        for prompt in [
            crate::agent_prompt::BUILTIN_AGY_PROMPT,
            crate::agent_prompt::BUILTIN_COMPOSER_PROMPT,
            crate::agent_prompt::BUILTIN_CURSOR_GROK_PROMPT,
            crate::agent_prompt::BUILTIN_GROK_BUILD_PROMPT,
        ] {
            assert!(
                !prompt.contains(TEST_NODE_WAIT_GUARD),
                "wait guard must stay scoped to test/verify nodes"
            );
        }
    }

    // TC-5058 / FR-5055: spec, implement, and test prompts carry the workspace boundary rule.
    #[test]
    fn tc_5058_spec_impl_test_prompts_include_workspace_boundary() {
        let json = r#"{"tasks":[
            {"id":"task-1","title":"work","done_check":"d","size":"small"}
        ],"steps":[
            {"id":"spec-step","role":"spec","job":"write the spec","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-1"},
            {"id":"impl-step","role":"implement","job":"write the code","runner":"grok","model":"grok-4.7","depends_on":["spec-step"],"task":"task-1"},
            {"id":"verify-step","role":"test","job":"run tests","runner":"grok","model":"grok-4.7","depends_on":["impl-step"],"task":"task-1"},
            {"id":"research-step","role":"research","job":"read the code","runner":"grok","model":"grok-4.7","depends_on":[],"task":"task-1"}
        ]}"#;
        let session = session_for(plan_from_json(json, 4));
        for id in ["spec-step", "impl-step", "verify-step"] {
            let prompt = session.assignment_for_node(id).expect(id).prompt;
            assert!(
                prompt.contains(WORKSPACE_BOUNDARY_RULE),
                "{id} missing boundary rule: {prompt}"
            );
        }
        let research = session
            .assignment_for_node("research-step")
            .expect("research")
            .prompt;
        assert!(!research.contains(WORKSPACE_BOUNDARY_RULE));
        let lite = crate::graph::lite_directive("docs/specs", &WorkflowSettings::default());
        assert!(lite.contains(WORKSPACE_BOUNDARY_RULE), "{lite}");
    }
}
