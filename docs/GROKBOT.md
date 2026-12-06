# Using dmuxai with Grok Bot (or any external orchestrator)

dmuxai stays a coding-run coordinator. An external orchestrator such as Grok Bot plans the work, hands coding to dmuxai through the CLI, and reads the results back. A read-only **Grokbot** dashboard panel that lists what such callers asked for is planned as an official **plugin** (not core); until the plugin runtime ships, use the CLI commands below. Design: [SPEC-grokbot-panel](specs/SPEC-grokbot-panel.md). dmuxai never calls the orchestrator and exposes nothing new over MCP; approvals of plans, specs and grill interviews stay human-only.

## 1. The loop

1. **Ask for work, labelled.** Direct run (fast, one agent or `--graph`):

   ```bash
   dmuxai -C <repo> run - --agent cursor --model <model> --json --requester grok \
     --request-note "fix #123: input box too small" < prompt.md
   ```

   `--requester` and `--request-note` have env equivalents `DMUXAI_REQUESTER` and `DMUXAI_REQUEST_NOTE` (flags win). The requester is a label (`a-z`, `0-9`, `_`, `-`, at most 32 characters, `owner` is reserved); the note is one line of at most 280 characters, secret-masked. The prompt itself is never stored.

   Work that needs a plan and a human decision goes through the board instead: `dmuxai board add -C <repo> --title ... --kind feature --prompt - --bot grok --json` (see [API.md](API.md#decision-board)).
2. **Watch.** `dmuxai runs list --requester grok --json`, `dmuxai runs show <id> --json`, `dmuxai board wait --any --since-seq S --json`.
3. **Read the result** from `runs show` (status, end summary, diff stat) or the board item thread.
4. **Relay human decisions.** Plan approval, spec review, grill confirmation and memory approval are done by the owner in the dashboard or on a terminal; the bot only relays the human's verbatim answers where the board allows it.

## 2. The Grokbot panel (planned plugin)

The panel is not part of the dmuxai core. It is planned as the official `grokbot` plugin (kind `service`) that reads runs, board items and pending memory proposals through a read-only Host API and shows them in a dashboard panel slot. It will not be available until the plugin runtime, the read-only Host API and the panel slot ship (see [PLAN-grokbot-panel](plans/PLAN-grokbot-panel.md)). It will show:

- **Needs you:** decisions, grill rounds, spec reviews, runs awaiting approval and pending memory proposals, as links only.
- **Requests:** board items created with `--bot` plus runs with a requester, newest first, with a requester filter, status, runner/model and age. Click a row for the note, the thread, linked runs and "Open in Board" / "Open run".

The plugin never approves, decides, confirms or starts anything, never receives the dashboard token, and is reached by the browser only through the dashboard. Core keeps only requester tagging and the `dmuxai memory` CLI.

## 3. One shared state base

The dashboard (and later the Grokbot plugin) lists what is in its own state base (`$XDG_STATE_HOME`, default `~/.local/state`). A caller that runs `dmuxai` with a private `XDG_STATE_HOME` per task is invisible to it. Point every caller at the same base and keep only scratch files (prompts, logs) per task. For a `run-orch.sh`-style wrapper:

```bash
export DMUXAI_SHARED_STATE="$HOME/.local/state"   # same base the dashboard uses
# inside the wrapper, instead of XDG_STATE_HOME=$per_task_dir:
XDG_STATE_HOME="${DMUXAI_SHARED_STATE:-$per_task_dir}" DMUXAI_REQUESTER=grok dmuxai -C "$wt" run - ...
```

Runs are keyed per repository path inside the base, so one shared base serves many worktrees.

## 4. Shared memory

Memory is the existing Obsidian-style vault (`[memory] vault` in `dmuxai.toml`, notes under `<vault>/memory`) and is injected into every run as a bounded `<memory>` block. Use the CLI, not MCP:

```bash
dmuxai -C <repo> memory context            # what runs will see
dmuxai -C <repo> memory search "semver"
dmuxai -C <repo> memory list --target decisions/release.md
dmuxai -C <repo> memory propose --text "use plain semver vX.Y.Z" --requester ci   # needs human approval
dmuxai -C <repo> memory add --requester grok --text "..." --target decisions/release.md   # trusted only
dmuxai -C <repo> memory edit --requester grok --id e1a2b3c4 --text "..."
dmuxai -C <repo> memory remove --requester grok --id e1a2b3c4
```

**Trusted write lane.** Only requesters listed in the **user** config (`$XDG_CONFIG_HOME/dmuxai/dmuxai.toml`) can write directly; the list is empty by default and ignored in a workspace `dmuxai.toml`:

```toml
[memory]
vault = "~/notes"
trusted_requesters = ["grok"]
```

The lane is refused inside a dmuxai agent run (`DMUXAI_RUN_ID` set), never touches `human.md`, and logs `{ts, requester, op, target, id}` (never the text) to `<memory root>/queue/lane-log.jsonl`. Every other caller can only `propose`; the owner approves in the dashboard Memory settings.

**What may go in:** repo conventions, decisions with the reason, gotchas, durable repo facts, one-line handoff facts.

**What must never go in:** secrets, tokens, passwords, API keys, private keys, customer or company data, personal data, private chat content, raw logs, long code.

Limits: one line, at most 200 characters per entry; the injected block is at most 3000 characters (900 per section). The secret filter is a keyword check, not DLP, so the writer is responsible for the content. The vault is local; do not put it in a public repository.
