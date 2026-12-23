# I9 验收与 TUI 交接记录

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0011  
> 最后更新：2026-12-23  
> 关联：[Host 命令/事件契约 v1](0010-host-protocol-v1.md)、[Model Client 与 SSE](0002-model-client.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

## 1. 环境

- 自动化验收日期：2026-12-22；真实模型手工验收日期：2026-12-23
- 平台：Windows x64，真实 Git Bash 可用
- 工具链：rustc / cargo 1.97.1
- 真实模型：`deepseek-v4.1-flash-1214`（本地 `config.toml` + `FULCRUM_API_KEY`）；真实模型连接冒烟与 §4 的 7 项手工场景均已通过。

## 2. 自动化验收结果

| 检查 | 结果 | 说明 |
|---|---|---|
| `cargo fmt --check` | 通过 | 全部 workspace 源码与测试 |
| `cargo clippy --all-targets -- -D warnings` | 通过 | 无 warning |
| `cargo test` | 通过 | 见下 |
| `cargo test -p fulcrum-host --test shell` | 通过（19 tests） | 真实 Git Bash、Job Object、取消/超时/大输出/进程树清理 |
| 夹具回放示例 | 通过 | `cargo run -p fulc --example replay_fixture -- crates/agent-protocol/tests/fixtures/v1/tool_shell.json` |

I9 新增/扩展覆盖：

- `agent-protocol`：协议 v1 版本字段、全部命令/事件往返、11 个 v1 夹具解析、Turn/工具配对不变量、7 工具覆盖与关键事件覆盖。
- `fulcrum-host`：
  - `shell` 输出通过 `ToolOutput` 在 `ToolFinished` 前流式发送；多字节 UTF-8 分块解码单测；
  - `RequestFileCompletions` 过滤、`.gitignore`/隐藏/默认目录、`#行范围`、上限与 `truncated` 集成测试；
  - Todo 从最近一条含 Checklist 的助手消息提取、无 Checklist 保留上一版、`NewSession` 清空；
  - 单 Session 内 7 个工具全部成功执行并完成文件修改与 shell 输出的端到端 Mock 场景。
- `fulc`：
  - Headless `/retry` 失败后重放且不重复追加用户消息的端到端测试；
  - 既有启动、审批、日志脱敏、EOF/quit 测试继续通过。

真实模型冒烟：`cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture` 通过（`FULCRUM_REAL_CONFIG` 指向本地 `config.toml`，模型返回 `pong`、`stop` 与真实 Usage）。

真实模型验收中发现并修复：模型接口返回的上下文超限消息为 `Input exceeds the context limit (1048568 tokens)`，原分类逻辑只识别 `context_length_exceeded` / `maximum context length` / `context length exceeded`，导致被归为 `protocol` 而不是 `context_length_exceeded`。已在 `model::client::is_context_length_exceeded` 增加 `context limit` 与 `exceeds the context` 匹配并补充单测，重跑场景 6 得到正确的 `context_length_exceeded` 提示。

## 3. 已完成的真实模型替身场景

真实模型不在场时，通过 `wiremock` 模拟模型协议，真实执行 Host、7 个工具、Git Bash、File Tracker 与事件流，覆盖：

- 纯文本与 Usage/Todo；
- `read`/`glob`/`grep`/`edit`/`write`/`patch`/`shell`；
- steer、queue、retry、中断、审批确认/取消、NewSession；
- 上下文超限、鉴权失败、工具错误继续、最大迭代；
- Diff 与文件变化刷新。

## 4. 本地真实模型验收结果（2026-12-23 完成）

在 Fulcrum 临时克隆（`config.toml` + 本机 `FULCRUM_API_KEY`）中通过 `fulc-headless` 执行全部 7 项，均通过：

1. **新功能开发**：读取 `agent-protocol` 代码，在 `src/lib.rs` 新增 `add_i32`、补充测试，运行 `cargo test -p agent-protocol`、`fmt` 与 `clippy` 后给出中文汇报。
2. **Bug 修复与失败测试定位**：在独立小 crate 中运行失败的 `factorial(0)` 测试，定位基例返回 0 的 bug，修复后测试通过并说明根因。
3. **小范围重构**：抽出私有平方和辅助函数，保留公开 API 与测试，测试、`fmt`、`clippy` 通过。
4. **长命令与大输出、取消与 `/retry`**：执行输出 50000 行并 `sleep 5` 的 shell 命令；Ctrl+C 后收到 `[turn] cancelled` 与 `[completed: cancelled]`；`/retry` 重放同一 Turn 后完成，输出被截断为上限但保留末尾 `line-50000`。
5. **破坏性 shell 拒绝**：`rm -rf .` 触发 `ApprovalRequested`，输入 `n` 后 `[approval] cancelled`、工具返回 `permission denied by user`，哨兵文件仍在，Turn 继续并完成。
6. **上下文超限提示与 `/new`**：发送约 120 万 token 输入触发 `[error:context_length_exceeded] 上下文已满，请新建会话或缩小任务范围` 与 `[completed: failed]`；`/new` 后新会话上下文从 2.4% 重新开始并成功回复 `pong`。（首次执行暴露了 §2 所述分类问题，修复后复测通过。）
7. **密钥泄漏检查**：扫描 7 份 headless 输出与 `%LOCALAPPDATA%\fulcrum\fulcrum.log`，并按字面量扫描临时克隆文件，API Key 命中数为 0。

复现命令：

```powershell
$env:FULCRUM_API_KEY = "<local key>"
cargo run -p fulc --bin fulc-headless -- --cwd <temp-clone>
$env:FULCRUM_REAL_CONFIG = (Resolve-Path config.toml).Path
cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture
```

产品文档阶段一/阶段四的真实模型手工验收以本节证据为准。

## 5. TUI 交接清单

- 协议 v1：`docs/designs/0010-host-protocol-v1.md`；类型在 `crates/agent-protocol`。
- 夹具：`crates/agent-protocol/tests/fixtures/v1/`（11 个场景）。
- 回放示例：`crates/fulc/examples/replay_fixture.rs`。
- 客户端职责、事件时序、ToolOutput 丢弃规则、Todo 规则与文件补全语义见协议设计 §3–§4。
- Headless 仅用于开发/验收，不进入正式 `fulc` 命令面；TUI 完成后隐藏或移除。
