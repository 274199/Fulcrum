# I9 验收与 TUI 交接记录

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0011  
> 最后更新：2026-12-22  
> 关联：[Host 命令/事件契约 v1](0010-host-protocol-v1.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

## 1. 环境

- 日期：2026-12-22
- 平台：Windows x64，真实 Git Bash 可用
- 工具链：rustc / cargo 1.97.1
- 真实模型：本机未设置 `FULCRUM_API_KEY`，也没有可用的 `FULCRUM_REAL_CONFIG` / 项目配置，因此真实模型手工验收未执行（见 §4）。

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

运行 `cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture` 在缺少配置/密钥时按预期失败于配置加载；未产生或泄漏任何密钥。

## 3. 已完成的真实模型替身场景

真实模型不在场时，通过 `wiremock` 模拟模型协议，真实执行 Host、7 个工具、Git Bash、File Tracker 与事件流，覆盖：

- 纯文本与 Usage/Todo；
- `read`/`glob`/`grep`/`edit`/`write`/`patch`/`shell`；
- steer、queue、retry、中断、审批确认/取消、NewSession；
- 上下文超限、鉴权失败、工具错误继续、最大迭代；
- Diff 与文件变化刷新。

## 4. 待执行的本地真实模型验收

待本地提供配置与 `FULCRUM_API_KEY` 后，在 Fulcrum 的临时克隆中执行：

1. 新功能开发（涉及读代码、修改、运行检查、最终答复）；
2. Bug 修复与失败测试定位；
3. 小范围重构；
4. 长命令与大输出，随后取消并 `/retry`；
5. 破坏性 `shell` 命令拒绝，确认未执行；
6. 上下文超限提示与 `/new`；
7. 全程检查输出与日志不含 API Key。

建议命令：

```powershell
$env:FULCRUM_API_KEY = "<local key>"
cargo run -p fulc --bin fulc-headless -- --cwd <temp-clone>
cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture
```

在真实模型验收完成前，不宣称产品文档阶段一/阶段四的真实模型手工验收已经通过。

## 5. TUI 交接清单

- 协议 v1：`docs/designs/0010-host-protocol-v1.md`；类型在 `crates/agent-protocol`。
- 夹具：`crates/agent-protocol/tests/fixtures/v1/`（11 个场景）。
- 回放示例：`crates/fulc/examples/replay_fixture.rs`。
- 客户端职责、事件时序、ToolOutput 丢弃规则、Todo 规则与文件补全语义见协议设计 §3–§4。
- Headless 仅用于开发/验收，不进入正式 `fulc` 命令面；TUI 完成后隐藏或移除。
