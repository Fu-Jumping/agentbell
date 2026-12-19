# AgentBell 跨平台改造方案

状态：**第一阶段（平台分支落地）已完成，macOS/Linux 待真机验证。**
日期：2026-12-19

## 1. 目标与非目标

- 目标：同一份代码在 Windows / macOS / Linux 上都能构建出可用的后台 + CLI + MCP，ZCode / Claude Code 等跨平台智能体可接入。五语界面（简中 / 繁中 / 英文 / 日语 / 西班牙语）已在桌面窗口、CLI 与 MCP 中落地。
- 非目标（本期）：各平台安装器（.dmg / .deb / .AppImage）、系统原生通知中心的深度整合。

## 2. 分层改造矩阵

| 层 | Windows | macOS | Linux | 状态 |
|---|---|---|---|---|
| 数据目录 | `%LOCALAPPDATA%\AgentBell` | `~/Library/Application Support/AgentBell` | `$XDG_DATA_HOME/agentbell`（缺省 `~/.local/share/agentbell`） | ✅ 已实现 |
| 安装目录 | `%LOCALAPPDATA%\Programs\AgentBell` | 数据目录 `bin/` | 数据目录 `bin/` | ✅ 已实现 |
| 本机通信 | 命名管道 `\\.\pipe\agentbell.v1.<user>`（仅当前用户 SDDL + 拒绝远程客户端） | Unix 域套接字（`0o600`，$XDG_RUNTIME_DIR 或 `<data>` 或临时目录） | 同左（`0o600` 套接字，`0o700` 数据子目录） | ✅ 已实现（core/cli/mcp 已通过 Linux 交叉编译检查） |
| 单实例 | 命名互斥量 | 锁文件（`flock` 锁住 `agentbell.<hash>.lock`） | 同左 | ✅ 已实现 |
| 提示音 | MessageBeep / WAV / MP3 | `afplay`（自定义音频 + Ping/Sosumi/Basso 系统声音） | 自定义音频依次尝试 `paplay` / `aplay` / `ffplay`；系统声音用 `canberra-gtk-play`（缺失则静默） | ✅ 已实现 |
| 语音播报 | SAPI（SpVoice，`SPF_IS_NOT_XML`，中文看系统语音包） | `say -r 160 -- <文本>` | `espeak-ng` / `spd-say` / `espeak` 依次尝试（带 `--`） | ✅ 已实现；Linux 中文语音依赖系统安装 |
| 卡片定位 | Win32：置顶 + 不抢焦点；按显示器真实像素自动探测坐标缩放（多屏异缩放率实测通过） | Tauri 窗口 API | 同左 | ⚠️ Windows 分支已实测；Unix 分支未真机验证，不保证「不抢焦点」 |
| 开机自启 | 注册表 HKCU Run | LaunchAgent plist（`~/Library/LaunchAgents/com.agentbell.desktop.plist`） | XDG Autostart（`$XDG_CONFIG_HOME/autostart/agentbell.desktop`） | ⚠️ 已在 `agentbell_core::autostart` 实现；Unix 分支待真机验证 |
| 整包卸载 | `uninstall-app --yes`（停后台与小进程、删自启与安装目录） | `uninstall-app --yes`（停后台、删 LaunchAgent 与 `bin/`） | `uninstall-app --yes`（停后台、删 `.desktop` 与 `bin/`） | ⚠️ 已实现；Unix 分支待真机验证 |
| 打开项目目录 | explorer.exe | `open` | `xdg-open` | ✅ 已实现 |

## 3. 关键取舍

1. **通信层用行式 JSON over 本机通道**（命名管道/域套接字），协议自带版本号（`v: 1`），新旧版本混用时可识别。
2. **Unix 分支优先用系统自带命令**（afplay/say/canberra），不引入额外依赖；装不上就静默跳过，不阻塞提醒卡片。
3. **弹窗定位的「不抢焦点」只有 Windows 做到精确保证**（SWP_NOACTIVATE）。macOS/Linux 用 Tauri 通用 API，焦点行为以真机测试为准；如不可接受，macOS 可改用 NSPanel no-activate（后续项）。
4. **事件协议新增 `transient` 可选字段**（工具执行失败的临时红色提醒），旧版后台收到该字段会忽略，向前兼容。

## 4. 剩余工作（按优先级）

1. **CI 三平台检查、测试与打包矩阵**（`.github/workflows/ci.yml`）：Linux 先跑 `lint`（`cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings`），再在 Windows / macOS / Linux 三个平台执行 `cargo test --workspace --locked` 与打包脚本（`scripts/package.ps1` / `scripts/package.sh` 并生成 `SHA256SUMS.txt`）。
2. **真机验收清单**（每平台）：
   - 单实例锁生效；杀进程后锁可恢复（Linux/macOS）
   - socket 残留清理逻辑（崩溃后重启能重新绑定）
   - 卡片定位到鼠标所在显示器右下角；置顶；是否抢焦点
   - 提示音 + 语音（macOS：`say` 中文；Linux：espeak-ng 中文语音包 `pacman -S espeak-ng` / `apt install espeak-ng` + `espeak-ng-data` 中文）
   - spool 补发、CLI notify、MCP roundtrip
   - ZCode / Claude Code hook 触发（两平台路径用正斜杠已处理）
3. **开机自启**：
   - macOS：写 `~/Library/LaunchAgents/com.agentbell.desktop.plist`（LaunchAgent，`launchctl load`）
   - Linux：写 `~/.config/autostart/agentbell.desktop`（XDG Autostart，主流桌面可用）
4. **分发**：GitHub Releases 附件（`win-<arch>.zip` / `darwin-<arch>.tar.gz` / `linux-<arch>.tar.gz` + `SHA256SUMS.txt`）；后续考虑 .dmg 与 .deb。
5. **可选增强**：Linux 用 `notify-send` 做系统通知中心的补充通道；macOS 用 `osascript` display notification。

## 5. 风险与已知问题

- GUI 的 Unix 分支（win.rs / audio.rs / pipe.rs）尚未在任何真机编译过——CI 会先拦住语法/API 误用。
- Linux 语音几乎必然缺中文语音包，首次体验是「有卡片无语音」；README 需写明安装指引。
- Lock 文件方案在 NFS 等网络家目录上语义弱化（少见场景，暂不处理）。
- ZCode/Qoder/WorkBuddy 等智能体自身在 macOS/Linux 上的目录结构（`~/.zcode` 等）与 Windows 一致性未逐一验证。
