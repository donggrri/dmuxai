# Plugins

Third-party plugins are executables plus a `plugin.toml`. dmuxai does not ship a Rust SDK. Supported OS is Linux only (the linux-musl release). WSL 2 is supported when the plugin lives on a Linux filesystem. macOS is not supported. Plugins on WSL Windows drives (`/mnt/<letter>/...`) are refused: plugins on Windows drives are not supported (exec bits and symlinks are unreliable); move it under your Linux home.

The workspace discovery file `.dmuxai/web.json` may hold the dashboard token. A user-privileged plugin could read it. dmuxai itself never passes that token to a plugin (#452).

Third-party plugin: it runs with your user rights. dmuxai does not sandbox plugins in this version.

Permissions are not an OS sandbox and this version has no CPU or memory limits: a trusted plugin runs with your privileges and can read your files.

Permissions are informational in this version: they are shown and pinned, not enforced; a plugin can also read core data through the dmuxai ... --json CLI, which is not limited by [permissions].

The `/plugin` slash command is for an interactive composer. It does not run plugins. See [§ /plugin](#plugin).

## /plugin

`/plugin` creates and manages plugins from the TUI or a browser dashboard composer (`Sec-Fetch-Site: same-origin` and an `Origin` of `http://{Host}`). Any other `POST /api/prompt` (no Fetch Metadata, another site value, no or rejected Origin, or a requester tag), a follow-up queue, `dmuxai run`, `todo run`, and any process with `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` set get "`/plugin` is only available in an interactive composer". `X-Dmuxai-Client` is also sent by the dashboard page, so it does not mean non-browser. A local process can forge those headers; this is a usability guard, and trust stays on a TTY.

Subcommands are `new`, `edit`, `list`, `info`, `install`, `enable`, `disable`, and `check`. `--json` is refused on every subcommand. `trust`, `untrust`, `remove`, and `check --run` stay on the `dmuxai plugin` CLI. `/plugin check` does not run the plugin. `/plugin edit` does not accept `--run`.

`/plugin new <name> [--kind command|hook] <description>` scaffolds into `$XDG_DATA_HOME/dmuxai/plugin-src/<name>/` (default `~/.local/share/dmuxai/plugin-src/<name>/`), makes one local git commit (no network; author and committer are set only in that repo), and runs one agent turn whose working directory is that folder. `*-fast` models are blocked for that turn even when `[models] allow_fast` is on. The source folder must not be a symlink, must stay under the plugin source root, and its `.git` must be a directory (a gitdir file is refused). Before the turn, dmuxai hashes the trust store, its sidecar digest, `plugin-origins.json`, and the user and workspace `dmuxai.toml` first, then the installed plugin directory and every other plugin source folder (each tree has its own cap; too many files fails the command). It also records `git status` in the workspace. Ignored files and `.git` internals of the workspace are not covered. A change outside the source folder fails the command and installs nothing. That check is detection, not prevention: this version does not sandbox the agent. A passing static check installs the plugin untrusted, without its `.git`, and writes `[plugins.<name>] enabled = false`. Trust it in a terminal with `dmuxai plugin trust <name>`, then `/plugin enable <name>`. A failed or cancelled turn, or a failing check, leaves the source folder and installs nothing. An existing source folder or installed plugin with that name is refused; use `/plugin edit`.

`/plugin edit <name> <change>` uses the same turn on that plugin's source folder, then reinstalls with `--replace` (the installed copy still omits `.git`). The plugin becomes untrusted again. The enabled flag is kept and does nothing until a human trusts it on a TTY. A failing check leaves the previous installed version untouched. If the turn changes the installed tree, that copy is restored from a pre-turn backup before the error is returned. Only plugins that have a source folder can be edited. `/plugin install` accepts a path, a tarball, or a git URL.

Created and edited plugins are never executed before that trust. `--kind service` is refused: services are not yet available to third-party plugins.

## Kinds

| Kind | What it does in this version |
| --- | --- |
| `command` | `dmuxai <name> ...` runs a trusted, enabled plugin. argv and stdio are passed through. |
| `hook` | JSON Lines on stdin, one event per line. The core does not deliver hooks yet. `plugin check --run` feeds fixture events to the executable directly. |
| `service` | Not available to third-party plugins yet. `plugin new --kind service` refuses, and `plugin check --run` reports that services are not yet available to third-party plugins. |

A plugin declares one or more `[[provides]]` entries. Built-in command names always win.

## Manifest keys

`plugin.toml` is protocol 1. Unknown keys are kept and warned about. `exec.command` is an argv array, never a shell string.

```toml
protocol = 1
name = "hello-command"
version = "0.1.0"
description = "Print a greeting"
dmuxai = ">=0.5.0, <1.0.0"

[exec]
command = ["./hello.sh"]
timeout_secs = 5

[[provides]]
kind = "command"
name = "hello-command"

[permissions]
host_api = []
net = []
fs = []
env = []
```

| Key | Required | Meaning |
| --- | --- | --- |
| `protocol` | yes | Protocol major. This core accepts `1`. |
| `name` | yes | `[a-z][a-z0-9-]{0,31}`. Reserved names (`dashboard`, `plugin`, built-in subcommands) are refused. |
| `version` | yes | `MAJOR.MINOR.PATCH`. |
| `description` | no | Short text shown by `plugin info`. |
| `dmuxai` | yes | Semver range for the core. `plugin new` writes a range that includes the running core. |
| `host_api` | service only | `dmuxai.host/v1`. Other values are incompatible and never run. |
| `exec.command` | yes | Argv. The first element is a path inside the plugin directory. |
| `exec.timeout_secs` | hooks | Seconds, capped at 30. `plugin check --run` uses it for hooks (default 5). |
| `provides.kind` | yes | `command`, `hook`, or `service`. |
| `provides.name` | yes | Command name or hook name. |
| `provides.events` | hooks | Event names the hook wants. The check fixture is not filtered by this list. |
| `provides.aliases` | no | Extra command names. |
| `permissions.*` | no | Shown at trust time and pinned in the trust record. Not enforced. |

`approvals.forward` is reserved for the dashboard. A third-party manifest that requests it fails `plugin check`.

## Environment

A running plugin gets a cleared environment. dmuxai then sets only:

| Variable | Value |
| --- | --- |
| `DMUXAI_PLUGIN_PROTOCOL` | Protocol major (`1`). |
| `DMUXAI_PLUGIN_NAME` | Manifest name. |
| `DMUXAI_PLUGIN_DIR` | Directory the process was started from (a snapshot, not the live plugin directory). |
| `DMUXAI_WORKSPACE` | Workspace directory. |
| `DMUXAI_BIN` | Path of the dmuxai binary. |
| `PATH`, `HOME`, `LANG`, `TZ`, `USER`, `LOGNAME`, `SHELL`, `TERM`, `TMPDIR`, `LC_*`, `XDG_*` | Copied from the parent when present, for a normal command dispatch. |
| names in `[permissions] env` | Copied only after trust. Names containing `TOKEN`, `KEY`, `SECRET`, or `PASSWORD` need a second typed `yes`. |

`DMUXAI_WEB_TOKEN`, `DMUXAI_CONFIG`, runner keys, and CI tokens (`GITHUB_TOKEN`, `GH_TOKEN`, `CI_*TOKEN*`, `*_API_KEY`) are never passed, even if listed.

`plugin check --run` does not copy the parent environment. The child receives the five `DMUXAI_PLUGIN_*` / `DMUXAI_WORKSPACE` / `DMUXAI_BIN` variables, a temporary `DMUXAI_STATE_DIR`, `TMPDIR` pointed at that directory, and `PATH=/usr/local/bin:/usr/bin:/bin`.

## Messages

Hook stdin is one JSON object per line. Readers ignore unknown fields. A secret in the payload is masked before the plugin reads the line.

```json
{"v":1,"seq":12,"ts":"2026-01-01T00:00:00Z","kind":"node","task":"plugin-check","node":"sample","runner":"none","model":"","from_state":"running","to_state":"completed","message":null}
```

A masked field looks like `"api_key": "[REDACTED]"`. The core never puts prompts or file contents on this stream.

Exit status of a command plugin is returned to the caller. `0` is success, `2` is usage, any other non-zero is a plugin failure. A plugin failure does not change a run's status.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success. `plugin check` passes (warnings allowed). |
| `1` | `plugin check` failed, or `plugin doctor` found a plugin that is not runnable. |
| `2` | Usage: bad name, missing flag, or `plugin new --kind service`. |

## Permissions

`[permissions]` is informational. `host_api`, `net`, `fs`, and `env` are shown in the trust prompt and stored with the trust record. They do not grant or deny OS access. `dmuxai status --json`, `runs`, `events`, `board`, and `todo` are not limited by the table.

Until the Host API exists, `plugin check --run` treats a stdout or stderr line that is a JSON object with a string field `host_api_call` as a Host API call. The check fails when that route is missing from `[permissions] host_api`, and `approvals.forward` always fails.

## Trust

Trust is a human on a terminal typing `yes`. A pipe, a flag, or an environment variable cannot approve. `plugin trust`, `plugin install`, and `plugin untrust` are refused while `DMUXAI_RUN_ID`, `DMUXAI_PLUGIN_NAME`, or `DMUXAI_AGENT_PTY` is set. `dmuxai term` sets `DMUXAI_AGENT_PTY=1` on every PTY child, and `term open --env` cannot clear it. There is no dashboard trust button. `plugin doctor` reports a hand-edited `trusted-plugins.json`; that store is treated as empty until a human trusts again.

The trust record pins a tree hash of every file in the plugin directory, plus the manifest hash, the executable hash, and the permissions. Any change makes the plugin untrusted again. Before a trusted command runs, dmuxai copies the tree into a private snapshot and executes that copy.

`plugin list` and `plugin info` show the source class (`third-party` for anything you install) and the warning above. The warning cannot be hidden in config.

`plugin check` and `plugin new` do not read or write the trust store or the user config.

## Versioning and deprecation

Protocol 1 is additive: new keys, environment variables, message fields, and optional behaviors do not break existing plugins. A breaking change bumps the protocol major. This core supports the current major and, once one exists, the previous major for at least two core minor releases.

A deprecated element keeps working for at least two core minor releases, or until the next protocol major, whichever is later. `plugin check` and `plugin doctor` warn with the removal version. Removing an element before that window ends is a release blocker.

| Element | Removed in |
| --- | --- |
| _none_ | No protocol element is deprecated. |

## Testing with plugin check

`dmuxai plugin check <path>` reads the directory and does not execute it. It checks the manifest, the protocol, reserved names and grants, that `exec.command` is an argv array, that the executable is present and executable, and deprecated elements.

`dmuxai plugin check <path> --run` copies the tree to a temporary directory and runs that copy. It prints one line that it executes the plugin with your user rights, then pass, warn, or fail for each check. Exit `0` is pass (warnings allowed). Exit `1` is a failed check. It does not modify the source directory, the trust store, or config.

A `command` plugin is invoked with `--help` and then with the argument `sample`. Both must exit `0`. A `hook` plugin receives fixture events on stdin, including one masked secret, and must exit before its timeout. Output is capped at 1 MiB and 64 KiB per line. Executable files in `tests/` are run with no arguments and must exit `0`.

`--json` prints `{"ok":true,"rights":null,"checks":[...]}`. With `--run`, `rights` is that one line.

## Publishing on git

Publish a git repository that already contains `plugin.toml` and the executable. This version has no build step and no plugin registry. Installing from git (`dmuxai plugin install <git-url>`, added in a parallel branch) pins the commit. A later trust of a different commit is a new approval. Do not put secrets, tokens, or private data in the repository.

## Known limitations

These are known gaps in plugin protocol 1. Each one fails safe or is disclosed elsewhere.

- **No sandbox.** A trusted plugin runs as your user. dmuxai re-hashes the sealed snapshot right before spawn, but another process running as the same user can still change the snapshot between that check and the spawn. Only trust plugins you would run yourself.
- **Line cap and invalid UTF-8.** Output lines are cut at 64 KiB on a UTF-8 character boundary. If a line already contains invalid UTF-8 before the cut, the cut is not trimmed; the output is still valid UTF-8 because invalid bytes are shown as U+FFFD.
- **One truncation marker.** When stdout or a line is cut, one `[truncated]` marker is added at the end of the output, not one per cut line.
- **Absolute symlinks at install.** `plugin install` refuses absolute symlinks while copying. The second escape check on the staged tree before it is swapped in only catches links that leave the tree, not absolute links that stay inside it. That case cannot reach the staged tree today because the copy already refuses it.
- **Service plugins are experimental.** `--kind service` is refused until the service runtime lands (see #454).

## Write your first plugin

Create a command plugin in the current directory (not in the installed plugin directory):

```sh
dmuxai plugin new hello --kind command
dmuxai plugin check hello
dmuxai plugin check hello --run
```

Or start from the example that the test suite runs:

```sh
dmuxai plugin check examples/plugins/hello-command --run
```

`examples/plugins/hello-command` is a shell command. `examples/plugins/notify-hook` is a Python hook that prints one desktop-style line per event (`notify: completed sample`). Copy either directory, change the `name`, and run `plugin check --run` before you ask anyone to trust it.

The skeleton contains `plugin.toml` (`protocol = 1`, the kind, and a `dmuxai` range for the core that wrote it), an executable (`plugin.sh` or, with `--lang python`, `plugin.py`), `README.md`, and `tests/smoke.sh`.
