# Host 命令/事件契约 v0

> 性质：技术方案（design）  
> 状态：已被取代（superseded）  
> 编号：0001  
> 被取代：[0010 Host 命令/事件契约 v1](0010-host-protocol-v1.md)  
> 最后更新：2026-12-22  
> 关联：[ADR-0002 共用 Host 接口](../decisions/0002-shared-host-interface.md)、[ADR-0004 Workspace 分层](../decisions/0004-workspace-crate-boundaries.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

> 历史文档：v0 契约已在 I9 冻结为协议 v1，当前契约见 [0010](0010-host-protocol-v1.md)。以下内容仅保留 v0 建立时的设计记录。

本文档记录 `agent-protocol` crate 中已落地的 v0 契约。v0 在 I0 建立，随后在各迭代中按需扩展并保持夹具测试；协议 v1 在 I9 冻结。除 `HostReady` 与会话/状态视图外，I0 尚未实现大多数命令的业务行为。

## 1. 边界与约束

- `agent-protocol` 只包含可序列化的数据契约，只依赖 `serde`；不依赖 Tokio、Reqwest、Windows API 或 UI 库。
- 事件携带**面向展示的结构化视图数据**。SSE 解析、Tool Call 组装、工具结果 JSON、Todo 提取、基线/diff 计算都在 Host 完成，客户端不重复解析原始协议。
- 字段演进必须同步更新本文档与 `agent-protocol/tests/roundtrip.rs`。
- 命令和事件均为内部标签枚举：JSON 形如 `{ "type": "shutdown" }`、`{ "type": "host_ready", "host": { ... } }`。

## 2. 传输与 Channel 骨架

- 客户端 → Host：有界 Tokio `mpsc` 命令通道，容量 `64`（`fulcrum_host::host::COMMAND_CHANNEL_CAPACITY`）。
- Host → 客户端：有界 Tokio `mpsc` 事件通道，容量 `1024`（`EVENT_CHANNEL_CAPACITY`）。
- Host 启动后的第一个事件必须是 `HostReady`，携带版本、项目根、模型名和上下文窗口；`Shutdown` 命令使 Host 任务退出并关闭事件通道。
- 高频事件 `assistant_delta`、`tool_output` 标记为可合并/可丢弃（`HostEvent::is_coalescible`）；其余状态事件不可丢失。背压与合并策略在 I6 落地。
- I0 的实现范围：`spawn_host` 发送 `HostReady`，处理 `Shutdown`，其他命令仅按 `kind()` 记录日志并忽略。Headless 客户端只支持 `quit` 与 stdin EOF。

## 3. 标识类型

所有 ID 都是透明序列化的字符串新类型，带 `Display` 与 `From<&str>`：

`SessionId`、`TurnId`、`RequestId`、`MessageId`、`ToolCallId`、`ApprovalId`、`DiffRequestId`。

客户端为提交输入、中断、重试、补全、新建会话生成 `RequestId`；Diff 请求使用 `DiffRequestId`；Tool Call 与审批分别使用独立 ID。Host 是输入接受、排队、Turn 状态和文件变化的唯一事实源。

## 4. 命令（`HostCommand`）

| `type` | 字段 | 语义 / 状态 |
|---|---|---|
| `submit_input` | `request_id`, `text`, `mode` | 提交输入。`mode` 为 `send_or_steer` 或 `queue`；I4/I6 实现 |
| `interrupt` | `request_id` | 中断当前 Turn；不把取消结果返还模型；I4/I6 |
| `resolve_approval` | `approval_id`, `decision` | `decision` 为 `confirm` 或 `cancel`；仅针对待处理审批；I4 |
| `retry` | `request_id`, `turn_id: Option` | 重试失败请求的语义（不重复追加用户消息）；I6 |
| `request_diff` | `request_id`（DiffRequestId）, `scope`, `file: Option` | `scope` 为 `last_turn` 或 `session_baseline`；I7 |
| `request_file_completions` | `request_id`, `query` | `@` 文件/行范围补全查询；I6/T6 |
| `new_session` | `request_id` | 请求清空当前内存会话并重置；I6 |
| `shutdown` | — | 请求 Host 退出；I0 已实现 |

`SubmitMode`：`send_or_steer`（空闲时开启 Turn，运行中尽快 steer）、`queue`（当前 Turn 结束后发送）。`ApprovalDecision`：`confirm` / `cancel`。`DiffScope`：`last_turn` / `session_baseline`。

## 5. 事件（`HostEvent`）

| `type` | 字段 | 说明 / 状态 |
|---|---|---|
| `host_ready` | `host: HostInfo` | 启动元数据：`version`、`cwd`、`model`、`context_window`；I0 已实现 |
| `input_accepted` | `request_id`, `mode` | Host 接受输入的回执，避免 Turn 结束竞态丢输入；I6 |
| `queued_inputs_updated` | `items: Vec<QueuedInputView>` | 待发送队列内容及数量；元素为 `request_id`、`text`；I6 |
| `session_title_updated` | `title: SessionTitleView` | `text: Option` + `status`：`pending` / `generating` / `ready`；I4/I6 |
| `session_reset` | `request_id` | 新建 Session 完成确认；I6 |
| `turn_started` | `session_id`, `turn_id` | Turn 开始；I4 |
| `assistant_started` | `session_id`, `turn_id`, `message_id` | 助手消息开始；I4 |
| `assistant_delta` | `session_id`, `turn_id`, `message_id`, `delta` | 仅文本增量，可合并；I4 |
| `assistant_finished` | `session_id`, `turn_id`, `message_id`, `reason`, `duration_ms`, `tokens_per_second: Option` | `reason`：`completed` / `interrupted` / `failed`；用于 Footer 计时与速度；I4/I6 |
| `tool_call_started` | `session_id`, `turn_id`, `tool_call_id`, `tool_name`, `summary` | 工具开始与标题行摘要；I4/I5 |
| `tool_output` | `tool_call_id`, `chunk` | 仅用于 `shell` 合并输出增量，可合并；I4 |
| `tool_finished` | `session_id`, `turn_id`, `result: ToolResultView` | 完整结构化结果；见 §6；I4/I5 |
| `context_updated` | `context: ContextView` | tokens、百分比、缓存、费用及来源；I4/I6 |
| `todo_updated` | `items: Vec<TodoItem>` | 从助手 Markdown Checklist 提取后的展示数据；I6 |
| `file_changes_updated` | `files: Vec<FileChangeView>` | 相对 Session 基线的文件列表；I7 |
| `approval_requested` | `request: ApprovalRequestView` | 仅 `shell` 破坏性命令；含 `command` 与命中 `reason`；I3/I4 |
| `approval_resolved` | `approval_id`, `decision` | 审批结果回执；I4 |
| `file_completions_updated` | `request_id`, `candidates: Vec<FileCompletionItem>`, `truncated` | `@` 补全结果；`FileCompletionItem { path, line_range: Option<LineRange> }` |
| `file_diff_ready` | `request_id`（DiffRequestId）, `diff: FileDiffView` | 结构化 Diff 响应；I7 |
| `file_diff_failed` | `request_id`, `error: RequestErrorView` | Diff 请求失败；`RequestErrorView { message, retryable }`；I7 |
| `turn_cancelled` | `session_id`, `turn_id` | 用户中断后的即时状态事件；I4/I6 |
| `completed` | `session_id`, `turn_id`, `status` | 终止状态：`completed` / `cancelled` / `failed` / `max_iterations`；I4 |
| `error` | `error: HostErrorView` | 错误类别、是否可重试、脱敏后的消息与可选详情；I4 起 |

`ErrorCategory`：`config`、`auth`、`rate_limit`、`network`、`protocol`、`context_length_exceeded`、`internal`。

## 6. 结构化视图

### Context 与状态

- `ContextView { tokens, used_percent: Option<f64>, source, context_window, cached_tokens: Option<u64>, cost_usd: Option<f64> }`。
  - `source` 为 `reported`（模型接口返回的真实 Usage）或 `estimated`（本地估算）。
  - 只有 `reported` 才允许展示百分比；`estimated` 时 `used_percent` 必须为 `None`，客户端显示 `≈` 估算标记。
  - 没有价格配置时不伪造费用，`cost_usd` 为 `None`。
- `TodoItem { text, status }`，`status`：`pending` / `in_progress` / `completed` / `cancelled`；仅展示，不代表执行事实。
- `FileChangeView { path, status, added_lines, removed_lines }`，`status`：`added` / `modified` / `deleted`。
- `ApprovalRequestView { approval_id, session_id, turn_id, tool_call_id, command, reason }`。

### 文件补全与 Diff

- `LineRange { start, end }`，`FileCompletionItem { path, line_range: Option<LineRange> }`。
- `FileDiffView { path, old_path: Option, status, added_lines, removed_lines, binary, too_large, hunks, notice: Option }`。
  - `hunks: Vec<DiffHunk>`；`DiffHunk { header, old_start, old_lines, new_start, new_lines, lines }`。
  - `DiffLine { kind, old_line: Option<u32>, new_line: Option<u32>, content }`，`kind`：`context` / `added` / `removed` / `no_newline`。
  - 二进制或超大文件不填充 hunks，以 `binary` / `too_large` / `notice` 表达摘要。

### 工具结果

- `ToolName`：`read` / `glob` / `grep` / `edit` / `write` / `patch` / `shell`。
- `ToolResultView { tool_call_id, tool_name, status, duration_ms, summary, stats: ToolStats, body: ToolResultBody, error: Option<String> }`。
  - `status`：`success` / `error` / `cancelled` / `timed_out`。
  - `ToolStats { added_lines, removed_lines, file_count, match_count, exit_code, truncated, timed_out }` 供标题行统计展示；`truncated` 可与成功/超时状态并存。
  - `ToolResultBody` 按工具类型提供结构化正文：
    - `read { content, line_range: Option<LineRange> }`
    - `glob { paths: Vec<String> }`
    - `grep { matches: Vec<GrepMatchView> }`，`GrepMatchView { path, line, preview }`
    - `diff { files: Vec<FileDiffView> }`（`edit`；I4 之前 `edit`/`write` 暂用 `text { content }`）
    - `text { content: String }`（尚无专用富视图的工具正文，I4 Headless 与 Tool Block 可显示）
    - `write { path, outcome, lines, preview }`，`outcome`：`created` / `overwritten`
    - `patch { files: Vec<PatchFileOutcome> }`，`PatchFileOutcome { path, old_path: Option, operation, added_lines, removed_lines, diff: Option<FileDiffView> }`，`operation`：`added` / `updated` / `deleted` / `moved`
    - `shell { exit_code: Option<i32>, output, timed_out, truncated, wall_time_seconds: f64 }`
    - `empty`（失败或占位）
  - 工具失败通过 `status` / `error` 表达，不产生独立协议错误；对应 tool error 仍回填给模型。

## 7. 行为约定与演进

- **Turn 关联：** 除全局/请求响应事件外，事件携带 `session_id` 与（适用时）`turn_id`；工具事件使用 `tool_call_id` 关联开始、增量与结束。
- **错误安全：** `Error`、`RequestErrorView`、`HostErrorView.details` 不得包含 API Key、Authorization 或未脱敏的原始错误体；日志只记录事件/命令的 `kind()`，不记录文本载荷。
- **扩展规则：** v0 阶段新增字段或变体时同步更新本文档、协议代码与 JSON 夹具测试；不兼容修改优先以新增变体/字段完成。I9 冻结 v1 后按版本管理。
- **非目标：** 本契约不暴露原始 SSE、工具参数原文、消息历史内部结构或 Git patch 文本；不包含 UI 本地状态（焦点、滚动、对话框、主题、键位）。

## 8. 验证

- `agent-protocol/tests/roundtrip.rs`：所有命令与事件变体的 JSON 往返、标签格式、`kind()` 与 `is_coalescible` 分类。
- `fulcrum-host`：`spawn_host` 首事件为 `HostReady`、`Shutdown` 退出、未实现命令不导致 Host 退出、Channel 容量为有界常量。
- `fulc/tests/headless_smoke.rs`：Headless 启动收到 `HostReady` 后打印安全摘要，并支持 `quit` / EOF 退出。
