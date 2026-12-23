# agent-tui T2 纵向切片：Home → Session → 流式回复

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0014  
> 最后更新：2026-12-23  
> 关联：[TUI 设计方案](../specs/tui_design.md)、[TUI 开发计划](../plans/tui/tui-development-plan.md)、[agent-tui T1](0013-agent-tui-t1-terminal-theme-layout.md)

## 1. 背景

T1 已交付终端生命周期、内置主题、响应式布局与 Home/Session 静态骨架，但尚无输入状态机、Host 命令发送或流式回复展示。T2 打通第一条可运行的纵向切片：从 Home 提交任务进入 Session，消费真实 Host 事件流展示 User / 流式 Assistant 文本，支持运行中 steer、queue、Esc 中断与排队数量展示。

## 2. 目标与非目标

- 目标：基础单行 Prompt 输入与编辑；空输入不提交；运行中仍可编辑；提交后仅在 Host `InputAccepted` 时追加 User 消息，避免 Retry/queue/steer 重复；Home 首次 Turn 进入 Session；流式 Assistant 文本、完成 Footer、Prompt 状态区 spinner/耗时/排队数量；空闲/运行/leader 提示与 leader 超时；开发态 `fulc-tui` 入口接入真实 Host + crossterm 事件循环。
- 非目标：PromptEditor 完整能力（选区、换行、undo/redo、历史、粘贴 chip，T3）；Markdown 与工具块完整渲染（T4）；Sidebar 交互与 Diff Viewer（T5）；可配置键位、命令面板、`/` 与 `@` 补全（T6）；Permission 弹层与鼠标（T7）；正式 `fulc` 入口与 ConPTY 自动化（T8）。

## 3. 方案

### 3.1 模块与职责

| 模块 | 职责 |
|---|---|
| `agent-tui::prompt` | 基础单行 `PromptBuffer`：UTF-8 字符级插入/删除、左右/Home/End 移动、`take`/`clear`/`is_blank` |
| `agent-tui::app` | `TuiApp` 状态机：持有 `UiState` 与 `PromptBuffer`；`handle_key` 把按键转换为 `HostCommand`；`apply_event` 先做待确认提交映射再调用 T0 纯归约 |
| `agent-tui::view` | `ViewContext` 传入 Prompt 文本、leader 状态与可选当前时间；新增 `render_app_*_with_context`，现有 T1 API 保持默认上下文 |
| `fulc::tui` | T2 开发态运行时：加载配置、创建模型客户端与真实 `spawn_host`、进入 `TerminalGuard`、crossterm 输入线程 + tokio `select!` 主循环、退出恢复并关闭 Host |
| `fulc-tui` bin | 临时 TUI 开发入口，复用 `args` 解析与 `tui::run`；正式入口仍留待 T8 |

### 3.2 输入与命令映射

- 普通字符、Backspace/Delete、方向键与 Home/End 直接编辑 `PromptBuffer`，不产生 Host 命令；运行中编辑不受限制。
- `Enter`：空/纯空白不提交；非空清空 Prompt 并发送 `SubmitInput { mode: SendOrSteer }`。Host 在有活动 Turn 时把它作为 steer，否则启动新 Turn。
- `Ctrl+X` 后 `Enter`：仅当存在活动 Turn 且 Prompt 非空时发送 `SubmitInput { mode: Queue }`；空闲或空输入不发送队列命令并保留 Prompt。
- `Ctrl+X` 后 `q`：发送 `Shutdown` 并标记退出；leader 状态 2000ms 超时后自动清除。
- `Esc`：运行中发送 `Interrupt` 且保留当前 Prompt 草稿；空闲时清空 Prompt。
- `Ctrl+C`：清空当前 Prompt；退出由 `Ctrl+X q` 或 Host 事件流结束触发。
- 本地不在 `Enter` 时立即写入 User 消息；`TuiApp` 以 `RequestId → text` 保存待确认提交，仅在 `HostEvent::InputAccepted` 匹配时调用 `record_user_message` 并移除待确认项。这样 Retry、queue 延迟启动、Turn 结束竞态都不会产生重复或丢失的 User 条目；`SessionReset` 清空待确认表。

### 3.3 展示与状态

- `ViewContext` 携带 `prompt_text`、`leader_pending` 与 `now`；`render_app` / `render_app_snapshot` / `render_app_buffer` 保持原签名并委托默认上下文，避免破坏 T1 快照 API。
- Prompt 框显示当前输入或占位符；状态行在活动 Turn 时追加 braille spinner、`Working… <s>` 耗时，在队列非空时追加 `<n> queued`。
- 空闲 Hints 保持 T1 文案；运行中显示 `Enter steer · Ctrl+X Enter queue · Esc interrupt`（紧凑宽度省略 queue 提示）；leader pending 时显示 `Ctrl+X …`。
- Assistant 完成并收到 `AssistantFinished` 后，在文本下方展示 `agent · <model> · <s>`，有吞吐时追加 `tok/s`，中断时追加 `interrupted`。该展示使 T1 Session 快照中的 Assistant 区域新增 Footer 行，快照已同步更新。
- spinner 帧由活动 Turn 经过时间推导（100ms/帧，10 帧循环），测试使用固定时间点得到确定快照，不依赖后台定时器。

### 3.4 运行时与真实 Host

- `fulc-tui` 启动路径与 `fulc-headless` 一致：先加载配置、初始化日志脱敏、检查 Git Bash、构造 `ModelClient`、启动 `spawn_host` 并等待 `HostReady`，再进入终端 raw mode/alternate screen。
- 主循环同时监听 Host 事件、crossterm 按键/Resize 和 50ms tick；tick 用于刷新 leader 超时与运行中耗时/spinner，仅在需要时重绘。
- 退出时先停止输入线程并恢复终端，再等待 Host 优雅结束；异常路径由 `TerminalGuard` 与 panic hook 保证终端恢复。

## 4. 验证方式

- `cargo test -p agent-tui`：
  - `t2_vertical_slice`（6 个测试）：空/空白输入不提交、Enter 提交与 `InputAccepted` 后本地 User 记录、编辑键与运行中草稿保留、steer/queue/leader 超时/退出/Ctrl+C、Turn 结束竞态下 queued 输入不丢失、流式 Prompt 状态/Footer/leader 提示快照（`t2_streaming_120x40.snap`）。
  - T0/T1 既有 30 个测试与快照继续通过。
- `cargo test -p fulc --test tui_vertical_slice`（2 个真实 Host + wiremock 场景）：
  - 流式 Turn 中 Enter steer、Ctrl+X Enter queue，验证真实 Host 的三次模型请求顺序、User/Assistant transcript 与排队数量变化；
  - 运行中 Esc 中断取消当前 Turn，同时已排队输入保留并启动下一 Turn 完成；验证中断耗时、Cancelled/Completed 状态与消息不丢失。
- 手工验证：`cargo run -p fulc --bin fulc-tui -- --help` 可输出帮助；真实模型端到端交互与 Windows Terminal raw mode/ConPTY 仍按 T8 验收计划手工确认。
- 质量门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

## 5. 备选方案与取舍

| 方案 | 优点 | 缺点 | 结论 |
|---|---|---|---|
| 直接在 `fulc` 中驱动 ratatui 与 Host，不建 `TuiApp` | 文件少 | 无法对输入状态机与竞态做无终端测试 | 不采用；输入状态机保留在 `agent-tui`，可注入时间 |
| 本地 Enter 时立即追加 User 消息 | 简单 | Retry/queue 延迟确认与 Turn 结束竞态会导致重复或顺序错误 | 不采用；以 `InputAccepted` 为唯一确认点 |
| 用后台定时线程驱动 spinner | 直观 | 测试不确定，退出线程管理复杂 | 不采用；按经过时间推导帧并随主循环重绘 |
| 直接实现正式 `fulc` 入口 | 一步到位 | 仍缺多组件、命令面与 T8 验收，过早暴露不稳定入口 | 不采用；沿用 `fulc-headless` 模式增加临时 `fulc-tui` 开发入口 |

## 6. 影响与风险

- `agent-tui::view` 新增上下文 API；T1 默认调用不受影响，但 Assistant Footer 属于可见行为变化，相关快照已更新。
- `fulc` 新增对 `agent-tui`、`ratatui`、`crossterm` 的直接依赖，用于组合根运行时；`agent-tui` 仍不依赖 `fulcrum-host`。
- 运行中 Esc 中断后当前 Turn 草稿保留，排队输入由 Host 决定继续执行；UI 不自行丢弃或重放队列。
- 基础 `PromptBuffer` 仅支持单行与字符级编辑，长文本折行、IME 与选区留待 T3。
- 真实 Windows Terminal 交互（组合键、IME、resize、异常退出）尚未在自动化测试中覆盖，T8 补 PTY/ConPTY 与手工清单。

## 7. 关联文档

- `docs/specs/tui_design.md`
- `docs/plans/tui/tui-development-plan.md`
- `docs/designs/0012-agent-tui-t0-contract-and-test-skeleton.md`
- `docs/designs/0013-agent-tui-t1-terminal-theme-layout.md`
