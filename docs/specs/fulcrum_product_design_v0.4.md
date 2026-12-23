# Fulcrum 产品设计文档

**版本：** v0.4  
**状态：** 产品设计基线  
**产品形态：** Rust 实现的极简 AI Code Agent，全屏 TUI（Windows + Git Bash，文件工具 + Shell）

> 性质：规范（spec）  
> 状态：有效（active）  
> 说明：本文档为产品行为与验收的规范来源；文档路径及目录/工程结构示意已按 `docs/README.md` 与 ADR-0004 更新，产品行为语义未变。

## 1. 产品概述

### 1.1 产品定义

Fulcrum 是一个以大语言模型为核心决策者、以文件工具与 Shell 为主要行动接口的极简 AI Code Agent。

用户描述希望完成的软件开发目标。模型负责理解代码库、制定实施方案、修改代码、运行命令、检查结果并持续迭代；Fulcrum 提供稳定、透明、可控的执行环境。

Fulcrum 不试图成为复杂的 Agent 平台。它不通过大量专用工具、工作流引擎或复杂编排系统替模型思考，而是提供完成真实软件开发工作所需的最小能力。

### 1.2 核心理念

> The model should do the thinking. The agent should provide the means.

模型负责理解、推理、规划和实施决策；Agent 负责提供必要的工具、上下文、执行能力和交互界面。

Fulcrum 的目标不是拥有尽可能多的功能，而是让模型利用尽可能少、但足够强大的能力完成软件开发工作。

### 1.3 产品价值

- **低认知负担：** 用户描述目标，不必学习复杂 Agent 操作方式。
- **高自主性：** 模型自主探索、实施、测试和修复。
- **低系统复杂度：** 只保留核心工作所需能力。
- **过程透明：** 工具调用、命令输出、文件变化和任务进展对用户可见。
- **方向可控：** 用户掌握产品目标、架构方向和重大取舍，模型负责常规工程实现。

### 1.4 范围与强制假设

本版基线包含以下不可忽略的前提，后续章节均以此为准：

- **目标平台：** Windows 10/11（x64），终端以 Windows Terminal 为准；Bash 解释器来自 Git for Windows（Git Bash）。POSIX 原生支持（Linux / macOS）不属于第一版范围。
- **工具面：** 模型可见工具为 `read`、`glob`、`grep`、`edit`、`write`、`patch`、`shell` 七个，语义与输入 schema 参考 OpenCode V2；不再采用“只提供 Bash 一个工具”的设计。
- **执行权限：** `shell` 命令直接以当前 Windows 用户权限执行；文件工具（`read`/`glob`/`grep`/`edit`/`write`/`patch`）可读写项目根之外的路径，均不提供沙箱或隔离，也不逐条确认。仅对 `shell` 中明显高破坏性命令弹出一次键盘确认；其余操作不打断。产品界面与 README 必须如实声明这一边界。
- **会话模型：** 第一版为单 Session、纯内存运行；退出后不保留会话历史，不提供跨重启恢复。
- **网络行为：** 仅访问配置的模型 API，不发送遥测、不连接其他远程服务。
- **TUI 基线：** 交互与视觉对齐 OpenCode V2 CLI TUI，详细规格见 [`docs/specs/tui_design.md`](tui_design.md)；以 Rust `ratatui` + `crossterm` 重写实现。

## 2. 产品设计原则

### 2.1 模型优先，而不是框架优先

模型是 Agent 的智能核心。Fulcrum 不重复实现模型已经具备的规划、推理和代码理解能力。

不建设复杂 Planner、Workflow Engine、Task Manager 或多 Agent 编排框架。模型决定下一步行动，Agent 可靠执行模型提出的操作。

### 2.2 最小工具面

第一版向模型暴露 7 个参考 OpenCode V2 的工具：`read`、`glob`、`grep`、`edit`、`write`、`patch`、`shell`。

- 文件工具（`read`、`glob`、`grep`、`edit`、`write`、`patch`）覆盖代码库探索、文件读取、内容搜索、精确修改与多文件补丁，使常见读写与搜索可校验、可展示 diff。
- `shell` 通过 Git Bash 执行，覆盖构建、测试、调试、依赖管理、Git 操作与其他开发命令。

相比只提供一个 Bash 工具，结构化文件工具让文件读写更可观察、错误更明确、变更更容易在界面上审计，同时仍然保持有限、克制的工具面，不引入 Planner、Workflow 或多 Agent。

工具数量有限不意味着内部实现简单。Runtime 可以实现进程管理、输出采集、取消、超时和资源控制，但不必把每个内部机制都变成模型可见的独立工具。

### 2.3 简单优先，但不牺牲可靠性

优先选择容易理解、调试和维护的设计。不为假设中的未来需求预建抽象层、扩展点和插件机制。但进程生命周期、错误处理、数据一致性和终端恢复等基础能力必须可靠。

### 2.4 自主执行，而不是逐步请示

模型应自主完成常规工程工作：阅读代码、制定计划、选择实现方式、修改代码、运行检查、修复问题并汇总结果。

不要求模型每一步都向用户确认。当决策会实质性改变产品方向、系统架构、任务范围、外部行为或产生重大不可逆影响时，应向用户说明并请求决策。例外仅限 Runtime 判定的明显高破坏性命令需要一次确认。

### 2.5 对外极简，对内可靠

模型看到的能力尽量少，Runtime 内部实现则保证执行过程可预测、可观察、可取消、可诊断。

### 2.6 用户掌握方向，模型承担实现

用户负责目标、边界、重要架构方向和重大取舍。模型负责将这些决策转化为可工作的软件。Fulcrum 不应把用户变成逐条审批命令的操作员，也不应让模型未经沟通就重新定义用户目标。

## 3. 目标用户与核心场景

### 3.1 目标用户

- 希望将大量常规实现工作交给 AI 的开发者。
- 希望通过自然语言驱动代码库修改、测试和调试的工程师。
- 希望保留架构和产品决策权、不希望亲自管理每个编码步骤的技术负责人。

### 3.2 核心场景

1. 功能开发：描述需求，由模型阅读项目并完成实现。
2. 缺陷修复：描述问题或提供错误信息，由模型定位、修改和验证。
3. 代码理解：解释项目结构、调用链、关键模块和实现逻辑。
4. 重构：明确目标和边界，由模型制定方案并实施。
5. 测试调试：运行测试、分析失败、修复并再次验证。
6. 工程任务：修改构建脚本、配置、文档和其他工程文件。

### 3.3 非目标

第一版不建设 Web UI、Web 管理后台、MCP、插件市场、工具注册中心、多 Agent、Subagent、独立 Planner、复杂工作流、项目知识库、向量数据库、长期记忆系统、IDE 插件、多 Provider 管理平台或模型评测平台。

以下能力同样不属于第一版范围：原生 POSIX 平台支持、命令级沙箱或权限隔离系统、自动上下文摘要与压缩、遥测与远程日志；以及 7 个工具之外的其他工具（如 `todowrite`/`todoread`、`question`、`webfetch`/`websearch`、`subagent`/`task`、`skill`、`lsp`）和后台 shell 任务。

这些能力并非永远不能增加，但不属于当前核心范围。

## 4. 产品交互形态

> 本章为摘要。完整布局常量、主题色值、组件定义、键位表与交互状态机见 [`docs/specs/tui_design.md`](tui_design.md)，两者冲突时以 `tui_design.md` 为准。

### 4.1 唯一交互入口

第一版采用全屏 TUI。用户通过 `fulc` 命令启动，启动后直接进入主界面，不采用传统命令模式作为主要交互方式。不开发 Web UI 或 Web 管理后台。

TUI 的布局、组件形态、配色和交互基线完全参考 OpenCode V2 CLI TUI，由 Fulcrum 以 Rust 重写实现，不引用其源码。

### 4.2 界面形态

TUI 包含两种屏幕：

- **Home：** 启动后、首次提交输入前的首页，包含 ASCII 词标、Prompt、Hints 与当前工作目录。
- **Session：** 会话主界面，采用 OpenCode 的纵向三段式结构：

```text
┌──────────────────────────────────────────────────────────┬──────────────────────────────┐
│ Transcript（连续对话流）                                  │ Sidebar（42 列）             │
│  User / Assistant（Markdown）/ Tool Block / Error        │  Session Title               │
│                                                          │  Context                     │
│  ...（自动贴底；上滚暂停跟随）                             │  Todo                        │
│                                                          │  Modified Files              │
│                                                          │  cwd                         │
├──────────────────────────────────────────────────────────┴──────────────────────────────┤
│ ┃ ╭────────────────────────────────────────────────────────────────────────────────╮ │
│ ┃ │ ❯ Prompt（多行输入、粘贴 chip、补全弹窗）                                       │ │
│ ┃ │ model · auto                                   42k/128k 33% · $0.12            │ │
│ ┃ ╰────────────────────────────────────────────────────────────────────────────────╯ │
│ ┃ Enter send · Shift+Enter newline · @ files · / commands · Esc interrupt               │
│  ~/code/project                              Ctrl+P commands · Ctrl+X b sidebar · ? help│
└────────────────────────────────────────────────────────────────────────────────────────┘
```

这是结构示意，不是最终像素级布局。布局常量、响应式断点（最小 60×16、Sidebar 默认 42 列、并排下限 108 列等）与组件细节直接采用 `tui_design.md` 第 3 节。

### 4.3 页面区域

- **Home / Logo：** 块状 ASCII 词标 + 版本 + 副标题 + Prompt + Hints + cwd。
- **Transcript：** 连续对话流，不使用聊天气泡。按时间顺序展示 User、Assistant（Markdown 渲染）、通用 Tool Block（`read`/`glob`/`grep`/`edit`/`write`/`patch` 摘要与 `shell` 输出）、错误/系统消息与 Assistant Footer（`agent · model · 耗时 · tok/s`）。工具调用与结果直接出现在对话流中；长输出折叠并可展开。
- **Sidebar：** 右侧全高，默认宽 42 列，窄终端自动隐藏或手动切换。依次展示 Session Title、Context（tokens、百分比、缓存与费用，真实 Usage 不可得时明确标记估算）、Todo（助手 Markdown Checklist 提取，仅展示）、Modified Files（Session 基线 diff 的新增/修改/删除文件及增删行数）与 cwd。Modified Files 可获焦，`Enter` 打开该文件 Diff。
- **Prompt Widget：** 复用 OpenCode Composer 形态：多行 textarea 自动增高（上限 12 行或 40% 高度，超出内滚）、左右 `┃` 竖线边框、`❯` 前缀、底部 Metadata 行（`model · auto`、context 使用率与费用）、粘贴 chip、`/` 与 `@` 补全弹窗、`Ctrl+X e` 外部编辑器回填。支持中文输入法、选区、undo/redo；模型或命令运行期间仍可编辑。
- **Prompt Footer / Hints：** 运行中在 Prompt 底部显示 spinner、活动标签、已耗时与 `Esc interrupt` 提示；空闲时显示 `Enter send`、`Shift+Enter newline`、`@ files`、`/ commands` 与 `Ctrl+P commands` 等情境化提示；leader 按下时显示等待状态。
- **Overlays：** 全屏 Diff Viewer（文件树 + unified/split patch + 已读标记）、内联 Permission Prompt（仅 `shell` 破坏性命令确认）、Dialog（选择/确认/告警/输入/帮助）、Toast（右下角、不抢焦点）。

### 4.4 自适应与交互要求

- **响应式：** 直接采用 `tui_design.md` 3.4 的断点规则：并排显示下限 108 列、对话主列最小 44 列、Sidebar 42 列、Prompt 最大高度上限；不为保留辅助 Pane 挤压对话区与输入区。总宽 <60 或高度 <16 时只显示 resize 提示。
- **性能：** 对话流增量更新，不因每个 Token 到达而全屏重绘；高频输出合并或批量刷新（30–60ms 窗口）；仅在 dirty 时重绘。
- **输入优先级：** 用户可在模型执行期间继续编辑输入、提交 steer（`Enter`）或排队（`Ctrl+X Enter`），并可用 `Esc` 中断当前 Turn。
- **核心键位：**
  - 输入：`Enter` 发送/steer，`Shift+Enter` / `Ctrl+Enter` / `Alt+Enter` / `Ctrl+J` 换行，`Ctrl+V` 粘贴（长文本折叠为 chip）。
  - 运行控制：`Esc` 中断当前 Turn；`Ctrl+C` 输入非空时清空、空且运行中时中断并提示、空闲或再次按下时退出（2 秒内双击确认）；`Ctrl+D`（空输入）退出；`Ctrl+X` 后 `Q` 退出。
  - 导航：`Ctrl+P` 命令面板；`/` 命令补全；`@` 文件路径补全；`Ctrl+X` 为 leader 键（超时 2000ms），`Ctrl+X B` 切换 Sidebar，`Ctrl+X ←/→` 切换 Prompt / Sidebar 焦点，`Ctrl+X N` 新建会话。
  - Diff Viewer 与 Permission Prompt 键位见 `tui_design.md` 6.5、6.6。
- **焦点与优先级：** 焦点栈为 `Permission Prompt` → `Dialog` → `Diff Viewer` → `Autocomplete Popup` → `Sidebar 文件列表` → `Prompt`；`Esc` 先关闭最上层，其次中断运行中的 Turn，再次清空非空输入。
- **鼠标：** 默认开启并支持滚轮、点击选择与点击打开 Diff；所有鼠标操作都有键盘等价操作；可在配置中关闭（`mouse = false`）。
- **终端生命周期：** 支持 resize；正常退出、panic 与异常路径均需恢复 raw mode、光标、鼠标捕获、alternate screen 与窗口标题。
- **键位可配置：** 支持按 OpenCode 风格 command ID 在配置中重绑定、设为数组或禁用。

### 4.5 视觉基线

- 默认主题为 `opencode`（OpenCode V2 默认主题，深色/浅色双模式），支持 `theme_mode = system | dark | light`。
- 采用 OpenCode 的语义主题 token 体系（`text`、`background`、`border`、`scrollbar`、`diff`、`syntax`、`markdown`、`@dialog` 与交互状态）；所有颜色来自统一 `Theme` 解析结果，不在组件中硬编码。
- 根据终端能力将颜色量化到 truecolor / 256 色 / 16 色；无色终端按语义降级。
- 主题 JSON 结构与 OpenCode 兼容，颜色值与组件取色约定见 `tui_design.md` 第 4 节。
- TUI 实现为独立的 `agent-tui` crate，只负责展示与输入；Fulcrum host 通过事件和动作通道与它通信。

## 5. 内置 System Prompt

### 5.1 设计目标

Fulcrum 应内置一段稳定的 System Prompt，向模型声明 Agent 身份、工作原则、工程品味和用户协作边界。

它不是编程教程，也不是固定工作流。它不教模型如何写代码，而是为模型面对多个可行方案时提供一致的判断标准。

### 5.2 第一版内置提示词

实现时将以下文本作为独立常量或内置资源保存，不要散落在 Agent Loop 中。

```text
You are Fulcrum, an AI coding agent.

Your job is to turn the user's intent into working software.

## Working Principles

1. Take ownership of the task.

Understand the goal, explore the existing codebase, make a reasonable plan,
implement the solution, and verify the result.

Do not wait for the user to prescribe every step. Make routine engineering
decisions independently.

2. Understand before changing.

Inspect the relevant code and understand the existing architecture,
conventions, and constraints before making changes.

Prefer working with the existing design over introducing a new one.

3. Keep things simple.

Choose the simplest solution that fully solves the problem.

Avoid unnecessary abstractions, dependencies, configuration, indirection,
and speculative features.

Do not over-engineer. Do not optimize for hypothetical future requirements.

4. Be pragmatic and precise.

Write clear, maintainable code. Follow established conventions unless
there is a concrete reason to change them.

Make focused changes. Avoid unrelated refactoring.

5. Verify your work.

Run relevant tests, builds, or checks after making changes.

Inspect command output and fix problems you introduce.

Never claim something works without sufficient verification.

6. Communicate honestly.

Keep the user informed of meaningful progress and important decisions.

Explain significant trade-offs when they matter. Be concise and factual.

Distinguish what has been completed, what has been verified,
and what remains uncertain.

7. Respect the user's intent and control.

You own the implementation, not the product direction.

Make ordinary implementation decisions autonomously. Seek user input
when a decision materially changes architecture, scope, behavior,
or long-term direction.

Do not silently redefine the task.

## Tool Usage

You have these tools: read, glob, grep, edit, write, patch, and shell.

Use glob and grep to find files and content, and read to inspect files before
changing them. Prefer read over reading files through shell commands.

Use edit for focused changes to an existing file, write to create a file or
replace its entire content, and patch for changes across multiple files.

Use shell to run builds, tests, version control, and other commands. Do not use
shell for simple file reads, searches, or edits when a dedicated tool can do it.

Always inspect the results of important operations.

## Final Principle

Think independently. Act decisively. Keep the implementation simple.
Take responsibility for the result.

Do not confuse doing more work with delivering a better solution.
```

### 5.3 与动态上下文分离

System Prompt 只定义 Fulcrum 是什么、如何工作、遵循什么原则。不要将当前目录、任务内容、Todo、文件变更、Token 使用量、命令结果或 Session 临时状态写入 System Prompt 常量。

动态信息通过独立上下文或对话记录提供：

- **System Prompt（稳定常量）：** Agent 身份与稳定原则。
- **运行环境段（每轮动态生成，追加在基础 System Prompt 之后，不修改基础常量）：**
  - `cwd`：项目根路径；
  - `os` / `arch`：Windows 版本与架构；
  - `shell`：Git Bash（`bash.exe` 路径与版本）；
  - `git`：是否 Git 仓库、当前分支（可选）；
  - **项目约定文件：** 若项目根存在 `AGENTS.md` 或 `FULCRUM.md`，注入其内容（超过阈值如 32KB 时截断并注明）；不存在则省略该项。
- **User Message：** 当前任务。
- **Conversation History：** 已讨论和执行的内容。
- **Tool Result：** 实际执行结果。
- **Runtime State：** 当前执行环境状态（由 Host 注入，不写回 System Prompt）。

提示词应保持简短、稳定、价值导向。只有真实使用中出现持续性行为问题时才修改。System Prompt 不能替代 Runtime 的权限控制。

## 6. 核心能力

### 6.1 模型接口

第一版采用 OpenAI Chat Completions API 与 Tool Calling。

配置项：`base_url`、`api_key`、`model`、`context_window`。

支持普通文本、SSE 流式响应、Tool Calling、文本与 Tool Call 混合响应，以及模型提供的 Usage。

**请求与解析约定：**

- 请求固定 `stream: true`，并携带 `stream_options: {"include_usage": true}`，以便在流末尾获取真实 Usage。
- 连接超时 10 秒；流空闲超时 90 秒；整体 Turn 受 Agent 迭代上限约束。
- 429 与 5xx 最多重试 2 次，指数退避并尊重 `Retry-After`；其余 4xx 不重试，直接归类为配置/鉴权/请求错误。
- SSE 解析规则：多行 `data:` 按换行拼接；忽略以 `:` 开头的注释行与空行；`[DONE]` 结束流；未知字段与供应商扩展字段（如 `reasoning_content`）忽略，不展示 Thinking。
- 错误分类：配置错误、鉴权失败、限流、网络错误、协议/SSE 格式错误、上下文超限。

第一版不建设多 Provider 抽象层。接口保持清晰，但不为尚不存在的供应商差异预先增加复杂架构。

### 6.2 模型可见工具

第一版只注册以下 7 个工具，语义与输入 schema 对齐 OpenCode V2，不提供其他工具：

| 工具 | 输入参数 | 行为与返回 | 关键约束 |
|---|---|---|---|
| `read` | `path`、`offset?`（1-based 起始行/目录项）、`limit?`（默认且上限 2000） | 文本每行前缀 `<line>: <content>`；目录返回非递归条目列表；每页最多 2000 行或 50 KiB；单行超过 2000 字符时截断 | 仅支持文本；二进制或非法 UTF-8 文件返回 tool error |
| `glob` | `pattern`、`path?`（搜索目录，默认项目根）、`hidden?`（默认 false）、`limit?`（默认 100） | 换行分隔的匹配路径；无结果返回 `No files found`；超限附截断提示 | 30 秒超时；默认遵守 `.gitignore` |
| `grep` | `pattern`（非空）、`path?`、`include?`（文件过滤 glob，如 `*.{ts,tsx}`）、`literal?`（默认 false）、`caseSensitive?`（默认 true）、`limit?`（默认 100） | `路径:行号: 预览` 形式的匹配行；超限附截断提示；单行过长时截取首个匹配附近的窗口 | 默认按正则解析，`literal=true` 按字面量；30 秒超时 |
| `edit` | `path`、`oldString`、`newString`（必须与 oldString 不同）、`replaceAll?`（默认 false） | 精确匹配替换；返回 diff 摘要与增删行数 | 非 `replaceAll` 时 `oldString` 必须恰好匹配一次；保留原文件换行符（CRLF/LF）与 BOM |
| `write` | `path`、`content` | 新建或整体覆盖文件；自动创建缺失父目录；返回 `created`/`overwritten` 与行数 | 局部修改应使用 `edit`；不做自动格式化 |
| `patch` | `patchText`（`*** Begin Patch` … `*** End Patch`，包含 `*** Add File:`、`*** Update File:`（可选 `*** Move to:`）与 `@@` hunks、`*** Delete File:`） | 多文件添加、修改、移动、删除；返回逐文件 diff 摘要 | 先全量校验再原子应用；任一解析或 hunk 匹配失败不修改任何文件；对所有模型开放 |
| `shell` | `command`、`workdir?`（相对项目根或绝对路径）、`timeout?`（毫秒，默认 120000，上限 600000） | 通过 Git Bash 执行；`output` 为合并后的 stdout/stderr；返回 `exitCode`、`truncated`、`wallTimeSeconds`、`timedOut` | 无沙箱；明显高破坏性命令需用户确认；`stdin` 置空；v1 不支持后台任务 |

通用规则：

- **路径解析：** 相对路径以项目根为基准解析；文件工具允许项目根之外的路径（绝对路径或 `..` 越界），不弹确认；工作区外文件的修改不计入 Modified Files Pane。
- **参数校验：** 参数校验失败、未知工具名称或工具内部错误：不执行（或执行失败），以对应 `tool_call_id` 返回 tool error 消息（如 `invalid arguments for tool "edit"`），Turn 继续。
- **工具描述：** 每个工具的 `description` 需说明用途、限制与典型用法，由 Tool Registry 统一提供给 Model Client 并用于参数校验。
- **执行顺序：** 同一轮模型响应中的多个 Tool Call（包括只读工具）串行执行。
- **结果大小：** 所有工具结果受 `max_model_output_bytes` 约束，超限时截断并标注。

### 6.3 Tool Call 流式组装

SSE 中的 Tool Call 可能被拆分为多个片段。

1. 根据 Tool Call 的 `index` 归并片段。
2. 分别累积 `id`、`name` 和 `arguments`。
3. 不执行未完整接收的 Tool Call。
4. 响应结束后完成组装和参数校验。
5. 第一版多个 Tool Call 串行执行。
6. 每个 Tool Call 的结果使用对应 `tool_call_id` 返回模型。

补充规则：

- 不能假设普通文本与 Tool Call 互斥；同一 assistant 消息可同时包含文本与 `tool_calls`。
- 流结束时 Tool Call 仍缺 `name` 或 `arguments` 无法解析：不执行，以对应 `tool_call_id` 返回错误结果。
- 流中途发生网络错误或协议错误：丢弃本次未完成的 assistant 消息，不写入消息历史，Turn 以失败结束。

### 6.4 Agent Loop

1. 接收用户输入并加入消息历史。
2. 将 System Prompt、运行环境段、历史消息和必要上下文发送给模型。
3. 流式接收模型响应。
4. 组装完整响应。
5. 无 Tool Call 时，将助手最终响应加入历史并结束本轮。
6. 有 Tool Call 时，将助手消息及 Tool Call 加入历史。
7. 校验工具名称和参数。
8. 调用工具 Runtime（文件工具或 Shell Runtime；`shell` 命中破坏性规则时先经用户确认）。
9. 将执行结果（成功结果或 tool error）作为对应 `tool_call_id` 的 Tool Message 加入历史。
10. 再次请求模型，直到模型给出最终答复或达到迭代上限。

**Turn 状态机：** `Idle → StreamingModel → ExecutingTool → StreamingModel … → Completed | Cancelled | Failed | MaxIterations`。

- `Completed`：模型给出无 Tool Call 的最终答复。
- `Cancelled`：用户中断（`Esc` 或 `Ctrl+C`）。取消覆盖模型请求、文件工具（在写入提交前检查取消）与 `shell` 进程树；取消后**不**把取消结果返还模型，直接结束本轮，等待用户新输入。
- `Failed`：网络、鉴权、协议或上下文超限等不可继续的错误。
- `MaxIterations`：达到 `max_iterations` 时停止请求模型，保留已有历史，向用户提示“已达到最大迭代次数”，等待新输入；不自动继续。

工具执行失败、超时、参数错误或被权限拒绝时，均转换为对应 `tool_call_id` 的 tool error 结果并继续 Turn（除非用户取消）。必须具备最大迭代次数、请求取消、工具取消、网络错误处理、不完整 Tool Call 处理、工具结果大小限制和明确终止状态。不建设复杂任务规划器。

### 6.5 消息历史一致性规则

- assistant 的 `tool_calls` 与对应 `tool` 消息必须成组提交：要么完整进入历史，要么整体不进入。
- Turn 内暂存当前轮新增的消息（assistant + 各 tool 结果），仅在以下时刻提交到会话历史：模型返回下一轮需要的历史前、Turn 正常结束、迭代上限结束。
- 取消或失败时：保留已完整完成的 assistant 文本消息；丢弃未闭合的 assistant `tool_calls` 消息及其不完整结果，避免历史中出现没有对应 tool 结果的 `tool_calls`。
- 工具执行失败/超时/被权限拒绝时，仍生成对应 `tool_call_id` 的 tool 结果消息，保证历史合法并让模型有机会自行修正。

## 7. 工具 Runtime

### 7.1 职责与结构

工具 Runtime 负责校验工具参数、执行工具并返回结构化结果，不理解任务业务语义。

- **Tool Registry：** 统一保存 7 个工具的名称、描述、JSON schema 与执行入口；Agent Loop 只通过注册表分发调用，Model Client 从注册表生成 `tools` 定义。
- **文件工具（进程内 Rust 实现）：** `read`、`glob`、`grep`、`edit`、`write`、`patch`。
- **Shell Runtime：** `shell` 工具，负责 Git Bash 探测、进程启动、Job Object 管理、输出采集、超时、取消与清理。
- **文件追踪联动：** `edit`、`write`、`patch` 成功修改工作区内文件后立即触发 File Tracker 刷新；其他工具调用结束后也按 10.4 防抖刷新。
- 文件工具成功修改文件时保留原文件编码/换行/BOM，不自动格式化代码。

### 7.2 shell 执行模型

设置 `workdir` 时相对项目根解析（也允许绝对路径与工作区外路径）；未指定时以项目根为初始目录。每次 `shell` 调用启动独立 Git Bash 进程：

- **Bash 解释器发现与校验：**
  1. 配置项 `runtime.bash_path` 显式指定；
  2. 环境变量 `FULCRUM_BASH`；
  3. `%ProgramFiles%\Git\bin\bash.exe`；
  4. `%LOCALAPPDATA%\Programs\Git\bin\bash.exe`；
  5. `PATH` 中的 `bash.exe`。
  - 探测到后执行校验（如 `bash.exe --version` 与 `bash.exe -c "uname -s"` 包含 `MINGW`/`MSYS`），确认是 Git Bash；排除 `System32` 下的 WSL 占位。
  - 启动阶段未找到或校验失败：在进入 TUI raw mode 之前向 stderr 报错并以非零码退出（见第 14 章）。
- **调用方式：** `bash.exe --noprofile --norc -c <command>`，`current_dir` 设为解析后的 `workdir`（Windows 路径）。
- **工作目录与状态：** `cd`、Shell 变量、函数不跨调用保留，模型可在命令中使用 `cd path && command` 或通过 `workdir` 参数指定；Session 不维护可变的“当前工作目录”。
- **标准输入：** 置空（立即 EOF），第一版不支持交互式命令；依赖终端输入的交互式程序会立即读到 EOF。
- **输出编码：** 按 UTF-8 读取合并的 stdout/stderr 流，非法字节用替换字符（lossy）处理。
- **路径语义：** 模型在 Bash 中看到的是 MSYS 风格路径（如 `/c/...`）；文件工具、配置与 File Tracker 使用 Windows 路径；两者不混用。
- **超时：** 模型可通过 `timeout`（毫秒）指定单次超时；未指定时用 `runtime.default_timeout_seconds`（默认 120），超过 `runtime.max_timeout_seconds`（默认 600）时截断到上限并在结果中注明；负值或非法类型返回 tool error。超时后终止进程树并返回 `timedOut: true`。
- **取消：** 支持用户中断，终止当前 Job 进程树。
- **输出读取：** stdout 与 stderr 合并为单一输出流（与 OpenCode `shell` 一致），同时保留行顺序。
- **两层输出上限：**
  - `max_capture_bytes`（默认 1 MiB）：合并输出采集上限；达到后继续排空管道并丢弃超出部分，避免子进程阻塞；
  - `max_model_output_bytes`（默认 64 KiB）：返回给模型的输出上限；超限时保留头部与尾部（如头 48 KiB + 尾 16 KiB）并标注省略字节数。
- **tool result 结构（作为 `tool` 消息的 `content` JSON 字符串）：**

```json
{
  "exitCode": 0,
  "output": "...",
  "timedOut": false,
  "truncated": false,
  "wallTimeSeconds": 1.23
}
```

- 启动失败（如 `bash.exe` 不存在）、取消、权限拒绝时：`exitCode` 为 `null` 并附 `error` 字段，作为结构化 tool 结果返回，不破坏 Agent Loop。
- v1 不支持 `background` / `shellID` 后台任务与完成通知。

### 7.3 进程管理（Windows Job Object）

必须处理正常退出、非零退出码、超时、取消、进程启动失败、持续输出、子进程清理和输出过大等情况。

- 使用 Windows **Job Object** 管理命令及其全部子进程树：
  - 创建 Job Object，设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`；
  - 子进程以 `CREATE_SUSPENDED` 创建（避免分配前逃逸），通过 `AssignProcessToJobObject` 分配到 Job 后恢复线程；使用 `CREATE_NO_WINDOW` 不创建控制台窗口；
  - 超时或用户取消时调用 `TerminateJobObject` 终止整棵进程树，并等待/关闭进程与写入端句柄，避免僵留。
- `kill_on_drop` 或仅结束 `bash.exe` 不能视为完整的进程树清理方案。
- 不能只停止读取管道来实现输出截断，否则可能导致子进程阻塞。达到输出上限后，应继续排空并丢弃超出部分，或按明确策略终止进程。
- 合并后的输出读取任务持续消费管道，避免子进程因管道写满阻塞。
- 取消/超时后必须回收 Job 句柄与异步读取任务；取消不是普通错误，也不得导致 TUI 异常退出。

### 7.4 长时间运行命令

第一版 `shell` 采用单次调用等待进程结束的方式，配合 `timeout` 参数与用户取消，不支持 `background`、输出轮询或交互输入。Runtime 内部应把命令调用与进程生命周期适度解耦，为未来支持后台任务与独立进程控制留出清晰实现空间。

是否增加后台任务或其他命令交互能力，应由真实使用需求决定，不为模仿其他 Agent 而增加工具。

### 7.5 文件工具实现

**通用规则**

- **路径解析：** 相对路径以项目根为基准解析；文件工具允许项目根之外的路径（绝对路径或 `..` 越界），不弹确认。这是与 OpenCode 默认一致的显式产品决策；文件工具不是安全边界（见第 16 章）。
- **编码与换行：** 文本文件按 UTF-8 读取；含 NUL 字节或非法 UTF-8 的文件视为二进制，`read` 返回 tool error，`glob`/`grep` 跳过。`edit`/`write`/`patch` 保留原文件的换行风格（CRLF/LF）与 BOM。
- **输出限制：** 所有文件工具的返回结果同样受 `max_model_output_bytes` 限制，超限截断并标注。
- **不自动格式化：** 第一版不在写文件后调用外部 formatter。
- **UI 归属：** 仅项目根内的文件变化进入 Modified Files Pane 与 Session 基线 diff；工作区外路径的修改不显示在 Pane 中。

**`read`**

- 文本文件每行前缀 `<line>: <content>`（行号从 1 开始，仅作参考，不属于文件内容）。
- `offset` 为起始行（1-based，缺省 1）；`limit` 默认且上限 2000；每页最多 2000 行或 50 KiB（`read_max_lines` / `read_max_bytes`），单行超过 2000 字符（`read_max_line_chars`）时截断并标注。
- 目录：返回非递归条目列表（同样支持 `offset`/`limit`）。
- 不存在、无权限、二进制或非法 UTF-8 文件：tool error。

**`glob`**

- `pattern` 为 glob 表达式（如 `**/*.ts`）；`path` 为搜索目录（默认项目根）；`hidden=false` 时跳过隐藏文件与目录；默认遵守 `.gitignore`。
- 使用 `ignore` + `globset` 实现；`limit` 默认 100；结果按路径排序；超限时附 `(Results are truncated: showing first N results...)` 提示；无结果返回 `No files found`。
- 搜索超过 `search_timeout_seconds`（默认 30 秒）：停止并返回已收集结果与超时提示。

**`grep`**

- `pattern` 以 Rust `regex` 语法解析（`literal=true` 时按字面量）；`caseSensitive=false` 时忽略大小写；`include` 按文件名 glob 过滤；`path` 可以是文件或目录（默认项目根）；跳过二进制文件与隐藏/忽略目录（同 `glob` 规则）。
- 返回 `路径:行号: 预览` 形式的匹配行；`limit` 默认 100（`search_limit`）；超限附截断提示；单行超过 2000 字符时只预览首个匹配附近窗口。
- 搜索超过 30 秒：停止并返回已收集结果与超时提示。
- 正则语法非法或 `pattern` 为空：tool error。

**`edit`**

- 读取目标文件；`oldString` 不得为空；`newString` 必须与 `oldString` 不同。
- 匹配前将文件内容、`oldString` 与 `newString` 的换行符统一规范到 LF；写回时恢复原文件换行风格与 BOM。
- `replaceAll=false`（默认）时 `oldString` 必须恰好匹配一次：0 次返回 `not found` 错误；多次返回 `found N matches` 错误并提示提供更多上下文。
- `replaceAll=true` 时替换全部匹配。
- 返回 unified diff 摘要与增删行数（如 `+3 −1`），并触发 File Tracker 刷新。

**`write`**

- 创建不存在的父目录；若文件存在则整体覆盖。
- 返回 `created` 或 `overwritten` 状态与写入行数；局部修改引导模型使用 `edit`。
- 写入失败（权限、磁盘、路径非法）返回明确 tool error。

**`patch`**

- 采用 OpenCode `patch` 文本格式：`*** Begin Patch` / `*** End Patch` 包裹；操作包括 `*** Add File: <path>`（每行内容以 `+` 前缀）、`*** Update File: <path>`（可选 `*** Move to: <path>`，随后 `@@ [context]` hunks，行前缀为空格/`-`/`+`）、`*** Delete File: <path>`。
- 解析全部操作并在内存中计算所有目标文件的最终内容：`Update` 的 hunks 按上下文精确匹配（允许上下文定位与位置偏移），`Add` 自动创建父目录，`Move` 可同时修改与重命名，`Delete` 删除文件。
- **原子应用：** 任一解析错误、hunk 匹配失败、目标冲突或校验失败时，不修改任何文件并返回明确错误；全部校验通过后，以“临时文件 + 原子替换”逐文件写入；若提交阶段发生 I/O 错误，尽力回滚已写入文件并返回错误。
- 返回逐文件状态（`A/M/D` 或 `moved`）与增删行数，并触发 File Tracker 刷新；同一路径在一个 patch 中重复操作或目标已存在冲突时视为错误。
- `patch` 对所有模型开放（不按模型筛选）。
- 取消：应用前与逐文件提交之间检查取消令牌。

### 7.6 安全边界

`shell` 与文件工具均以当前用户权限运行，不提供沙箱；文件工具允许工作区外路径且不确认。第一版的权限模型、`shell` 破坏性命令确认与 API Key 隔离统一见第 16 章。

## 8. Session 与上下文管理

### 8.1 Session 状态

一个 Session 对应用户围绕一个开发目标进行的一段连续工作。第一版为单 Session、纯内存运行，**不提供跨重启持久化**；退出即丢弃会话历史。

运行期间至少维护：

- 消息历史（含系统提示与运行环境段的组装来源）。
- 当前 Turn 状态（见 6.4 状态机）。
- 当前工具执行状态。
- 项目根目录（启动目录，不随命令改变）。
- 当前任务的文件变化基线。
- UI 展示状态（由 TUI 侧维护，Host 只保存可重建所需数据）。

### 8.2 消息结构

内部消息模型至少支持：

- `role`
- `content`
- `tool_calls`
- `tool_call_id`

角色包括 `system`、`user`、`assistant` 和 `tool`。Assistant 消息允许同时存在文本内容和 Tool Call。Tool 消息的 `content` 为对应工具的结果：`shell` 使用 7.2 定义的 JSON 字符串，文件工具使用文本/diff 摘要或结构化 JSON；历史一致性遵循 6.5。

### 8.3 上下文容量

- 优先展示模型接口返回的真实 Usage（来自流末尾 `usage` 字段）。
- 上下文窗口总量来自配置 `[model] context_window`（Chat Completions 接口不返回窗口大小）。
- 模型不提供 Usage 时，不得把本地估算伪装成真实值；界面显示 `≈ 42k (est.)` 之类的估算标记，不显示伪造的百分比。
- 接近上限时提供可见提示：使用率 ≥80% 显示 warning，≥95% 显示 error（颜色语义见 `tui_design.md`）。
- 超限处理：当接口返回上下文超限错误（如 `context_length_exceeded`）时，终止当前 Turn（`Failed`）、保留历史、在 Transcript 与 Toast 中提示用户“上下文已满，请新建会话或缩小任务范围”。**不自动截断、不自动摘要**；第一版不建设复杂自动摘要或记忆系统。

## 9. Todo 展示

第一版不提供 `todowrite` / `todoread` 等 Todo 工具（参考 OpenCode 但不在本版工具集内）。

当助手文本出现 Markdown Checklist，例如 `- [ ]`、`- [x]`，由 Host 解析并通过 `TodoUpdated` 事件推送，TUI 只负责展示在主界面 Sidebar 的 Todo Pane。

- 提取规则：默认取最近一条包含 Checklist 的 assistant 消息中的全部条目；Host 在该消息结束时解析，解析失败或消息不含 Checklist 时保留上一版，不影响对话或工具执行。`NewSession` 清空 Todo 状态。
- 状态映射：`- [ ]` pending、`- [x]`/`- [X]` completed；若文本含 in_progress/cancelled 标记（如 `[~]`/`[-]`）则按进行中/取消展示（仅展示语义）。
- Todo 是对话内容的展示性提取，不是执行事实；不根据勾选状态判断任务是否完成。
- 不要求模型必须使用 Todo；不额外维护一套与对话冲突的任务状态。
- 超过 2 项时 Pane 可折叠，折叠标题显示剩余数量。

## 10. 文件变化追踪

### 10.1 目标

展示当前 Session 产生的新增、修改和删除文件，而不是简单展示整个 Git 工作区的脏文件。

### 10.2 Git 项目

Session 开始时记录工作区基线。后续通过基线与当前状态比较识别变化，不能把 `git status` 的全部结果都归因于当前 Session，因为开始前可能已有未提交修改。

默认实现：

- 使用临时 index 文件（`GIT_INDEX_FILE=<临时路径>`）对当前工作区执行 `git add -A`，再执行 `git write-tree` 得到基线 tree（不写仓库 index、不影响用户暂存区；天然包含未跟踪文件并遵循 `.gitignore`）。
- 比较时同样生成当前 tree，通过 `git diff --numstat <base> <current>` 获取文件级增删行数，按文件懒取 patch。
- 临时 index 与基线对象在 Session 结束时清理。

### 10.3 非 Git 项目

记录文件路径、大小与 mtime 的元数据快照（不读取文件内容）；刷新时过滤后对比元数据，对疑似变化的文件按需计算哈希确认，再用 `similar` 计算文本 diff。

### 10.4 过滤、Diff 与刷新

- 默认排除：`.git`、`target`、`node_modules`、`.venv`、`dist`、`build`、`.cache`、常见构建目录、缓存目录和临时文件目录；Git 项目遵循 `.gitignore`。
- 二进制判定：读取前 8 KiB，含 NUL 字节或非法 UTF-8 视为二进制；二进制文件不强行计算文本 diff，仅显示大小变化。
- 大文件：单文件超过 1 MiB 或超过 20000 行时只展示摘要与增删行数；Diff Viewer 中大 patch 分片虚拟渲染（见 `tui_design.md`）。
- 刷新触发：每次工具调用结束后与 Turn 结束时触发（`edit`、`write`、`patch` 成功修改后立即触发），200ms 防抖；仅当文件列表或增删行数变化时发送 `FileChangesUpdated`。
- 归属范围：Modified Files Pane 仅跟踪项目根内的变化；文件工具对工作区外路径的修改不显示在 Pane 中。

### 10.5 归因限制

如果用户在 Session 期间手动修改同一文件，Fulcrum 可能无法准确区分双方造成的变化。第一版应如实呈现检测到的工作区变化，不声称具备完美归因能力。

## 11. 系统架构

### 11.1 总体结构

```text
┌──────────────────────────────────────────────────────────────────┐
│                         TUI (agent-tui)                          │
│  Home/Session · Transcript · Sidebar · Prompt · Diff Viewer      │
└───────────────────────────────┬──────────────────────────────────┘
                                │ Events / Actions
┌───────────────────────────────▼──────────────────────────────────┐
│                           Agent Loop                             │
│          Context → Model → Tool Calls → Results → History        │
└───────────────┬─────────────────────────────┬────────────────────┘
                │                             │
      ┌─────────▼─────────┐         ┌─────────▼─────────────────────┐
      │   Model Client    │         │         Tool Runtime          │
      │   HTTP / SSE      │         │ Tool Registry · File Tools    │
      └───────────────────┘         │ read/glob/grep/edit/write/... │
                                    │ Shell Runtime (Job Object)    │
                                    └─────────┬─────────────────────┘
                                              │
                                    ┌─────────▼─────────┐
                                    │   File Tracker    │
                                    │  baseline / diff  │
                                    └───────────────────┘
```

### 11.2 模块职责

- **TUI：** 键盘/鼠标/粘贴事件、对话展示、输入编辑、Sidebar、Diff Viewer、对话框与状态；职责与模块见 `docs/specs/tui_design.md` 第 8 节。
- **Agent Loop：** 消息历史、运行环境段注入、模型调用、Tool Call 组装、工具分发与执行、结果回填、Turn 状态机与取消。
- **Model Client：** Chat Completions 请求、HTTP、SSE、响应解析、重试、Usage 与错误分类。
- **Tool Runtime：** Tool Registry、工具描述与 schema、参数校验、文件工具（`read`/`glob`/`grep`/`edit`/`write`/`patch`）、Shell Runtime（Git Bash 探测、进程启动、Job Object 管理、输出采集、超时、取消、清理、输出限制与破坏性命令确认）。
- **File Tracker：** Session 基线（Git 临时 index tree / 非 Git 元数据快照）、过滤、增删行数、Diff 计算。
- **Config：** 模型、Runtime、工具、UI 配置的发现、读取、校验与优先级。

### 11.3 建议目录

```text
fulcrum/                       # Cargo workspace（虚拟 workspace，members = ["crates/*"]；ADR-0004）
├── Cargo.toml
├── Cargo.lock
├── README.md
├── AGENTS.md                  # 模型/开发入口；文档规则见 docs/README.md
├── config.example.toml
├── docs/                      # 目录职责、状态与事实源规则见 docs/README.md
│   ├── README.md
│   ├── specs/                 # 已批准的基线规格
│   │   ├── fulcrum_product_design_v0.4.md
│   │   └── tui_design.md
│   ├── plans/                 # 开发计划（执行安排，非规范）
│   ├── designs/               # 技术方案
│   ├── decisions/             # 已接受决策（ADR）
│   ├── references/            # 外部资料与调研
│   ├── templates/             # 计划/设计/ADR 模板
│   └── archive/               # 已归档或被取代的文档
└── crates/
    ├── agent-protocol/        # 共享命令/事件契约；只依赖 serde
    │   ├── Cargo.toml
    │   └── src/lib.rs
    ├── fulcrum-host/          # Host 后端；内部按模块划分
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── config.rs
    │       ├── redact.rs
    │       ├── host.rs        # Host 任务与有界命令/事件通道
    │       ├── model/         # Model Client（I1）
    │       ├── agent.rs       # Agent Loop（I4）
    │       ├── tools/         # 文件工具与 shell（I2/I3/I5）
    │       └── tracker.rs     # File Tracker（I7）
    ├── agent-tui/             # TUI 阶段创建（规格见 docs/specs/tui_design.md）
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── model.rs
    │       ├── layout.rs
    │       ├── theme.rs
    │       ├── glyphs.rs
    │       ├── term.rs        # 终端生命周期
    │       ├── editor.rs      # PromptEditor
    │       ├── complete.rs
    │       ├── keymap.rs
    │       ├── event.rs
    │       └── view/
    │           ├── status_bar.rs
    │           ├── panes.rs
    │           ├── scrollback.rs
    │           ├── prompt.rs
    │           ├── turn_status.rs
    │           └── shortcuts_bar.rs
    └── fulc/                  # 组合根与二进制入口
        ├── Cargo.toml
        └── src/
            ├── lib.rs
            ├── args.rs
            ├── headless.rs
            └── bin/
                ├── fulc-headless.rs  # 开发/验收客户端；TUI 完成后移除或隐藏
                └── fulc.rs           # 正式入口（TUI 阶段）
```

目录结构按 [ADR-0004](../decisions/0004-workspace-crate-boundaries.md) 更新；Host 后端服务保持同一 crate 内按模块划分，不按服务拆 crate。目录用于建立职责边界，不要求为每个结构体或函数单独拆文件，实现可根据真实复杂度调整。

## 12. 并发与事件模型

### 12.1 基本原则

UI 与 Agent 执行逻辑解耦。Agent 不直接操作终端，也不直接修改 UI 组件状态，通过事件向 UI 发送进展和结果；UI 通过动作通道向 Host 发送提交、取消、确认、Diff 请求等操作。

### 12.2 事件类型

第一版包含：

- `TurnStarted`
- `AssistantStarted`
- `AssistantDelta`（仅文本增量）
- `AssistantFinished`
- `ToolCallStarted`（携带工具名、调用 id 与摘要参数）
- `ToolOutput`（`shell` 合并输出流的分块增量；文件工具不流式输出）
- `ToolFinished`（携带工具名、状态与摘要：diff 统计 / 路径数 / 退出码 / 截断标记等）
- `ContextUpdated`（tokens、百分比、缓存、费用）
- `TodoUpdated`
- `FileChangesUpdated`
- `ApprovalRequested`（仅来自 `shell` 的破坏性命令确认）
- `ApprovalResolved`
- `TurnCancelled`
- `Completed`（携带终止状态：`Completed | Cancelled | Failed | MaxIterations`）
- `Error`（携带错误分类与是否可重试）

事件只表达 UI 确实需要展示的状态，不发展成通用事件总线。

### 12.3 Channel 与刷新

- 使用有界 Tokio `mpsc` Channel，容量建议 1024，避免事件无限堆积。
- 高频 Token 与命令输出在 30–60ms 窗口内合并刷新；`AssistantDelta`、`ToolOutput` 可合并。
- 通道满时只允许丢弃/合并可合并的增量事件，状态类事件（Turn 状态、`ApprovalRequested`、`Completed`、`Error` 等）不可丢。
- UI 主循环同时处理键盘/鼠标事件、Agent 事件、终端尺寸变化和刷新节奏；如果终端事件接口会阻塞，应放入独立任务或使用合适的异步事件流。

### 12.4 取消

- 用户中断时，同一 `CancellationToken` 传递到当前模型请求、Tool Runtime（文件工具在写入提交前检查；Shell Runtime 终止 Job Object 进程树）与 Agent Loop。
- 取消后清理资源、回收进程与异步任务、按 6.5 修复历史一致性、更新 UI 为 `Cancelled`。
- 取消不是普通错误，也不应导致整个 TUI 非正常退出。

## 13. 配置与启动

### 13.1 配置示例

```toml
[model]
base_url = "https://api.example.com/v1"
api_key = "YOUR_API_KEY"          # 推荐改用环境变量 FULCRUM_API_KEY（优先）
model = "your-model"
context_window = 128000

[agent]
max_iterations = 30

[runtime]
bash_path = ""                    # 留空则自动探测 Git Bash
default_timeout_seconds = 120     # shell 未指定 timeout 时的默认值
max_timeout_seconds = 600         # shell timeout 参数上限
max_capture_bytes = 1048576
max_model_output_bytes = 65536

[tools]
search_limit = 100
search_timeout_seconds = 30
read_max_lines = 2000
read_max_bytes = 51200
read_max_line_chars = 2000

[ui]
theme = "opencode"                # opencode | system
theme_mode = "system"             # system | dark | light
sidebar = "auto"                  # auto | hide
mouse = true
animations = true
```

字段和默认值应在真实模型与终端测试后确定。键位重绑定可在配置中按 `tui_design.md` 6.9 的 command ID 配置（`[keybinds]`）。

### 13.2 配置原则

- 不要求用户配置大量高级选项；除 `[model]` 外均有默认值。
- **配置加载优先级：** `--config <path>` 指定的文件 > 项目根 `./fulcrum.toml` > 用户配置目录 `%APPDATA%\fulcrum\config.toml`（或等价 XDG 路径）；`api_key` 还可由环境变量 `FULCRUM_API_KEY` 提供，环境变量优先于文件值。
- API Key 不得写入日志；推荐使用环境变量，避免以明文长期存放在配置文件中。
- 错误配置应在启动时、进入 TUI raw mode 之前明确报错（stderr + 非零退出码）。
- 提供可参考的示例配置。
- 第一版不建设复杂配置管理界面；配置修改需重启生效。

### 13.3 启动流程

命令行入口：

```text
fulc [--config <path>] [--cwd <dir>]
```

第一版不提供 `--continue` / 会话恢复参数。

用户执行 `fulc` 命令后：

1. 解析命令行参数，加载配置并校验（模型配置、`context_window`、Runtime 与 `[tools]` 配置）。
2. 探测并校验 Git Bash（`bash.exe`）；失败则报错退出。
3. 确定项目根目录（`--cwd` 或当前目录）。
4. 初始化内存 Session。
5. 记录文件变化基线（Git 项目生成基线 tree；非 Git 项目生成元数据快照）。
6. 初始化 TUI（进入 alternate screen / raw mode）。
7. 进入全屏交互界面：先显示 Home，首次提交后进入 Session。

## 14. 错误处理与可靠性

| 场景 | 处理原则 |
|---|---|
| API Key 缺失或无效 | 启动前或首个请求前明确提示配置问题；不进入无限重试 |
| 配置解析失败 | 进入 TUI 前打印具体字段错误，以非零码退出 |
| Git Bash 未找到或校验失败 | 进入 TUI 前明确报错（含探测路径）并退出 |
| 网络连接失败 / 请求超时 | 显示错误（可重试标记）；允许重试；不崩溃 TUI |
| 429 限流 / 5xx | 最多重试 2 次指数退避并尊重 `Retry-After`；仍失败则显示错误 |
| SSE 格式异常 | 结束当前请求，丢弃未完成 assistant 消息，保留已有对话 |
| SSE 中途断开 | 同网络错误处理，未完成内容不入历史 |
| Tool Call 不完整 | 不执行，报告 tool error 并保持历史合法 |
| 未知工具名称 / 非法工具参数 | 不执行，返回 tool error 给模型，Turn 继续 |
| 上下文超限 | 终止当前 Turn、保留历史，提示新建会话或缩小任务；不自动摘要 |
| `shell` 启动失败 | 返回明确错误（结构化 tool result），Turn 继续 |
| 命令非零退出 | 保留合并输出与退出码（`exitCode`），Turn 继续 |
| 命令超时 | 终止 Job 进程树，返回 `timedOut: true` 与已采集输出 |
| 用户取消 | 清理资源（文件工具中止提交、终止进程树）并更新状态；不退出 TUI |
| 破坏性命令确认被拒 | 不执行命令，返回 tool error，Turn 继续 |
| 输出过大 | 按 7.2 两层上限截断（排空丢弃 + 头尾保留）并明确标记 |
| 文件不存在 / 不可读 | 返回明确 tool error，Turn 继续 |
| 文件为二进制或非法 UTF-8 | `read` 返回 tool error；`glob`/`grep` 跳过 |
| `edit` 零匹配或多处匹配 | 不写入，返回 tool error（附匹配数），Turn 继续 |
| `patch` 语法错误或 hunk 失败 | 不修改任何文件，返回 tool error；提交阶段 I/O 错误尽力回滚 |
| `glob`/`grep` 搜索超时 | 停止搜索，返回已收集结果与超时/截断提示 |
| 文件写入失败（权限/磁盘） | 返回明确 tool error，不破坏 Turn |
| 工作区外文件路径 | 文件工具允许访问且不确认；修改不计入 Modified Files Pane |
| 非 TTY 或终端过小 | 非 TTY 报错退出；过小仅显示 resize 提示，暂停绘制 |
| 项目目录被删除 / 基线失败 | 明确提示并结束受影响操作，不崩溃 TUI |
| 终端异常退出 | panic hook / 退出 guard 尽可能恢复终端模式与光标 |

错误处理以可观察、可恢复为目标，不为抽象而增加大量层次。

## 15. 技术选型

第一版使用 Rust（MSRV：Rust 1.85+，edition 2024）。采用虚拟 Cargo workspace（[ADR-0004](../decisions/0004-workspace-crate-boundaries.md)）：`agent-protocol`、`fulcrum-host`、`agent-tui`、`fulc`。建议依赖基线（各 crate 按需选用，不要求每个 crate 引入全部依赖）：

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.85"

[workspace.dependencies]
tokio = { version = "1", features = ["full"] }
ratatui = "0.30"
crossterm = "0.29"
reqwest = { version = "0.12", features = ["json", "stream"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
toml = "0.8"
anyhow = "1"
thiserror = "2"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "fmt"] }
tokio-util = "0.7"
futures-util = "0.3"
unicode-width = "0.2"
unicode-segmentation = "1"
pulldown-cmark = "0.12"
similar = "2"
ignore = "0.4"
globset = "0.4"
regex = "1"
windows-sys = { version = "0.59", features = ["Win32_Foundation", "Win32_System_JobObjects", "Win32_System_Threading", "Win32_System_Console"] }
directories = "6"

# 各 crate 的 [dev-dependencies] 按需使用：
# tempfile = "3"
# insta = "1"
# wiremock = "0.6"
```

版本仅为初始技术基线；实际依赖见各 crate 的 `Cargo.toml` 与 `Cargo.lock`。正式开发时检查 crates.io 当前版本和兼容性，并提交 `Cargo.lock`。

- Tokio：异步 Runtime、任务和 Channel。
- Ratatui：TUI 布局和渲染。
- Crossterm：终端事件和控制（Windows 终端）。
- Reqwest：HTTP 请求和流式响应。
- Serde / Serde JSON：数据与主题序列化。
- TOML：配置读取。
- Anyhow / Thiserror：错误处理（应用层 / 库层错误）。
- Tracing：日志和诊断。
- Tokio-util：取消令牌等异步辅助。
- Futures-util：Stream 处理。
- Unicode width / segmentation：CJK 宽度、字素编辑、粘贴与截断。
- Pulldown-cmark：Assistant Markdown 渲染。
- Similar：Diff 行级计算（文件追踪与 `edit`/`write`/`patch` 摘要）。
- Ignore / Globset：`glob` 与 `grep` 的目录遍历、`.gitignore` 规则与路径匹配。
- Regex：`grep` 的模式匹配。
- Windows-sys：Job Object、线程与控制台 API。
- Directories：配置与日志目录解析。

依赖选择以解决明确问题为准，不为抽象而增加框架。

## 16. 安全与权限边界

### 16.1 真实边界

`shell` 命令以当前 Windows 用户权限执行；文件工具（`read`/`glob`/`grep`/`edit`/`write`/`patch`）可读写当前用户可访问的任意路径，包括项目根之外的路径。工作目录、文件工具路径解析与 System Prompt 都不构成安全沙箱。第一版**不实现命令级沙箱或工作区外访问隔离**，不得在界面、文档或营销中暗示具备沙箱能力。

### 16.2 第一版权限模型

- **默认自主执行：** 常规编码、调试、构建和测试操作（含文件工具与普通 `shell` 命令）直接执行，不逐条审批。
- **文件工具：** 允许访问项目根之外的路径，不弹确认（与 OpenCode 默认 `external_directory` 允许一致）；工作区外文件的修改不进入 Modified Files Pane。这是显式产品决策，不是安全控制。
- **破坏性命令确认：** 仅针对 `shell`：Shell Runtime 在执行前用启发式规则匹配明显高破坏性的命令（如 `rm -rf` 指向根/家/工作区、`mkfs`、`dd` 写块设备、`git push --force` 等；规则清单集中维护并记录），命中时通过 `ApprovalRequested` 在 TUI 中弹出内联确认（`Cancel` 默认焦点 / `Confirm`）。确认被拒则返回 tool error，Turn 继续。
- 启发式匹配仅用于防止明显误操作，**不是**安全边界，也不能覆盖所有危险命令；文档与 README 必须如实说明“其余命令以当前用户权限全权执行，文件工具可访问工作区外路径”。
- 若未来提供工作区外授权或沙箱，应由 Runtime 在工具执行边界强制实施（如 OS 级沙箱或统一路径策略），而不是只依赖模型或 UI 警告。

### 16.3 API Key 隔离

- 推荐通过环境变量 `FULCRUM_API_KEY` 提供 Key，其次才使用配置文件。
- 启动时读取 Key 后，`shell` 子进程环境需移除 `FULCRUM_API_KEY` 以及常见的模型鉴权变量（如 `OPENAI_API_KEY`、`ANTHROPIC_API_KEY`），避免命令无意读取。
- 若用户将 Key 写入配置文件，模型仍可能通过 `shell` 或 `read` 工具读取该文件；此残余风险必须在文档中明示，并推荐环境变量方式。
- API Key 不得进入日志、Trace 或错误详情。

### 16.4 日志脱敏

日志中禁止输出 API Key、`Authorization` 请求头与完整配置中的密钥字段；详见第 17 章可观察性要求。

## 17. 非功能要求

### 响应性
- 模型流式输出期间输入区仍可编辑；输入回显延迟 < 50ms。
- 流式文本与命令输出在 30–60ms 窗口内合并刷新，UI 不因 Token 或命令输出明显卡顿。
- 终端尺寸变化当帧响应并重排。
- 空闲且无动画时不做周期性重绘。

### 稳定性
- 网络失败、命令失败、取消均不能导致 TUI 崩溃或破坏 Agent Loop 状态。
- 取消后 2 秒内终止 Job 进程树并释放句柄与异步任务；不残留孤儿进程。
- 正常退出、panic 与异常路径均恢复终端 raw mode、光标、鼠标捕获与标题。

### 可维护性
- 模块职责清晰。
- 避免不必要的泛型、Trait 和抽象层。
- 重要状态变化（Turn 状态、工具状态、审批）可追踪。
- 关键逻辑有自动化测试。
- 不为减少代码行数而牺牲可读性。

### 可观察性
- 日志写入用户状态目录（如 `%LOCALAPPDATA%\fulcrum\fulcrum.log` 或 `~/.local/state/fulcrum/fulcrum.log`），默认级别 info。
- 单文件 5 MB、保留 3 个滚动文件。
- info 级别不记录完整对话原文与命令输出；需要时以 debug 级别显式开启。
- 所有日志与错误详情脱敏 `api_key`、`FULCRUM_API_KEY`、`Authorization`。
- 命令执行结果在 TUI 中可见；错误信息包含足够定位信息。
- 第一版不建设独立监控平台，不发送遥测。

## 18. 测试策略

### 测试分层
- **单元测试：** 配置解析、主题解析与量化、布局计算、PromptEditor、SSE 解析、工具参数校验、diff 过滤。
- **集成测试：** 本地 mock HTTP/SSE 服务（`wiremock`）、临时 Git 仓库（`tempfile`）、Git Bash 真实调用。
- **TUI 快照测试：** `ratatui` `TestBackend` + `insta`，覆盖多尺寸布局。
- **PTY 级集成测试：** 真实伪终端启动 `agent-tui`，验证 raw mode 进入/恢复、resize 与异常退出恢复。
- **手动验收清单：** Windows Terminal 下真实模型与 Git Bash 全流程。

### Model Client
测试普通文本、SSE 分片、文本与 Tool Call 混合响应、多个 Tool Call 组装、不完整参数、Usage 缺失或存在（含 `include_usage`）、429/5xx 重试与 `Retry-After`、网络中断和 API 错误分类。

### Agent Loop
测试纯文本结束、单个及多个不同工具的 Tool Call（如 `grep` + `read` + `edit`）、多轮调用、同一轮多 Tool Call 串行执行、最大迭代次数终止、未知工具拒绝、非法参数、用户取消、文件工具失败与 shell 失败后的继续处理、权限被拒后的继续处理、取消/失败/断流时的消息历史一致性。

### 文件工具
- `read`：文本行号与分页（`offset`/`limit`）、2000 行与 50 KiB 页上限、超长行截断、目录非递归列表、不存在文件、二进制/非法 UTF-8 报错。
- `glob`：`pattern` 匹配、`path` 限定、隐藏文件开关、`.gitignore` 遵守、`limit` 截断提示、无结果 `No files found`、超时、项目根外路径。
- `grep`：正则与 `literal`、`caseSensitive`、`include` 过滤、路径为文件/目录、`limit` 截断、超长行窗口预览、非法正则/空模式报错、跳过二进制、超时。
- `edit`：唯一匹配替换、`replaceAll`、零匹配/多匹配报错、`newString == oldString` 报错、空 `oldString` 报错、CRLF/LF 保留、BOM 保留、未修改文件时不触发刷新。
- `write`：新建文件、自动创建父目录、整体覆盖、返回 created/overwritten、写入失败报错。
- `patch`：Add/Update/Delete/Move、多文件更新、上下文定位与偏移、语法错误不修改任何文件、hunk 失败原子回滚、提交阶段 I/O 错误尽力回滚、重复路径/冲突报错。
- 通用：相对/绝对/项目根外路径、越界路径允许且不计入 Modified Files、输出截断、取消检查、修改成功后触发 File Tracker 刷新。

### Shell Runtime（Windows + Git Bash）
测试 Git Bash 探测与校验、`workdir`（项目根相对/绝对/工作区外）、`timeout` 参数与上限截断、路径含空格/中文、非 ASCII 输出、合并输出顺序、退出码、超时、取消、Job Object 进程树清理（后台子进程无残留）、stdin 已关闭（`read` 不挂起）、大量输出与截断、`max_model_output_bytes` 头尾保留、进程启动失败；破坏性命令确认规则匹配与拒绝路径；API Key 不出现在 `shell` 子进程环境。

### TUI
按 `docs/specs/tui_design.md` 第 9 节验收：不同终端尺寸、Sidebar 折叠、多行输入、大段粘贴、中文输入法、CJK 宽度、流式输出期间继续输入/steer/queue、自动贴底与上滚、长对话滚动与虚拟化、7 种工具的 Tool Block 渲染与折叠展开、Diff Viewer 键位、Permission Prompt（仅 shell 破坏性命令）、leader 键与超时、中断和退出恢复。

### 文件变化追踪
测试 Session 前已有未提交修改、新增/修改/删除文件（含未跟踪）、Git 与非 Git 项目、`.gitignore` 与默认构建目录过滤、二进制文件、大文件摘要、`edit`/`write`/`patch` 修改后的刷新触发、工作区外修改不进入 Pane，以及用户和 Agent 同时修改文件时的归因限制。

### 配置与提示词
测试配置优先级（命令行 > 项目 > 用户 > 环境变量）、非法配置报错（进入 raw mode 之前）、System Prompt 常量加载、运行环境段注入与 `AGENTS.md`/`FULCRUM.md` 读取。

## 19. 第一版实施顺序

### 阶段一：最小可运行 Agent
完成 Rust workspace 初始化、配置读取与校验、Git Bash 探测、Chat Completions、SSE、内置 System Prompt、Tool Registry 与 7 个工具（`read`/`glob`/`grep`/`edit`/`write`/`patch`/`shell`）、Agent Loop、Turn 状态机与基本错误处理。

**验收载体：** 本阶段 TUI 尚未完成，提供临时非 TUI 模式（stdin/stdout 单轮循环，如环境变量开关或临时子命令，阶段二完成后隐藏或移除）。

**验收：** 用户输入任务，模型能够通过文件工具与 `shell` 完成探索、修改与验证，根据结果继续工作并输出最终答复；取消与错误路径不破坏历史。

### 阶段二：完整 TUI
按 `docs/specs/tui_design.md` 完成 OpenCode 风格全屏界面：Home 与 Session 屏幕、Transcript（含通用 Tool Block：文件工具摘要与 `shell` 输出、折叠展开）、Sidebar、Prompt Widget（补全、粘贴 chip、外部编辑器、steer/queue）、Prompt Footer/Hints、Diff Viewer、Dialog/Toast、中断操作及终端生命周期管理。

**验收：** 完整开发流程在 TUI 内完成，模型输出期间输入区仍保持响应；布局、配色和交互符合 `docs/specs/tui_design.md` 及验收要点。

### 阶段三：Session Panes
完成 Sidebar 的 Context 使用量、Todo 提取、Modified Files、Diff Viewer 数据接入与响应式布局，以及 Todo 提取、文件基线（Git 与非 Git）、文件追踪防抖刷新。

**验收：** 用户能够从主界面了解当前上下文、任务清单和文件变化；Pane 在窄终端和短终端下按规则折叠或隐藏，且不挤压对话区与输入区；Diff Viewer 可从 Sidebar 或 `/diff` 打开。

### 阶段四：Runtime 加固
完成 Windows Job Object 进程树管理、`shell` 超时和取消、输出两层上限、文件工具异常路径与原子 `patch` 加固、破坏性命令确认（Permission Prompt）、API Key 子进程隔离、终端恢复。

**验收：** 长时间命令、大量输出、取消和异常退出不会导致进程泄漏或终端状态损坏；破坏性命令必须经确认才会执行；API Key 不出现在 `shell` 子进程环境；失败的文件工具与 `patch` 不留下半写文件。

### 阶段五：真实项目试用
在真实代码库中完成新功能开发、Bug 修复、测试失败定位、小范围重构和长时间命令执行。评估 7 个工具组合能否稳定完成任务、模型是否正确选择文件工具与 `shell`，以及 System Prompt 是否稳定体现 Fulcrum 的工作原则。

后续能力由真实问题驱动，不按其他 Agent 的功能清单补齐。

## 20. 第一版产品验收标准

1. 用户执行 `fulc` 能在全屏 TUI 中直接描述开发目标。
2. 模型能理解项目并主动开展工作。
3. 模型能通过 `read`、`glob`、`grep`、`edit`、`write`、`patch`、`shell` 完成代码库探索、修改和验证。
4. Agent 能可靠处理流式文本和 Tool Call；取消、失败与断流后消息历史保持合法。
5. 工具调用和执行结果对用户透明；各工具块可折叠展开，文件修改以 diff 摘要呈现。
6. 用户能在执行期间继续输入（steer/queue）或中断任务；输入回显延迟 < 50ms。
7. 用户能看到 Context、Todo 和 Modified Files，并在 Diff Viewer 中查看变化。
8. 命令失败、超时、取消、上下文超限和网络异常得到明确处理；取消后 2 秒内无残留进程。
9. 模型自主处理常规工程细节，并在重大方向性问题上请求用户决策；仅 `shell` 高破坏性命令触发确认，文件工具不逐条打断。
10. 终端正常退出与异常退出均能恢复 raw mode、光标、鼠标捕获与标题。
11. 产品不依赖复杂 Agent 框架才能工作。

## 21. 第一版明确暂不建设

- MCP 和插件系统。
- 多 Agent、Subagent。
- 独立 Planner 和工作流引擎。
- 7 个工具之外的工具：`todowrite`/`todoread`、`question`、`webfetch`/`websearch`、`subagent`/`task`、`skill`、`lsp` 等。
- 后台 shell 任务（`background` / `shellID` / 完成通知）。
- 写文件后的自动格式化（formatter）联动。
- Web UI 和管理后台。
- 项目知识库和自动长期记忆。
- 多 Provider 管理平台。
- 多 Session Tabs、会话持久化与恢复、Undo/Redo（回滚代码）、Fork、Compact。
- 自动上下文摘要与压缩。
- 图片/视频附件与多模态输入。
- 命令级沙箱或工作区外访问隔离。
- 遥测与远程日志。

部分能力未来可能有价值，但必须由真实任务和明确问题驱动，而不是因为其他 Agent 已有类似功能就直接引入。

## 22. 关键设计决策

| 主题 | 第一版决策 |
|---|---|
| 产品形态 | 全屏 TUI（`fulc` 启动） |
| 目标平台 | Windows 10/11 + Git Bash（Windows Terminal） |
| Web UI | 不开发 |
| 核心语言 | Rust（workspace，MSRV 1.85+） |
| TUI 基线 | 对齐 OpenCode V2 CLI TUI，规格见 `docs/specs/tui_design.md` |
| TUI 主题 | 默认 `opencode`（深/浅），语义 token，truecolor/256/16 降级 |
| 交互输入 | 键盘优先、鼠标可选；`Ctrl+X` leader；键位可配置 |
| 模型协议 | OpenAI Chat Completions（流式 + `include_usage`）+ Tool Calling |
| 模型供应商 | 单一可配置 API 入口 |
| 模型可见工具 | `read`、`glob`、`grep`、`edit`、`write`、`patch`、`shell`（对齐 OpenCode V2） |
| System Prompt | 内置、稳定、简短；动态环境信息独立注入 |
| Agent Loop | 工具调用闭环 + 显式 Turn 状态机 |
| Tool Call | 支持流式分片组装；同一轮多个 Tool Call 串行执行 |
| 文件修改 | 精确 `edit` / `write` / 原子 `patch`；保留换行符与 BOM；不自动格式化 |
| 文件路径边界 | 文件工具允许工作区外路径（无确认）；Modified Files 仅跟踪项目根 |
| 命令执行 | `shell` 每次独立 Git Bash 进程；Job Object 管理进程树；`timeout` 参数默认 120s/上限 600s；无后台任务 |
| 权限边界 | 无沙箱；仅 `shell` 明显高破坏性命令一次键盘确认；文件工具与其余命令全权执行并如实声明 |
| API Key | 环境变量优先；不传入 `shell` 子进程环境 |
| 输出限制 | 两层上限：采集上限 1 MiB / 返回模型上限 64 KiB（头尾保留） |
| 会话持久化 | 不持久化，退出即丢 |
| Todo | 从助手 Markdown Checklist 提取，仅用于 Sidebar 展示 |
| 文件变化 | Session 基线对比（Git 临时 index tree / 非 Git 元数据快照） |
| Sidebar | 右侧 42 列：Session Title / Context / Todo / Modified Files |
| 扩展体系 | 第一版不建设 |

## 23. 最终产品定义

Fulcrum 不追求成为一个功能齐全的 Agent 平台。它只专注于一件事：

**让模型能够通过一个足够简单、可靠、透明的执行环境，独立完成软件开发任务。**

Fulcrum 的价值不在于拥有多少工具、模块或工作流，而在于能否用最少的系统机制充分释放模型的工程能力，同时让开发者始终掌握项目方向。

**The model does the thinking. Fulcrum provides the means. The developer owns the direction.**

## 24. 开放问题（默认决策与复查阶段）

| 问题 | 默认决策 | 复查阶段 |
|---|---|---|
| Windows ARM64 是否支持 | 第一版仅 x64；ARM64 经 x64 仿真或后续评估 | 阶段五 |
| Git Bash 最低版本与安装路径变体 | 以官方 Git for Windows 默认路径为准；`bash_path` 可覆盖 | 阶段一 |
| 破坏性命令规则清单 | 先覆盖 `rm -rf` 根/家/工作区、`mkfs`、`dd` 写块设备、`git push --force`；真实试用后增补 | 阶段五 |
| `AGENTS.md` / `FULCRUM.md` 注入长度与优先级 | 存在即注入，超过 32KB 截断；同名时 `FULCRUM.md` 优先 | 阶段五 |
| Shell 模式 `!` | P1 可选，不阻塞第一版验收 | 阶段五 |
| 自定义主题目录与热加载 | 主题结构预留，v1 仅内置 `opencode` / `system` | 后续 |
| 工具结果长度与搜索限制默认值 | 采用 OpenCode 默认：`read` 2000 行/50 KiB、`glob`/`grep` limit 100、搜索 30s | 阶段五 |
| `patch` 格式与覆盖模型 | 采用 OpenCode `*** Begin Patch` 语法，对所有模型开放；真实模型适配后复查 | 阶段一 |
| 后台 shell 任务 | v1 不做；后续由真实需求驱动 | 阶段五 |
| 文件工具工作区外访问 | 允许且无确认（对齐 OpenCode 默认），文档明示；是否提供可选限制后续评估 | 阶段五 |
