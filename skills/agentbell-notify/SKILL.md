---
name: agentbell-notify
description: 任务完成、需要用户确认或执行出错时，通过本机 AgentBell 发出强提醒（置顶卡片 + 提示音 + 中文语音）。适用于 ZCode、Claude Code、Codex、Qoder、WorkBuddy、DSH 等智能体。用户抱怨"智能体干完活我不知道"时优先使用。
---

# AgentBell 强提醒

## 何时调用

- 一个多步任务刚刚完成，尤其是耗时超过 1 分钟的构建、重构、批量修改、长测试。
- 智能体需要用户输入、批准命令或做出选择才能继续。
- 任务以失败、超时或异常结束。

不要对每个小步骤都发提醒；同一会话同一结果不要重复发送。

## 方式一：MCP 工具（若已配置 agentbell-mcp）

工具 `notify`：

```json
{
  "agent": "zcode",
  "event": "completed",
  "title": "重构登录模块",
  "message": "已修改 12 个文件，测试通过",
  "cwd": "E:\\work\\project-a",
  "session_id": "019f..."
}
```

- `event`：`completed`（已完成）/ `needs_input`（待处理）/ `error`（异常）/ `notify`（一般提醒）。
- `title` 用 40 字以内的对话摘要，不要粘贴完整提示词或大段代码。
- `session_id` 优先复用当前会话 ID，用于去重。

其他工具：`status`（当前提醒与待处理数）、`ack`（全部确认并关闭）、`list_pending`（未确认提醒清单）、`mute`（定时静音，分钟数可选，0 为取消）。用户说「先别打扰我」时优先用 mute 而不是让助手憋着不发。

## 方式二：命令行

```powershell
& "$env:LOCALAPPDATA\Programs\AgentBell\agentbell-cli.exe" notify `
  --agent zcode --event completed --title "重构登录模块" `
  --cwd "E:\work\project-a" --session-id "019f..."
```

或把 `%LOCALAPPDATA%\Programs\AgentBell` 加入 PATH 后直接调用 `agentbell-cli`。

命令总是退出码 0、stdout 为空；后台未运行时事件写入 spool，后台启动后自动补发，不会阻塞智能体。

## 注意

- 提醒窗口默认置顶但不抢焦点，用户可点"知道了"确认。
- `needs_input` 常驻直到用户确认；`completed` 约 8 秒后自动收起；由 hooks 自动上报的工具执行失败属于临时红色提醒，8 秒自动收起但计入待处理数。
- 后台由 `agentbell.exe` 提供；若 `agentbell-cli status` 报不可达，提示用户启动 AgentBell。
