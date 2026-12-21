# PLAN: Plugin trust refusal in agent contexts

Status: complete
Spec: [SPEC-plugin-trust-agent-guard.md](../specs/SPEC-plugin-trust-agent-guard.md) (#451)

## Approach

1. `src/term/backend.rs`: apply session `--env` first, then force `DMUXAI_AGENT_PTY=1` and restore a parent `DMUXAI_RUN_ID`. (FR-4905)
2. `src/plugins/install.rs`: refuse every `plugin install`, not only `--replace`, in an agent context. Keep the existing `remove` refusal. (FR-4904)
3. `src/plugins/mod.rs`: `untrust` uses `blocked_because("plugin untrust")` so the error names the command. (FR-4904)
4. `src/plugins/trust.rs`: persist `written_at` and a plugin-map `digest` in `trusted-plugins.json`. Load treats a present digest that does not match as a mismatch. Sidecar verification stays. (FR-4906)
5. Tests in `tests/plugins_trust_guard.rs` cover the four #451 acceptance checks, including a real `dmuxai term` PTY and a human PTY. Update `tests/plugins_install.rs` where agent install without `--replace` was previously allowed. (TC-4904..TC-4907)
6. Docs: SPEC-plugins FR-4507 wording, `docs/PLUGINS.md`, README, CHANGELOG.

## Risks and rollback

- `/plugin new` and `/plugin edit` call `install_plugin` from the interactive composer, which is not an agent context. Those paths stay allowed.
- Forcing the PTY marker after `--env` can surprise a caller that wanted to clear it; that is the intended guard.
- Rollback: revert the commit. A leftover `digest` field is ignored by older loaders that only check the sidecar... older loaders deserialize `TrustFile` with `version` and `plugins` only; extra keys are ignored by serde default if deny_unknown_fields is not set. Current `TrustFile` does not deny unknown fields.

## Dependency order

Marker env → install/untrust guards → store digest → tests → docs.
