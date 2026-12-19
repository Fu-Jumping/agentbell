English | [简体中文](./README.zh-CN.md)

The Chinese translation may occasionally lag behind; this English version is authoritative.

# AgentBell

When your AI coding assistant finishes its work, a card pops up in the bottom-right corner of your screen — no need to keep staring at the terminal waiting for it.

![AgentBell notification card example](tests/artifacts/card.png)

## What Problem It Solves

Many people now use AI coding assistants (AI tools that write and edit code for you in a terminal or editor, such as ZCode, Claude Code, and Codex). After handing a task to one, you usually switch to another window and get on with other things — but when the assistant finishes, pauses to ask you to confirm an operation, or runs into an error, the interface often shows nothing attention-grabbing. You switch back minutes later only to find it has been sitting there waiting all along; time just drains away.

AgentBell fills in exactly this "call the human" step: the moment something happens, a small always-on-top card pops up in the bottom-right corner of the screen (it floats above every window but never steals focus from the one you are typing in — whatever you are doing is untouched), plays a sound, and reads the reminder aloud. You can hear it even when you are away from the desk, and the card is the first thing you see when you switch back.

## Features

- **Always-on-top cards, color-coded by severity**: task completed (green check), needs your confirmation (amber flag), error (red cross) — one glance tells you how urgent it is.
- **Never steals focus**: you can keep typing, watching a video, or sitting in a meeting when the card pops up; nothing is disturbed.
- **Graded sounds**: completion, confirmation, and error each use a different sound effect, so the sound alone tells you how big the matter is; you can also use your own audio (pick a WAV / MP3 once on the settings page — it is copied to this machine automatically, so deleting the original does no harm).
- **Voice announcements**: the reminder content is read aloud, so the message reaches you even when you have left the screen; the speaking voice is chosen to match the interface language (Simplified Chinese / Traditional Chinese / English / Japanese / Spanish).
- **Duplicate reminders are merged**: if the same event fires repeatedly within 5 seconds, only one card pops up with a cumulative count; "completed" events additionally go through content fingerprinting, so the same final result re-sent by the host 60 seconds later does not ring again (a new task round is unaffected).
- **Error alerts are silent by default**: while coding, failed commands and tool retries are normal working state, so these "error" reminders do not pop a card or make a sound by default, and intermediate errors will not flood the screen; turn on "pop a card on errors" in settings whenever you want them back.
- **Auto-dismiss with a countdown (and 5-minute snooze)**: cards that dismiss themselves have a thin progress bar at the bottom that runs out and then the card goes away; cards that need your confirmation have no bar, stay until handled, and include a **5m** snooze button that hides the card temporarily and re-alerts you five minutes later without duplicating history (both the corner card and the fullscreen focus mask also support the `S` snooze shortcut).
- **Cards show the key information up front**: when confirmation is needed, the tool and command awaiting your approval are shown; on error, the reason is shown — no need to switch back to the terminal.
- **One click back to the conversation**: the card's "Open conversation" button pulls the matching agent straight onto that session — WorkBuddy, Codex and Qoder can land on the exact conversation, ZCode on the project, Trae brings an already-running window to the front (button "Back to Trae"), DSH brings its desktop window to the front (button "Open DSH"), and the remaining agents fall back to opening the project folder; targets are tiered automatically by capability, and when one path fails the next tier down is tried, so a click never does nothing.
- **Important reminders hold back minor ones**: while a "needs confirmation" card is still on screen, an ordinary "task completed" card queues up and only pops after the important one has been dealt with.
- **Pending and history in one place**: when several reminders are waiting for you, clicking the tray icon, the floating capsule, the global hotkey, or running `agentbell-cli list` opens the main window on the "List → Pending" tab, where you can confirm them one by one, jump back to the conversation, or confirm all at once; the tray's "History" opens the main window on the "List → History" tab. The small corner card in the bottom-right only handles popping a single new reminder and "show the last one", independently of the main window.
- **Scheduled mute and meeting mode**: the tray menu or the overview control bar offers mute for 30 minutes / 1 hour / 3 hours (or `agentbell-cli mute`), plus meeting mode for 30 minutes / 1 hour / 2 hours, restoring automatically when the timer runs out; cards still pop up, they just stay silent.
- **Main window (a three-area workspace)**: opened from the tray menu's "Main window" item (the old "Settings" menu item was renamed; you can also go straight there with the command line `agentbell-cli open`). It is a normal desktop window that resizes freely and maximizes (default 960×680, minimum 800×560); the window title and top-left brand show only "AgentBell", with no system title bar — the title bar is drawn by the app itself and blends into the interface (drag by the top, double-click to maximize, minimize / maximize / close in the top-right). The far left is the top-level navigation "Overview / List / Settings":
  - **Overview**: a run-control bar at the top (shows running/paused plus the remaining time of active mute, meeting mode, scheduled do-not-disturb and night whisper; offers pause/resume, a mute flyout, meeting-mode flyouts for 30 minutes / 1 hour / 2 hours, send a test reminder, and show the last reminder), an urgent pending glance (latest 5 items, with 5-minute snooze buttons and a snoozed count pill), Codex remaining quota (Codex only, for now), active assistants and projects, a **Last 7 days activity** summary card (today/7-day/needs-input/error counts, a 7-day bar chart, peak hour pill, and clickable top-agent chips that jump straight into filtered History), and a **Local health** card (showing detected local integrations, data-directory status, corrupted-history warnings with one-click repair, **Copy diagnostics** for privacy-safe plain text, refresh, and jump-to-data actions); when you switch to Overview, the run-status block in the bottom-left collapses automatically.
  - **List**: three tabs — "Pending", "History", and "By assistant and project" — supporting confirming pending items one by one or all at once, snoozing items for 5 minutes from Pending or managing deferred items in the auto-shown **Snoozed reminders** panel (showing wake-up time with **Wake now** and **Wake all** actions), filtering history by assistant / project / severity / keyword with a one-click "Reset filters" button and paginated loading, exporting a table / raw file / **30-day Markdown digest**, running **Repair history** (backs up the original file first), and clearing it, and expanding groups by assistant and project; with privacy shield mode on, the list likewise hides project names and body text, and offers "show temporarily / hide again" buttons at the top (effective for this run only).
  - **Settings**: expands a second-level sidebar that keeps the search box and all 11 categories (General — including one-click **scenario presets**: Balanced / Focus / Loud / Presentation — Alert style, Resident indicator, Alert scope, Do not disturb, Sounds, Voice announcements, Assistants and projects, Click and jump, Hotkeys, History and backup — also offering **Export digest** and **Repair history**), plus the bottom bar "Send test reminder" and "Restore defaults" (the original "Settings" option under "General → Tray left-click" has been renamed "Main window"); the "List" and "Settings" views keep a "Run status" block in the bottom-left, with one-click pause, mute, or a jump straight to "Pending".
  - Every settings change is saved automatically and takes effect immediately (cards already on screen move over the moment you change their position); pressing Ctrl+F in any view switches to Settings and focuses the search box (↑↓ to pick a result, Enter to jump); pressing `Alt+1` / `Alt+2` / `Alt+3` outside input boxes jumps directly between Overview / List / Settings; arrow keys switch options within an option group; the window remembers its last size, position, view, tab, and settings category for this run, and returns to the default home page "Overview" after a restart.
- **Single instance**: accidentally launching it twice never produces a second copy of the program.
- **Theme sync and multi-monitor placement**: when you switch "Alert theme" (follow system / dark / light) in settings, the main window together with the corner card, the thin bar, the fullscreen mask, and the floating capsule change color instantly; positions are computed correctly across monitors with different scale factors.
- **Multilingual**: Simplified Chinese / 繁體中文 / English / 日本語 / Español — five languages, defaulting to "follow system language" (auto), decided by the Windows display language (Traditional Chinese regions such as Taiwan / Hong Kong / Macau are recognized as 繁體中文, other Chinese locales as Simplified Chinese, Japanese systems as 日本語, Spanish systems as Español, everything else as English); users upgrading from older versions follow the system language the same way. You can lock a language any time in the dropdown at "Settings → General → Interface language" (follow system / 简体中文 / 繁體中文 / English / 日本語 / Español, with each language name always shown in its own native writing), and the change takes effect immediately without a restart. All five desktop windows (main window, corner card and thin bar, fullscreen mask, floating capsule, edge-glow title), the tray menu, Windows system notifications, settings search, exported table headers and the file picker, voice announcement wording and voice selection all follow the language together; Traditional Chinese uses Taiwan's common interface wording (設定／通知／確認／儲存／資料夾) rather than a character-by-character conversion of Simplified Chinese; the Japanese and Spanish translations are machine-translated first drafts and have not yet been reviewed line by line by native speakers. Original text coming from the assistants (conversation titles, summaries, error messages, real project folder names, brand names) is always kept verbatim and never translated. The command-line tool `agentbell-cli` (the small program you run in a terminal) likewise supports all five languages for its help text, result messages, and errors, and follows the same "interface language" setting (the Windows display language when set to "follow system"; the next command picks up the change, no restart needed) — in `--json` and other machine-readable results only the human-facing text changes, while field names and the pass / warn / fail values stay in English. DSH approval reminders also show their reason in the interface language — when DSH supplies the reason in several languages, the matching sentence is picked; if none matches, it falls back to the Chinese or English original, with no machine translation, and DSH plugins connected before this upgrade must be re-connected once to take effect. The fixed headings in the CLI help (`Usage:` / `Commands:` / `Options:`) remain in English, and error text returned by Windows itself follows the system language; the CLI's Japanese and Spanish translations are machine-translated first drafts too. The conversation bridge service `agentbell-mcp` (see "How It Works" and "MCP Tools" below) also localizes its tool descriptions and error text — it reads the interface language once at startup, so after changing the language, restarting that service makes it take effect.
- **Tray menu** (the tray is the row of resident small icons next to the clock in the bottom-right corner of the screen): send test reminder / show last reminder / pending list / history / wake snoozed reminders / mute (30 minutes / 1 hour / 3 hours / pause-resume / cancel mute) / meeting mode (30 minutes / 1 hour / 2 hours / off) / main window / quit AgentBell; a left-click on the icon keeps the default "smart switch" (opens the main window's "List → Pending" when 2 or more reminders are pending, otherwise shows the last reminder in the corner).

## How It Works

AgentBell is made of four parts, each with its own job once installed:

| Component | What it is | What it does |
| --- | --- | --- |
| `agentbell` (background tray app) | The main program resident in the tray at the bottom-right of the screen | Receives reminders, pops cards, plays sounds, announces by voice, maintains the tray menu |
| `agentbell-cli` (command-line tool) | The small tool you run in a terminal | Connects/disconnects each assistant with one command; also used for self-checks and manual reminders |
| `agentbell-mcp` (bridge service) | An MCP service. MCP (Model Context Protocol) is a standard interface that lets AI assistants connect to external tools, so an assistant can call them like built-in features | Provides twelve tools (`notify` / `status` / `ack` / `ack_one` / `list_pending` / `mute` / `pause` / `meeting` / `snooze` / `wake_snoozed` / `recent_history` / `activity_stats`) to MCP-capable assistants |
| `agentbell-notify` (skill package) | An instruction sheet written for AI assistants, telling them when and how to raise a reminder (it comes in Chinese and English editions; the one matching the interface language is written in at connect time — Chinese editions for Simplified and Traditional Chinese, the English edition for English, Japanese, and Spanish) | Installed automatically when connecting ZCode, Claude Code, Trae, and WorkBuddy, teaching the assistant to remind you proactively |

The assistants do not pop the cards themselves; instead they forward events through **hook triggers** (a mechanism where the assistant automatically calls an external program at key moments — such as finishing an answer, needing approval, or hitting an error) to `agentbell-cli hook`, which converts them into a standard format for the background app. Everything happens on your own computer — no network access and no servers involved. The `--event` values accepted by `agentbell-cli hook` are `prompt` / `stop` / `permission` / `error` / `notify`: `prompt` only records the conversation title and raises no reminder, while the other four map to completed, needs-confirmation, error, and ordinary notification respectively (per-assistant mappings in "Connecting the Assistants").

## Installation and Usage

### Building from Source

Prerequisites:

- A **stable Rust toolchain** (Rust is the programming language this app is written in; the toolchain is the official all-in-one set of compiler and build tools), installed with one command via [rustup](https://rustup.rs).
- **On Windows, the MSVC build components**: Visual Studio 2022 (or Build Tools for Visual Studio) with the "Desktop development with C++" workload.
- The **WebView2 runtime** (the browser engine the tray app needs to run): preinstalled on Windows 11; on Windows 10, install Microsoft's [Evergreen runtime](https://developer.microsoft.com/microsoft-edge/webview2/) if it is missing. Building or using only the command-line tool and the bridge service does not need it.

```bash
git clone https://github.com/Fu-Jumping/agentbell
cd agentbell
cargo build --release
```

After building, install the program into your user directory and register autostart (Windows only; for macOS / Linux see [docs/cross-platform.md](docs/cross-platform.md)):

```bash
agentbell-cli setup
```

Add one switch if you do not want autostart: `agentbell-cli setup --no-autostart`.

`setup` installs the program into `%LOCALAPPDATA%\Programs\AgentBell` (a per-user install, no administrator needed), with data under `%LOCALAPPDATA%\AgentBell` (see "Data on Disk and Privacy" below). To produce a distributable archive with SHA-256 checksums (`SHA256SUMS.txt`, containing the three programs, bilingual documentation, and install instructions), run `scripts/package.ps1` (Windows) or `scripts/package.sh` (macOS / Linux) — the script runs `cargo build --release --locked` first, so the Rust toolchain is still required; proper one-click installers remain on the roadmap.

Then start the background app: run `agentbell.exe` on Windows, `agentbell` on macOS / Linux. Once the AgentBell icon appears in the tray, it is on standby. Try "Send test reminder" from the tray menu to see the effect.

### Uninstalling

- Uninstall one assistant's integration: `agentbell-cli uninstall --agent <name>`. If a pre-install backup exists, that assistant's configuration is restored wholesale to its pre-install state (see "Integration safety net" below).
- Uninstall the whole app (removing the background tray app, the command-line tool, and the bridge service together): `agentbell-cli uninstall-app`. Without arguments it only prints the plan and hints that `--yes` is needed to actually execute; `--dry-run` likewise only shows the plan. Add `--purge-data` to delete the data directory as well; if the data directory still holds assistants' configuration backups (or generated Codex/DSH plugins), it refuses and prompts you to run `agentbell-cli uninstall --agent <name>` for each assistant first. On Windows it also stops the running bridge service (`agentbell-mcp`) and lists any locked files in `residual` (close the assistants using AgentBell, then delete them by hand). Autostart registration (Windows Registry / macOS LaunchAgent / Linux XDG Autostart) is removed only when it points into the install directory being deleted.

## Connecting the Assistants

One command connects an assistant; replace `<name>` with the agent identifier from the table:

```bash
agentbell-cli install --agent <name>
```

| Assistant | `--agent` value | Notes |
| --- | --- | --- |
| ZCode | `zcode` | Automatically installs the agentbell-notify skill package and registers the MCP service |
| Claude Code | `claudecode` | Automatically installs the agentbell-notify skill package |
| Qoder (China edition) | `qodercn` | Experimental support: plugin hooks (6 events) |
| WorkBuddy | `workbuddy` | Full support: plugin hooks (6 events) + MCP service + user-level skill package |
| Codex | `codex` | Local plugin hooks; honors `CODEX_HOME`; real events and session jump need on-device verification |
| Trae | `trae` | Trae CN (`~/.trae-cn`): global hooks + user-level skill package |
| DSH | `dsh` | Full integration: Cordis plugin (2 events) + automatic registration via the official `dsh plugin add`; jumping can only reach the desktop window |

- To preview which files would change without writing anything, add `--dry-run`: `agentbell-cli install --agent workbuddy --dry-run`.
- Uninstall one assistant's integration: `agentbell-cli uninstall --agent <name>`.
- Qoder (China edition) and Trae also accept the aliases `qoder` and `trae-cn` respectively, with the same effect as the table values.

### Integration Safety Net (Backup, Restore, and Chained Forwarding)

**AgentBell's forwarding program is always silent and never influences the assistant's decisions.** This is the explicit promise of the integration: the forwarding program inside the hook trigger only reads the event and pops the reminder — it does not modify, intercept, or approve/reject anything in your place, nor does it rewrite any of the assistant's replies; even if it fails to run, the assistant keeps working as usual.

- **Automatic backup before install**: before `install` touches any assistant configuration file, it copies the original file in full into AgentBell's data directory (on Windows `%LOCALAPPDATA%\AgentBell\backups\<assistant>\`, with the same file name as the original). Repeated installs of the same file keep only the most recent backup instead of piling up; a `--dry-run` preview creates no backup.
- **One-click restore on uninstall**: if a pre-install backup exists when you run `uninstall`, the configuration file is restored wholesale to its pre-install state, and the output lists which files were restored. Note: manual edits you made to the configuration after installing are also reverted to the pre-install state. When there is no backup (or the directory holding it was deleted), it falls back to precise removal — deleting only the entries AgentBell itself registered, leaving other configuration untouched. A successful restore clears the backup; the `doctor` self-check has an "Integration safety net (backup & restore)" item where you can check any time whether a backup exists and can be restored.
- **Chained forwarding, never overwriting your existing notifications**: connecting only adds or removes entries that carry AgentBell's own managed markers. If your configuration already has your own notification hook / notifier, it is kept as is and AgentBell's call is appended after it, so both fire. The hooks of Claude Code, Trae, and ZCode are arrays and naturally support appending; Qoder, WorkBuddy, Codex, and DSH connect through plugins, and plugins coexist by design, so there is nothing to overwrite. The only structural limitation is Codex's `notify` field — it holds a single notifier and cannot take a second one; AgentBell does not occupy that field and forwards via plugin hooks instead, so your `notify` keeps working, and the `doctor` self-check notes this as well.

### WSL (Windows Subsystem for Linux) Scenarios

AgentBell's background app runs on the Windows side. For an assistant inside WSL to receive reminders, there are two ready-made routes:

1. **Interop: call the Windows-side `agentbell-cli.exe` (recommended, verified in WSL on this machine)**. WSL can run Windows programs directly by default: write the path as `/mnt/<drive letter>/...`, pass arguments unchanged; inside, the program resolves the Windows-side environment (user name, data directory, communication channel), so it connects straight to the Windows background. Both usages below were verified to work — the hook mode that feeds data through a pipe, and `status`, which queries the background:

   ```bash
   # In a WSL terminal (adjust the path to your actual install location)
   echo '{"session_id":"wsl-demo"}' | /mnt/c/Users/<your user name>/AppData/Local/Programs/AgentBell/agentbell-cli.exe hook --agent claudecode --event stop
   /mnt/c/Users/<your user name>/AppData/Local/Programs/AgentBell/agentbell-cli.exe status
   ```

   Common arguments involve no paths and work as is; when you need a path-bearing argument such as `--cwd`, first convert it with `wslpath -w <WSL path>` before passing it. Note: the `install` subcommand only handles Windows-side assistant configuration — an assistant inside WSL needs the hook command above written into its configuration by hand; also, when calling `wsl.exe` from Windows' Git Bash, it rewrites `/mnt/...`-style arguments into native paths, so quote path arguments or run them in a WSL terminal instead. If your WSL has interop disabled (cannot run Windows programs), use route 2.

2. **Write the event file directly into the spool directory (replayed when the background app next starts)**. From WSL, Windows' spool directory `%LOCALAPPDATA%\AgentBell\spool` is `/mnt/c/Users/<your user name>/AppData/Local/AgentBell/spool` (directory reachability and writability verified on this machine). Write one event JSON into that directory, in the same format as the spooled events the CLI writes: `v` (fixed 1), `kind` (fixed "event"), `id` (any unique string), `source`, `agent`, `event` (completed / needs_input / error / notify), `occurred_at` (ISO time), and optionally `session_id`, `title_hint`, `message`, `transient`. Compared with route 1: the background app reads the spool directory only at startup, so if it is running when you write, the card only pops at its next start; and ordinary completion-type events that are too old are dropped as expired while confirmation-type ones are kept. The end-to-end path "write file → restart background → replayed card" is still pending on-device verification.

### Codex Integration and Verification Boundaries

- Install and uninstall read `CODEX_HOME/config.toml` first, falling back to `~/.codex/config.toml` when unset or empty; existing `notify` and other non-managed configuration is preserved, and Hooks trust is never approved automatically.
- The managed marketplace omits `policy.authentication`, no longer writing the `NONE` value the host rejects. In an isolated check against Codex CLI `0.169.0-alpha.11.1` on this machine, omitting the field made the host adopt `ON_INSTALL`; other versions still need real verification.
- AgentBell's install command generates the managed files and enablement configuration, but does not replace Codex's plugin installation. Then run `codex plugin add agentbell@agentbell-local`, and confirm the host's listing shows it under `installed` with `enabled: true` — appearing only under `available` does not count as installed. On uninstall, run `codex plugin remove agentbell@agentbell-local` first, then `agentbell-cli uninstall --agent codex`, to avoid leaving host cache behind.
- The Codex plugin directory receives a copy of the very CLI that ran the install command, avoiding a different copy fetched from an old install directory. Run installs with an up-to-date CLI; this operation does not replace the old CLI inside the system install directory.
- `agentbell-cli doctor --json` checks the TOML, the plugin enablement configuration, explicitly disabled feature switches, the marketplace policy, the plugin manifest, the three hook commands, and the CLI file's existence. `pass` only means these local file checks passed; the JSON always marks `validation_scope: "local_files"` and `runtime_verified: false` — it does not prove the host has loaded the plugin, the hooks are trusted, or events are actually delivered.
- Use `codex plugin list --marketplace agentbell-local --available --json` to check whether the host recognizes the plugin; even after a successful listing you should still verify, separately, a real task completing, an approval reminder, and the click returning to the same session. A manually sent test reminder cannot substitute for these verifications.
- For assistants marked "experimental support", their official integration methods are still in flux; after connecting, verify both with the tray menu's "Send test reminder" and with one real task.

### Where Clicking "Open Conversation" Lands

The card's jump button picks its target automatically according to each agent's capability, falling back one tier when a path fails:

| Agent | Where a click lands | Basis |
| --- | --- | --- |
| WorkBuddy | That conversation | `workbuddy://chat/{session ID}`; the `session_id` reported by hooks shares its origin with the local session table's primary key (verified on Windows) |
| Codex | That thread | `codex://threads/{thread ID}`, the officially declared deep link; ID same-origin still to be verified on a real machine |
| ZCode | The project workspace | Prefers its official open-folder switch `--open-workspace <dir>` (the same command registered by the Explorer right-click "Open in ZCode" entry — goes straight there without a dialog; the ZCode install path is read live from the system registry, falling back to the deep link when not found or the app is uninstalled). The deep link `zcode://workspace/open?path=` is its only outbound link scheme, whitelist-style, accepting only the four kinds workspace / payment / share / oauth; the session ID and `session.id` are proven same-origin — what is missing is only session-level routing (see below) |
| Qoder (China edition) | That conversation | `qoder-cn://chat/open?sessionId=`, verified on this machine with Qoder CN 0.5.12 to switch to the target session; the hook-reported `session_id` shares its origin with the UI session. The IDE-style `qoder-cn://aicoding.aicoding-deeplink/...` is rejected by the host — do not use it |
| Trae | An already-running Trae window (opens the project when not running) | Prefers bringing the existing window to the front: Agent windows have no workspace, so passing a directory to `--reuse-window` opens a separate IDE window instead (verified); only when no Trae window exists does it launch with the project directory. The URI route table has no address for "open a session by local session ID", and `/teleport_session` only accepts cloud share codes |
| DSH | The DSH desktop window (staying where it last was) | First finds the main window by process name and raises it itself (`SetForegroundWindow`, falling back to `SwitchToThisWindow` on failure, counting as success only when foreground is confirmed); if raising fails, falls back to the official deep link `dsh://open` (the desktop's `deep_link.rs` matches this exact string, and on a hit does unminimize → show → focus; URLs with parameters are ignored entirely, so no session ID is appended) |
| Claude Code / others | The project folder | No session-level routing yet; whether Claude Code desktop's session ID shares its origin with the CLI `session_id` is unverified, so we do not guess |

When a deep link fails to open (scheme not registered, launch failure), it automatically falls back to opening the project folder. But there is one failure mode we cannot detect: **the URL is syntactically valid and the process starts, only the address is not in the host's route whitelist** — the host silently drops it, and the caller still sees "launched successfully". So this table only registers routes verified to exist one by one; we do not extrapolate from product style. A wrong guess produces "clicked, nothing happened", which is much harder to troubleshoot than falling back to the folder.

Session IDs are validated for legitimacy before being spliced into a URL: MCP `notify` lets agents supply their own `session_id`, and ad-hoc identifiers shaped like `adhoc-…` are demoted outright; path separators, spaces, percent signs and the like are rejected across the board, to avoid malformed URLs or unauthorized paths. The character set is limited to letters, digits, `-` and `_` because the agents' ID shapes differ (WorkBuddy and Codex use plain UUIDs, ZCode uses `sess_<uuid>`).

#### Why ZCode Only Reaches the Workspace

Checked item by item in 2026-11; the conclusion is **the data is all there, only the delivery address is missing**:

| Check | Result |
| --- | --- |
| Session ID same origin? | Yes. The hook's `sess_d2e73c54-…` matches `session.id` in `~/.zcode/cli/db/db.sqlite` character for character, and `cwd` matches `session.directory` |
| Deep-link routes | The whitelist has only `workspace/open`, `payment/callback`, `share/import`, `oauth/callback` — no session-level route |
| Mismatched URLs | `handleDeepLink` returns false directly; the host does not error, log, or switch windows |
| Launch arguments | Only `--open-workspace=<path>` (single instance additionally has `openWorkspacePath`) |
| Render layer | Tabs are organized by workspace (`activateTabByPath`); there is no addressable address like `/session/{id}` |

So the click lands on "switch to that project's workspace tab", and where inside it you end up is decided by ZCode's own tab restoration — we cannot specify it. If upstream adds a session route someday, one more match arm in `crates/core/src/handoff.rs` is enough; the validation logic already accepts the `sess_` shape.

There is one trade-off in how it opens (decided 2026-11-16): when a deep link opens an external path, the host may pop a "Open external-link workspace?" confirmation, costing one extra click; so the card's click prefers the official open-folder switch `--open-workspace <dir>`, going straight there with no dialog. The install path is read live from the system registry (`HKCR\zcode\shell\open\command`), never hard-coded; when the registry entry is missing or the app is uninstalled, it falls back to the deep link, and only after the deep link fails does the folder serve as the final fallback. ZCode has a single-instance mechanism — when already running, a new process forwards its arguments to the running window and focuses it, so we do not need to handle the "already running" case ourselves. The alternative for resuming a specific conversation (the command-line `--resume sess_xxx`) renders as a fullscreen terminal text interface, too far from the desktop window to serve as the card's jump target for now; the real-machine effects of both the deep link and the direct switch have not been clicked even once yet (to avoid yanking away the tab in use) and will be observed when naturally reached.

### Qoder (China Edition) Integration Notes

`agentbell-cli install --agent qodercn` installs AgentBell as a local plugin under `~/.qoder-cn/plugins/cache/local/agentbell/<version>/` and registers enablement in `installed_plugins_v2.json` and `settings.json`. It covers 6 events:

| Event | Mapping | Notes |
| --- | --- | --- |
| `UserPromptSubmit` | Records the conversation title | The hook's `session_id` shares its origin with the UI session |
| `Stop` | Completed | Fires when a round ends normally (success records already seen in this machine's history logs) |
| `StopFailure` / `PostToolUseFailure` | Error | Temporary card; `StopFailure`'s payload carries `error` / `last_assistant_message` |
| `PermissionRequest` / `Notification` | Needs confirmation | `Notification`'s `permission_prompt` corresponds to tool confirmation, `elicitation_dialog` to form dialogs; `auth_success` and the end-of-round `idle_prompt` (duplicating Stop) are dropped outright, and remaining notifications are demoted to ordinary reminders |

A few version-related cautions:

- Approval reminders currently come mainly from `Notification(permission_prompt)`; `PermissionRequest` is registered but has never actually fired on this machine yet, pending one real approval.
- The deep link `qoder-cn://chat/open?sessionId=` is verified against Qoder CN **0.5.12**; after upgrading Qoder, click a card once as a regression check, and if the route changed, editing `handoff.rs` suffices.
- The plugin directory layout and registration files are Qoder's internal formats; if the integration stops working after an upgrade, run `install --agent qodercn` again; uninstall with `uninstall --agent qodercn`.

### Trae Integration Notes

`agentbell-cli install --agent trae` writes to two places (only adding or removing its own entries, preserving other configuration):

| Destination | Content |
| --- | --- |
| `~/.trae-cn/hooks.json` | Global hooks, declaring the three events `UserPromptSubmit` / `Stop` / `Notification` |
| `~/.trae-cn/skills/agentbell-notify/SKILL.md` | User-level skill package, teaching the agent to raise reminders proactively |

Event mapping:

| Trae event | AgentBell | Notes |
| --- | --- | --- |
| `UserPromptSubmit` | Records the conversation title | Trae uses `workspace_roots` (workspaces, possibly an array) and `text_content` (the prompt); `cwd` / `prompt` are also accepted; no card pops |
| `Stop` | Completed | Payload carries `workspace_roots` / `last_assistant_message`; ignored when `stop_hook_active=true`, avoiding misreporting "the Hook asked to continue" as completion |
| `Notification` (`permission_prompt` / `tool_confirm` / `ask_user_question` / `browser_interaction` / `document_review`) | Needs confirmation | A tool call, a question, a browser interaction, or a document review waiting on the user; stays until the user confirms |
| `Notification` (`idle_prompt`) | Dropped | Trae also sends this when a task completes (the text is literally "Agent has completed the task"), duplicating `Stop`'s completion card |
| `Notification` (other kinds) | Ordinary reminder | Temporary card, dismisses itself |

A few limitations and cautions:

- **Clicking back to the Trae window**: Trae CN's URI route table only has `/open` (focus), `/side-chat` (new side conversation), `/teleport_session` (cloud share code) and the like — there is no address for "open an existing session by local `session_id`". The card's button reads "Back to Trae"; clicking it first brings an already-running Trae window to the front (matching the project directory against window titles, taking the most recently active one if none matches) — Trae's Agent windows have no workspace, so passing `<project directory>` to `--reuse-window` cannot reuse it and merely opens another IDE window (verified). Only when no Trae window exists does it launch the app itself with the project directory; on launch failure it tries the deep link to focus, and finally falls back to opening the directory.
- **Do not connect Claude Code at the same time**: Trae merges and executes the hooks in `~/.claude/settings.json` (official behavior). With AgentBell installed on both sides, every event fires twice and two cards pop. Pick one or the other; prefer `--agent trae` for Trae.
- **How hooks run**: the first time Trae executes a hook it asks whether to run sandboxed or locally and automatically; for AgentBell to reach this machine's background app, allow local automatic running. If `hooks.json` was written by hand, you must also confirm the global Hook is enabled under `Settings > Hooks`; the configuration is snapshotted when a session starts, so start a new session after changing it. **If there is no Hooks page in Settings at all, the feature is not open to your current Trae account/version (`iCubeApp.hooks.enable` is controlled by remote configuration); in that case the hooks never run, and AgentBell can only wait for Trae to open the rollout.**
- The hook command receives JSON on stdin and keeps stdout empty, so `Stop` is never blocked; when the background app is not running, events go into the spool and never stall the session.
- Self-check: in `agentbell-cli doctor --json`, the "Trae integration" item should read `pass` (3 managed hooks + skill package); uninstall with `uninstall --agent trae`, which removes the managed hook entries and the skill directory and touches no other hooks.

### DSH Integration Notes

`agentbell-cli install --agent dsh` does three things:

| Step | Content |
| --- | --- |
| Generate the plugin package | `%LOCALAPPDATA%\AgentBell\plugins\dsh\`: `package.json` (with `dsh.bundle.patch` and `engines.dsh`), an in-package `cordis.patch.yml`, and `lib/index.js` |
| Register into the profile | Automatically runs `dsh plugin --profile <current profile> add link:<plugin package directory>`. This is DSH's official plugin entry point (forwarded to the pnpm inside the profile); on success the package name is written into `dsh.profile.bundles` |
| Restart to take effect | The plugin loads when the harness starts, so restart DSH after installing (the desktop side restarts the harness itself); `agentbell-cli doctor`'s "DSH integration" item should show pass; when the plugin is still the old version (without the per-language approval reason originals), the item downgrades to "warning" with a re-connect hint |

Profile selection order: explicit command-line `--profile <name>` (supported by both `install --agent dsh` and `uninstall --agent dsh`) > the current profile remembered by the desktop side (`setting.active_profile` in `%APPDATA%\dsh-tauri\.store.dat`) > the most recently modified profile. Earlier versions hard-coded `tauri` as the preference, while the desktop side may actually be running a self-built profile such as `core-021` — installing into the wrong profile equals not installing at all. When the `dsh` command cannot be found, only the plugin package is generated and the command to run is printed verbatim.

Event mapping (checked against the type declarations of `@deepseek-ai/dsh-agent` and `dsh-user-approval`):

| DSH event | AgentBell | Notes |
| --- | --- | --- |
| `agent/turn-stopping` | Completed | Fires at the end of a round; carries `agent.id` (the session ID) and `agent.session.header.cwd` |
| `approval/request` | Needs confirmation | A waterfall event; the plugin simply calls `next()` through and does not change the approval outcome |

The language of approval reasons: when the plugin reports `approval/request`, besides one default reason it also carries DSH's per-language reason originals verbatim (`message_i18n`, the display reason first, the original reasons after); on receipt, `agentbell-cli hook` picks one to display according to AgentBell's "interface language" — the display reason first, then the original reasons, choosing within one entry by "interface language → Chinese → English → the first sentence", with language labels compared case-insensitively and treating underscores and hyphens as equal (`en` matches `en-US`, `es` matches `es-419`). When an old plugin carries no originals, behavior is exactly as before, and `doctor`'s "DSH integration" item recognizes the old plugin and hints at re-connecting.

A few pitfalls learned the hard way:

- The injected service name is `agents` (plural). Writing `agent` leaves the plugin pending forever and `apply` never executes.
- The plugin manifest must have `dsh.bundle.patch`; otherwise `dsh plugin add` treats it as an ordinary dependency, it never enters `dsh.profile.bundles`, and so is never mounted.
- Declaring `@deepseek-ai/dsh-*` in `peerDependencies` gets judged incompatible by the compatibility gate and silently disabled; declare the lower bound with `engines.dsh` instead.
- Do not edit `<profile>/cordis.yml` directly: it is rewritten to `[]` at every startup. There are two extension points: the plugin package's own `cordis.patch.yml` (no profile edit needed) and the profile's own `cordis.patch.yml`.
- On this machine the permission preset was `danger-full-access / approval: never`, so approval requests essentially never fire; in that case "needs confirmation" cards naturally never appear either — that is not an integration failure.

**Jump boundaries**: the DSH desktop app (0.31.7) registers only one deep link, `dsh://open`, whose effect is "bring the window to the front", accepting no parameters; `dsh://open/<session ID>` does not error, it is simply ignored entirely (even harder to troubleshoot than a fallback). The web UI (`http://127.0.0.1:3080`) has no `?session=`-style routes either — it has no frontend routing, session selection is in-memory UI state, and the server has no "open / focus session" endpoint; inside the app, "locate by session" exists in exactly two places: clicking the system notification (the Tauri event `dsh://notification-clicked`, carrying a sessionId) and the shell-injected `window.__DSH_NAVIGATION__` — neither is reachable from outside.

So the card's button is "Open DSH" and lands on the window. On click, it first finds the DSH main window by process name and raises it itself (`SetForegroundWindow`, falling back to `SwitchToThisWindow` on failure, and confirming it truly became the foreground window); only when raising fails or the app has not started does it use the `dsh://open` deep link (which doubles as cold start), and opening the project folder is the final fallback. This extra layer exists because Windows' foreground lock silently swallows cross-process `SetForegroundWindow` calls — verified: a direct call returns `false`, and sending only the deep link produces "clicked, nothing happened".

Making **direct jumps to a specific conversation** would require an upstream DSH entry point; two routes have been scouted: ① the desktop shell adds a `dsh://session/<session ID>` deep-link route and passes the target through to the page; ② the browser-side half is added to AgentBell's DSH plugin (a `dsh.client` export) that calls `ctx.uiWorkspace.openSession(sessionId)` in the page, with some way to deliver the target session ID into the already-open page — the Host side has no channel whatsoever for "commanding the client to switch sessions", and the forwarded event names are a compile-time hard-coded whitelist, so this half must live on the client.

### Full WorkBuddy Integration

`agentbell-cli install --agent workbuddy` completes four things in one go:

| Destination | Content |
| --- | --- |
| `~/.workbuddy/plugins/marketplaces/agentbell-local/` | Local plugin marketplace + plugin package, declaring 6 hook events |
| `~/.workbuddy/plugins/{installed_plugins,known_marketplaces}.json` | Registers the plugin and the local marketplace (only its own entries added or removed) |
| `~/.workbuddy/settings.json` | `enabledPlugins["agentbell@agentbell-local"] = true` |
| `~/.workbuddy/mcp.json` + `~/.workbuddy/skills/agentbell-notify/` | stdio MCP service + user-level skill package |

Hook events covered (confirmed against this machine's WorkBuddy CLI implementation):

| Event | Mapping | Notes |
| --- | --- | --- |
| `UserPromptSubmit` | Records the conversation title | Automatically strips host-injected blocks such as system-reminder / task-notification |
| `Stop` | Completed | Suppressed when `stop_hook_active=true`; abnormal content such as rate limiting or interruption is demoted to a temporary error card |
| `StopFailure` / `PostToolUseFailure` | Error | Auto-dismisses after 8 seconds, counted into the pending total |
| `Notification` / `PermissionRequest` | Needs confirmation | Persistent card; non-permission notifications are demoted to ordinary reminders, and `auth_success` (authentication success before each round starts) and `idle_prompt` ("waiting for input" 60 seconds after the assistant goes idle) are dropped outright |

**Why `idle_prompt` is dropped**: WorkBuddy's host `resetIdleTimer` fires `Notification(idle_prompt)` via `setTimeout(..., 6e4)` after the assistant goes idle, with the body fixed as `CodeBuddy is waiting for your input`. `Stop` has already produced the completion card, so this notification 60 seconds later makes users think "the conversation ended and it rang again". The mapping layer drops this type uniformly (the same kind of notification from Qoder / Trae is handled the same way), and the background additionally has completion-content fingerprinting as a safety net against a second reminder caused by duplicate hooks or a duplicate MCP notification.

Enabling MCP for the first time requires clicking "Trust" on `agentbell` in WorkBuddy's connector panel, effective from the next new session; hooks and the skill package need no trust. Verification:

```bash
agentbell-cli doctor --json    # the "WorkBuddy integration" item's checks should be 7/7 all true
```

Uninstalling with `agentbell-cli uninstall --agent workbuddy` removes the plugin, the marketplace registration, the MCP registration, and the skill package together, without touching other MCP services. Every rewritten configuration file is first backed up into AgentBell's data directory (see "Integration safety net"), restored with one click at uninstall.

## Self-Check and Operations

```bash
agentbell-cli doctor                         # full self-check: daemon, install dir, integrations, backups, settings.json, spool queue, and history integrity
agentbell-cli status [--short]               # query the background: current reminder, pending/snoozed counts, mute/pause/meeting/DND/quiet state (--short prints one line)
agentbell-cli usage                          # view Codex remaining-quota usage (add --json for JSON output)
agentbell-cli history [--days 7] [--agent X] # query local reminder history offline (also --project, --level, --keyword, --limit, --json, --export-csv, --export-json, --repair --yes)
agentbell-cli stats [--days 7]               # view local activity stats offline with daily bar chart (add --json for JSON output)
agentbell-cli digest [--days 7] [--out FILE] # generate a localized Markdown reminder digest offline (also --agent, --project)
agentbell-cli run -- <command...>            # run a command, notify on finish (preserving exit code; supports --title, --min-secs, --only-on-fail, --cwd, --agent)
agentbell-cli open                           # open or focus the main window (at where it last stopped this run)
agentbell-cli open overview                  # open the main window's "Overview" view (list / settings also supported)
agentbell-cli open list history              # open the main window's "List → History" (tabs: pending / history / agents)
agentbell-cli list                           # open the main window's "List → Pending" (equivalent to open list pending) and return the pending count
agentbell-cli ack                            # confirm the current reminder, closing the card and clearing the pending count
agentbell-cli ack-one --id <id>              # confirm one specific pending reminder by its id
agentbell-cli snooze [minutes] [--id <id>]   # snooze the current or specified reminder (default 5, range 1..=1440; also accepts --minutes N)
agentbell-cli wake [--id <id>]               # wake one snoozed reminder or all snoozed reminders immediately
agentbell-cli wait [--timeout 300]           # poll status until pending reaches 0 (exit 0) or timeout (exit 124; --interval N, 0 = no limit)
agentbell-cli spool [--clear --yes] [--json] # inspect or clear queued `.json` and quarantined `.bad` events in spool/ (preview unless --yes is passed)
agentbell-cli logs [--lines 40] [--grep WORD] [--json] [--clear --yes] [--path] # print/filter/clear gui.log (preview unless --yes is passed; --path prints path only)
agentbell-cli config [--json] [--export F]   # show or atomically export/import local settings.json (use --import F --yes to overwrite with backup)
agentbell-cli backups [--json]               # list saved host configuration backup files (read-only)
agentbell-cli mute [minutes]                 # mute for N minutes (default 30; 0 cancels; also accepts --minutes N)
agentbell-cli unmute                         # lift the mute and restore reminder sounds
agentbell-cli pause                          # pause sound and voice indefinitely (cards still appear)
agentbell-cli resume                         # resume paused sound and voice
agentbell-cli meeting [minutes]              # start or stop meeting mode (default 60; 0 turns off; also accepts --minutes N)
agentbell-cli test                           # ask the background app to send a test reminder
agentbell-cli show                           # show the last reminder in the screen corner again
agentbell-cli quit                           # let the background exit normally (the tray icon goes away with it)
```

`agentbell-cli open [overview|list|settings] [pending|history|agents]` with no arguments opens where this run last stopped; tabs only take effect in the `list` view, and a wrong view or tab name errors out directly. `agentbell-cli list` keeps its original command name; its behavior has changed to opening the main window's "List → Pending" tab and no longer pops the old corner list mini-window.

The CLI's help text, result messages, and error text follow AgentBell's "interface language" setting (see "Multilingual" above), not the terminal's own language; in `--json` and other machine-readable results, field names and status values (`pass` / `warn` / `fail`) stay in English — only the human-facing `item` / `detail` / `fix` texts change.

To send a reminder by hand (for instance from a script):

```bash
agentbell-cli notify --event completed --title "Build finished"
```

Values for `--event`: `completed` / `needs_input` / `error` / `notify` (ordinary notification). You can also add `--agent` (agent identifier, default generic), `--message` (supplementary info), `--session-id` (session ID, used for deduplication), and `--cwd` (project directory).

## MCP Tools

Assistants connected through MCP (WorkBuddy, ZCode) can call the following twelve tools directly. Registering the MCP service (Model Context Protocol, the standard interface that lets AI assistants connect to external tools) is done automatically by `agentbell-cli install --agent workbuddy` / `install --agent zcode`; in WorkBuddy, tool names take the form `mcp__agentbell__<tool>`. Tool descriptions and errors follow the interface language (see "Multilingual").

| Tool | What it does | Parameters |
| --- | --- | --- |
| `notify` | Raise a reminder; the background pops a card and announces by voice | `title` (required, the conversation title, 40 characters or fewer recommended), `event` (completed / needs_input / error / notify, default completed), `agent` (agent identifier), `message` (supplementary info, 200 characters or fewer), `session_id` (session ID, used for deduplication), `cwd` (project directory) |
| `status` | Query the background: current reminder, pending and snoozed counts/items, mute/pause/meeting/DND/quiet state | none |
| `ack` | Confirm the current reminder, closing the card and clearing the pending count | none |
| `ack_one` | Confirm one specific pending reminder without clearing the others | `id` (required, reminder ID from `list_pending`) |
| `list_pending` | View summaries of currently unconfirmed and snoozed reminders | none |
| `mute` | Mute for a number of minutes (0 cancels); cards still show, just without sound | `minutes` (default 30, 0..10080) |
| `pause` | Pause or resume sound and voice indefinitely; cards still show | `paused` (boolean, default `true`) |
| `meeting` | Start or end meeting mode (0 turns off): silences voice and softens alert sounds | `minutes` (default 60, 0..1440) |
| `snooze` | Temporarily hide and re-alert the current or specified reminder later (does not duplicate history) | `id` (optional, reminder ID), `minutes` (optional, default 5, 1..1440) |
| `wake_snoozed` | Wake one snoozed reminder or all snoozed reminders immediately (does not duplicate history) | `id` (optional, snoozed reminder ID; omits to wake all) |
| `recent_history` | Read and filter local reminder history offline (no daemon required; newest first) | `days` (optional, 1..90), `agent` (optional), `project` (optional), `keyword` (optional), `limit` (optional, 1..100, default 20) |
| `activity_stats` | Summarize local reminder activity offline as JSON metrics or a Markdown digest (no daemon required) | `days` (optional, 1..90, default 7), `format` (optional, `json` or `markdown`, default `json`) |

WorkBuddy's first-time enablement requires clicking "Trust" on `agentbell` in the connector panel; the other assistants take effect with a new session.

## Data on Disk and Privacy

All data stays on your own computer; nothing is uploaded, and no network connection is needed. Data directory locations:

| System | Directory |
| --- | --- |
| Windows | `%LOCALAPPDATA%\AgentBell` (that is, `C:\Users\<your user name>\AppData\Local\AgentBell`) |
| macOS | `~/Library/Application Support/AgentBell` |
| Linux | `$XDG_DATA_HOME/agentbell` (default `~/.local/share/agentbell`) |

The directory holds these files and subfolders (configuration, history, logs, and backups are plain text you can inspect in any editor):

- `settings.json`: app settings (theme, alert style, sounds, voice, hotkeys, language, retention).
- `history/reminders.jsonl`: reminder history records (one JSON record per line, pruned by retention days).
- `sounds/`: copied custom audio files (WAV / MP3) selected in Settings.
- `sessions/`: conversation title cache. To display reminders more nicely, the conversation titles of the various assistants are recorded.
- `spool/`: spooled reminders. Reminders received while the background is not running are stored here first, replayed at the next startup and cleared once sent.
- `logs/`: the app's running log, for troubleshooting.
- `backups/`: the integration safety net's backups. Before `install` touches an assistant's configuration, the original file is backed up here in per-assistant folders (keeping the first pre-install snapshot), used for one-click restore at uninstall.
- `quota-state.json`: cached Codex quota snapshot metadata for overview notifications.
- `marketplaces/codex/`: generated local Codex plugin marketplace files.
- `plugins/dsh/`: generated local DSH plugin package files.
- `bin/` (macOS / Linux only): installed executable binaries (`agentbell`, `agentbell-cli`, `agentbell-mcp`).
- `agentbell.<hash>.lock` (macOS / Linux only): single-instance lock file (the Unix socket usually lives under `$XDG_RUNTIME_DIR` or this directory).

**Warning before deleting**: these files include settings, reminder history, custom sounds, generated Codex / DSH plugins, and pre-install backups. Deleting the entire data directory permanently removes them — if you have integrated assistants, run `agentbell-cli uninstall --agent <name>` first so their original configuration files can be restored automatically; on macOS / Linux, deleting the data directory also removes `bin/`.

## Platform Support Status

| Platform | Status |
| --- | --- |
| Windows | Fully working (pop-up cards, sounds, voice announcements, autostart all verified) |
| macOS / Linux | Code ready, pending on-device verification; for installation and platform differences see [docs/cross-platform.md](docs/cross-platform.md) |

## Project Layout

```
crates/core   # shared logic: event format, local inter-process communication, data directory, title extraction
crates/cli    # agentbell-cli: connect/disconnect assistants, self-check, manual reminders
crates/gui    # agentbell: background tray app — cards, sounds, voice announcements
crates/mcp    # agentbell-mcp: the MCP bridge service
skills/       # the agentbell-notify skill package (a reminder instruction sheet written for AI assistants)
docs/         # documents such as the cross-platform plan
scripts/      # packaging scripts (package.ps1 / package.sh)
tests/        # test fixtures and UI screenshots (artifacts)
```

## Development

```bash
cargo fmt --all -- --check                         # check code formatting
cargo clippy --workspace --all-targets -- -D warnings  # lint all targets
cargo test --workspace --locked                    # run all workspace tests
```

## Related Documentation

- [CHANGELOG.md](CHANGELOG.md): the change log (in English).
- [CONTRIBUTING.md](CONTRIBUTING.md): the contributing guide (in English; a Chinese edition is at [CONTRIBUTING.zh-CN.md](CONTRIBUTING.zh-CN.md)).
- [SECURITY.md](SECURITY.md): the security policy (in English).
- [docs/cross-platform.md](docs/cross-platform.md): the macOS / Linux cross-platform plan (in English; a Chinese edition is at [docs/zh-CN/cross-platform.md](docs/zh-CN/cross-platform.md)).

## Roadmap

- On-device acceptance for macOS / Linux, closing the per-platform gaps
- One-click installers per platform, so building from source is no longer needed
- Integration with the system notification centers (Windows notification center, macOS notification center) as an alternative reminder form

## License

This project is open source under the [MIT license](LICENSE) — free to use, modify, and distribute.
