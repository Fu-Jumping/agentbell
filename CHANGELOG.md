# Changelog

All notable changes to AgentBell are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Cross-platform login autostart in `agentbell_core::autostart` (macOS LaunchAgent plist and Linux XDG Autostart `.desktop` alongside Windows Registry Run) with safe XML/desktop escaping and unified wiring across `setup`, `uninstall-app`, and the desktop Settings app.
- Cross-platform `agentbell-cli uninstall-app` support on macOS and Linux (reusing `plan_uninstall_app`, backup/local-plugin purge refusal, and autostart ownership checks).
- Shared history reading, filtering, and activity analytics module (`agentbell_core::history_stats`) powering both the desktop workbench and offline CLI commands.
- New CLI commands and ergonomic flags: `run` (wrap any command and notify on completion/failure while preserving exit code), `pause`, `resume`, `meeting`, `test`, `show`, `history`, `stats`, plus positional `[minutes]` support alongside `--minutes` on `mute` and `meeting`.
- Three new 5-language MCP tools (`ack_one`, `pause`, `meeting`, bringing the total to 8) and richer daemon IPC `status` fields (`paused`, `meeting`, `meeting_remaining_secs`, `dnd_active`, `dnd_remaining_secs`, `quiet_active`, `quiet_remaining_secs`) plus `pause` and `meeting` actions.
- Desktop workbench **Last 7 days activity** card on Overview (`main_activity_stats` command, KPI strip, pure-CSS 7-day bar chart, peak hour pill, clickable top-agent chips into filtered History) and a **Reset filters** button in List → History (also fixed Page 2+ DOM append duplication using the deduplicated `fresh` slice).
- Shared localized Markdown digest generator (`agentbell_core::history_stats::render_markdown_digest`) powering both `agentbell-cli digest` and the desktop History **Export Markdown digest** action (30-day localized summary saved atomically).
- Reminder **snooze** end-to-end across daemon (`snoozed` queue and wake timer without duplicating history, session auto-clear cancellation), IPC (`snooze` action using protected `target_id` and `snoozed` count in `status`), corner card **5m** button, 9th MCP tool `snooze` (1..=1440 min), and `agentbell-cli snooze [minutes] [--id <id>]`.
- New CLI commands `agentbell-cli digest` (offline Markdown report with `--days`, `--agent`, `--project`, `--out`) and `agentbell-cli wait` (poll `status` until `pending == 0` with exit 0 or timeout with exit 124).
- Desktop workbench **Local health** card on Overview (`main_health_summary` command) and one-click **scenario presets** under Settings → General (`balanced`, `focus`, `loud`, `presentation`) preserving personal fields such as language, autostart, card position, muted assistants, and custom sound files.
- Complete snooze lifecycle across desktop workbench, IPC, MCP, and CLI: `wake_at_iso` and `snoozed_items` in `status` / `main_pending`, manual wake (`wake_snoozed_by_id`, IPC `"wake"`, Tauri `main_snooze` / `main_wake_snoozed`), **10th MCP tool** `wake_snoozed`, **Overview** snoozed pill, **List → Pending** 5-minute snooze buttons and auto-shown **Snoozed reminders** panel (`Wake now` / `Wake all`).
- New offline troubleshooting CLI subcommands (fully 5-language localized): `wake [--id <id>]`, `spool [--clear --yes] [--json]`, `logs [--lines N] [--path]`, and `config [--json] [--export FILE]`.
- Shared formula-safe CSV export and history integrity inspection in `agentbell_core::history_stats` (`csv_field`, `occurred_display`, `render_history_csv`, `inspect_history_integrity`), CLI `history --export-csv` / `--export-json`, safe `config --import <FILE> [--yes]` with automatic `settings.json.bak` backup, three new local data-health checks in `doctor` (`settings.json`, `spool/`, `history/reminders.jsonl`), and 5-minute snooze (`5m` button + `S` shortcut) on the fullscreen focus mask (`mask_snooze`).
- Atomic history repair (`agentbell_core::history_stats::repair_history_file` and `agentbell-cli history --repair [--days N] [--yes]`, backing up original content to `reminders.jsonl.bak`), read-only `agentbell-cli backups [--json]` listing saved host configuration backups, the tray menu **Wake snoozed reminders** entry (`Key::TrayWakeSnoozed` across all 5 languages), and `Alt+1` / `Alt+2` / `Alt+3` workbench view-switching shortcuts in `settings.html`.

### Security

- Restricted local IPC access to the current user: Windows named pipe now applies an explicit owner-only SDDL (`D:P(A;;GA;;;{sid})`), `reject_remote_clients(true)`, and QoS flags; Unix domain sockets use `0o600` permissions inside `0o700` data subdirectories.
- Added strict Content Security Policy (CSP) in `crates/gui/tauri.conf.json`, removed unused Tauri capabilities (`notification:default`, `global-shortcut:default`), restricted privileged `main_*` / settings commands to the settings window, and constrained custom sound paths to the managed `sounds/` directory with MP3 magic checks.
- Hardened process launches and hook command generation against argument injection and control characters (`Command::args` argument vectors, `is_safe_local_dir_path`, trusted session ID checks rejecting `adhoc-`/`cli-`, envelope-key protection, and `cmd /C` quoting), plus removed HTML injection (`innerHTML`) in settings `data-i18n-html` rendering.
- Bounded untrusted input sizes across IPC (512 KiB), MCP stdin (2 MiB), CLI `run_hook` stdin (4 MiB / 2 s timeout), spool replay (256 KiB), settings import (1 MiB), WAV processing (10 MiB), and child-process stdout/stderr drain (1 MiB), with log rotation at 5 MiB.

### Changed

- Hardened CI (`.github/workflows/ci.yml`) with read-only permissions, concurrency cancellation, a `lint` job (`cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings`), a 3-OS `cargo test --workspace --locked` matrix, and archive + `SHA256SUMS.txt` artifact uploads on Windows, macOS, and Linux.
- Updated `scripts/package.ps1` and `scripts/package.sh` to use `--locked`, detect Windows architecture dynamically (`win-x64` / `win-arm64`), set `COPYFILE_DISABLE=1` on Unix tarballs, bundle `CHANGELOG.md` / `CONTRIBUTING*.md` / `SECURITY.md` when present, document exact Unix install paths and Windows `uninstall-app --yes`, and generate `SHA256SUMS.txt`.
- Centralized Windows Registry autostart helpers in `agentbell_core::autostart`, atomic writes with `fsync` + retry in `agentbell_core::util::atomic_write`, and backup-snapshot preservation (retaining the first pre-install snapshot with FNV-1a hashed filenames) in `agentbell-cli`.
- Updated paired EN/ZH documentation (`README`, `docs/cross-platform.md`, `skills/agentbell-notify/SKILL.md`), `SECURITY.md`, and this changelog to reflect current behavior, 5-language UI, full `data_dir` inventory, and CI/packaging workflows.

### Fixed

- Fixed MCP JSON-RPC 2.0 compliance (proper `-32700` / `-32600` / `-32602` errors, `2025-03-26` / `2024-11-05` version negotiation, `notify`/`mute` validation, `ok: false` propagation, dynamic language reading).
- Fixed GUI backend concurrency and resource bugs: poison-recovering mutexes, pipe listener pre-creation with `Semaphore(32)`, startup spool replay ordering, graceful `settings::flush_pending_saves()` and single-instance handle/lock release on exit, RAII COM guards, SAPI `SPF_IS_NOT_XML` escaping, `spawn_blocking` offloading for disk/voice/dialog calls, O(N) agents/projects summary, and 5-second quota cache.
- Fixed CLI integration bugs across Codex, DSH (`--profile` support, CLI/patch health checks), Trae, Qoder CN, ZCode (`--dry-run` uninstall parity), `doctor` temp-file cleanup and dual Trae+CC warning, `uninstall-app` cleanup retries and conservative purge refusal, `mute` default 30 min, and 5-language i18n audit coverage (including `gui/pipe.rs` and `gui/win.rs`).
- Fixed frontend UI accessibility, privacy, localization, and interaction defects across all 5 HTML pages: keyboard-accessible controls and `:focus-visible`, `prefers-reduced-motion`, WCAG contrast upgrades, GPU `scaleX` progress drain, startup privacy-flash race in `settings.html`, safe save/load error recovery, pagination dedup, hotkey status refresh, timer cleanup, and EN/ES/JA/ZH copy fixes.
- Fixed CRLF/LF YAML frontmatter handling in `skill_md_tests`, fenced-code-block skipping in `docs_pairs`, and all workspace Clippy warnings.
- Fixed missing SVG icon reference (`#i-folder` → `#i-data`) on the Overview **Local health** card's data-folder button and added a static regression test ensuring every `href="#i-..."` matches a defined `<symbol id="i-...">` in `settings.html`.
- Fixed undefined CSS variables across desktop overlays and workbench: added missing `--text` and `--text-title` to `mask.html` (`:root` and `html.no-lightdark`), replaced undefined `--warn-bg` and `--muted` in `settings.html` with `--warn-soft`/`--warn-border` and `--text-dim`, and added the 5-page static test `all_ui_html_pages_have_no_undefined_css_vars`.
- Replaced all 120 remaining production `.lock().unwrap()` calls across `crates/gui/src/state.rs` (88) and `crates/gui/src/win.rs` (32) with poison-recovering `MutexRecoverExt::lock_safe()`, and added static regression guards `no_prod_mutex_lock_unwrap_in_gui` (across all 8 GUI backend files) and `overlay_html_pages_have_five_language_i18n_parity` (across `index.html`, `mask.html`, and `capsule.html`).

## [0.1.0] - 2026-12-17

First public release. AgentBell tells you — with a pop-up card, a sound and a voice announcement — when an AI coding assistant finishes a task, waits for your confirmation or runs into an error, so you can step away from the terminal without losing track of it. Windows is fully supported today; the macOS and Linux code paths are in place and pending on-device verification (see `docs/cross-platform.md`).

The **Changed** section records decisions that were revised in the run-up to this first release.

### Added

- **Tray app (`agentbell.exe`)**: always-on-top notification cards in the bottom-right corner that never steal focus, color-coded by level (green check = task completed, amber flag = waiting for your confirmation, red cross = run error). Auto-dismissing cards show a countdown bar; cards that need your attention stay until handled.
- **Per-level sounds with custom audio**: distinct sound effects for completed / needs-input / error; you can pick your own WAV / MP3 in Settings — it is copied into the local data folder, so the original file can be deleted afterwards.
- **Voice announcements**: reminder content is spoken aloud, and the speaking voice is selected to match the interface language (Simplified Chinese / Traditional Chinese / English / Japanese / Spanish).
- **Duplicate suppression**: repeated triggers within 5 seconds collapse into one card with a counter; completion events additionally use a content fingerprint, so a host re-delivering the same final result about a minute later does not ring again (a new task round is unaffected).
- **Error alerts silent by default**: run errors pop no card and play no sound unless you turn "pop a card on errors" on in Settings, so routine command failures and tool retries stay quiet.
- **Priority queueing**: while a needs-confirmation card is on screen, ordinary completion cards wait their turn.
- **Click-to-return buttons**: the card's button pulls the matching assistant back to the right place — WorkBuddy, Codex and Qoder to that conversation, ZCode to its project workspace, Trae brings its running window to the front, DSH raises its desktop window — and degrades step by step (window → deep link → project folder) based on per-assistant routing verified against each host. Deep links are only built from session identifiers that pass a character whitelist, with synthetic identifiers excluded.
- **Pending and history management**: the tray icon, the floating capsule, a global hotkey or `agentbell-cli list` opens the main window's List → Pending tab for one-by-one or one-click acknowledge; history supports filtering by assistant / project / level / keyword, paging, export, and a privacy mode that hides project names and message text.
- **Timed mute and meeting mode** from the tray menu or the Overview control strip (mute 30 min / 1 h / 3 h; meeting mode 30 min / 1 h / 2 h), restoring automatically when the time is up.
- **Main window (three-zone workbench)**: Overview (run controls, urgent pending items, local Codex quota snapshot, active assistants and projects), List (Pending / History / By assistant & project) and Settings (11 categories with search). A resizable, maximizable frameless window; Ctrl+F jumps into settings search; the theme follows system / dark / light across all windows; cards position correctly on multi-monitor setups with mixed scaling.
- **Five interface languages** — 简体中文 / 繁體中文 / English / 日本語 / Español — defaulting to "follow system language", switchable in Settings without restart. The tray menus, system notifications, voice phrasing, exports, the main window, and the CLI all follow the same setting; agent-supplied text (titles, summaries, errors, real project paths) is kept as-is and never machine-translated. Japanese and Spanish translations are machine-first-pass, not yet reviewed by native speakers.
- **Command-line tool `agentbell-cli`** with subcommands: `hook`, `notify`, `install`, `uninstall`, `uninstall-app`, `setup`, `doctor`, `status`, `usage`, `ack`, `ack-one`, `list`, `open`, `mute`, `unmute`, `quit`. Help and messages follow the interface language; `--json` output keeps field names and pass/warn/fail values in English.
- **One-command integration for seven assistants**: `agentbell-cli install --agent zcode|claudecode|qodercn|workbuddy|codex|trae|dsh`, with `--dry-run` preview; remove one with `agentbell-cli uninstall --agent <name>`.
- **Integration safety net**: every assistant configuration file is backed up before `install` touches it (under the data folder's `backups/<assistant>/`); `uninstall` restores the original in one step. Forwarding is purely additive — existing notification hooks are preserved and run alongside AgentBell's, never overwritten (Codex's single-slot `notify` field is deliberately left untouched; AgentBell forwards via plugin hooks instead).
- **Integration self-check `doctor`**: backend process, install folder, per-assistant integration state, backup safety net, Codex plugin files — each item pass/warn/fail with a concrete fix suggestion; `--json` for scripts.
- **MCP service (`agentbell-mcp`)**: a stdio JSON-RPC service exposing `notify` / `status` / `ack` / `list_pending` / `mute` to any MCP client; registered automatically by `install --agent zcode` / `install --agent workbuddy`.
- **Whole-app uninstall**: `agentbell-cli uninstall-app` shows a plan first (only `--yes` executes; `--dry-run` plans too), politely stops a running background app and force-stops the running bridge service (`agentbell-mcp`) that would otherwise lock files, removes the install folder including leftover `.old` and `.agentbell-backup-*` copies, and only deletes the autostart registry value when it actually points at this install folder. Files that stay locked by running assistants are listed in the output's `residual` field instead of being silently skipped — close the assistants, then delete them by hand. `--purge-data` removes the data folder but refuses while assistant-config backups remain, so each assistant can still be restored with `uninstall --agent <name>` first.
- **Skill package `agentbell-notify`**: instructions an assistant reads so it learns to notify proactively; installed automatically with the ZCode / Claude Code / Trae / WorkBuddy integrations.
- **WSL support**: assistants inside WSL can call the Windows-side `agentbell-cli.exe` through WSL interop (verified locally), or drop event files into the data folder's `spool` directory for delivery at the background app's next start.
- **Cross-platform groundwork (macOS / Linux)**: per-platform data folders, Unix-socket transport, single-instance lock files, and per-platform sound and speech commands (`afplay` / `say` on macOS, `canberra-gtk-play` / `espeak-ng` on Linux). Pending on-device verification; see `docs/cross-platform.md`.
- **Packaging scripts**: `scripts/package.ps1` (Windows) and `scripts/package.sh` (macOS / Linux) build a release and stage `dist/` archives with the executables and companion files.
- **Documentation**: README and the cross-platform guide in English and Simplified Chinese, a contributing guide in both languages, this changelog, and a security policy.

### Changed

- Interface-language detection lives in the shared library (`agentbell-core`), so the tray app, the CLI and the MCP service all resolve one and the same "interface language" setting.
- The MCP service's tool descriptions, parameter descriptions and error messages come from the shared five-language dictionary and follow the interface language, instead of being fixed Simplified Chinese; its reported server name and version are unchanged.
- Skill instructions ship as two files — `skills/agentbell-notify/SKILL.md` (English) and `skills/agentbell-notify/SKILL.zh-CN.md` (Simplified Chinese), embedded at compile time; integration writes the copy matching the interface language (zh_cn / zh_tw → Chinese, en / ja / es → English).

[Unreleased]: https://github.com/Fu-Jumping/agentbell/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Fu-Jumping/agentbell/releases/tag/v0.1.0
