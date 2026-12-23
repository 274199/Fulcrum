# AGENTS.md — Fulcrum

Fulcrum：Rust 实现的极简 AI Code Agent，目标平台为 Windows 10/11 x64 + Windows Terminal + Git Bash。workspace 分为 `agent-protocol`（共享命令/事件契约）、`fulcrum-host`（全部 Host 后端）和 `fulc`（组合根，以及临时的 `fulc-headless`、`fulc-tui` 开发入口）；`crates/agent-tui` 在 TUI 阶段加入（ADR-0004）。后端 I0–I9 实现、自动化验收、真实模型手工验收与协议 v1/TUI 交接已完成；TUI T0–T2（契约骨架、终端、主题、布局与静态骨架、Home → Session → 流式回复纵向切片）已完成。其余进度见 `docs/plans/README.md`。

## 事实源

- 现状看代码和测试；规范看 `docs/specs/` 的有效版本和 `docs/decisions/README.md` 的已接受 ADR；执行顺序看 `docs/plans/README.md`。
- `docs/plans/`、`docs/references/`、`docs/archive/` 及标记为 `draft`、`superseded`、`archived` 的文档不是约束。按 `docs/README.md` 只读与任务相关的章节，不要批量加载整个 `docs/`。
- 代码与有效规范或已接受 ADR 冲突时，明确报告冲突；不要静默选边或重定义任务。

## v1 硬边界（不要自行“顺手增强”）

- 模型工具只有 `read`、`glob`、`grep`、`edit`、`write`、`patch`、`shell`；不新增 Todo/Web/Subagent/Skill/LSP 等工具，不支持后台 shell。
- **没有沙箱**：`shell` 以当前用户权限执行；文件工具可访问项目根之外且不逐条确认（工作区外修改不进入 Modified Files）。只有明显高破坏性的 shell 命令需要一次确认，该规则不是安全边界；不得暗示产品具备沙箱。
- 单 Session、纯内存运行：不提供持久化/恢复、Fork、Compact 或自动上下文摘要。仅访问配置的模型 API，无遥测。
- API Key 优先取 `FULCRUM_API_KEY`；不得进入日志、Trace、错误信息，并从 `shell` 子进程环境移除常见模型鉴权变量。
- 完整定义见 `docs/specs/fulcrum_product_design_v0.4.md`，改行为前只读相关章节。

## 架构与实施顺序

- 后端优先（ADR-0001）：先用真实模型 + 工具 + Agent Loop 打通最小闭环，并交付临时 `fulc-headless` 开发客户端；之后再全面开发 TUI。
- Host 独占会话、Turn、队列、审批、文件追踪和 diff；Headless 与 TUI 只通过共享命令/事件接口交互，不要再写第二套 Agent Loop（ADR-0002）。
- `agent-tui` 将只负责展示与输入，不放模型、工具、文件或 diff 逻辑。TUI 计划仍是草案，启动前基于真实 Host 协议核对；验收基线是 `docs/specs/tui_design.md`。

## 构建与检查

- 提交前在 workspace 根目录运行并通过：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。
- 聚焦测试：`cargo test -p agent-protocol`、`cargo test -p fulcrum-host`、`cargo test -p fulc`、`cargo test -p agent-tui`。
- 开发客户端帮助：`cargo run -p fulc --bin fulc-headless -- --help`；运行需要配置文件与 `FULCRUM_API_KEY`；支持普通输入/运行中 steer、`/queue <text>`、`/retry`、`/new`、审批 `y`/其他取消、Ctrl+C 中断、`quit`/EOF。
- TUI 开发入口（T2 临时入口）：`cargo run -p fulc --bin fulc-tui -- --help`；支持 Enter 提交/steer、Ctrl+X Enter 排队、Esc 中断（运行中）/清空（空闲）、Ctrl+X q 退出；正式 `fulc` 入口与完整编辑/覆盖层仍待 T3–T8。
- 协议 v1 与夹具交接：`docs/designs/0010-host-protocol-v1.md`；夹具在 `crates/agent-protocol/tests/fixtures/v1/`；回放示例 `cargo run -p fulc --example replay_fixture -- <scenario.json>`。
- Shell 集成测试需要真实 Git Bash：`cargo test -p fulcrum-host --test shell`。
- 真实模型冒烟（不计入默认测试，需要真实配置与 `FULCRUM_API_KEY`）：`cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture`。

## 文档维护

- 新增或修改文档遵循 `docs/README.md` 和 `docs/templates/`（头部必须标注性质与状态）。
- 行为变化同时更新测试与规范；重大架构/范围决定新增 ADR，并更新 `docs/decisions/README.md`，不要只留在对话里。
