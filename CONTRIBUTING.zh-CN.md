[English](./CONTRIBUTING.md) | 简体中文

# 参与 AgentBell 开发

感谢你有兴趣参与贡献。本文说明如何搭建开发环境、构建与测试项目，以及这个代码库遵循的约定。

## 项目概览

AgentBell 是一个 Windows 原生桌面提醒工具，面向 AI 编程助手的使用者：助手完成任务、停下等你确认或运行出错时，屏幕右下角弹出置顶小卡片（不抢焦点），同时播放提示音并用语音播报。仓库是一个 Rust 工作区，包含四个 crate：

- `agentbell-core` — 公共库：事件格式、本机进程间通信、数据目录、会话跳转目标，以及五语词典。
- `agentbell-cli` — 命令行工具 `agentbell-cli`：hook 转发、一条命令接入/卸载各助手、自检、手动发提醒。
- `agentbell-gui` — 托盘程序 `agentbell.exe`：卡片、提示音、语音播报、托盘菜单、主界面。
- `agentbell-mcp` — 对话接入服务 `agentbell-mcp`，向 MCP 客户端提供 `notify` / `status` / `ack` / `list_pending` / `mute` 五个工具。

另外，`skills/agentbell-notify/` 存放接入助手时安装的技能说明（中英两份）；现有七个助手的接入：`zcode`、`claudecode`、`qodercn`、`workbuddy`、`codex`、`trae`、`dsh`。

## 开发环境

- **Rust 稳定版工具链**，通过 [rustup](https://rustup.rs) 安装。工作区使用 2021 版本（edition 2021）。
- **Windows 上**，Rust 目标是 `x86_64-pc-windows-msvc`，需要 **MSVC 构建组件**：Visual Studio 2022（或 Build Tools for Visual Studio），勾选「使用 C++ 的桌面开发」工作负载。
- **WebView2 运行时**是运行托盘程序（`agentbell.exe`，一个 Tauri 2 应用）所需的。Windows 11 自带；Windows 10 缺失时可安装 [Evergreen 运行时](https://developer.microsoft.com/microsoft-edge/webview2/)。
- Git 用于日常版本管理。只构建命令行工具和对话接入服务不需要 WebView2。

## 获取代码

```
git clone https://github.com/Fu-Jumping/agentbell
cd agentbell
```

完整构建（含托盘程序）目前只在 Windows 上验证过。macOS 与 Linux 的代码路径已就绪，待真机验证；当前状态见 `docs/zh-CN/cross-platform.md`。

## 构建与测试

先做一次全工作区的快速编译检查，再做发布版构建：

```
cargo check --workspace
cargo build --release
```

发布版程序产出在 `target/release/`（`agentbell.exe`、`agentbell-cli.exe`、`agentbell-mcp.exe`）。日常安装用 `cargo build --release` 之后跟一条 `agentbell-cli setup`，会把程序复制到当前用户的安装目录并登记开机自启；不想自启就加 `--no-autostart`。

行为改动应带测试。代码库大部分逻辑刻意写成纯函数，测试因此不需要碰真实配置文件和注册表——新逻辑请沿用这个写法。

### 常用命令

| 命令 | 作用 |
| --- | --- |
| `cargo check --workspace` | 全部代码的快速编译检查 |
| `cargo build --release` | 发布版构建到 `target/release/` |
| `cargo test --workspace` | 全量测试（提交变更前跑一遍） |
| `cargo test -p agentbell-core` | 只跑公共库的测试（快） |
| `cargo test -p agentbell-cli` | 只跑命令行工具的测试 |
| `cargo test -p agentbell-mcp` | 只跑对话接入服务的测试 |
| `./scripts/package.ps1` | Windows 打包（PowerShell）：构建发布版并在 `dist/agentbell-<版本>-win-x64/` 产出一个 `.zip` |
| `bash scripts/package.sh` | macOS / Linux 打包：同样思路，产出 `.tar.gz` |

托盘程序的测试是全量测试里最慢的部分，因为它会触达本机真实环境；平时迭代建议用上表按 crate 拆分的命令，全量测试留到最后。

## 目录结构

```
crates/core    agentbell-core 公共库（事件、本机通信、路径、五语词典）
crates/cli     agentbell-cli 命令行（hook、接入、自检、手动提醒）
crates/gui     agentbell.exe 托盘程序（卡片、提示音、语音、主界面）
crates/mcp     agentbell-mcp 对话接入服务
skills/agentbell-notify   技能说明，中英两份
docs/          对外文档（英文），docs/zh-CN/ 存放中文对应版
tests/         测试样例、界面截图脚本、截图产物（tests/artifacts）
scripts/       打包脚本（PowerShell 与 Bash 各一份）
```

注意：两份技能说明在编译时内嵌进命令行程序（`include_str!`），改 `skills/agentbell-notify/*.md` 后要重新构建才会生效。

## 约定

### 给人看的文字走词典

凡是给人读的文字——帮助说明、结果提示、报错、工具描述——都必须从五语词典取词，五种语言齐全：简体中文、繁体中文、英文、日文、西班牙文。

- 命令行侧：用 `tr` / `trf`，词条加在 `crates/cli/src/i18n_cli.rs` 的 `CliKey` 里。
- 公共库与对话接入服务侧：用 `t` / `t1`，词条加在 `crates/core/src/i18n.rs` 的 `Key` 里。

有一条自动检查（随 `cargo test -p agentbell-cli` 运行）会扫描命令行与对话接入服务的源码，确保没有残留未翻译的中文字符串字面量。写给别的程序读的文字（例如写进各助手插件清单里的介绍）不在检查范围内，沿用现有的豁免清单。

### 注释

注释用中文或英文都可以——现有代码两者都有；跟着所在文件的现状选即可。

### 提交说明

提交说明用「英文关键字: 中文摘要」的形式，例如：

```
feat: 新增卸载整个软件的命令，并理顺自检的提示文字
docs: 说明文件同步命令行与 DSH 审批提醒的五语支持
refactor: 语言判断下沉到核心库
```

常用关键字：`feat`、`fix`、`refactor`、`docs`、`chore`。

## 文档成对规则

每份对外文档都有中英两份，文件名一一对应：

| 英文 | 简体中文 |
| --- | --- |
| `README.md` | `README.zh-CN.md` |
| `CONTRIBUTING.md` | `CONTRIBUTING.zh-CN.md` |
| `skills/agentbell-notify/SKILL.md` | `skills/agentbell-notify/SKILL.zh-CN.md` |
| `docs/cross-platform.md` | `docs/zh-CN/cross-platform.md` |

规则：

- 改了其中一边，同一次改动里必须把另一边一起改掉。
- 两份文件的章节标题结构要逐级保持一致——有一条自动检查（随 `cargo test -p agentbell-core` 运行）会按级别比对标题数量，对不上就失败。
- README 两份的开头几行还互带指向对方的语言切换链接，两边要保持同步。

## 提交变更

1. 分支（或 fork）开发，每次改动聚焦一件事。
2. 遵守上文约定；受影响的文档成对文件两边同步更新。
3. 用户可见的改动在 CHANGELOG.md 的 `[Unreleased]` 下补一条记录。
4. 先跑 `cargo check --workspace` 和相关的按 crate 测试；提交前跑 `cargo test --workspace`。
5. 提交 PR 时写清楚改了什么、为什么改；无法在真机验证的部分请一并说明。
