# AgentBell Cross-Platform Plan

Status: **Phase 1 (platform-specific branches landed) is complete; macOS/Linux still await verification on real machines.**
Date: 2026-12-19

## 1. Goals and Non-Goals

- Goal: the same code base builds into a usable daemon + CLI + MCP on Windows / macOS / Linux, so cross-platform agents such as ZCode / Claude Code can hook in. Five-language UI (`zh_cn` / `zh_tw` / `en` / `ja` / `es`) is already implemented across desktop windows, CLI, and MCP.
- Non-goals (this round): per-platform installers (.dmg / .deb / .AppImage), deep integration with the OS-native notification centers.

## 2. Layered Porting Matrix

| Layer | Windows | macOS | Linux | Status |
|---|---|---|---|---|
| Data directory | `%LOCALAPPDATA%\AgentBell` | `~/Library/Application Support/AgentBell` | `$XDG_DATA_HOME/agentbell` (default `~/.local/share/agentbell`) | ✅ Done |
| Install directory | `%LOCALAPPDATA%\Programs\AgentBell` | data directory `bin/` | data directory `bin/` | ✅ Done |
| Local IPC | named pipe `\\.\pipe\agentbell.v1.<user>` (owner-only SDDL + reject remote clients) | Unix domain socket (`0o600`, `$XDG_RUNTIME_DIR` or `<data>` or temp if >96B) | same (`0o600` socket, `0o700` data subdirs) | ✅ Done (core/cli/mcp already pass the Linux cross-compile check) |
| Single instance | named mutex | lock file (`flock` on `agentbell.<hash>.lock`) | same | ✅ Done |
| Alert sound | MessageBeep / WAV / MP3 | `afplay` (custom audio + Ping/Sosumi/Basso system sounds) | custom audio via `paplay` / `aplay` / `ffplay`; system sounds via `canberra-gtk-play` (silent when missing) | ✅ Done |
| Voice announcement | SAPI (SpVoice, `SPF_IS_NOT_XML`; Chinese depends on the system voice pack) | `say -r 160 -- <text>` | `espeak-ng` / `spd-say` / `espeak` tried in order (with `--`) | ✅ Done; Chinese voice on Linux depends on the system install |
| Card positioning | Win32: topmost + no focus steal; coordinate scaling auto-detected per monitor's real pixels (verified on multi-monitor mixed scaling) | Tauri window API | same | ⚠️ The Windows branch has been tested for real; the Unix branch is unverified on real machines, "no focus steal" is not guaranteed |
| Autostart at login | registry HKCU Run | LaunchAgent plist (`~/Library/LaunchAgents/com.agentbell.desktop.plist`) | XDG Autostart (`$XDG_CONFIG_HOME/autostart/agentbell.desktop`) | ⚠️ Implemented in `agentbell_core::autostart`; Unix branches await real-machine verification |
| Whole-app uninstall | `uninstall-app --yes` (stops daemon + bridges, removes autostart & install dir) | `uninstall-app --yes` (stops daemon, removes LaunchAgent & `bin/`) | `uninstall-app --yes` (stops daemon, removes `.desktop` & `bin/`) | ⚠️ Implemented; Unix branches await real-machine verification |
| Open project folder | explorer.exe | `open` | `xdg-open` | ✅ Done |

## 3. Key Trade-offs

1. **The IPC layer uses line-delimited JSON over a local channel** (named pipe / domain socket); the protocol carries its own version number (`v: 1`) so mixed old/new versions can recognize each other.
2. **The Unix branches prefer commands that ship with the OS** (afplay/say/canberra) and introduce no extra dependencies; if a command is unavailable it is skipped silently and never blocks the alert card.
3. **Precise "no focus steal" for pop-up cards is guaranteed on Windows only** (SWP_NOACTIVATE). macOS/Linux use the generic Tauri API; the actual focus behavior must be confirmed by real-machine testing. If unacceptable, macOS can switch to NSPanel no-activate (follow-up item).
4. **The event protocol gains an optional `transient` field** (a temporary red alert when a tool run fails); older daemons ignore this field when they receive it, so this is forward compatible.

## 4. Remaining Work (by priority)

1. **CI lint, test, and package matrix for all three platforms** (`.github/workflows/ci.yml`): runs `lint` (`cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings`) on Linux, then `cargo test --workspace --locked` and packaging (`scripts/package.ps1` / `scripts/package.sh` with `SHA256SUMS.txt`) across Windows, macOS, and Linux runners.
2. **Real-machine acceptance checklist** (per platform):
   - Single-instance lock works; the lock recovers after killing the process (Linux/macOS)
   - Stale-socket cleanup logic (after a crash and restart it can bind again)
   - Card lands in the bottom-right corner of the monitor holding the mouse; stays on top; whether it steals focus
   - Alert sound + voice (macOS: Chinese via `say`; Linux: espeak-ng Chinese voice pack `pacman -S espeak-ng` / `apt install espeak-ng` + `espeak-ng-data` Chinese)
   - Spool catch-up delivery, CLI notify, MCP roundtrip
   - ZCode / Claude Code hook triggering (forward-slash paths on both platforms are already handled)
3. **Autostart at login**:
   - macOS: write `~/Library/LaunchAgents/com.agentbell.desktop.plist` (LaunchAgent, `launchctl load`)
   - Linux: write `~/.config/autostart/agentbell.desktop` (XDG Autostart, works on mainstream desktops)
4. **Distribution**: GitHub Releases attachments (`win-<arch>.zip` / `darwin-<arch>.tar.gz` / `linux-<arch>.tar.gz` + `SHA256SUMS.txt`); .dmg and .deb to be considered later.
5. **Optional enhancements**: Linux adds `notify-send` as a supplementary channel to the system notification center; macOS adds `osascript` display notification.

## 5. Risks and Known Issues

- The GUI's Unix branches (win.rs / audio.rs / pipe.rs) have never been compiled on any real machine yet — CI will catch syntax/API misuse first.
- Linux voice will almost certainly lack the Chinese voice pack, so the first-run experience is "card without voice"; the README needs to spell out the install instructions.
- The lock-file approach weakens on network home directories such as NFS (rare scenario; not handled for now).
- Whether agents such as ZCode/Qoder/WorkBuddy keep their own directory layout (`~/.zcode` etc.) consistent with Windows on macOS/Linux has not been verified one by one.
