# Security Policy

## Supported versions

Security fixes are made for the latest release line.

| Version | Supported |
| --- | --- |
| 0.1.x | Yes |

AgentBell has not shipped any earlier release, so there are no unsupported versions to date.

## Reporting a vulnerability

Please do **not** open a public GitHub issue for anything you believe is exploitable.

- **Preferred**: GitHub's private vulnerability reporting — open this repository's **Security** tab and choose **Report a vulnerability**. This keeps the details out of public view until a fix is ready.
- **Non-sensitive problems** (a crash, a wrong message, a broken check): a normal GitHub issue is fine.

When reporting, please include:

1. The affected component: the tray app (`agentbell.exe`), the command-line tool (`agentbell-cli`), the MCP service (`agentbell-mcp`), or the `agentbell-notify` skill package.
2. Your operating system and version (Windows / macOS / Linux, and build method: from source or a released archive).
3. The exact steps to reproduce, and what you expected to happen instead.

The project is maintained by volunteers; there is no guaranteed response time, but reports through private vulnerability reporting are treated with the highest priority and will be acknowledged on the reporting thread.

## Scope

**In scope**: the four components this repository ships — the tray app, the CLI, the MCP service, and the skill package — including the entries they add to other assistants' configuration files.

**Out of scope**:

- Vulnerabilities in the AI assistant host applications themselves (ZCode, Claude Code, Qoder, WorkBuddy, Codex, Trae, DSH) — please report those to their respective vendors.
- Anything that requires an attacker who already controls your Windows user account, or a local administrator — see the limitations below; this project stores its data in plaintext and makes no attempt to defend against a compromised user session.

## Data and privacy

- **Everything runs locally.** Events arrive from assistant hooks or the local MCP service, travel over a local named pipe (Windows) or a Unix domain socket (macOS / Linux), and are stored in local files. AgentBell has no server, collects no telemetry, and none of its four Rust crates depends directly on a networking library — its own code makes no network requests.
- **Reminder content and settings are stored in plaintext** (any text editor can open them):

  | Platform | Data folder |
  | --- | --- |
  | Windows | `%LOCALAPPDATA%\AgentBell` |
  | macOS | `~/Library/Application Support/AgentBell` |
  | Linux | `~/.local/share/agentbell` (or `$XDG_DATA_HOME/agentbell`) |

  Inside: `settings.json` (app preferences), `history/reminders.jsonl` (reminder history), `sounds/` (copied custom WAV / MP3 audio files), `sessions/` (a conversation-title cache used to label cards), `spool/` (events that arrived while the background app was not running, delivered at its next start), `logs/` (runtime logs for troubleshooting, rotated at 5 MiB), `backups/` (first pre-install snapshots of assistant configuration files, used by one-click restore), `quota-state.json` (Codex quota notification state), `marketplaces/codex/` (generated local Codex plugin marketplace), `plugins/dsh/` (generated local DSH plugin package), and `bin/` on macOS / Linux (installed executables). On Unix systems, created data subdirectories use `0o700` permissions.
- **Retention is configurable**: reminder history is pruned after a configurable number of days (3 / 7 / 30; default 7) in Settings.
- **You stay in control**: you can delete the data folder — or any file in it — at any time, though deleting everything permanently removes settings, history, custom sounds, generated Codex / DSH plugins, and pre-install backups (run `agentbell-cli uninstall --agent <name>` first if you want automatic configuration restoration; on macOS / Linux, `bin/` is also inside the data folder).

## Security hardening and known limitations

- **Local IPC access is restricted to the current user.** On Windows, the named pipe uses an explicit owner-only security descriptor (`D:P(A;;GA;;;{sid})`), rejects remote clients, and applies client QoS restrictions. On macOS / Linux, the Unix domain socket sets `0o600` file permissions and data subdirectories use `0o700`. Incoming IPC and MCP payloads are size-bounded.
- **Desktop webview and command execution boundaries.** The Tauri UI enforces a strict Content Security Policy (CSP), trims unused plugin capabilities, restricts privileged frontend commands to the main settings window, validates custom sound paths stay inside `sounds/`, and hardens external process launches against argument injection and control characters (passing arguments directly as lists with quoting/validation guards where shells are required).
- **All local data is plaintext.** Anyone who can read your user account's files — another administrator, malware running as you, someone at your unlocked keyboard — can read conversation titles, reminder text and settings. Do not route content you would not keep in plain files.
- **Agent-supplied payloads are displayed as they arrive.** Titles, summaries and error text from the assistants are shown without rewriting (markup is neutralized via text rendering). The tray app never executes anything from payload content; click-to-return actions only build deep links from session identifiers that pass a strict character whitelist (synthetic identifiers are excluded and fall back to opening the project folder) and validate directory paths before launching.
