# Agent Loop、Host Actor 与 Headless 纵向切片（I4）

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0005  
> 最后更新：2026-12-20  
> 关联：[产品设计文档 §5、§6.4、§6.5、§8、§13](../specs/fulcrum_product_design_v0.4.md)、[ADR-0001](../decisions/0001-backend-first.md)、[ADR-0002](../decisions/0002-shared-host-interface.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

本文档记录 I4 落地的最小可运行 Agent：System Prompt 与环境上下文、Agent Loop、Turn 历史事务、Host Actor 的审批/取消通路，以及使用同一命令/事件接口的 Headless 开发客户端。`glob`/`grep`/`patch` 在 I5 补齐；steer/queue/retry/NewSession 等控制语义在 I6 完成。

## 1. 模块

| 文件 | 职责 |
|---|---|
| `crates/fulcrum-host/src/prompt.rs` | 内置 `SYSTEM_PROMPT` 常量；每轮生成运行环境段与项目约定文件注入 |
| `crates/fulcrum-host/src/agent.rs` | Agent Loop：模型迭代、流式文本、工具调用、历史事务、取消、错误映射、协议事件 |
| `crates/fulcrum-host/src/host.rs` | Host Actor：命令 Channel、事件 Channel、Turn 任务、内部审批请求、Interrupt/Shutdown |
| `crates/fulc/src/headless.rs` | 临时 Headless 客户端：Host 启动前预检、事件渲染、输入/审批/中断处理 |

## 2. System Prompt 与运行环境段

- `prompt::SYSTEM_PROMPT` 是产品设计 §5.2 的稳定文本，不包含任何动态状态。
- 每个 Turn 开始时 `build_system_prompt(project_root, runtime)` 生成：

```text
<SYSTEM_PROMPT>

## Environment
- cwd: <friendly path>
- os: <os> (<arch>)
- shell: Git Bash at <path> (<version first line>) | Git Bash unavailable (<reason>)
- git: repository (branch: <branch>) | repository (detached HEAD) | repository (branch unavailable) | not a git repository

## Project instructions (<FULCRUM.md | AGENTS.md>)
<content>
```

- `FULCRUM.md` 与 `AGENTS.md` 同时存在时只注入 `FULCRUM.md`；内容超过 32 KiB 时按 UTF-8 字符边界截断并追加 `[truncated to 32 KiB]`；两者都不存在时省略该段。
- 环境信息每轮重新生成，不写回 `SYSTEM_PROMPT` 常量，也不作为历史消息保存；每次模型请求临时作为第一条 `system` 消息加入。
- `git` 信息通过 `.git` 存在性与 `git -C <project> branch --show-current` 获取；失败时降级为不可用说明。

## 3. Agent Loop

`agent::run_turn` 在一个独立 Tokio 任务中执行一次用户 Turn：

1. 构造 `ModelRequest`：`[system_prompt_with_environment, ...history]` + `ToolRegistry::definitions()`。
2. 调用 `ModelClient::start_stream`，成功后发送 `AssistantStarted`。
3. 消费 `ModelStream`：`TextDelta` 实时发送 `AssistantDelta` 并送入 `ResponseAccumulator`；`ToolCallDelta`/`Usage` 只进入组装器。
4. 流结束后发送 `ContextUpdated`（Usage 有值时 `reported`，缺失时 `estimated`）：
   - `reported`：`tokens = usage.total_tokens`（为 0 时取 prompt+completion），`used_percent = tokens / context_window × 100`，`cached_tokens` 来自接口，`cost_usd = None`。
   - `estimated`：对 system prompt、历史 JSON 与当前响应字节数做 `bytes / 4` 粗略估算，`used_percent = None`，界面必须显示 `≈` / `(est.)`，不显示百分比。
5. 无 Tool Call：提交纯文本 assistant 消息，发送 `AssistantFinished(Completed)`，以 `Completed` 结束。
6. 有 Tool Call：
   - 归一化空 `id` 为 `<turn>-call<N>`，保证 assistant 消息中的 id 与 `tool` 消息的 `tool_call_id` 一致。
   - 串行执行每个 Tool Call。文件名/参数解析在调用 Registry 之前完成：
     - 缺工具名、缺 arguments、arguments 非 JSON：不执行，生成 `invalid arguments for tool "<name>": ...` tool error；
     - 未知工具名：不执行，生成 `unknown tool: <name>` tool error；由于协议 `ToolName` 只有 7 个合法变体，未知工具不发送 `ToolCallStarted`/`ToolFinished` 事件；
     - 已知工具参数非法由 Registry 返回带 `invalid arguments...` 的 `ToolResult::Error`，仍发送工具事件；
     - 工具失败/非零退出码/权限拒绝作为 tool 结果回填并继续 Turn。
   - 每个工具执行使用带运行时配置的 `ToolContext`，并挂载 `ApprovalBridge`：审批请求经内部 Channel 交给 Host Actor，由 Host 发送 `ApprovalRequested` 并等待客户端 `ResolveApproval`。
   - 每个已知工具发送 `ToolCallStarted` / `ToolFinished`；`summary` 对 shell 为 `$ <command>`，对文件工具为路径，限长 200 字符；`ToolResultView` 映射：
     - `shell`：解析工具返回的 JSON，填充 `ToolStats { exit_code, timed_out, truncated }` 与 `ToolResultBody::Shell`，`error` 透传；解析失败退化为 `Text`；
     - `read` 成功：`ToolResultBody::Read { content, line_range: None }`；
     - 其他成功（目前 `edit`/`write`）：`ToolResultBody::Text { content }`（富视图在 File Tracker/TUI 迭代补充）；
     - 失败/取消/超时：`ToolResultBody::Empty` + `error`，同时保留 `stats`（shell）。
7. 工具全部完成后把 `assistant(tool_calls) + 所有 tool 消息` 作为一组提交历史，发送 `AssistantFinished(Completed)`，进入下一轮模型请求。
8. 达到 `max_iterations` 且模型仍返回 Tool Call 时：执行并提交该轮工具组后停止，不再请求模型，发送 `Completed(MaxIterations)`。
9. 循环结束后统一发送 `Completed { status }` 并返回 `TurnFinished { history, status }`。

### 历史事务与取消/失败

- 用户消息在 Turn 开始时加入历史。
- 一轮模型响应中的 assistant 文本 + tool_calls 与对应全部 tool 结果**成组提交**：只有整轮工具全部完成（或达到迭代上限）才 `history.push(assistant); history.extend(tool_messages)`。
- 取消或失败时：
  - 流式阶段取消/失败：不提交未完成的 assistant 消息；若 `AssistantStarted` 已发送，则发送 `AssistantFinished(Interrupted | Failed)`；取消发送 `TurnCancelled`，两者最终都发送 `Completed`。
  - 工具阶段取消：当前工具（若为已知工具）发送 `ToolFinished(Cancelled)`，未执行的后续 Tool Call 不发送事件；整轮 assistant + 部分 tool 结果全部丢弃，发送 `AssistantFinished(Interrupted)`、`TurnCancelled`、`Completed(Cancelled)`。之前已提交的历史轮次保留。
  - 模型错误（鉴权/限流/网络/协议/上下文超限等）：发送 `Error`；若流已开始，先发送 `AssistantFinished(Failed)`；发送 `Completed(Failed)`；不提交当前未完成轮次。
- 取消通过 `CancellationToken` 传递到 Model Client、工具 Context、Shell Job Object；取消后不再请求下一轮模型。
- `Error` 映射：`Configuration→config`、`Auth→auth`、`RateLimit→rate_limit`（可重试）、`Request→protocol`、`Server→internal`（可重试）、`Network→network`（可重试）、`Protocol→protocol`；`ContextLengthExceeded→context_length_exceeded`，消息固定为“上下文已满，请新建会话或缩小任务范围”，原始接口消息放入 `details`。

## 4. Host Actor

`spawn_host(HostSettings)` 启动一个 Tokio 任务，持有命令接收端、事件发送端、内部审批 Channel（容量 8）与 Turn 完成 Channel（容量 1）。`HostSettings` 包含项目根、版本、模型名、上下文窗口、已构造的 `Arc<ModelClient>`、`AgentConfig`、`RuntimeConfig`、`ToolsConfig`；`HostReady` 由这些字段生成。

命令处理（I4）：

- `SubmitInput`：仅空闲时接受；空输入返回 `Error(config)` 不启动 Turn；运行中收到时记录警告并忽略（steer/queue 属于 I6）。接受后发送 `InputAccepted`；首次输入派生会话标题（首条非空行，最多 60 字符，不额外调用模型）并发送 `SessionTitleUpdated(Ready)`；加入用户消息、分配 `turn-N`、发送 `TurnStarted`，派生 Turn 任务。
- `Interrupt`：取消当前 Turn 的令牌并清除待处理审批。
- `ResolveApproval`：只接受当前 `pending_approval` 的 ID；先发送 `ApprovalResolved`，再把决定经 oneshot 回复给等待中的工具。
- `Shutdown`：空闲时退出；运行中先取消 Turn，等待 `TurnFinished` 后退出（退出前丢弃待处理审批）。
- 其他命令（`Retry`/`NewSession`/`RequestDiff`/`RequestFileCompletions`）：仅记录 `kind()` 警告，不中断 Host。

内部通路：

- Agent Loop 的 `ApprovalBridge` 通过内部 Channel 发送 `InternalApprovalRequest { session_id, turn_id, tool_call_id, prompt, reply }`；
- Host Actor 分配 `approval-N`，发送 `ApprovalRequested { approval_id, session_id, turn_id, tool_call_id, command, reason }`，保存 reply；若 Turn 已取消则直接回复 `Denied`；
- 客户端断开或命令 Channel 关闭时取消当前 Turn 并退出任务；Turn 完成消息携带最终历史覆盖 Host 的 `history`。

## 5. Headless 开发客户端

启动顺序（`fulc-headless --config ... --cwd ...`）：

1. 加载/校验配置（I0）；
2. 预检 Git Bash（`discover_git_bash`）；失败则在 `HostReady` 前报错退出；
3. 构造 `ModelClient`；失败则报错退出；
4. `spawn_host`，等待并打印 `HostReady` 摘要；
5. 进入事件/输入循环。

行为：

- 普通行：空闲时提交 `SubmitInput(SendOrSteer)`；运行中不排队，提示 `[busy] ... Use Ctrl+C to interrupt it.`；`quit`/`exit`/`/quit`/stdin EOF 发送 `Shutdown`；`Ctrl+C` 空闲时退出、运行中发送 `Interrupt`。
- 审批：收到 `ApprovalRequested` 后打印原因、命令与提示，并把后续第一行输入作为回复——`y`/`yes`（不区分大小写）确认，其余取消；收到 `ApprovalResolved` 清除待审批状态。
- 输出事件渲染：
  - `AssistantDelta` 原始流式输出，`AssistantFinished` 结束当前行并打印耗时/速度；
  - `ToolCallStarted` 打印 `[tool] <name>: <summary>`；`ToolFinished` 打印 `[tool done] <name>: <status>` 及退出码/截断/错误；成功结果（含 shell 输出与非 shell 文本）打印最多 20 行、2000 字符预览；
  - `ContextUpdated` 对 `reported` 打印 tokens/百分比/cached，对 `estimated` 打印 `[context] ≈ N tokens (est.)`；
  - `Error` 打印分类与详情；`Completed` 打印状态并清除运行态；`TurnCancelled` 打印取消。
- Headless 仅用于开发/验收，TUI 完成后移除或隐藏；它不实现自己的 Agent Loop，全部通过 Host 命令/事件工作。

## 6. 验证

- `prompt::tests`：System Prompt 文本形态、环境段、FULCRUM.md 优先、AGENTS.md 回退、缺失省略、32 KiB UTF-8 安全截断。
- `tests/agent_loop.rs`（10 个）：纯文本 Turn 事件顺序与真实 Usage 百分比；无 Usage 的估算上下文且无百分比；`read` 工具调用后的第二轮请求历史与 `tool` 结果；非法 JSON 参数与未知工具作为 tool error 且 Turn 继续；`max_iterations=1` 提交工具轮后以 `MaxIterations` 结束且不再请求模型；Shell 运行中取消后历史丢弃未完成轮次、后续 Turn 历史合法；破坏性 Shell 命令确认后执行并继续；取消后返回 `permission denied by user` 并继续；401 与上下文超限的错误分类与失败结束；多轮 Turn 的历史持久化与 `FULCRUM.md` 注入。
- `fulc/tests/headless_smoke.rs`：保留启动摘要、退出、EOF、相对 cwd、配置错误、API Key 不泄漏、帮助/版本及 Git Bash 预检失败测试。
- `fulc/tests/headless_e2e.rs`（2 个）：真实子进程 + 本地 mock 模型服务器完成“提示 → 流式回复 → 完成 → quit”；破坏性 Shell 命令经 Headless 审批提示输入 `y` 后执行并继续。
- 质量门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

## 7. 当前限制与后续

- **ToolOutput 流式事件尚未接入**：Shell 工具目前只在完成后通过 `ToolFinished` 返回采集输出，Headless 在完成后预览输出；`ToolOutput` 增量事件与 30–60ms 合并留待 I6/后续实现。
- **控制语义**：运行中 `SubmitInput` 的 steer/queue、失败重试、`NewSession`、retry、Diff/补全请求尚未实现（I6/I7）。
- **工具集**：当前注册 `read`/`edit`/`write`/`shell`；`glob`/`grep`/`patch` 在 I5 加入。System Prompt 常量按规范始终声明 7 个工具，模型请求中的 `tools` 数组只包含当前已注册工具。
- **富工具视图**：`edit`/`write` 暂用 `ToolResultBody::Text`，未知工具不产生协议工具事件；File Tracker 与完整 Diff 视图在 I7 完成。
- **审批等待**：Host 只保留一个待处理审批；同一轮工具串行执行，因此不会并发出现多个审批请求。
- **上下文估算**：`estimated` 只是字节/4 的粗估，不能当作真实 Usage；不自动压缩/摘要，上下文超限由模型接口错误触发失败提示。
