---
name: agentbell-notify
description: 任务完成、需要用户确认或执行出错时，通过本机 AgentBell 发出强提醒（置顶卡片 + 提示音 + 随界面语言的语音播报）。也用于静音、查询状态、确认待处理提醒。适用于 WorkBuddy、ZCode、Claude Code、Codex、Qoder、Trae、DSH 等智能体。用户抱怨「智能体干完活我不知道」时优先使用。
---

# AgentBell 强提醒

## 先判断：需要主动调用吗

接入完成后，**绝大多数事件由 hooks 自动上报**，不需要你手动发提醒。只有以下三种情况才主动调用：

1. 用户明确要求「提醒我」「结束后喊我」「别让我一直盯着」。
2. 用户说「先别打扰我」「安静一会儿」→ 用 `mute`，而不是自己憋着不发。
3. 用户问「还有几条没处理」「现在什么状态」→ 用 `status` / `list_pending` / `ack`。

不要对每个小步骤都发提醒；同一会话同一结果不要重复发送。

## 方式一：MCP 工具

WorkBuddy 与 ZCode 接入时会登记 `agentbell` MCP 服务。WorkBuddy 中工具名形如 `mcp__agentbell__<工具>`；若未直接可见，用工具搜索找到它。

| 工具 | 作用 | 参数 |
| --- | --- | --- |
| `notify` | 发一条提醒，由后台弹卡片并语音播报 | `title`（必填）、`event`、`agent`、`message`、`session_id`、`cwd` |
| `status` | 当前提醒、待处理与已延后数量及摘要、静音/暂停/会议/免打扰/轻声状态 | 无 |
| `ack` | 确认当前提醒，关闭卡片并清空待处理计数 | 无 |
| `ack_one` | 按 ID 确认单条待处理提醒 | `id`（必填） |
| `list_pending` | 未确认与已延后的提醒清单 | 无 |
| `mute` | 静音 N 分钟（0 取消）；卡片照常显示，只是不出声 | `minutes` |
| `pause` | 暂停或恢复声音与语音（不限时）；卡片仍会显示 | `paused`（布尔值，缺省 `true`） |
| `meeting` | 开启或关闭会议模式（0 关闭）：静音语音并减轻提示音 | `minutes`（缺省 60） |
| `snooze` | 暂时收起当前或指定提醒，到点后重新提醒 | `id`（可选）、`minutes`（缺省 5，范围 1..1440） |
| `wake_snoozed` | 立即唤醒指定或全部已延后提醒 | `id`（可选；不填则唤醒全部） |
| `recent_history` | 离线读取并筛选本机提醒历史（最新在前，无需后台运行） | `days`（1..90）、`agent`、`project`、`keyword`、`limit`（1..100，默认 20） |
| `activity_stats` | 离线汇总本机提醒活跃度（JSON 或 Markdown 摘要，无需后台运行） | `days`（1..90，默认 7）、`format`（`json` 或 `markdown`，默认 `json`） |

`notify` 示例：

```json
{
  "agent": "workbuddy",
  "event": "completed",
  "title": "重构登录模块",
  "message": "已修改 12 个文件，测试通过",
  "cwd": "E:\\Work\\demo"
}
```

- `event`：`completed`（已完成）/ `needs_input`（待确认）/ `error`（异常）/ `notify`（一般提醒）。
- `error` 默认被后台静默（用户设置里「运行出错时弹卡片」关闭时）：照常接收但不会弹卡片、出声。不要把普通命令失败当成需要提醒用户的事，优先用 `completed` / `needs_input`。
- `agent` 按当前宿主填写：`workbuddy` / `zcode` / `claudecode` / `codex` / `qodercn` / `trae` / `dsh`。
- `title` 用 40 字以内的对话摘要，不要粘贴完整提示词或大段代码。
- `session_id` 优先复用当前会话 ID：既用于去重，也是卡片「打开对话」跳回具体会话的依据（仅 WorkBuddy / Codex / Qoder CN 支持会话级跳转，其余最高到项目）。填错或省略，按钮会退化成「打开项目」或「打开目录」。不要编造，拿不到就留空。

## 方式二：命令行

```powershell
& "$env:LOCALAPPDATA\Programs\AgentBell\agentbell-cli.exe" notify `
  --agent workbuddy --event completed --title "构建完成" `
  --cwd "E:\Work\demo"
```

或把 `%LOCALAPPDATA%\Programs\AgentBell` 加入 PATH 后直接调用 `agentbell-cli`；macOS / Linux 调用数据目录下的 `bin/agentbell-cli`（`~/Library/Application Support/AgentBell/bin/agentbell-cli` 或 `${XDG_DATA_HOME:-$HOME/.local/share}/agentbell/bin/agentbell-cli`）。对于耗时较长的终端命令，也可以用 `agentbell-cli run --min-secs 10 -- <命令...>` 包装执行，结束或失败时自动提醒并原样保留退出码。此外还提供 `agentbell-cli snooze [分钟数] [--id <编号>]`（延后提醒）、`agentbell-cli wake [--id <编号>]`（唤醒已延后提醒）、`agentbell-cli digest [--days 7] [--out 文件]`（离线导出 Markdown 摘要）、`agentbell-cli wait [--timeout 300]`（等待待处理清零）、`agentbell-cli history --export-csv|--export-json 文件`（导出筛选后的历史）、`agentbell-cli history --repair [--days 天数] [--yes]`（预览或清理空行/损坏行/过期记录并自动备份）、`agentbell-cli backups [--json]`（只读列出已保存的宿主配置备份）、`agentbell-cli spool [--clear --yes]`（查看或清理离线积压事件）、`agentbell-cli logs [--lines 40] [--grep 词] [--json] [--clear --yes] [--path]`（查看、筛选或清理 `gui.log`）、`agentbell-cli status [--short]`（完整 JSON 或单行摘要）与 `agentbell-cli config [--json] [--export 文件 | --import 文件 --yes]`（查看、导出或安全导入本机配置）。

后台未运行时事件写入 spool，后台启动后自动补发，不会阻塞智能体。

## WorkBuddy 专属说明

- 接入：`agentbell-cli install --agent workbuddy`；卸载：`agentbell-cli uninstall --agent workbuddy`。
- 安装内容：本地插件市场 `agentbell-local`（6 个 hook 事件）、`~/.workbuddy/mcp.json` 的 stdio MCP 服务、用户级技能包 `~/.workbuddy/skills/agentbell-notify`。
- 首次启用 MCP 需在 WorkBuddy 连接器面板对 `agentbell` 点「信任」，之后新建会话生效；hooks 无需信任。
- hook 覆盖：`UserPromptSubmit`（记录对话标题）、`Stop`（完成）、`StopFailure` 与 `PostToolUseFailure`（异常）、`Notification` 与 `PermissionRequest`（等待确认）。
- 自检：`agentbell-cli doctor --json`，查看 `WorkBuddy 接入` 项的 `checks` 数组，7 项全为 `true` 即完整接入。
- 卸载会同步移除插件、市场登记、MCP 登记与技能包，不触碰其他 MCP 服务。

## Trae 专属说明

- 接入：`agentbell-cli install --agent trae`；卸载：`agentbell-cli uninstall --agent trae`。
- 安装内容：`~/.trae-cn/hooks.json`（`UserPromptSubmit` / `Stop` / `Notification` 三个事件）与用户级技能包 `~/.trae-cn/skills/agentbell-notify`。只增删托管条目，保留用户已有 hooks。
- 当前会话 ID 在 Trae 注入的环境变量 `TRAE_CHAT_SESSION_ID` 中；主动调用 `notify` 时带上它用于去重。
- Trae 的 URI 路由没有「按本地会话 ID 打开会话」的地址，卡片最高只能到「打开项目」；hook 负载里的工作区在 `workspace_roots` 中，AgentBell 会自动取第一个作为项目目录。
- 不要同时用 `--agent claudecode` 接入：Trae 会合并执行 Claude Code 的全局 hooks，两边都装会导致每个事件触发两次、弹两张卡片。
- 自检：`agentbell-cli doctor --json` 的「Trae 接入」项应为 `pass`（3 个托管 hook + 技能包）。

## 注意

- 卡片默认置顶但不抢焦点，用户可点「知道了」确认。
- `needs_input` 常驻直到用户确认；`completed` 约 8 秒后自动收起；工具执行失败属临时红色提醒，8 秒自动收起但计入待处理数——前提是用户在设置里打开了「运行出错时弹卡片」（默认关闭）。
- 同一事件 5 秒内重复触发会合并，并显示累计次数；「已完成」另按最终回复内容做 10 分钟指纹去重，防止宿主 idle 通知或重复 hook 在结束后再次弹卡。新一轮任务有不同最终回复，不会被合并。
- 后台由 `agentbell.exe` 提供；若 `agentbell-cli status` 报不可达，提示用户启动 AgentBell。
