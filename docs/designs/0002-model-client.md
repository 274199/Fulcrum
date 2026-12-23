# Model Client 与 SSE 流式解析

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0002  
> 最后更新：2026-12-23  
> 关联：[产品设计文档 §6.1、§6.3](../specs/fulcrum_product_design_v0.4.md)、[ADR-0004 Workspace 分层](../decisions/0004-workspace-crate-boundaries.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

本文档记录 I1 落地的模型传输层设计。该层只负责发送 Chat Completions 请求、解析 SSE 与组装流式响应；不持有会话历史、不执行工具、不实现 Turn 状态机。

## 1. 模块边界

`crates/fulcrum-host/src/model/`：

| 文件 | 职责 |
|---|---|
| `types.rs` | `ChatMessage`、`ToolDefinition`、`ModelRequest`、`ModelResponse`、`ModelUsage`、`ModelToolCall`、`ModelStreamEvent` |
| `sse.rs` | 增量 SSE 解析器 `SseParser`：字节块 → `SseEvent { data }` |
| `chunk.rs` | OpenAI chunk 解析 `ChatChunkDecoder` 与响应收集 `ResponseAccumulator` |
| `client.rs` | `ModelClient`：HTTP 请求、重试、超时、取消、`ModelStream` |
| `error.rs` | `ModelError` |

不引入多 Provider 抽象；只支持 OpenAI Chat Completions 兼容接口。原始 SSE、Tool Call 分片和 Usage 在 `fulcrum-host` 内解析，不进入 UI 协议。

## 2. 请求契约

`ModelClient` 通过 `from_config(&ModelConfig, options)` 或 `new(base_url, api_key, model, options)` 创建，持有 endpoint、API Key、模型名和客户端选项。

- Endpoint：保留 `base_url` 的路径前缀，追加 `/chat/completions`。例如 `https://api.example.com/v1` → `https://api.example.com/v1/chat/completions`。
- `base_url` 必须是 `http://` 或 `https://`，不得包含用户名/密码、查询串或片段。
- 请求头：`Authorization: Bearer <key>`、`Content-Type: application/json`、`Accept: text/event-stream`。
- 自动重定向禁用，非 2xx 一律按错误处理。
- 请求体固定包含 `stream: true` 与 `stream_options: { include_usage: true }`；`tools` 仅在非空时发送。
- 消息格式对齐 OpenAI Chat Completions：`system` / `user` / `assistant` / `tool`；assistant 消息可同时带 `content` 与 `tool_calls`（`type: "function"`）。

## 3. 流事件与组装

`ModelClient::start_stream(&ModelRequest, CancellationToken) -> Result<ModelStream, ModelError>` 在状态检查与重试完成后返回流对象。`ModelStream::next_event` 依次产出：

- `TextDelta(String)`：`choices[].delta.content` 的非空增量。
- `ToolCallDelta { index, id?, name?, arguments? }`：按 `index` 归并的 Tool Call 分片。
- `Usage(ModelUsage)`：Usage chunk（通常 `choices` 为空）。
- `Finished { finish_reason }`：收到 `[DONE]` 时发出，`finish_reason` 为此前最后一个非空值。

收到 `Finished` 后再次调用 `next_event` 返回 `None`。`ModelStream::collect_response`（内部使用 `ResponseAccumulator`）按 `index` 排序组装 `ModelResponse { text, tool_calls, usage, finish_reason }`。

约束：

- `id`、`name`、`arguments` 都可能跨多个 chunk，按出现顺序追加，不假设只在第一片出现。
- Tool Call 缺少 `name` 或 `arguments` 无法解析时不在此执行，由 I4 Agent Loop 按契约返回 tool error。
- `reasoning_content`、`role`、`service_tier` 等未知/扩展字段忽略，不展示 Thinking。
- 流中途出错（协议或网络）时 `collect_response` 返回错误，不返回半成品 `ModelResponse`。

## 4. SSE 解析规则

`SseParser` 是纯状态机，接受任意字节分块：

- 支持 `\n`、`\r\n`、`\r` 行结束符；CRLF 被拆到两个 chunk 时不会产生多余空行。
- 仅保留 `data` 字段；忽略以 `:` 开头的注释行及 `event` / `id` / `retry` 字段。
- 多行 `data:` 用 `\n` 拼接；去掉冒号后的单个前导空格。
- 空行分发事件；没有 `data` 的空事件忽略。
- 非法 UTF-8 行返回 `Protocol` 错误。
- 流结束时未以空行完成的事件丢弃（符合 SSE 规范）。
- `[DONE]` 只在 `ModelStream` 层解释；之后的数据忽略。
- 流在 `[DONE]` 前 EOF 或读取错误返回 `Network` 错误。

## 5. 超时、重试与错误分类

默认 `ModelClientOptions`：

- `timeouts.connect = 10s`（reqwest 连接超时）
- `timeouts.idle = 90s`（等待响应头与每次读取响应体的空闲超时；收到数据后重置，不是总时长）
- `retry.max_retries = 2`（初次尝试外最多重试 2 次，共 3 次）
- `retry.base_delay = 500ms`（指数退避：第 1 次重试 500ms，第 2 次 1s）

重试规则：

- 仅 HTTP `429` 与 `5xx` 在收到响应头后、流开始前重试。
- 延迟优先取 `Retry-After`（秒数或 HTTP-date，过去时间按 0 处理）；缺失或无法解析时使用指数退避。
- 重试等待可被取消令牌中断。
- `200` 开始流式返回后不再自动重试；中途断流或协议错误直接返回错误，交由上层结束 Turn 并丢弃未完成响应。

`ModelError` 分类：

| 情况 | `ModelError` | 未来映射到协议 `ErrorCategory`（I4） |
|---|---|---|
| 构造/URL/选项错误 | `Configuration` | `config` |
| `401` / `403` | `Auth { status, message }` | `auth` |
| `429` 重试耗尽 | `RateLimit { status, message }` | `rate_limit` |
| 其他 `4xx` | `Request { status, message }` | `protocol`（请求错误） |
| `5xx` 重试耗尽 | `Server { status, message }` | `internal`（服务端失败） |
| 错误码/类型为 `context_length_exceeded` 或消息命中已知最大上下文提示（如 `Input exceeds the context limit`） | `ContextLengthExceeded { message }` | `context_length_exceeded` |
| 连接失败、超时、流中断 | `Network(String)` | `network` |
| JSON/chunk/SSE 格式错误 | `Protocol(String)` | `protocol` |
| 取消令牌触发 | `Cancelled` | 不作为错误展示；由 Turn 取消路径处理 |

错误响应体最多读取 8 KiB；优先取 JSON `error.message`，否则使用截断后的原始响应体；最终消息截断到 2000 字符并脱敏 API Key。错误消息不包含请求头。

## 6. 取消与安全

- `start_stream` 在请求前、发送中、响应头等待、重试延迟、错误体读取与每次流读取中响应 `CancellationToken`，返回 `ModelError::Cancelled`。
- 预取消的令牌不会发起请求。
- `ModelClient` 自定义 `Debug` 省略 API Key；`SecretString` 继续负责格式化脱敏。
- 服务端错误消息即使回显 API Key，也会在进入 `ModelError` 前替换为 `[REDACTED]`。

## 7. 验证

- 单元测试：`model::sse::tests`（chunk 边界、CRLF、注释、多行 data、UTF-8 拆分、EOF 丢弃）、`model::chunk::tests`（文本、混合 Tool Call、交错分片、Usage、未知字段、错误）、`model::client::tests`（endpoint、Debug 脱敏、错误分类、Retry-After）。
- 集成测试：`tests/model_client.rs`（wiremock 校验请求体/头，文本与 Tool Call 组装，429/5xx 重试与耗尽，401/400/上下文超限，取消重试延迟，畸形 JSON，`[DONE]` 前 EOF）；`tests/model_timing.rs`（本地原始 TCP 服务验证响应头空闲超时、chunk 间空闲超时、每 chunk 重置计时、流中取消、预取消）。
- 手工冒烟：`tests/real_model_smoke.rs` 标记 `#[ignore]`，需要真实配置与 `FULCRUM_API_KEY`：

```powershell
cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture
```

## 8. 当前不在本设计内

Agent Loop、工具注册与执行、Turn 历史事务、`fulc-headless` 交互式模型对话、Headless 协议事件映射。模型客户端只暴露流事件与完整响应，由 I4 决定如何把它们映射为 Host 事件。
