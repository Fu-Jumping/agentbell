[English](./README.md) | 简体中文

中文版更新如有滞后，以英文版为准。

# AgentBell

AI 编程助手干完活，屏幕右下角弹一张卡片告诉你——不用一直盯着终端等它。

![AgentBell 提醒卡片示例](tests/artifacts/card.png)

## 它解决什么问题

现在很多人用 AI 编程助手（就是在终端或编辑器里替你写代码、改代码的 AI，比如 ZCode、Claude Code、Codex）。让它干活之后，你通常会切到别的窗口去忙别的——但助手干完活、停下来等你确认某个操作、或者出了错的时候，界面上往往没有任何醒目的提示。等你几分钟后切回来，才发现它早就停在那儿干等，时间就这么浪费掉了。

AgentBell 补上的就是"喊人"这个环节：助手一有动静，屏幕右下角弹出一张置顶小卡片（一直浮在所有窗口最上面，但不会抢走你正在打字的窗口的焦点，你手上的活完全不受影响），同时播放提示音，并用语音把提醒内容念出来。人不在电脑前也能听见，切回来一眼就能看到卡片。

## 功能特性

- **置顶卡片，按级别着色**：任务完成（绿色对勾）、需要你确认（琥珀色旗标）、运行出错（红色叉），一眼分清轻重缓急。
- **不抢焦点**：卡片弹出时你正在输入、看视频、开会都不受影响。
- **提示音分级**：完成、待确认、异常使用不同的音效，听声音就知道事情大小；也可以换用自己的音频（设置页选一次 WAV / MP3，会自动复制到本机，原文件删了也不影响）。
- **语音播报**：把提醒内容读出来，离开屏幕也能收到消息；朗读人声随界面语言挑选（简中 / 繁中 / 英文 / 日文 / 西文）。
- **重复提醒合并**：同一件事 5 秒内反复触发只弹一次卡片并显示累计次数；对「已完成」再做内容指纹去重，宿主 60 秒后补发的同一份最终结果也不会再响一次（新一轮任务不受影响）。
- **出错提醒默认静默**：写代码时命令失败、工具重试属于工作常态，这类"运行出错"提醒默认不弹卡片、不出声，也不会把过程性报错刷成一片；需要时在设置里打开"运行出错时弹卡片"即可恢复。
- **自动收起有倒计时（支持延后 5 分钟）**：会自动消失的卡片底部有一条细进度条，走到头就收起；需要你确认的卡片没有进度条，会一直留着，并提供 **5分** 延后按钮，点一下暂时收起、5 分钟后重新弹出提醒且不重复写入历史（角落卡片与全屏聚焦遮罩均支持 **5分** 按钮与快捷键 `S`）。
- **卡片直接给出关键信息**：待确认时显示要确认的工具和命令，出错时显示错误原因，不用切回终端。
- **点一下就回到对话**：卡片上的「打开对话」直接把对应智能体拉到那条会话上——WorkBuddy、Codex 与 Qoder 能定位到具体对话，ZCode 能定位到项目，Trae 会把已在运行的窗口带到前台（按钮「回到 Trae」），DSH 会把桌面窗口带到前台（按钮「打开 DSH」），其余智能体退化为打开项目目录；按能力自动分级，打不开就往下一档退，不会点了没反应。
- **重要提醒压住次要提醒**：屏幕上还挂着一条"需要确认"的卡片时，普通的"任务完成"会先排队，等重要的处理完再弹出。
- **待处理与历史集中管理**：攒了好几条等你处理的提醒时，点托盘图标、悬浮胶囊、全局快捷键或运行 `agentbell-cli list` 会直接打开主界面的「列表 → 待处理」页签，逐条确认、跳回对话或一键全部确认；托盘「历史提醒」打开主界面的「列表 → 历史记录」页签。右下角角落小卡片只负责弹单条新提醒与「显示最后一条」，与主界面互不干扰。
- **定时静音与会议模式**：托盘菜单或主界面概览控制条可选静音 30 分钟 / 1 小时 / 3 小时（或 `agentbell-cli mute`），以及会议模式 30 分钟 / 1 小时 / 2 小时，到时自动恢复；卡片照常弹出，只是不出声。
- **主界面（三区工作台）**：托盘菜单点「主界面」打开（原「设置」菜单项已改名；也可用命令行 `agentbell-cli open` 直达），是一个可自由缩放、可最大化的标准桌面窗口（默认 960×680，最小 800×560），窗口标题与左上角品牌只显示「AgentBell」，不带系统标题栏——标题栏由程序自绘、与界面连成一体（按住顶部拖动、双击最大化，右上角是最小化 / 最大化 / 关闭）。最左侧是一级导航「概览 / 列表 / 设置」：
  - **概览**：顶部运行控制条（显示运行中/已暂停及生效中的静音、会议模式、定时免打扰、夜间轻声剩余时长，提供暂停/恢复、静音浮层、会议模式 30 分钟 / 1 小时 / 2 小时浮层、发送测试提醒、看最后一条）、紧急待处理速览（最新 5 条，支持一键延后 5 分钟并显示已延后数量标签）、Codex 剩余额度（目前只支持 Codex）、活跃助手与项目、**最近 7 天活跃度**统计卡（今日/近 7 天/待确认/出错计数、7 天柱状图、高峰时段标签及可点击跳转到筛选后历史的常用助手标签），以及**本机健康状态**卡（展示已检测到的本机助手接入、数据目录状态、历史损坏行警告与一键修复、脱敏**复制诊断摘要**、刷新与直达数据设置）；切到概览时左下角运行状态块自动收起。
  - **列表**：包含「待处理」「历史记录」「按助手与项目」三个页签，支持待处理逐条/全部确认、一键延后 5 分钟，以及在自动显现的**已延后的提醒**面板中查看唤醒时刻并点击**立即唤醒**或**全部唤醒**；历史记录支持按助手/项目/级别/关键词筛选（带一键「重置筛选」按钮）与分页加载、导出表格/原始文件/**30 天 Markdown 摘要**、**修复历史**（先备份原文再清理）与清空、按助手与项目分组展开查看；开启防窥模式时列表同样隐藏项目名与正文，并在顶部提供「临时显示 / 重新隐藏」按钮（本次运行内有效）。
  - **设置**：展开二级侧边栏，原样保留搜索框和 11 个分类（常规——含一键**场景预设**：均衡 / 专注 / 强提醒 / 演示——提醒样式、常驻指示、提醒范围、免打扰、提示音、语音播报、助手与项目、点击与回跳、快捷键、历史与备份——亦提供**导出摘要**与**修复历史**），以及底栏「发送测试提醒」「恢复默认设置」（「常规 → 托盘左键」里的原「设置」档已改名「主界面」）；「列表」与「设置」视图左下角保留「运行状态」块，可一键暂停、静音或直切「待处理」。
  - 所有设置更改自动保存并立即生效（换位置时已挂着的卡片会立刻挪过去）；任意视图按 Ctrl+F 自动切到设置并聚焦搜索框（↑↓ 选结果、回车直达）；在输入框外按 `Alt+1` / `Alt+2` / `Alt+3` 可直接切换「概览 / 列表 / 设置」；选项组里可用方向键换档；本次运行期间记住上次的大小、位置、视图、页签与设置分类，程序重启后回到默认首页「概览」。
- **单实例运行**：不小心重复启动也不会开出多个程序。
- **主题联动与多屏定位**：在设置里切换「提醒界面主题」（跟随系统 / 深色 / 浅色）时，主界面与右下角小卡片、细横条、遮罩、悬浮胶囊一起即时换色；多显示器不同缩放比例下自动正确定位。
- **多语言支持**：简体中文 / 繁體中文 / English / 日本語 / Español 五语，默认「跟随系统语言」（auto）——按 Windows 显示语言自动判断（繁体中文地区如台湾 / 香港 / 澳门认成繁體中文，其余中文认成简体中文，日语系统认成日本語，西班牙语系统认成 Español，其他语言认成英文），老用户升级后同样自动跟随；在「设置 → 常规 → 界面语言」的下拉框里可随时手动锁定（跟随系统 / 简体中文 / 繁體中文 / English / 日本語 / Español，语言名始终保持各自的母语写法），改完不用重启立即生效。桌面全部五扇窗口（主界面、角落卡片与细横条、全屏遮罩、悬浮胶囊、边缘光晕标题）、托盘菜单、Windows 系统通知、设置搜索、导出表格列名与文件选择框、语音播报话术与朗读人声挑选一起随语言联动；繁体中文采用台湾常用界面用语（設定／通知／確認／儲存／資料夾），不是简体字逐字转换；日语、西班牙语两套译文由机器初翻，尚未经母语者逐条校对。外部助手发来的原文（对话标题、摘要、报错、真实项目目录名、品牌专名）一律原样保留不做翻译。命令行工具 `agentbell-cli`（在终端里敲命令用的小程序）的帮助说明、结果提示与报错同样支持五种语言，并跟随这里的「界面语言」设置（选「跟随系统」时按 Windows 显示语言；改完下一条命令就生效，不用重启程序），`--json` 这类给程序读的结果只有给人看的文字会变，字段名与通过 / 警告 / 不通过的取值保持英文不变；DSH 审批提醒的理由也按界面语言显示——DSH 同时给出多种语言的理由原文时挑对应的一句，没有就退回中文或英文原文，不做机器翻译，升级前接入的 DSH 插件要重新接入一次才生效。命令行帮助里 `Usage:` / `Commands:` / `Options:` 这类固定格式标题仍是英文，Windows 自己返回的报错原文随系统语言；命令行的日语、西班牙语译文同样是机器初翻。对话接入服务 `agentbell-mcp`（下文「工作原理」与「MCP 工具」）的工具描述与报错文字也随界面语言——启动时读取一次界面语言，改语言后重启该服务即生效。
- **托盘菜单**（托盘：屏幕右下角时钟旁边那一排常驻小图标）：发送测试提醒 / 显示最后一条 / 待处理列表 / 历史提醒 / 唤醒已延后提醒 / 静音（30 分钟 / 1 小时 / 3 小时 / 暂停恢复 / 取消静音）/ 会议模式（30 分钟 / 1 小时 / 2 小时 / 关闭）/ 主界面 / 退出 AgentBell；左键点图标默认保持「智能切换」（待处理达到 2 条及以上时打开主界面「列表 → 待处理」，否则在角落显示最后一条）。

## 工作原理

AgentBell 由四个部分组成，装好后各司其职：

| 组成部分 | 是什么 | 干什么 |
| --- | --- | --- |
| `agentbell`（后台托盘程序） | 常驻在屏幕右下角托盘里的主程序 | 接收提醒、弹卡片、放提示音、语音播报、维护托盘菜单 |
| `agentbell-cli`（命令行工具） | 在终端里敲命令用的小工具 | 一条命令接入/卸载各个智能体，也用于自检和手动发提醒 |
| `agentbell-mcp`（接口服务） | MCP 服务。MCP（Model Context Protocol）是一种让 AI 助手连接外部工具的标准接口，助手可以像调用自带功能一样调用它 | 给支持 MCP 的智能体提供 `notify` / `status` / `ack` / `ack_one` / `list_pending` / `mute` / `pause` / `meeting` / `snooze` / `wake_snoozed` / `recent_history` / `activity_stats` 十二个工具 |
| `agentbell-notify`（技能包） | 一份写给 AI 助手看的说明书，告诉它什么时候、怎么调用提醒（说明有中英两份，接入时按界面语言写入：简中、繁中用中文版，英文、日文、西文用英文版） | ZCode、Claude Code、Trae、WorkBuddy 接入时自动安装，让助手"学会"主动提醒 |

各智能体并不是自己直接弹卡片，而是通过 **hook 触发点**（智能体在关键时机——比如回答结束、需要审批、出错——自动调用外部程序的机制）把事件转发给 `agentbell-cli hook`，由它转成标准格式交给后台程序。整个过程都在你自己的电脑上完成，不需要联网，也没有任何服务器。`agentbell-cli hook` 的 `--event` 取值为 `prompt` / `stop` / `permission` / `error` / `notify`：`prompt` 只记录对话标题、不发提醒，其余四种分别转成完成、需要确认、出错与普通通知（各助手具体映射见「接入各智能体」）。

## 安装与使用

### 从源码构建

前置条件：

- **Rust 稳定版工具链**（Rust 是这个程序使用的编程语言，工具链是官方提供的编译与构建整套工具），通过 [rustup](https://rustup.rs) 一键安装。
- **Windows 上需要 MSVC 构建组件**：Visual Studio 2022（或 Build Tools for Visual Studio），勾选「使用 C++ 的桌面开发」工作负载。
- **WebView2 运行时**（托盘程序运行所需的浏览器内核）：Windows 11 自带；Windows 10 缺失时可安装微软官网的 [Evergreen 运行时](https://developer.microsoft.com/microsoft-edge/webview2/)。只构建、使用命令行工具与对话接入服务不需要它。

```bash
git clone https://github.com/Fu-Jumping/agentbell
cd agentbell
cargo build --release
```

构建完成后，把程序安装到当前用户目录并注册开机自启（仅 Windows；macOS / Linux 的安装方式见 [docs/zh-CN/cross-platform.md](docs/zh-CN/cross-platform.md)）：

```bash
agentbell-cli setup
```

不想开机自启就加一个开关：`agentbell-cli setup --no-autostart`。

`setup` 把程序安装到 `%LOCALAPPDATA%\Programs\AgentBell`（用户级安装，无需管理员），数据则放在 `%LOCALAPPDATA%\AgentBell`（见下文「数据落盘与隐私」）。想打一个可分发的压缩包（内含三个程序、双语文档、安装说明与 `SHA256SUMS.txt` 校验文件），运行 `scripts/package.ps1`（Windows）或 `scripts/package.sh`（macOS / Linux）——脚本会先执行 `cargo build --release --locked`，所以同样需要 Rust 工具链；正式的一键安装包仍在路线图上。

之后启动后台程序：Windows 下运行 `agentbell.exe`，macOS / Linux 下运行 `agentbell`。看到托盘里出现 AgentBell 图标，就说明它在待命了。可以先从托盘菜单点"发送测试提醒"试试效果。

### 卸载

- 卸载某个智能体的接入：`agentbell-cli uninstall --agent <名字>`。若安装前有备份，会把该助手的配置整体还原回安装前的样子（详见下文「接入安全网」）。
- 卸载整个软件（后台托盘程序、命令行工具与对话接入服务一起移除）：`agentbell-cli uninstall-app`。不带参数时只输出将要执行的计划，并提示加 `--yes` 才会真正执行；`--dry-run` 同样只看计划。加 `--purge-data` 把数据目录一并删除；若数据目录里还留着各助手的配置备份（或生成的 Codex/DSH 插件），会拒绝删除并提示先逐个执行 `agentbell-cli uninstall --agent <名字>`。Windows 上卸载时会一并结束正在运行的对话接入小进程；因被占用而删不掉的文件会列在输出的 `residual` 字段里，关闭正在使用 AgentBell 的 AI 助手后手动删除即可。开机自启登记（Windows 注册表 / macOS LaunchAgent / Linux XDG Autostart）只有在它指向本次要删的安装目录时才会移除。

## 接入各智能体

一条命令完成接入，`<名字>` 换成下表中的智能体标识：

```bash
agentbell-cli install --agent <名字>
```

| 智能体 | `--agent` 取值 | 说明 |
| --- | --- | --- |
| ZCode | `zcode` | 接入时自动安装技能包 agentbell-notify，并自动登记 MCP 服务 |
| Claude Code | `claudecode` | 接入时自动安装技能包 agentbell-notify |
| Qoder（国内版） | `qodercn` | 实验性支持：插件 hooks（6 个事件） |
| WorkBuddy | `workbuddy` | 完整支持：插件 hooks（6 个事件）+ MCP 服务 + 用户级技能包 |
| Codex | `codex` | 本地插件 Hooks；支持 `CODEX_HOME`，真实事件及会话跳转需在本机验收 |
| Trae | `trae` | Trae CN（`~/.trae-cn`）：全局 hooks + 用户级技能包 |
| DSH | `dsh` | 完整接入：Cordis 插件（2 个事件）+ 官方 `dsh plugin add` 自动登记；跳转只能到桌面窗口 |

- 想先看看会改动哪些文件、不动手落盘，加 `--dry-run` 预览：`agentbell-cli install --agent workbuddy --dry-run`。
- 卸载某个智能体的接入：`agentbell-cli uninstall --agent <名字>`。
- Qoder（国内版）与 Trae 另接受别名 `qoder`、`trae-cn`，效果与表中取值相同。

### 接入安全网（备份、还原与链式转发）

**AgentBell 的转发程序永远静默，绝不影响智能体决策。**这是接入的明确承诺：hook 触发点里的 AgentBell 转发程序只读取事件、弹出提醒——不修改、不拦截、不代替你批准或拒绝任何操作，也不改写助手的任何回复内容；它就算运行失败，也不影响智能体本身干活。

- **安装前自动备份**：`install` 改动任何助手配置文件之前，先把原文件完整复制到 AgentBell 数据目录（Windows 为 `%LOCALAPPDATA%\AgentBell\backups\<助手名>\`，文件名与原配置相同）。同一个文件重复安装只覆盖保留最近一次备份，不会越积越多；`--dry-run` 预览不产生备份。
- **卸载一键还原**：`uninstall` 时若存在安装前备份，会把配置文件整体还原回安装前的样子，并在输出里说明还原了哪些文件。注意：你在安装之后自己对配置做的手工修改也会一并回到安装前状态。没有备份（或备份对应的目录已被删除）时退回精确移除——只删除 AgentBell 自己登记的条目，不动其他配置。还原成功后备份随之清掉；`doctor` 自检里有「接入安全网（备份还原）」一项，随时可查备份是否存在、能否还原。
- **链式转发，不覆盖你原有的通知**：接入只增删 AgentBell 自己带托管标记的条目。配置里已有你自己的通知 hook / 通知程序时原样保留，AgentBell 的调用追加在后面，两边都会触发。Claude Code、Trae、ZCode 的 hooks 是数组，天然支持追加；Qoder、WorkBuddy、Codex、DSH 走插件接入，插件之间本来就并存，不存在覆盖。唯一的结构限制在 Codex 的 `notify` 字段——它只能放一个通知程序、放不下第二个；AgentBell 不占用这个字段，改走插件 hooks 转发，你的 `notify` 照常工作，`doctor` 自检里也会注明这一点。

### WSL（Windows 内置的 Linux 子系统）场景

AgentBell 的后台跑在 Windows 侧；WSL 里的助手想收到提醒，有两条现成路子：

1. **互操作调用 Windows 侧的 `agentbell-cli.exe`（推荐，已在本机 WSL 实测）**。WSL 默认可以直接运行 Windows 程序：路径写成 `/mnt/<盘符>/...` 形式，参数原样传递；程序内部解析的是 Windows 侧的环境（用户名、数据目录、通信通道），所以能直接连上 Windows 后台。实测两种用法都通——管道喂数据的 hook 模式，与查询后台状态的 `status`：

   ```bash
   # 在 WSL 终端里（路径按实际安装位置调整）
   echo '{"session_id":"wsl-demo"}' | /mnt/c/Users/<用户名>/AppData/Local/Programs/AgentBell/agentbell-cli.exe hook --agent claudecode --event stop
   /mnt/c/Users/<用户名>/AppData/Local/Programs/AgentBell/agentbell-cli.exe status
   ```

   常用参数都不涉及路径，直接可用；要用 `--cwd` 这类带路径的参数时，先用 `wslpath -w <WSL 路径>` 把它转成 Windows 形式再传。注意：`install` 子命令只处理 Windows 侧的助手配置，WSL 里的助手要靠手工把上面的 hook 命令写进它的配置；另外若从 Windows 的 Git Bash 里调 `wsl.exe`，它会把 `/mnt/...` 形式的参数改写成本机路径，路径参数请加引号包住或改在 WSL 终端里执行。若你的 WSL 关闭了互操作（无法直接运行 Windows 程序），用路子 2。

2. **把事件文件直接写进积压目录（后台下次启动时补发）**。Windows 的积压目录 `%LOCALAPPDATA%\AgentBell\spool` 从 WSL 里就是 `/mnt/c/Users/<用户名>/AppData/Local/AgentBell/spool`（目录可达、可写已实测）。把一条事件 JSON 写进该目录即可，格式与命令行工具落盘的积压事件一致：`v`（固定 1）、`kind`（固定 "event"）、`id`（任意唯一串）、`source`、`agent`、`event`（completed / needs_input / error / notify）、`occurred_at`（ISO 时间），可选 `session_id`、`title_hint`、`message`、`transient`。与路子 1 的差别：后台只在启动时读取积压目录，写入时如果后台正在运行，要等它下次启动才会弹卡；且太久之前的普通完成类事件会被按过期丢弃、待确认类保留。「写文件 → 重启后台 → 补发弹卡」的端到端连通待真机验证。

### Codex 接入与验证边界

- 安装和卸载优先读取 `CODEX_HOME/config.toml`，未设置或为空时读取 `~/.codex/config.toml`；保留现有 `notify` 和其他非受管配置，不自动批准 Hooks 信任。
- 受管市场省略 `policy.authentication`，不再写入宿主拒绝的 `NONE`。在本机 Codex CLI `0.169.0-alpha.11.1` 的隔离核查中，省略该字段时宿主采用 `ON_INSTALL`；其他版本仍需实际验证。
- AgentBell 安装命令生成受管文件和启用配置，但不代替 Codex 的插件安装。随后运行 `codex plugin add agentbell@agentbell-local`，并确认宿主列举结果位于 `installed` 且 `enabled: true`，不能把仅出现在 `available` 当作已安装。卸载时先运行 `codex plugin remove agentbell@agentbell-local`，再运行 `agentbell-cli uninstall --agent codex`，以免留下宿主缓存。
- Codex 插件目录复制的是执行安装命令的 CLI 本身，避免从旧安装目录取到不同副本。请使用已更新的 CLI 运行安装；此操作不会替换系统安装目录内的旧 CLI。
- `agentbell-cli doctor --json` 校验 TOML、插件启用配置、显式关闭的功能开关、市场策略、插件清单、三类 Hook 命令和 CLI 文件是否存在。`pass` 只表示这些本地文件检查通过，JSON 中始终标明 `validation_scope: "local_files"`、`runtime_verified: false`，不证明宿主已加载、Hooks 已获信任或事件已经送达。
- 使用 `codex plugin list --marketplace agentbell-local --available --json` 检查宿主能否识别插件；列举成功后仍需分别验收真实任务完成、审批提醒和点击返回同一会话。手工发送测试提醒不能代替这些验收。
- 标注"实验性支持"的智能体，其官方对接方式还在变动中，接入后建议先用托盘菜单里的"发送测试提醒"和一次真实任务各验证一遍。

### 点开对话的落点

卡片上的跳转按钮会按智能体的能力自动选目标，打不开就往下一档退：

| 智能体 | 点击后落到哪 | 依据 |
| --- | --- | --- |
| WorkBuddy | 该条对话 | `workbuddy://chat/{会话 ID}`，hook 上报的 `session_id` 与本地会话表主键同源（Windows 实测） |
| Codex | 该条线程 | `codex://threads/{线程 ID}`，官方声明的深链；ID 同源性待在真机核对 |
| ZCode | 项目工作区 | 优先走它官方的开目录开关 `--open-workspace <目录>`（资源管理器右键「在ZCode中打开」登记的就是这条命令，直达不弹框；ZCode 安装路径从系统登记处现读，读不到或程序已卸载再退回深链）。深链 `zcode://workspace/open?path=` 是它唯一对外的链接路径，白名单式的，只认 workspace / payment / share / oauth 四类；会话 ID 与 `session.id` 已实证同源，缺的只是会话级路由（见下） |
| Qoder（国内版） | 该条对话 | `qoder-cn://chat/open?sessionId=`，Qoder CN 0.5.12 本机实测可切到目标会话；hook 上报的 `session_id` 与界面会话同源。IDE 风格的 `qoder-cn://aicoding.aicoding-deeplink/...` 会被宿主拒绝，不要使用 |
| Trae | 已在运行的 Trae 窗口（未运行时打开项目） | 优先把现有窗口带到前台：Agent 窗口没有工作区，传目录给 `--reuse-window` 会另开 IDE 窗口（实测）；没有 Trae 窗口时才以项目目录启动。URI 路由表里没有「按本地会话 ID 打开会话」的地址，`/teleport_session` 只接受云分享码 |
| DSH | DSH 桌面窗口（停在上次的位置） | 先按进程名找到主窗口自己抬高（`SetForegroundWindow`，失败补 `SwitchToThisWindow`，确认成了前台才算成功），抬不起来再退官方深链 `dsh://open`（桌面端 `deep_link.rs` 用精确相等判断这个字符串，命中就 unminimize → show → focus；带参数的 URL 一律忽略，所以不拼会话 ID） |
| Claude Code / 其他 | 项目目录 | 暂无会话级路由；Claude Code 桌面端的会话 ID 与 CLI `session_id` 是否同源尚未验证，先不猜 |

深链打不开（协议未注册、启动失败）时自动退到打开项目目录。但有一种失败我们识别不了：**URL 语法合法、进程也起来了，只是不在宿主的路由白名单里**——宿主会静默丢弃，调用方拿到的仍是"启动成功"。所以这张表只登记逐条实查过确实存在的路由，不按产品风格推测；猜错的结果是"点了没反应"，比降级到目录更难排查。

会话 ID 会在拼进 URL 前做合法性校验：MCP `notify` 允许智能体自填 `session_id`，形如 `adhoc-…` 的临时标识会被直接降级，路径分隔符、空格、百分号等也一律拒绝，避免拼出畸形 URL 或越权路径。字符集限定为字母数字与 `-` `_`，是因为各家 ID 形态不统一（WorkBuddy、Codex 是纯 UUID，ZCode 是 `sess_<uuid>`）。

#### 为什么 ZCode 只到工作区

2026-11 逐项查过，结论是**数据齐了，缺投递地址**：

| 检查 | 结果 |
| --- | --- |
| 会话 ID 是否同源 | 是。hook 传来的 `sess_d2e73c54-…` 与 `~/.zcode/cli/db/db.sqlite` 的 `session.id` 逐字符相同，`cwd` 也与 `session.directory` 一致 |
| 深链路由 | 白名单只有 `workspace/open`、`payment/callback`、`share/import`、`oauth/callback`，无会话级 |
| 不匹配的 URL | `handleDeepLink` 直接返回 false，宿主不报错、不记日志、不切窗口 |
| 启动参数 | 只有 `--open-workspace=<路径>`（单实例另有 `openWorkspacePath`） |
| 渲染层 | 标签页按工作区组织（`activateTabByPath`），没有 `/session/{id}` 这类可寻址地址 |

所以点击落点是"切到该项目的工作区标签页"，进去停在哪条会话由 ZCode 自己的标签恢复决定，我们无法指定。上游哪天加一条会话路由，`crates/core/src/handoff.rs` 里补一个 match 分支即可，校验逻辑已经能接受 `sess_` 形态。

打开方式上有一层取舍（2026-11-16 定）：深链打开外部路径时宿主可能弹"打开外部链接工作区？"确认框，多一次点击；所以卡片点击优先用它的官方开目录开关 `--open-workspace <目录>`，直达不弹框。安装路径从系统登记处（`HKCR\zcode\shell\open\command`）现读，不写死；读不到登记或程序已卸载时退回深链，深链再失败才是目录兜底。ZCode 有单实例机制，已在运行时新进程会把参数转发给运行中的窗口并聚焦，不需要我们自己处理"已在运行"的情况。按会话精确续聊的替代路（命令行 `--resume sess_xxx`）呈现为终端全屏文字界面，与桌面窗口落差大，暂不作为卡片跳转的目标；深链与直达开关的真机效果都还没点过一次（避免切走正在使用的页签），待自然触达时观察。

### Qoder（国内版）接入说明

`agentbell-cli install --agent qodercn` 把 AgentBell 作为本地插件写入 `~/.qoder-cn/plugins/cache/local/agentbell/<版本>/`，并在 `installed_plugins_v2.json` 与 `settings.json` 登记启用。覆盖 6 个事件：

| 事件 | 映射 | 说明 |
| --- | --- | --- |
| `UserPromptSubmit` | 记录对话标题 | hook 的 `session_id` 与界面会话同源 |
| `Stop` | 已完成 | 正常结束一轮时触发（本机历史日志已见成功记录） |
| `StopFailure` / `PostToolUseFailure` | 异常 | 临时卡片；`StopFailure` 的 payload 带 `error` / `last_assistant_message` |
| `PermissionRequest` / `Notification` | 需要确认 | `Notification` 的 `permission_prompt` 对应工具确认，`elicitation_dialog` 对应表单对话框；`auth_success` 与每轮结束的 `idle_prompt`（与 Stop 重复）直接丢弃，其余通知降级为普通提醒 |

几处版本相关的注意点：

- 审批提醒目前以 `Notification(permission_prompt)` 为主要来源；`PermissionRequest` 已注册，但本机尚未实际触发过，等一次真实审批确认。
- 深链 `qoder-cn://chat/open?sessionId=` 按 Qoder CN **0.5.12** 实测；升级 Qoder 后建议点一次卡片回归，若路由变了改 `handoff.rs` 即可。
- 插件目录结构与登记文件是 Qoder 的内部格式，升级后若接入失效，重新执行 `install --agent qodercn`；卸载用 `uninstall --agent qodercn`。

### Trae 接入说明

`agentbell-cli install --agent trae` 写入两处（只增删自己的条目，保留其他配置）：

| 落点 | 内容 |
| --- | --- |
| `~/.trae-cn/hooks.json` | 全局 hooks，声明 `UserPromptSubmit` / `Stop` / `Notification` 三个事件 |
| `~/.trae-cn/skills/agentbell-notify/SKILL.md` | 用户级技能包，让智能体学会主动发提醒 |

事件映射：

| Trae 事件 | AgentBell | 说明 |
| --- | --- | --- |
| `UserPromptSubmit` | 记录对话标题 | Trae 用 `workspace_roots`（工作区，可能为数组）与 `text_content`（提示词）；同时兼容 `cwd` / `prompt`，不弹卡片 |
| `Stop` | 已完成 | payload 带 `workspace_roots` / `last_assistant_message`；`stop_hook_active=true` 时忽略，避免把「被 Hook 要求继续」误报为完成 |
| `Notification`（`permission_prompt` / `tool_confirm` / `ask_user_question` / `browser_interaction` / `document_review`） | 需要确认 | 工具调用、提问、浏览器交互或文档审阅等待用户处理，常驻到用户确认 |
| `Notification`（`idle_prompt`） | 丢弃 | Trae 在任务完成时也会发这条（文案就是「Agent has completed the task」），与 `Stop` 的完成卡片重复 |
| `Notification`（其他类型） | 普通提醒 | 临时卡片，自动收起 |

几点限制与注意：

- **点击回到 Trae 窗口**：Trae CN 的 URI 路由表只有 `/open`（聚焦）、`/side-chat`（新建侧边对话）、`/teleport_session`（云分享码）等，没有「按本地 `session_id` 打开已有会话」的地址。卡片按钮显示「回到 Trae」，点击时优先把已在运行的 Trae 窗口带到前台（按窗口标题匹配项目目录，找不到就取最近活跃的那个）——Trae 的 Agent 窗口没有工作区，传 `<项目目录>` 给 `--reuse-window` 无法复用它，只会另开一个 IDE 窗口（实测）。没有 Trae 窗口时才以项目目录启动本体；启动失败再走深链聚焦，最后退到打开目录。
- **不要同时接入 Claude Code**：Trae 会合并执行 `~/.claude/settings.json` 里的 hooks（官方行为）。若两边都装了 AgentBell，每个事件会触发两次、弹两张卡片。二选一即可；Trae 接入优先用 `--agent trae`。
- **hook 运行方式**：Trae 首次执行 hook 时会询问沙箱运行还是本地自动运行；要让 AgentBell 连上本机后台，需要允许本地自动运行。若 `hooks.json` 是手工写入的，还需在 `设置 > Hooks` 里确认全局 Hook 已启用；配置在会话启动时形成快照，改完请新建会话。**如果设置里根本没有 Hooks 页，说明当前 Trae 账号/版本未开放该功能（`iCubeApp.hooks.enable` 由远端配置控制），此时 hooks 不会执行，AgentBell 只能等 Trae 放开灰度。**
- hook 命令通过 stdin 接收 JSON、stdout 保持为空，`Stop` 不会被阻断；后台未运行时事件写入 spool，不阻塞会话。
- 自检：`agentbell-cli doctor --json` 里「Trae 接入」项应为 `pass`（3 个托管 hook + 技能包）；卸载用 `uninstall --agent trae`，会移除托管 hook 条目与技能目录，不动其他 hooks。

### DSH 接入说明

`agentbell-cli install --agent dsh` 做三步：

| 步骤 | 内容 |
| --- | --- |
| 生成插件包 | `%LOCALAPPDATA%\AgentBell\plugins\dsh\`：`package.json`（带 `dsh.bundle.patch` 与 `engines.dsh`）、包内 `cordis.patch.yml`、`lib/index.js` |
| 登记到 profile | 自动执行 `dsh plugin --profile <当前 profile> add link:<插件包目录>`。这是 DSH 官方的插件入口（转发给 profile 里的 pnpm），成功后会把包名写进 `dsh.profile.bundles` |
| 重启生效 | 插件在 harness 启动时加载，装完要重启 DSH（桌面端会自己重启 harness）；`agentbell-cli doctor` 的「DSH 接入」项应显示通过；插件还是旧版（不带各语言的审批理由原文）时该项降为「警告」并提示重新接入 |

profile 的选择顺序：命令行显式 `--profile <名字>`（`install --agent dsh` 与 `uninstall --agent dsh` 均支持）> 桌面端记住的当前 profile（`%APPDATA%\dsh-tauri\.store.dat` 里的 `setting.active_profile`）> 最近改动过的 profile。早先版本写死优先 `tauri`，而桌面端实际跑的可能是 `core-021` 这类自建 profile，装错等于没装。找不到 `dsh` 命令时只生成插件包，并把要执行的命令原样打印出来。

事件映射（对照 `@deepseek-ai/dsh-agent` 与 `dsh-user-approval` 的类型声明）：

| DSH 事件 | AgentBell | 说明 |
| --- | --- | --- |
| `agent/turn-stopping` | 已完成 | 一轮结束时触发；带 `agent.id`（即会话 ID）与 `agent.session.header.cwd` |
| `approval/request` | 需要确认 | waterfall 事件，插件把 `next()` 接下去，不改变审批结果 |

审批理由的语言：插件上报 `approval/request` 时，除了一句默认理由，还把 DSH 给出的各语言理由原文原样带上（`message_i18n`，展示用的理由在前、原始理由在后）；`agentbell-cli hook` 收到后按 AgentBell 的「界面语言」挑一句显示——先看展示用的理由、再看原始理由，同一条里按「界面语言 → 中文 → 英文 → 第一句」挑，语言标签不分大小写、下划线与连字符等同（`en` 能对上 `en-US`，`es` 能对上 `es-419`）。旧版插件不带原文时行为与之前完全一致，`doctor` 的「DSH 接入」项会认出旧版插件并提示重新接入。

几处踩过的坑：

- 注入的服务名是 `agents`（复数）。写 `agent` 会让插件永远 pending，`apply` 根本不执行。
- 插件清单必须有 `dsh.bundle.patch`，否则 `dsh plugin add` 只把它当普通依赖，不会进 `dsh.profile.bundles`，也就不会挂载。
- `peerDependencies` 里写 `@deepseek-ai/dsh-*` 会被兼容性闸门判为不匹配并静默禁用；改用 `engines.dsh` 声明下限。
- 不要直接改 `<profile>/cordis.yml`：每次启动都会被重写成 `[]`。扩展点有两种，插件包内自带的 `cordis.patch.yml`（免改 profile）和 profile 自己的 `cordis.patch.yml`。
- 这台机器上权限预设是 `danger-full-access / approval: never`，审批请求基本不会触发；此时「需要确认」卡片自然也不会出现，不是接入失败。

**跳转边界**：DSH 桌面端（0.31.7）只注册了 `dsh://open` 一条深链，作用是「把窗口带到前台」，不接受任何参数；`dsh://open/<会话 ID>` 不会报错，只会被完全忽略（比降级更难排查）。Web UI（`http://127.0.0.1:3080`）也没有 `?session=` 之类路由——它没有前端路由，会话选择是内存里的 UI 状态，服务端也没有「打开 / 聚焦会话」的接口；应用内部的「按会话定位」只出现在两处：点系统通知（Tauri 事件 `dsh://notification-clicked` 带 sessionId）和外壳注入的 `window.__DSH_NAVIGATION__`，两者外部都投递不进去。

所以卡片按钮是「打开 DSH」，落到窗口。点击时先按进程名找到 DSH 主窗口自己抬高（`SetForegroundWindow` 失败再补 `SwitchToThisWindow`，并确认确实成了前台窗口），抬不起来或还没启动才走 `dsh://open` 深链（兼冷启动），最后才是打开项目目录。加这一层是因为 Windows 的前台锁定会静默吞掉跨进程的 `SetForegroundWindow`——实测直接调用返回 `false`，只发深链会「点了没反应」。

想做**直达某条对话**需要 DSH 上游补一个入口，两条路都已探明：①桌面壳给深链加一条 `dsh://session/<会话 ID>` 路由并把目标透传给页面；②给 AgentBell 的 DSH 插件加一个浏览器端半边（`dsh.client` 导出），在页面里调 `ctx.uiWorkspace.openSession(sessionId)`，再设法把目标会话 ID 送进已打开的页面——Host 端没有任何「命令客户端切会话」的通道，转发事件名是编译期写死的白名单，所以这一半必须在客户端。

### WorkBuddy 完整接入

`agentbell-cli install --agent workbuddy` 一次完成四件事：

| 落点 | 内容 |
| --- | --- |
| `~/.workbuddy/plugins/marketplaces/agentbell-local/` | 本地插件市场 + 插件包，声明 6 个 hook 事件 |
| `~/.workbuddy/plugins/{installed_plugins,known_marketplaces}.json` | 登记插件与本地市场（只增删自己的条目） |
| `~/.workbuddy/settings.json` | `enabledPlugins["agentbell@agentbell-local"] = true` |
| `~/.workbuddy/mcp.json` + `~/.workbuddy/skills/agentbell-notify/` | stdio MCP 服务 + 用户级技能包 |

覆盖的 hook 事件（对照本机 WorkBuddy CLI 实现确认）：

| 事件 | 映射 | 说明 |
| --- | --- | --- |
| `UserPromptSubmit` | 记录对话标题 | 自动剥离 system-reminder / task-notification 等宿主注入块 |
| `Stop` | 已完成 | `stop_hook_active=true` 时抑制；限流、中断等异常内容降级为临时错误卡片 |
| `StopFailure` / `PostToolUseFailure` | 异常 | 8 秒自动收起，计入待处理数 |
| `Notification` / `PermissionRequest` | 需要确认 | 常驻卡片；非权限类通知降级为普通提醒，`auth_success`（每轮开工前的鉴权成功）与 `idle_prompt`（助手 idle 60 秒后的「等待输入」）直接丢弃 |

**为什么丢弃 `idle_prompt`**：WorkBuddy 宿主的 `resetIdleTimer` 在助手进入 idle 后用 `setTimeout(..., 6e4)` 触发 `Notification(idle_prompt)`，正文固定为 `CodeBuddy is waiting for your input`。`Stop` 已经出过完成卡片，这条 60 秒后的通知会让用户误以为"对话结束又响了一次"。映射层统一丢弃该类型（Qoder / Trae 的同类通知也一并处理），后台另有完成内容指纹兜底，防止重复 hook 或 MCP 二次通知造成第二次提醒。

首次启用 MCP 需在 WorkBuddy 连接器面板对 `agentbell` 点「信任」，之后新建会话生效；hooks 与技能包无需信任。验证：

```bash
agentbell-cli doctor --json    # 「WorkBuddy 接入」项的 checks 应 7/7 全为 true
```

卸载 `agentbell-cli uninstall --agent workbuddy` 会同步移除插件、市场登记、MCP 登记与技能包，不触碰其他 MCP 服务。所有被改写的配置文件都会先备份到 AgentBell 数据目录（见「接入安全网」），卸载时一键还原。

## 自检与运维

```bash
agentbell-cli doctor                         # 全面自检：后台进程、安装目录、各助手接入、备份、settings.json、积压队列与历史完整性
agentbell-cli status [--short]               # 查询后台状态：当前提醒、待处理/已延后数量、静音/暂停/会议/免打扰/轻声状态（--short 输出单行摘要）
agentbell-cli usage                          # 查看 Codex 剩余额度用量（加 --json 输出 JSON）
agentbell-cli history [--days 7] [--agent X] # 离线查询本地提醒历史（还支持 --project / --level / --keyword / --limit / --json / --export-csv / --export-json / --repair --yes）
agentbell-cli stats [--days 7]               # 离线查看本地活跃统计与每日柱状图（加 --json 输出 JSON）
agentbell-cli digest [--days 7] [--out 文件] # 离线生成当前语言的 Markdown 提醒摘要（还支持 --agent / --project）
agentbell-cli run -- <命令...>               # 包装执行命令，结束后发提醒并保留退出码（支持 --title / --min-secs / --only-on-fail / --cwd / --agent）
agentbell-cli open                           # 打开或聚焦主界面（停在本次运行上次停留的位置）
agentbell-cli open overview                  # 打开主界面「概览」视图（也支持 list / settings）
agentbell-cli open list history              # 打开主界面「列表 → 历史记录」（页签支持 pending / history / agents）
agentbell-cli list                           # 打开主界面「列表 → 待处理」（与 open list pending 等价）并返回待处理条数
agentbell-cli ack                            # 确认当前提醒，关闭卡片并清空待处理计数
agentbell-cli ack-one --id <编号>            # 只确认指定的某一条待处理提醒
agentbell-cli snooze [分钟数] [--id <编号>]  # 延后当前或指定的待处理提醒（默认 5，范围 1..=1440；也支持 --minutes N）
agentbell-cli wake [--id <编号>]             # 立即唤醒指定或全部已延后的提醒
agentbell-cli wait [--timeout 300]           # 轮询后台直到待处理清零（退出码 0）或超时（退出码 124；支持 --interval N，0 表示不限时）
agentbell-cli spool [--clear --yes] [--json] # 查看或清理 spool/ 中的离线积压事件（`.json`）与隔离损坏文件（`.bad`）（未传 --yes 时仅预览）
agentbell-cli logs [--lines 40] [--grep 词] [--json] [--clear --yes] [--path] # 查看、筛选或清理后台日志 gui.log（未传 --yes 仅预览；--path 仅打印路径）
agentbell-cli config [--json] [--export 文件] # 离线查看或原子导出/导入本机 settings.json（加 --import 文件 --yes 会先备份再覆盖）
agentbell-cli backups [--json]               # 只读列出已保存的宿主配置备份文件
agentbell-cli mute [分钟数]                  # 静音指定分钟数（默认 30，传 0 取消；也支持 --minutes N）
agentbell-cli unmute                         # 取消静音，恢复提醒声音
agentbell-cli pause                          # 暂停提醒声音与语音（不限时，卡片仍会弹出）
agentbell-cli resume                         # 恢复被暂停的提醒声音与语音
agentbell-cli meeting [分钟数]               # 开启或关闭会议模式（默认 60，传 0 关闭；也支持 --minutes N）
agentbell-cli test                           # 让后台立即发送一条测试提醒
agentbell-cli show                           # 在屏幕角落重新显示最后一条提醒
agentbell-cli quit                           # 让后台正常退出（托盘图标一并消失）
```

`agentbell-cli open [overview|list|settings] [pending|history|agents]` 不带参数时按本次运行上次停留的落点打开；页签只在 `list`（列表）视图下生效，传错视图或页签名会直接报错。`agentbell-cli list` 保留原命令名，行为已改为打开主界面的「列表 → 待处理」页签，不再弹出旧的角落列表小窗。

命令行的帮助说明、结果提示与报错文字跟随 AgentBell 的「界面语言」设置（见上文「多语言支持」），不依赖终端自己的语言；`--json` 这类给程序读的结果，字段名与状态取值（`pass` / `warn` / `fail`）保持英文不变，变的只有 `item` / `detail` / `fix` 这些给人看的文字。

想手动发一条提醒（比如脚本里用）：

```bash
agentbell-cli notify --event completed --title "构建完成"
```

`--event` 取值：`completed`（完成）/ `needs_input`（需要你确认）/ `error`（出错）/ `notify`（普通通知）。还可以加 `--agent`（智能体标识，缺省 generic）、`--message`（补充信息）、`--session-id`（会话编号，用于去重）、`--cwd`（项目目录）。

## MCP 工具

通过 MCP 接入的智能体（WorkBuddy、ZCode）可以直接调用以下十二个工具。MCP（Model Context Protocol，让 AI 助手连接外部工具的标准接口）服务的登记由 `agentbell-cli install --agent workbuddy` / `install --agent zcode` 自动完成；WorkBuddy 中工具名形如 `mcp__agentbell__<工具>`。工具描述与报错随界面语言（见「多语言支持」）。

| 工具 | 作用 | 参数 |
| --- | --- | --- |
| `notify` | 发一条提醒，由后台弹卡片并语音播报 | `title`（必填，对话标题，建议 40 字以内）、`event`（completed / needs_input / error / notify，默认 completed）、`agent`（智能体标识）、`message`（补充信息，200 字以内）、`session_id`（会话编号，用于去重）、`cwd`（项目目录） |
| `status` | 查询后台状态：当前提醒、待处理与已延后数量及摘要、静音/暂停/会议/免打扰/轻声状态 | 无 |
| `ack` | 确认当前提醒，关闭卡片并清空待处理计数 | 无 |
| `ack_one` | 按 ID 确认单条待处理提醒，不影响其他条目 | `id`（必填，可从 `list_pending` 获取） |
| `list_pending` | 查看当前未确认与已延后的提醒摘要 | 无 |
| `mute` | 静音指定分钟数（0 取消）；卡片照常显示，只是不出声 | `minutes`（缺省 30，范围 0..10080） |
| `pause` | 暂停或恢复声音与语音（不限时）；卡片仍会显示 | `paused`（布尔值，缺省 `true`） |
| `meeting` | 开启或关闭会议模式（0 关闭）：静音语音并减轻提示音 | `minutes`（缺省 60，范围 0..1440） |
| `snooze` | 暂时收起当前或指定提醒，到点后重新提醒（不重复写入历史） | `id`（可选，提醒编号）、`minutes`（可选，缺省 5，范围 1..1440） |
| `wake_snoozed` | 立即唤醒指定或全部已延后提醒（不重复写入历史） | `id`（可选，提醒编号；不填则唤醒全部） |
| `recent_history` | 离线读取并筛选本机提醒历史（无需后台运行，最新在前） | `days`（可选，1..90）、`agent`（可选）、`project`（可选）、`keyword`（可选）、`limit`（可选，1..100，默认 20） |
| `activity_stats` | 离线汇总本机最近 N 天提醒活跃度，支持 JSON 或 Markdown 摘要（无需后台运行） | `days`（可选，1..90，默认 7）、`format`（可选，`json` 或 `markdown`，默认 `json`） |

WorkBuddy 首次启用需在连接器面板对 `agentbell` 点「信任」；其余智能体新建会话即生效。

## 数据落盘与隐私

所有数据只存在你自己的电脑上，不上传任何数据，也不需要联网。数据目录位置：

| 系统 | 目录 |
| --- | --- |
| Windows | `%LOCALAPPDATA%\AgentBell`（即 `C:\Users\你的用户名\AppData\Local\AgentBell`） |
| macOS | `~/Library/Application Support/AgentBell` |
| Linux | `$XDG_DATA_HOME/agentbell`（缺省 `~/.local/share/agentbell`） |

目录里有以下文件与子目录（设置、历史、日志与备份为明文，用文本编辑器就能直接查看）：

- `settings.json`：应用设置（主题、提醒样式、提示音、语音、快捷键、语言、保留天数）。
- `history/reminders.jsonl`：提醒历史记录（每行一条 JSON，按保留天数清理）。
- `sounds/`：设置页选取后复制到本机的自定义提示音文件（WAV / MP3）。
- `sessions/`：会话标题缓存。为了把提醒显示得更友好，会把各个助手的对话标题记下来。
- `spool/`：积压提醒。后台没运行时收到的提醒先存在这里，启动后补发、发完即清。
- `logs/`：程序运行的流水账记录，用于排查问题。
- `backups/`：接入安全网的备份。`install` 改动助手配置前，原文件按助手分目录备份在这里（保留首次安装前的原始快照），卸载时用它一键还原。
- `quota-state.json`：概览通知使用的 Codex 额度状态缓存。
- `marketplaces/codex/`：生成的本地 Codex 插件市场文件。
- `plugins/dsh/`：生成的本地 DSH 插件包文件。
- `bin/`（仅 macOS / Linux）：安装后的可执行文件（`agentbell`、`agentbell-cli`、`agentbell-mcp`）。
- `agentbell.<hash>.lock`（仅 macOS / Linux）：单实例锁文件（Unix 域套接字通常位于 `$XDG_RUNTIME_DIR` 或本目录）。

**删除前注意**：这些文件包含设置、历史记录、自定义提示音、生成的 Codex / DSH 插件以及安装前备份。直接删掉整个数据目录会永久丢失以上内容——若已接入过智能体，请先运行 `agentbell-cli uninstall --agent <名字>` 自动还原原始配置；在 macOS / Linux 上删除数据目录还会一并删除 `bin/` 中的程序。

## 平台支持状态

| 平台 | 状态 |
| --- | --- |
| Windows | 完整可用（弹窗、提示音、语音播报、开机自启均已验证） |
| macOS / Linux | 代码已就绪，待真机验证，安装与差异说明见 [docs/zh-CN/cross-platform.md](docs/zh-CN/cross-platform.md) |

## 项目结构

```
crates/core   # 公共逻辑：事件格式、本机进程间通信、数据目录、标题提取
crates/cli    # agentbell-cli：接入/卸载各智能体、自检、手动发提醒
crates/gui    # agentbell：后台托盘程序，卡片、提示音、语音播报
crates/mcp    # agentbell-mcp：MCP 接口服务
skills/       # agentbell-notify 技能包（写给 AI 助手看的提醒说明书）
docs/         # 跨平台方案等文档
scripts/      # 打包脚本（package.ps1 / package.sh）
tests/        # 测试样例与界面截图（artifacts）
```

## 开发

```bash
cargo fmt --all -- --check                             # 检查代码格式
cargo clippy --workspace --all-targets -- -D warnings  # 检查全部目标的静态问题
cargo test --workspace --locked                        # 运行工作区全部测试
```

## 相关文档

- [CHANGELOG.md](CHANGELOG.md)：改动记录（英文）。
- [CONTRIBUTING.zh-CN.md](CONTRIBUTING.zh-CN.md)：贡献指南（中文；另有英文版 [CONTRIBUTING.md](CONTRIBUTING.md)）。
- [SECURITY.md](SECURITY.md)：安全说明（英文）。
- [docs/zh-CN/cross-platform.md](docs/zh-CN/cross-platform.md)：macOS / Linux 跨平台方案（中文；另有英文版 [docs/cross-platform.md](docs/cross-platform.md)）。

## 路线图

- macOS / Linux 真机验收，补齐各平台差异
- 提供各平台一键安装包，免去从源码构建
- 与系统通知中心（Windows 通知中心、macOS 通知中心）整合，提供另一种提醒形态

## 许可证

本项目基于 [MIT 许可证](LICENSE) 开源，可自由使用、修改与分发。
