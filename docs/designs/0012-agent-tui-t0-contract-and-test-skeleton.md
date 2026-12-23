# agent-tui T0 契约消费与测试骨架

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0012  
> 最后更新：2026-12-23  
> 关联：[Host 命令/事件契约 v1](0010-host-protocol-v1.md)、[TUI 设计方案](../specs/tui_design.md)、[TUI 开发计划](../plans/tui/tui-development-plan.md)

## 1. 背景

后端 I0–I9、协议 v1 与 11 个 v1 事件夹具已经冻结。TUI 阶段需要先建立独立的 `agent-tui` crate 与可重复的契约测试驱动，确认协议事件可以被 UI 状态无歧义消费，再进入终端、主题与布局实现。

## 2. 目标与非目标

- 目标：建立只依赖 `agent-protocol` 与 UI/测试库的 `agent-tui`；消费协议 v1 的全部命令/事件视图；提供可注入时钟、脚本化 Host 驱动、TestBackend 首张快照与 `cargo test -p agent-tui` 门禁。
- 非目标：终端 raw mode、alternate screen、主题解析、完整布局、PromptEditor、Markdown/Tool Block 渲染与正式 `fulc` 入口（T1 及以后）。

## 3. 方案

`crates/agent-tui` 模块划分：

| 模块 | 职责 |
|---|---|
| `model.rs` | 视图状态 `UiState`、Transcript 条目、Tool/Assistant 状态、Diff/Completion/审批等视图类型与 `UiError` |
| `reducer.rs` | `apply_event(&mut UiState, HostEvent, &dyn Clock)` 纯归约；覆盖 `HostEvent` 全部 v1 变体 |
| `action.rs` | `UiAction` 到 `HostCommand` 映射与确定性 `RequestIds` |
| `clock.rs` | `Clock` trait、`SystemClock`、测试用可推进 `ManualClock` |
| `testing.rs` | v1 夹具加载、`ScriptedHarness`、`ScriptStep` 与脚本运行结果 |
| `view.rs` | T0 最小无颜色文本渲染探针，用 `ratatui::TestBackend` 生成稳定快照 |

状态归属遵守 ADR-0002：TUI 不保存第二套历史/队列/Turn/文件追踪语义，所有状态均由 Host 事件归约得到；`SessionReset` 清空本地会话视图但保留 `HostInfo`。

关键行为：

- `HostReady` 校验 `PROTOCOL_VERSION`，不匹配返回 `UiError::ProtocolVersionMismatch` 并拒绝继续启动。
- `AssistantStarted`/`AssistantDelta`/`AssistantFinished` 维护流式文本与完成状态；`ToolCallStarted`/`ToolOutput`/`ToolFinished` 维护工具条目，`ToolFinished` 的最终结果覆盖流式输出。
- `ContextUpdated` 仅在 `source = reported` 时展示百分比；`estimated` 不展示百分比。
- `Retry`、审批、Diff、补全、新建会话和退出动作生成确定性请求 ID（`tui-req-*`、`tui-diff-*`）；`Retry` 与本地非提交动作不追加用户消息。
- 当前协议映射以 `HostCommand::RequestDiff` 与 `HostEvent::FileDiffReady`/`FileDiffFailed` 为准（TUI 规范中旧称 `FileDiffRequested` 不作为协议事件）。

## 4. 接口与数据流

```text
HostEvent --apply_event--> UiState --snapshot_lines/render_snapshot--> TestBackend 快照
UiAction --to_command--> HostCommand（脚本化 Host 记录命令顺序）
```

夹具直接读取 `crates/agent-protocol/tests/fixtures/v1/*.json`，不在 TUI 内复制协议定义。

## 5. 备选方案与取舍

| 方案 | 优点 | 缺点 | 结论 |
|---|---|---|---|
| T0 直接接真实 Host/终端 | 早期验证集成 | 无法稳定快照，依赖环境与密钥 | 不采用；按计划用脚本化 Host |
| 在 TUI 内解析原始事件或 SSE | 字段自足 | 违反 ADR-0002，形成第二套语义 | 不采用 |
| `ratatui 0.30` | 最新 API | MSRV 1.88，高于 workspace 的 1.85 | 暂用 `ratatui 0.29`，后续统一升级再评估 |

## 6. 影响与风险

- 新增 `ratatui 0.29` 依赖树；T1 可复用其 `crossterm` 后端。
- T0 渲染探针只输出纯文本，不代表最终布局；T1 引入主题后组件仍需遵守语义 token，不得硬编码颜色。
- 协议 v1 的全部夹具已由 TUI 归约测试覆盖；发现字段缺口时仍应修改协议/Host 测试，不在 TUI 内绕过。

## 7. 验证方式

- `cargo test -p agent-tui`：10 个契约测试，覆盖协议版本校验、全部 11 个 v1 夹具归约、所有 `UiAction` 命令映射与确定性 ID、重试不追加用户消息、SessionReset 清理、ToolFinished 覆盖流式输出、估算 Context 无百分比、Diff 失败/补全截断、脚本化启动→事件→动作→退出与首张快照。
- 质量门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

## 8. 开放问题

- 无阻塞缺口；T1 需补充真实终端初始化/恢复、主题 token 与布局测试。

## 9. 关联文档

- `docs/designs/0010-host-protocol-v1.md`
- `docs/designs/0011-i9-acceptance-report.md`
- `docs/specs/tui_design.md`
- `docs/plans/tui/tui-development-plan.md`
