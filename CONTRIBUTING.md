English | [简体中文](./CONTRIBUTING.zh-CN.md)

# Contributing to AgentBell

Thank you for considering a contribution. This document describes how to set up a development environment, build and test the project, and the conventions the codebase follows.

## Project Overview

AgentBell is a native Windows desktop reminder tool for AI coding assistants: when an assistant finishes a task, waits for your confirmation or hits an error, a pop-up card appears in the bottom-right corner (without stealing focus), backed by a sound and a voice announcement. The repository is a Rust workspace with four crates:

- `agentbell-core` — shared library: event format, local inter-process communication, data folders, session-handoff targets, and the five-language dictionary.
- `agentbell-cli` — the `agentbell-cli` command-line tool: hooks, one-command assistant integration and uninstall, self-checks, manual reminders.
- `agentbell-gui` — the `agentbell.exe` tray app: cards, sounds, voice, tray menu, main window.
- `agentbell-mcp` — the `agentbell-mcp` MCP service exposing `notify` / `status` / `ack` / `list_pending` / `mute` to MCP clients.

In addition, `skills/agentbell-notify/` holds the skill instructions (in English and Simplified Chinese) that get installed into assistants, and integrations exist for seven assistants: `zcode`, `claudecode`, `qodercn`, `workbuddy`, `codex`, `trae`, `dsh`.

## Development Environment

- **Rust stable toolchain**, installed via [rustup](https://rustup.rs). The workspace uses the 2021 edition.
- **On Windows**, the Rust target is `x86_64-pc-windows-msvc`, so you need the **MSVC build components**: Visual Studio 2022 (or Build Tools for Visual Studio) with the "Desktop development with C++" workload.
- **WebView2 Runtime** is required to run the tray app (`agentbell.exe`, a Tauri 2 application). It comes preinstalled on Windows 11; on Windows 10 you can install the [Evergreen Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) if it is missing.
- Git for the usual workflow. Building the CLI and the MCP service alone does not need WebView2.

## Getting the Code

```
git clone https://github.com/Fu-Jumping/agentbell
cd agentbell
```

The full build — including the tray app — has only been verified on Windows so far. macOS and Linux code paths exist and are pending on-device verification; see `docs/cross-platform.md` for their current status.

## Build and Test

A quick compile check across the workspace, then a release build:

```
cargo check --workspace
cargo build --release
```

Release binaries land in `target/release/` (`agentbell.exe`, `agentbell-cli.exe`, `agentbell-mcp.exe`). To install them for daily use, `cargo build --release` followed by `agentbell-cli setup` copies them into the per-user install folder and registers autostart; add `--no-autostart` to skip that.

Behavior changes should come with tests. Most of the codebase is written as pure functions precisely so tests do not need to touch real config files or the registry — follow that pattern for new logic.

### Common Commands

| Command | What it does |
| --- | --- |
| `cargo check --workspace` | Fast compile check of everything |
| `cargo build --release` | Release build into `target/release/` |
| `cargo test --workspace` | Full test suite (run before opening a pull request) |
| `cargo test -p agentbell-core` | Tests of the shared library only (fast) |
| `cargo test -p agentbell-cli` | Tests of the CLI only |
| `cargo test -p agentbell-mcp` | Tests of the MCP service only |
| `./scripts/package.ps1` | Windows packaging (PowerShell): builds a release and stages `dist/agentbell-<version>-win-x64/` plus a `.zip` |
| `bash scripts/package.sh` | macOS / Linux packaging: same idea, produces a `.tar.gz` |

The GUI crate's tests are the slowest part of the suite because they touch the real local environment; prefer the per-crate commands above while iterating and reserve the full suite for the end.

## Project Layout

```
crates/core    agentbell-core: shared library (events, IPC, paths, i18n dictionary)
crates/cli     agentbell-cli: hooks, integration, self-checks, manual reminders
crates/gui     agentbell.exe: tray app (cards, sounds, voice, main window)
crates/mcp     agentbell-mcp: MCP service for AI assistants
skills/agentbell-notify   skill instructions, English and Simplified Chinese
docs/          public documents (English), docs/zh-CN/ holds the Chinese pairs
tests/         fixtures, UI capture scripts, screenshots (tests/artifacts)
scripts/       packaging scripts (PowerShell and Bash)
```

Note: the two skill files are embedded into the CLI binary at compile time (`include_str!`), so editing `skills/agentbell-notify/*.md` requires a rebuild to take effect.

## Conventions

### User-Facing Text Goes Through the Dictionary

Every string a human reads — help texts, result messages, errors, tool descriptions — must come from the five-language dictionary, with all five languages filled in: Simplified Chinese, Traditional Chinese, English, Japanese, Spanish.

- In the CLI: `tr` / `trf` with a `CliKey` entry in `crates/cli/src/i18n_cli.rs`.
- In the shared library and the MCP service: `t` / `t1` with a `Key` entry in `crates/core/src/i18n.rs`.

An automated audit (run as part of `cargo test -p agentbell-cli`) checks that no untranslated Chinese string literals remain in the CLI and MCP sources. Text meant for other programs to read (for example descriptions written into assistants' plugin manifests) is exempt and follows the existing allowlist.

### Comments

Comments may be written in Chinese or English — both appear in the current codebase; pick whichever serves the surrounding file.

### Commit Messages

Use the form `keyword: summary` — an English keyword followed by a short Chinese summary, for example:

```
feat: 新增卸载整个软件的命令，并理顺自检的提示文字
docs: 说明文件同步命令行与 DSH 审批提醒的五语支持
refactor: 语言判断下沉到核心库
```

Common keywords: `feat`, `fix`, `refactor`, `docs`, `chore`.

## Documentation Pairing Rule

Every public-facing document exists in two languages — English and Simplified Chinese — with one-to-one file names:

| English | Simplified Chinese |
| --- | --- |
| `README.md` | `README.zh-CN.md` |
| `CONTRIBUTING.md` | `CONTRIBUTING.zh-CN.md` |
| `skills/agentbell-notify/SKILL.md` | `skills/agentbell-notify/SKILL.zh-CN.md` |
| `docs/cross-platform.md` | `docs/zh-CN/cross-platform.md` |

Rules:

- When you change one side of a pair, change the other side in the same change.
- Keep the section-heading structure identical between the two files, level by level — an automated check (part of `cargo test -p agentbell-core`) compares the heading counts per level and fails on any mismatch.
- The README pair also carries language-switcher links in its first lines; keep those in sync.

## Submitting Changes

1. Fork or branch, and keep each change focused.
2. Follow the conventions above; update both sides of any affected document pair.
3. Add a CHANGELOG.md entry under `[Unreleased]` for user-visible changes.
4. Run `cargo check --workspace` and the relevant per-crate tests; run `cargo test --workspace` before submitting.
5. Open a pull request with a short description of what changed and why, and mention anything you could not verify on real hardware.
