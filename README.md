# AgentBell

AI 编程助手干完活，屏幕右下角弹一张卡片告诉你——不用一直盯着终端等它。

![AgentBell 提醒卡片示例](tests/artifacts/card.png)

## English Summary

AgentBell is an open-source desktop reminder tool that bridges AI coding assistants and their human users. When an assistant finishes a task, waits for your confirmation, or hits an error, AgentBell pops up an always-on-top notification card in the bottom-right corner of the screen — without stealing focus — and backs it with a sound and a Chinese voice announcement. Assistants forward these events through hooks or MCP, so you can walk away from the terminal and get told the moment your attention is needed. It ships as four pieces (a tray app, a CLI, an MCP service and a skill package), currently fully working on Windows, with macOS and Linux support ready and pending on-device verification, licensed under MIT.

## 它解决什么问题

现在很多人用 AI 编程助手（就是在终端或编辑器里替你写代码、改代码的 AI，比如 ZCode、Claude Code、Codex）。让它干活之后，你通常会切到别的窗口去忙别的——但助手干完活、停下来等你确认某个操作、或者出了错的时候，界面上往往没有任何醒目的提示。等你几分钟后切回来，才发现它早就停在那儿干等，时间就这么浪费掉了。

AgentBell 补上的就是"喊人"这个环节：助手一有动静，屏幕右下角弹出一张置顶小卡片（一直浮在所有窗口最上面，但不会抢走你正在打字的窗口的焦点，你手上的活完全不受影响），同时播放提示音，并用中文把提醒内容念出来。人不在电脑前也能听见，切回来一眼就能看到卡片。

## 功能特性

- **置顶卡片，按级别着色**：任务完成（绿色对勾）、需要你确认（琥珀色旗标）、运行出错（红色叉），一眼分清轻重缓急。
- **不抢焦点**：卡片弹出时你正在输入、看视频、开会都不受影响。
- **提示音分级**：完成、待确认、异常使用不同的音效，听声音就知道事情大小。
- **中文语音播报**：把提醒内容读出来，离开屏幕也能收到消息。
- **5 秒重复提醒合并**：同一件事短时间内反复触发只弹一次卡片，并显示累计次数，不会连环轰炸。
- **自动收起有倒计时**：会自动消失的卡片底部有一条细进度条，走到头就收起；需要你确认的卡片没有进度条，会一直留着。
- **卡片直接给出关键信息**：待确认时显示要确认的工具和命令，出错时显示错误原因，不用切回终端。
- **重要提醒压住次要提醒**：屏幕上还挂着一条"需要确认"的卡片时，普通的"任务完成"会先排队，等重要的处理完再弹出。
- **待处理列表视图**：攒了好几条等你处理的提醒时，点托盘图标（或 `agentbell-cli list`）打开列表，逐条「×」确认或一键全部确认。
- **定时静音**：托盘菜单选静音 30 分钟 / 1 小时 / 3 小时（或 `agentbell-cli mute`），到时自动恢复；卡片照常弹出，只是不出声。
- **自动收起有倒计时**：
- **单实例运行**：不小心重复启动也不会开出多个程序。
- **跟随系统深浅色**：卡片自动适配系统深色 / 浅色主题，多显示器不同缩放比例下自动正确定位。
- **托盘菜单**（托盘：屏幕右下角时钟旁边那一排常驻小图标）：发送测试提醒 / 显示最后一条 / 待处理列表 / 静音（30 分钟 / 1 小时 / 3 小时 / 取消）/ 退出 AgentBell；左键点图标：有多条待处理时打开列表，否则显示最后一条。

## 工作原理

AgentBell 由四个部分组成，装好后各司其职：

| 组成部分 | 是什么 | 干什么 |
| --- | --- | --- |
| `agentbell`（后台托盘程序） | 常驻在屏幕右下角托盘里的主程序 | 接收提醒、弹卡片、放提示音、语音播报、维护托盘菜单 |
| `agentbell-cli`（命令行工具） | 在终端里敲命令用的小工具 | 一条命令接入/卸载各个智能体，也用于自检和手动发提醒 |
| `agentbell-mcp`（接口服务） | MCP 服务。MCP（Model Context Protocol）是一种让 AI 助手连接外部工具的标准接口，助手可以像调用自带功能一样调用它 | 给支持 MCP 的智能体提供 notify / status / ack / list_pending 四个工具 |
| `agentbell-notify`（技能包） | 一份写给 AI 助手看的说明书，告诉它什么时候、怎么调用提醒 | ZCode、Claude Code 接入时自动安装，让助手"学会"主动提醒 |

各智能体并不是自己直接弹卡片，而是通过 **hook 触发点**（智能体在关键时机——比如回答结束、需要审批、出错——自动调用外部程序的机制）把事件转发给 `agentbell-cli hook`，由它转成标准格式交给后台程序。整个过程都在你自己的电脑上完成，不需要联网，也没有任何服务器。

## 安装与使用

### 从源码构建

需要先安装 Rust 工具链（Rust 是这个程序使用的编程语言，工具链是官方提供的编译与构建整套工具，从 https://rustup.rs 一键安装）。

```bash
git clone <本仓库地址>
cd agentbell
cargo build --release
```

构建完成后，把程序安装到当前用户目录并注册开机自启（仅 Windows；macOS / Linux 的安装方式见 docs/cross-platform-plan.md）：

```bash
agentbell-cli setup
```

不想开机自启就加一个开关：`agentbell-cli setup --no-autostart`。

之后启动后台程序：Windows 下运行 `agentbell.exe`，macOS / Linux 下运行 `agentbell`。看到托盘里出现 AgentBell 图标，就说明它在待命了。可以先从托盘菜单点"发送测试提醒"试试效果。

## 接入各智能体

一条命令完成接入，`<名字>` 换成下表中的智能体标识：

```bash
agentbell-cli install --agent <名字>
```

| 智能体 | `--agent` 取值 | 说明 |
| --- | --- | --- |
| ZCode | `zcode` | 接入时自动安装技能包 agentbell-notify，并自动登记 MCP 服务 |
| Claude Code | `claudecode` | 接入时自动安装技能包 agentbell-notify |
| Qoder（国内版） | `qodercn` | 实验性支持 |
| WorkBuddy | `workbuddy` | 实验性支持 |
| Codex | `codex` | — |
| DSH | `dsh` | 实验性支持 |

- 想先看看会改动哪些文件、不动手落盘，加 `--dry-run` 预览：`agentbell-cli install --agent zcode --dry-run`。
- 卸载某个智能体的接入：`agentbell-cli uninstall --agent <名字>`。
- 标注"实验性支持"的智能体，其官方对接方式还在变动中，接入后建议先用托盘菜单里的"发送测试提醒"和一次真实任务各验证一遍。

## 自检与运维

```bash
agentbell-cli doctor    # 全面自检：后台进程、安装目录、各智能体接入状态，逐项给出通过/不通过
agentbell-cli status    # 查询后台状态：当前提醒、待处理数量、是否静音
agentbell-cli quit      # 让后台正常退出（托盘图标一并消失）
```

想手动发一条提醒（比如脚本里用）：

```bash
agentbell-cli notify --event completed --title "构建完成"
```

`--event` 取值：`completed`（完成）/ `needs_input`（需要你确认）/ `error`（出错）/ `notify`（普通通知）。还可以加 `--message`（补充信息）、`--session-id`（会话编号，用于去重）、`--cwd`（项目目录）。

## MCP 工具

通过 MCP 接入的智能体（例如 ZCode）可以直接调用以下四个工具。MCP（Model Context Protocol，让 AI 助手连接外部工具的标准接口）服务的启动与登记由 `agentbell-cli install --agent zcode` 自动完成。

| 工具 | 作用 | 参数 |
| --- | --- | --- |
| `notify` | 发一条提醒，由后台弹卡片并语音播报 | `title`（必填，对话标题，建议 40 字以内）、`event`（completed / needs_input / error / notify，默认 completed）、`agent`（智能体标识）、`message`（补充信息，200 字以内）、`session_id`（会话编号，用于去重）、`cwd`（项目目录） |
| `status` | 查询后台状态：当前提醒、待处理数量、是否静音 | 无 |
| `ack` | 确认当前提醒，关闭卡片并清空待处理计数 | 无 |
| `list_pending` | 查看当前未确认的提醒摘要 | 无 |

## 数据落盘与隐私

所有数据只存在你自己的电脑上，不上传任何数据，也不需要联网。数据目录位置：

| 系统 | 目录 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\AgentBell`（即 `C:\Users\你的用户名\AppData\Local\AgentBell`） |
| macOS | `~/Library/Application Support/AgentBell` |
| Linux | `~/.local/share/agentbell` |

目录里有三类文件，全部是明文（用记事本就能直接打开看）：

- `sessions/`：会话标题缓存。为了把提醒显示得更友好，会把各个助手的对话标题记下来。
- `spool/`：积压提醒。后台没运行时收到的提醒先存在这里，启动后补发、发完即清。
- `logs/`：程序运行的流水账记录，用于排查问题。

这些文件包含对话标题和部分对话内容，如果你介意，随时可以删除整个数据目录（或其中的任意文件），程序下次运行会自动重建，不影响其他功能。

## 平台支持状态

| 平台 | 状态 |
| --- | --- |
| Windows | 完整可用（弹窗、提示音、语音播报、开机自启均已验证） |
| macOS / Linux | 代码已就绪，待真机验证，安装与差异说明见 [docs/cross-platform-plan.md](docs/cross-platform-plan.md) |

## 项目结构

```
crates/core   # 公共逻辑：事件格式、本机进程间通信、数据目录、标题提取
crates/cli    # agentbell-cli：接入/卸载各智能体、自检、手动发提醒
crates/gui    # agentbell：后台托盘程序，卡片、提示音、语音播报
crates/mcp    # agentbell-mcp：MCP 接口服务
skills/       # agentbell-notify 技能包（写给 AI 助手看的提醒说明书）
docs/         # 跨平台方案等文档
tests/        # 测试样例与界面截图（artifacts）
```

## 开发

```bash
cargo check --workspace        # 快速检查全部代码能否通过编译
cargo test -p agentbell-core   # 运行公共逻辑包的测试
```

## 路线图

- macOS / Linux 真机验收，补齐各平台差异
- 提供各平台一键安装包，免去从源码构建
- 与系统通知中心（Windows 通知中心、macOS 通知中心）整合，提供另一种提醒形态

## 许可证

本项目基于 [MIT 许可证](LICENSE) 开源，可自由使用、修改与分发。
