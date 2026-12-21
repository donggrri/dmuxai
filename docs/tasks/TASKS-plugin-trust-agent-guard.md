# TASKS: Plugin trust refusal in agent contexts

Status: complete
Spec: [SPEC-plugin-trust-agent-guard.md](../specs/SPEC-plugin-trust-agent-guard.md)
Plan: [PLAN-plugin-trust-agent-guard.md](../plans/PLAN-plugin-trust-agent-guard.md)

| Done | Task | Requirement IDs | Verification |
| --- | --- | --- | --- |
| [x] | Force `DMUXAI_AGENT_PTY=1` after session `--env`; restore parent `DMUXAI_RUN_ID` | FR-4905 | `cargo test --locked --test plugins_trust_guard tc_4905` |
| [x] | Refuse `plugin trust`, `plugin install`, `plugin install --replace`, and `plugin untrust` in agent context with exit 2 and no trust-store mutation | FR-4904 | `cargo test --locked --test plugins_trust_guard tc_4904` |
| [x] | Write and verify in-file trust-store digest; doctor and runtime treat mismatch as untrusted | FR-4906 | `cargo test --locked --test plugins_trust_guard tc_4906` |
| [x] | Human TTY trust still writes a record and the plugin runs | FR-4907 | `cargo test --locked --test plugins_trust_guard tc_4907` |
| [x] | Spec/docs/TC links | FR-4904..FR-4907 | `bash scripts/check-spec.sh docs/specs/SPEC-plugin-trust-agent-guard.md`; `python3 scripts/check-spec.py --all`; `python3 scripts/check-tc-links.py` |
