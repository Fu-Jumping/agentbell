---
name: agentbell-notify
description: Sends a strong local alert (always-on-top card + sound + voice announcement matching the interface language) through AgentBell when a task completes, needs user confirmation, or fails. Also used for muting, checking status, and acknowledging pending alerts. Applies to agents such as WorkBuddy, ZCode, Claude Code, Codex, Qoder, Trae and DSH. Prefer this when the user complains "the agent finished and I didn't know".
---

# AgentBell Strong Alerts

## First, decide: do you need to call it proactively?

Once installed, **the vast majority of events are reported automatically by hooks**; you don't need to send alerts by hand. Only call proactively in these three cases:

1. The user explicitly asks to be reminded: "remind me", "tell me when you're done", "stop making me keep watching".
2. The user says "don't disturb me for now" or "keep it quiet for a while" → use `mute` instead of silently withholding alerts.
3. The user asks "how many are still unhandled" or "what's the current status" → use `status` / `list_pending` / `ack`.

Don't send an alert for every small step, and never resend the same result within the same session.

## Option 1: MCP tools

Installing into WorkBuddy and ZCode registers an `agentbell` MCP service. In WorkBuddy the tool names look like `mcp__agentbell__<tool>`; if it isn't directly visible, find it with tool search.

| Tool | What it does | Parameters |
| --- | --- | --- |
| `notify` | Sends an alert; the daemon pops up a card and reads it aloud | `title` (required), `event`, `agent`, `message`, `session_id`, `cwd` |
| `status` | Current alert, pending and snoozed counts/items, mute/pause/meeting/DND/quiet state | none |
| `ack` | Acknowledges the current alert, closes the card and clears the pending count | none |
| `ack_one` | Acknowledges a single pending reminder by its ID | `id` (required) |
| `list_pending` | List of unacknowledged and snoozed alerts | none |
| `mute` | Mute for N minutes (0 cancels); cards still show, they just stay silent | `minutes` |
| `pause` | Pause or resume sound and voice indefinitely; cards still show | `paused` (boolean, default `true`) |
| `meeting` | Start or end meeting mode (0 turns off): silences voice and softens sounds | `minutes` (default 60) |
| `snooze` | Temporarily hide and re-alert the current or specified reminder later | `id` (optional), `minutes` (default 5, 1..1440) |
| `wake_snoozed` | Wake one snoozed reminder or all snoozed reminders immediately | `id` (optional; omits to wake all) |
| `recent_history` | Read and filter local reminder history offline (newest first; no daemon needed) | `days` (1..90), `agent`, `project`, `keyword`, `limit` (1..100, default 20) |
| `activity_stats` | Summarize local reminder activity offline as JSON or Markdown digest (no daemon needed) | `days` (1..90, default 7), `format` (`json` or `markdown`, default `json`) |

Example of `notify`:

```json
{
  "agent": "workbuddy",
  "event": "completed",
  "title": "Refactor the login module",
  "message": "Changed 12 files, tests pass",
  "cwd": "E:\\Work\\demo"
}
```

- `event`: `completed` (task done) / `needs_input` (waiting for confirmation) / `error` (something failed) / `notify` (general notice).
- `error` is silenced by default by the daemon (when "show a card when a run fails" is off in the user's settings): it is still received but pops no card and makes no sound. Don't treat ordinary command failures as something worth alerting the user about; prefer `completed` / `needs_input`.
- `agent`: fill in the current host: `workbuddy` / `zcode` / `claudecode` / `codex` / `qodercn` / `trae` / `dsh`.
- `title`: a summary of the conversation in at most 40 characters; don't paste the full prompt or large chunks of code.
- `session_id`: reuse the current session ID when possible: it is used for deduplication and is what the card's "open conversation" button uses to jump back to the exact session (only WorkBuddy / Codex / Qoder CN support session-level jumps; the rest go up to the project at most). If it is wrong or omitted, the button degrades to "open project" or "open folder". Don't invent one; leave it empty if you can't get it.

## Option 2: command line

```powershell
& "$env:LOCALAPPDATA\Programs\AgentBell\agentbell-cli.exe" notify `
  --agent workbuddy --event completed --title "Build finished" `
  --cwd "E:\Work\demo"
```

Alternatively, add `%LOCALAPPDATA%\Programs\AgentBell` to PATH and call `agentbell-cli` directly; on macOS / Linux call `bin/agentbell-cli` inside the data directory (`~/Library/Application Support/AgentBell/bin/agentbell-cli` or `${XDG_DATA_HOME:-$HOME/.local/share}/agentbell/bin/agentbell-cli`). For long-running shell commands, you can also wrap them with `agentbell-cli run --min-secs 10 -- <command...>` to notify on completion or failure while preserving the exit code. Additional handy subcommands include `agentbell-cli snooze [minutes] [--id <id>]` (defer a reminder), `agentbell-cli wake [--id <id>]` (wake snoozed reminders), `agentbell-cli digest [--days 7] [--out file]` (export an offline Markdown summary), `agentbell-cli wait [--timeout 300]` (block until pending count reaches 0), `agentbell-cli history --export-csv|--export-json file` (export filtered history), `agentbell-cli history --repair [--days N] [--yes]` (preview or clean empty/corrupted/expired history lines with backup), `agentbell-cli backups [--json]` (list saved host configuration backups), `agentbell-cli spool [--clear --yes]` (inspect or clear offline queued events), `agentbell-cli logs [--lines 40] [--grep word] [--json] [--clear --yes] [--path]` (tail, filter, or clear `gui.log`), `agentbell-cli status [--short]` (full JSON or single-line summary), and `agentbell-cli config [--json] [--export file | --import file --yes]` (inspect, export, or safely import local settings).

While the daemon isn't running, events are written to the spool and flushed automatically once it starts; the agent is never blocked.

## WorkBuddy specifics

- Install: `agentbell-cli install --agent workbuddy`; uninstall: `agentbell-cli uninstall --agent workbuddy`.
- What gets installed: the local plugin marketplace `agentbell-local` (6 hook events), a stdio MCP service in `~/.workbuddy/mcp.json`, and the user-level skill pack `~/.workbuddy/skills/agentbell-notify`.
- The first time, the MCP service must be enabled by clicking "Trust" on `agentbell` in WorkBuddy's connector panel; it takes effect in newly created sessions. Hooks need no trust.
- Hooks covered: `UserPromptSubmit` (records the conversation title), `Stop` (completion), `StopFailure` and `PostToolUseFailure` (failures), `Notification` and `PermissionRequest` (waiting for confirmation).
- Self-check: `agentbell-cli doctor --json`; look at the `checks` array of the "WorkBuddy integration" item — all 7 entries `true` means fully installed.
- Uninstalling also removes the plugin, the marketplace registration, the MCP registration and the skill pack; other MCP services are not touched.

## Trae specifics

- Install: `agentbell-cli install --agent trae`; uninstall: `agentbell-cli uninstall --agent trae`.
- What gets installed: `~/.trae-cn/hooks.json` (the three events `UserPromptSubmit` / `Stop` / `Notification`) and the user-level skill pack `~/.trae-cn/skills/agentbell-notify`. Only managed entries are added or removed; the user's existing hooks are preserved.
- The current session ID is in the environment variable `TRAE_CHAT_SESSION_ID` injected by Trae; pass it along when calling `notify` proactively, for deduplication.
- Trae's URI routing has no address for opening a session by local session ID, so the card can go up to "open project" at most; the workspace in the hook payload is in `workspace_roots`, and AgentBell automatically takes the first entry as the project directory.
- Do not also install with `--agent claudecode`: Trae merges in and runs Claude Code's global hooks, so installing both makes every event fire twice and pop two cards.
- Self-check: the "Trae integration" item of `agentbell-cli doctor --json` should be `pass` (3 managed hooks + the skill pack).

## Caveats

- Cards stay on top by default but don't steal focus; the user can acknowledge with "Got it".
- `needs_input` stays until the user acknowledges it; `completed` auto-dismisses after about 8 seconds; tool failures are a temporary red alert that auto-dismisses after 8 seconds but still counts toward the pending number — provided the user has turned on "show a card when a run fails" in settings (off by default).
- Repeated triggers of the same event within 5 seconds are merged and show a cumulative count; "completed" is additionally deduplicated for 10 minutes by fingerprinting the final reply, so host idle notices or duplicate hooks don't pop another card after the run ends. A new round of work has a different final reply and won't be merged.
- The daemon is provided by `agentbell.exe`; if `agentbell-cli status` reports it unreachable, tell the user to start AgentBell.
