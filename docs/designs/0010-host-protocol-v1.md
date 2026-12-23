# Host 命令/事件契约 v1

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0010  
> 最后更新：2026-12-22  
> 关联：[ADR-0002 共用 Host 接口](../decisions/0002-shared-host-interface.md)、[ADR-0005 Todo 归属](../decisions/0005-todo-extraction-owned-by-host.md)、[Host 契约 v0](0001-host-protocol-v0.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

本文档冻结 I9 之后的协议 v1，并作为 TUI 阶段（T0 起）的交接依据。除特别说明外，命令/事件字段与 `crates/agent-protocol/src/lib.rs` 一致。

## 1. 背景与目标

- v0 在 I0 建立，I1–I8 按需扩展；I9 补齐 TUI 直接依赖但尚未实现的能力并冻结 v1。
- 目标：Headless 与未来 TUI 只消费同一套结构化事件；协议缺口不在 TUI 内绕过 Host 补实现。
- 非目标：持久化会话、多 Session、后台 shell、沙箱、自动上下文摘要、多 Agent。

## 2. 版本与兼容规则

- `agent_protocol::PROTOCOL_VERSION = 1`。
- `HostEvent::HostReady.host.protocol_version` 必须上报该值；客户端启动时校验，不匹配则拒绝继续启动。
- `HostInfo.version` 是 Fulcrum 程序版本，不是协议版本。
- v1 冻结后允许**兼容性新增**（新增可选字段/新的事件变体），但须同步更新协议代码、本文档与夹具测试；删除字段、改变字段语义、改变必填性等不兼容修改必须提升协议版本。
- 所有命令/事件继续使用内部标签 JSON（`{"type": "..."}`）与 snake_case 字段。

## 3. 命令与事件时序不变量

### 通用

- `HostReady` 永远是第一个事件；`Shutdown` 后 Host 退出并关闭事件通道。
- 客户端为输入、中断、重试、补全、新建会话生成 `RequestId`；Diff 使用 `DiffRequestId`。
- 状态类事件（`InputAccepted`、队列、Turn、工具、审批、Context、Todo、文件变化、Diff、Completed、Error 等）不可丢失；`AssistantDelta` 与 `ToolOutput` 可合并或丢弃。
- 事件通过 `session_id` / `turn_id` / `tool_call_id` 关联；工具事件只对协议已知的 7 个工具发送。

### 输入、Turn 与工具

- 空闲提交：`InputAccepted` → `TurnStarted` → `AssistantStarted` → (`AssistantDelta`)* → `ContextUpdated` → `AssistantFinished` → (`Completed`)。工具轮次中，`AssistantStarted` 后依次出现 `ToolCallStarted`、可选的 `ToolOutput`、`ToolFinished`，随后才是该模型消息的 `AssistantFinished`；下一轮模型请求会再次发送 `AssistantStarted`。
- 每个 `TurnStarted` 恰好对应一个 `Completed`；`Completed.status` 为 `completed` / `cancelled` / `failed` / `max_iterations`。
- `ToolCallStarted` / `ToolFinished` 使用同一 `tool_call_id`；`ToolFinished` 携带最终结构化结果与 `status`（`success` / `error` / `cancelled` / `timed_out`）。
- `ToolOutput`（仅 `shell`）：同一 `tool_call_id`，只能出现在 `ToolCallStarted` 之后、`ToolFinished` 之前，可合并或丢失；`ToolFinished.body.shell.output` 是权威最终输出，客户端不得假设流式输出完整。
- 工具失败通过 `ToolFinished.status` / `error` 表达，不产生协议级 `Error`；错误结果仍回填模型并保持 Turn 继续。

### 控制语义

- `SendOrSteer`：空闲时开启 Turn；运行中在安全边界注入（工具批次结束或最终回答完成后进入下一次模型请求），Host 返回 `InputAccepted`；无法注入时回退排队并发送 `QueuedInputsUpdated`。
- `Queue`：入队/出队发送 `QueuedInputsUpdated { items }`；Turn 结束自动取下一条时发送 `InputAccepted { mode: queue }` 与新的 `TurnStarted`。当前 Turn 取消或失败不清空队列。
- `Interrupt`：只取消当前 Turn，已排队输入继续执行；立即进入取消流程并在 Turn 结束后发送 `Completed { status: cancelled }`。取消期间的未闭合 tool_calls/tool 结果不进入历史。
- `Retry`：仅空闲且目标（若提供）为最近完成 Turn 时可接受；Host 重放最近一条用户消息及更早历史，不重复追加用户消息。客户端发送 `Retry` 后不得再本地追加一条用户消息。
- 审批：`ApprovalRequested` 只由 `shell` 破坏性规则触发；`ResolveApproval` 后发送 `ApprovalResolved`，确认才执行，取消返回 `permission denied by user`。`Interrupt` / `Shutdown` / `NewSession` 若审批挂起，先发送 `ApprovalResolved { decision: cancel }`。
- `NewSession`：清空队列，活动 Turn 先取消并等待完成，再发送 `SessionReset` → `QueuedInputsUpdated { items: [] }` → `TodoUpdated { items: [] }`，以及（若有变化）`FileChangesUpdated { files: [] }`；随后切换 `session_id`。

### Context、Todo 与展示数据

- `ContextUpdated` 每个模型响应后发送；`source = reported` 时允许展示百分比，`estimated` 时 `used_percent` 必须为 `None`。没有价格配置时 `cost_usd = None`。
- Todo 由 Host 解析助手 Markdown Checklist 并经 `TodoUpdated` 推送（ADR-0005）：`- [ ]` pending、`- [x]`/`[X]` completed、`[~]` in_progress、`[-]` cancelled；跳过 fenced code block。仅当结果变化时发送；消息不含 Checklist 或解析失败时保留上一版。
- `FileChangesUpdated` 表示相对 Session 基线的项目根内变化；`FileDiffReady` / `FileDiffFailed` 按 `DiffRequestId` 响应，`file = None` 返回首个变化文件，客户端可按文件逐个请求。工作区外修改不进入列表。

### 文件补全（`RequestFileCompletions`）

- `query` 是用户输入在 `@` 之后的文本；允许带可选行范围 `#start-end` 或 `#line`（`start <= end`，行号从 1 开始）。
- Host 去掉开头的 `@`，将 `\` 归一化为 `/`，在项目根内查找普通文件；结果路径为项目根相对的 `/` 分隔路径。
- 匹配为忽略大小写的路径模糊子序列匹配；空查询返回有界初始候选。跳过隐藏文件/目录与 `.gitignore`、`.git/info/exclude` 等忽略规则（非 Git 目录也遵守 `.gitignore`）。
- 结果按路径排序去重；候选数上限为 `min(tools.search_limit, 100)`，最多收集 4 倍上限后排序截断；超限或搜索超时返回 `truncated = true`。
- 解析到合法行范围时，每个候选附带 `line_range`；否则为 `None`。始终返回 `FileCompletionsUpdated`（无结果为空数组）。

## 4. 客户端职责（TUI/Headless）

- 用户消息由客户端在本地展示：使用自己提交的文本或 `QueuedInputsUpdated` 中的文本；`Retry` 不追加重复用户消息；`SessionReset` 清空本地会话视图。
- Assistant 文本由 `AssistantStarted` / `AssistantDelta` / `AssistantFinished` 维护；客户端可按 30–60ms 合并刷新，不重复解析原始 SSE。
- Tool Block 由 `ToolCallStarted` / `ToolOutput` / `ToolFinished` 维护；`ToolFinished` 覆盖并校准流式输出，折叠展开与 `d` 请求 Diff 属于本地行为。
- Todo、Context、Modified Files、Session Title 只根据对应事件更新；Todo 可在 `SessionReset` 时本地清空，同时也会收到空 `TodoUpdated`。
- 审批仅对 `ApprovalRequested` 弹窗；默认焦点取消，回传 `ResolveApproval`。不自行猜测破坏性命令。
- 文件补全请求带新的 `RequestId`；只展示 `FileCompletionsUpdated` 返回的候选。
- 客户端不得在本地维护第二套历史、队列、Turn 或文件追踪状态；所有语义以 Host 事件为准。

## 5. 夹具与回放

- 位置：`crates/agent-protocol/tests/fixtures/v1/*.json`。
- 格式：`{ "version": 1, "name": "<文件名词干>", "description": "...", "commands": [HostCommand...], "events": [HostEvent...] }`。
- 事件序列是完整可回放的 JSON 事件流；每个夹具首事件为带协议版本的 `HostReady`，并满足 Turn/工具配对不变量。
- 现有夹具：
  - `text_turn`：纯文本、Usage、Todo；
  - `tool_read` / `tool_glob` / `tool_grep` / `tool_edit` / `tool_write` / `tool_patch` / `tool_shell`：7 个工具的结构化结果与状态；
  - `control_steer_queue_retry`：steer、queue、取消、retry；
  - `approval_diff_completions`：审批取消、补全、Diff 成功/失败；
  - `session_context_limit`：NewSession 清理与上下文超限失败。
- 开发回放示例（不进入正式 `fulc` 命令）：`cargo run -p fulc --example replay_fixture -- <scenario.json>`。

## 6. 影响与风险

- `ToolOutput` 采用非阻塞 `try_send` 转发，事件通道满时丢弃增量但保留最终结果，避免拖慢命令执行/取消/超时。
- 文件补全遍历带数量与时间上限，避免大仓库卡住 Host 命令循环。
- 真实模型验收仍需本地 `FULCRUM_API_KEY` 与配置；自动化协议/异常路径测试不依赖真实密钥。
- Headless 仍是临时开发入口，TUI 完成后隐藏或移除。

## 7. 验证方式

- `cargo test -p agent-protocol`：所有命令/事件往返、版本字段、夹具解析与时序不变量、7 工具覆盖。
- `cargo test -p fulcrum-host`：ToolOutput 顺序、文件补全过滤/行范围/截断、Todo 提取与 NewSession 清理、I9 七工具端到端场景。
- `cargo test -p fulc`：Headless 启动/审批/日志脱敏/retry 回放。
- 质量门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、真实 Git Bash `shell` 测试。
