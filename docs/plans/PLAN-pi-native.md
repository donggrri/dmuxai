# PLAN: DmuxAI on a Pi fork (OmO Native / senpi shape)

Handoff for a Grok Build session. This plan does not change the Rust DmuxAI
application. The Rust tree stays the behavior reference until the fork runs
the first slice below.

## Decision

Build a product the way OmO Native does: one command whose engine is a fork of
[earendil-works/pi](https://github.com/earendil-works/pi), with DmuxAI's work
style compiled in as a builtin. Do not fork
[code-yeongyu/senpi](https://github.com/code-yeongyu/senpi). Copy only its
layout: builtins live under the coding-agent package, core edits stay at the
prompt entry, and each core edit is listed in `changes.md`.

Cursor and Antigravity (`agy`) are graph runners (child CLIs). They are not
Pi model providers.

## Non-goals for the first slice

- Porting Rust persistence, workspace trust, MCP, todos, or the multi-workspace hub.
- Editing Pi's tool loop, session file format, compaction, or `packages/ai`.
- Vendoring senpi or rebasing onto it.
- Replacing `dmuxai` in this repository.

## Repository

Create a sibling checkout, not a subdirectory of this Rust repo:

```text
/home/dongjin/dmuxai/dmuxai-pi
```

If that path exists and is not an empty directory, stop and ask. Clone
`https://github.com/earendil-works/pi` there. `badlogic/pi-mono` is the previous
name of this repository; do not clone it. Add `upstream` as that URL and
keep the working branch as the product branch. Record the upstream commit in
the fork's `docs/UPSTREAM.md` (one line: date, commit, tag if any).

## Where the product code goes

```text
packages/coding-agent/src/core/extensions/builtin/dmuxai/
  plan.ts          # prompt -> graph (trivial prompt = one node)
  execute.ts       # run ready nodes; one active step per runner
  runners/pi.ts    # hand a node to this Pi session's own loop
  runners/cursor.ts
  runners/agy.ts
  web.ts           # 127.0.0.1 HTTP + WebSocket: session events + graph state
  changes.md       # only if this directory is not enough and a core file changes
```

Wire it by one call on the path that accepts a user prompt and is about to
start the agent loop. Describe that function and file in the fork's
`docs/UPSTREAM.md`. Do not add a second call site.

A core diff outside that call is allowed only when the builtin API cannot
observe the prompt or emit graph status. Each such file gets a `changes.md`
beside it: upstream behavior, the extra behavior, and why the builtin could
not do it.

## First slice (done when all of these are true)

1. `dmuxai-pi` builds and the existing Pi CLI still starts.
2. A user prompt passes through `plan.ts`. One inferred step runs on the Pi
   loop and the session transcript is Pi's normal session.
3. A prompt that names two steps produces two graph nodes. The second does not
   start until the first settles.
4. A node marked `cursor` or `agy` spawns that CLI only when the binary is on
   `PATH`. When it is missing, the node fails with the runner name and the
   missing command, and the web view shows `failed`. No network call is added
   to imitate the CLI.
5. `web.ts` listens on `127.0.0.1` and a fixed port written in
   `docs/UPSTREAM.md`. The page shows the graph (node id, runner, state) and
   the assistant text Pi already emits. Bind nothing except loopback.
6. Tests cover: single-node plan, two-node order, missing `cursor` binary,
   missing `agy` binary. They do not call live providers.

## Graph behavior to copy from this repo

Read these as the reference, then reimplement the slice in TypeScript. Do not
translate the Rust modules line by line.

- `src/graph/planner.rs` — trivial work is one node; larger work is a small DAG.
- `src/graph/executor.rs` — a runner executes one step of a run at a time.
- `src/agent/cursor.rs` and `src/agent/acp_runner.rs` — Cursor is an ACP child
  process, not an HTTP model API.
- `src/agent/agy.rs` — Antigravity is the `agy` CLI.

The first planner may be a stub: a prompt containing the line `steps: a | b`
builds two sequential nodes; any other prompt is one Pi node. Replace the stub
only after the slice above is green.

## Verification

From `dmuxai-pi`, run the fork's documented check for
`packages/coding-agent` and the new tests. Record the commands and results in
`dmuxai-pi/docs/SLICE.md`. A live Cursor or AGY run is optional and separate;
skip it when the CLI is absent.

## Later slices (do not start them in the same session)

- Plan approval and sensitive-step confirmation.
- Resume of a stored graph.
- Todos and the richer dashboard panels from `src/web/`.
- A product command name distinct from `pi`, after the slice works with `pi`.

## Rollback

The fork is a new directory. Removing it leaves this Rust repo unchanged.
Do not point the installed `dmuxai` binary at the fork in the first slice.
