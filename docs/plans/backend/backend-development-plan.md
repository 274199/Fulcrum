# Fulcrum 后端开发计划

> 性质：执行计划（plan）  
> 状态：有效（active）  
> 适用范围：`fulc` Host 侧后端（配置与启动、Model Client、System Prompt、工具 Runtime、Agent Loop、File Tracker、审批、命令/事件契约）  
> 最后更新：2026-12-22  
> 依据：[产品设计文档 v0.4](../../specs/fulcrum_product_design_v0.4.md)、[ADR-0001 后端优先](../../decisions/0001-backend-first.md)、[ADR-0002 共用 Host 接口](../../decisions/0002-shared-host-interface.md)、[ADR-0004 Workspace 分层](../../decisions/0004-workspace-crate-boundaries.md)

> 本计划只描述执行安排、迭代范围与验收方式，不构成产品约束。产品行为以规范与已接受 ADR 为准。

## 1. 目标与边界

本计划只覆盖 `fulc` Host 侧后端，不包含 `agent-tui`、主题、键位和界面。完成后应达到：

- 真实模型能通过 7 个工具在真实项目里完成探索、修改、验证并给出最终答复。
- Headless 开发客户端与未来 TUI 共用同一套 Host 命令/事件接口，不存在第二套 Agent Loop。
- 取消、超时、断流、工具失败、审批拒绝、上下文超限等异常路径不破坏历史、不残留进程、不损坏终端之外的外部状态。
- 协议 v1、事件夹具和交接文档可让 TUI 阶段直接接入。

**当前状态：** I0–I9 实现、自动化验收与真实模型手工验收均已完成（I9 于 2026-12-22 完成代码、协议 v1、夹具与 TUI 交接；2026-12-23 完成 7 项真实模型手工验收并修复上下文超限错误分类）。后端已具备文件日志（5 MiB × 3 滚动）、日志/错误脱敏、启动预检与异常路径加固、无沙箱安全边界 README 与配置示例；7 个工具、控制语义、File Tracker/Diff、`ToolOutput` 流式事件、`RequestFileCompletions`、Host 侧 Todo 提取与协议 v1 已落地。验收记录见 `docs/designs/0011-i9-acceptance-report.md`。

## 2. 总体策略

1. **按最小可运行闭环排序。** 先让真实模型通过 `read`、`write`、`edit`、`shell` 完成一个小任务，再补齐 `glob`、`grep`、`patch`。7 个工具全部交付，但不在第一步同时开工。
2. **高风险 Windows 能力提前验证。** Git Bash 探测、Job Object 进程树、取消、超时、未关闭 stdin、大量输出在 Agent Loop 之前用真实进程验证。
3. **Headless 与未来 TUI 共用同一套 Host 接口**（ADR-0002）。`fulc-headless` 是独立开发二进制，只打印事件和读取简单命令，不进入正式 `fulc` 命令面，TUI 完成后隐藏或移除。
4. **一次只保留一套会话状态。** 历史、Turn 状态、队列、审批和文件追踪都由 Host 维护；Headless 和 TUI 都是客户端。
5. **事件面向展示，不暴露原始协议。** Model Client 的 SSE、工具 JSON 和 Git diff 在后端完成解析，向 UI 输出结构化摘要、增量与状态。

### 关键架构约定

- Host 接受命令（提交输入、中断、审批、重试、请求 Diff、新建会话等），输出事件（流式文本、工具状态、Usage、审批请求、完成状态、错误等），使用 Tokio 有界 `mpsc` Channel 和请求 ID。
- 状态类事件不得丢失；`AssistantDelta`、`ToolOutput` 等增量可以合并或丢弃；背压策略在 I0 用脚本测试。
- 契约类型放在独立的轻量 `agent-protocol` crate 中，只依赖 `serde`；`fulcrum-host` 与未来的 `agent-tui` 都依赖它，避免 `agent-tui` 依赖整个后端库（ADR-0004）。
- Turn 历史采用事务提交：assistant 的 `tool_calls` 与对应全部 `tool` 结果成组进入历史；取消或失败时丢弃未闭合部分，保留完整的助手文本。
- 文件工具在写入提交前检查取消；`shell` 取消通过 Job Object 终止整棵进程树。

## 3. 迭代计划

估算按单主线、理想人日给出。表格中的“人日”是工作量估算，不是工期承诺。

| 迭代 | 核心交付 | 退出验收 | 估算 |
|---|---|---|---|
| **I0 骨架、配置与协议 v0** | Cargo 工程与依赖锁定；配置结构、加载优先级（`--config` > 项目 > 用户 > 默认）、`FULCRUM_API_KEY` 优先、字段校验与明确报错；`--cwd` 与项目根确定；日志初始化与密钥脱敏；Host 命令/事件契约 v0；有界通道骨架；`fulc-headless` 开发入口雏形 | 非法配置在进入任何交互前报错退出；API Key 不出现在日志、错误和调试输出；Headless 能启动、订阅事件并退出；配置与脱敏单元测试通过 | 4–5 人日 |
| **I1 Model Client 与 SSE** | OpenAI Chat Completions 请求；固定 `stream: true` 与 `include_usage`；SSE 多行 `data:`、注释、空行、`[DONE]`、未知字段处理；文本与 Tool Call 混合响应；按 `index` 组装 `id`/`name`/`arguments`；连接 10s、流空闲 90s；429/5xx 最多重试 2 次并尊重 `Retry-After`；错误分类；Usage 与取消 | `wiremock` 覆盖文本、混合响应、多 Tool Call 分片、不完整参数、Usage 缺失/存在、429/5xx 重试、断流、取消和上下文超限；真实接口冒烟只做手工验证且不得使用真实密钥做自动化 | 7–9 人日 |
| **I2 Tool Registry 与基础文件工具** | 工具注册表、OpenCode V2 风格描述与 JSON schema、参数校验、未知工具错误、结果大小限制公共逻辑；路径解析与 UTF-8/二进制判定；实现 `read`、`write`、`edit`（分页、行号、CRLF/LF 与 BOM 保留、唯一匹配、diff 摘要）；取消检查 | `read`/`write`/`edit` 覆盖设计文档中的正常与异常路径：分页与截断、目录、二进制、零匹配、多匹配、换行与 BOM、自动建父目录；项目根外路径可访问但不触发追踪 | 7–9 人日 |
| **I3 Shell Runtime 与 Git Bash** | Git Bash 发现与校验（配置、环境变量、标准路径、PATH，排除 WSL 占位）；`--noprofile --norc -c` 启动；`workdir`；stdin 置空；合并输出与跨分块 UTF-8 解码；Job Object `CREATE_SUSPENDED` + 分配 + 恢复；`CREATE_NO_WINDOW`；超时与取消时终止整棵进程树；1 MiB 采集上限持续排空、64 KiB 头尾保留；子进程环境移除 API Key；破坏性规则匹配与 `ApprovalRequested` 挂起接口 | 在真实 Windows + Git Bash 上验证：退出码、路径含空格/中文、非 ASCII 输出、`read` 不悬挂、超时、取消后无残留子进程、超大量输出不阻塞、头尾截断、启动失败结构化返回；规则命中后未经确认不执行，拒绝后返回 `permission denied by user` | 9–11 人日 |
| **I4 Agent Loop 与 Headless 纵向切片** | 内置 System Prompt 常量；每轮动态运行环境段（cwd、os/arch、bash 路径与版本、git 分支、`FULCRUM.md`/`AGENTS.md` 及截断）；消息历史；Turn 状态机；文本与 Tool Call 混合响应处理；同轮工具串行执行；事务提交；最大迭代次数；错误、取消、上下文超限；Usage 真实/估算标记与 `ContextUpdated`；Headless 流式展示回复、工具摘要、审批 Y/N、中断 | 真实模型借助 `read`/`write`/`edit`/`shell` 在临时项目中完成“读代码 → 修改 → 运行检查 → 最终答复”；Mock 服务覆盖纯文本、单/多工具、多轮、工具失败继续、权限拒绝继续、最大迭代、各阶段取消、断流和失败后的历史一致性 | 8–10 人日 |
| **I5 补齐 `glob`、`grep`、`patch`** | `glob`：`ignore` + `globset`、隐藏文件、`.gitignore`、排序、limit 截断、超时；`grep`：正则/字面量、大小写、include 过滤、文件或目录、长行窗口预览、跳过二进制、超时；`patch`：Add/Update/Delete/Move、hunk 上下文与偏移、全量校验后应用、临时文件原子替换、提交阶段失败回滚、重复路径与冲突报错 | 三个工具按产品文档第 18 章的测试项逐条通过；`patch` 任一解析或 hunk 失败时所有目标文件字节不变；注入提交阶段 I/O 错误时尽力回滚；7 个工具全部注册到 Agent Loop 并完成一次真实任务 | 7–9 人日 |
| **I6 控制语义：steer、queue、retry、审批与会话生命周期** | `Submit` 意图区分发送并 steer、排队；请求 ID 与接受确认；排队数量事件；当前 Turn 结束后自动发送队列；steer 在安全边界注入；失败后的用户重试语义，不重复追加用户消息；审批确认/取消/取消 Turn 的竞态；`NewSession` 清理；增量合并与可靠状态事件；Turn 计时、Footer 数据（模型、耗时、tok/s） | 通过延迟 Mock 模型与慢工具制造竞态：流式中 steer、工具执行中 steer、Turn 即将结束时提交、连续排队、队列中中断、审批期间取消、双击退出；输入不丢失、不重复，历史始终合法，队列顺序正确 | 6–8 人日 |
| **I7 File Tracker 与 Diff 服务** | Git 项目：临时 index 与隔离对象目录生成基线与当前 tree，`--numstat` 文件统计，按需取 patch，清理临时 index/对象；非 Git 项目：路径/大小/mtime 快照、变化哈希确认、文本 diff；过滤规则、二进制、大文件摘要；工作区外修改排除；即时（修改类工具成功后）和 200ms 防抖刷新；仅变化时发送 `FileChangesUpdated`；`Last turn` 与 `Session baseline` 两种范围的结构化 Diff 请求 | 覆盖会话前已有未提交修改、未跟踪文件新增、修改、删除、重命名、`.gitignore`、默认构建目录、非 Git 项目、二进制、超过 1 MiB/20000 行、工作区外修改、用户同时手动修改；Session 结束临时对象清理，不污染用户暂存区与对象库 | 8–10 人日 |
| **I8 安全、可观察性与启动加固** | 文件日志与 5 MB × 3 滚动；全路径脱敏测试；日志不记完整对话与命令输出（debug 显式开启除外）；子进程环境隔离回归；错误分类与用户可读提示；启动顺序完整化（参数 → 配置校验 → Git Bash 探测 → 项目根 → Session → 基线）；项目目录被删除、基线失败、Shell 启动失败、文件写入失败；补充破坏性规则清单与 README 安全边界声明、`config.example.toml` | 日志扫描不到 API Key/Authorization；启动失败均在进入交互前明确退出；删除项目目录不导致进程崩溃；长时间/大量输出/取消压力测试无孤儿进程；配置示例与 README 准确声明无沙箱与工作区外访问边界 | 5–7 人日 |
| **I9 端到端验收与 TUI 交接** | 真实项目验收：功能开发、Bug 修复、测试失败定位、小范围重构、长命令、取消与重试、破坏性命令拒绝、上下文超限；全量回归；冻结协议 v1、per-tool 事件夹具、脚本化事件回放；交接文档与 Headless 仅开发用途说明 | 产品文档阶段一验收通过；后端相关阶段四要求通过；TUI 可直接用协议 v1 和夹具开发；所有关键路径在提交前实际执行并通过 | 5–7 人日 |

**合计约 66–85 人日。** 单人主线约 13–17 周；两人并行可让 Model Client/Agent Loop 与工具 Runtime/File Tracker 分轨，日历约 9–11 周，但 I0 契约、I4 集成和 I9 验收保持串行。

## 4. 关键里程碑

- **I3 结束：** 模型接入与工具执行底座分别可用，但还没有 Agent 闭环。
- **I4 结束：** 最小可运行 Agent，真实模型能完成任务，Headless 可完整交互。
- **I5–I8 结束：** 7 工具、控制语义、File Tracker、安全与可观察性完整。
- **I9 结束：** 后端验收完成，协议与夹具可交给 TUI。

## 5. 固定质量门禁

1. 每个迭代通过 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。
2. Model Client 用 `wiremock` 固定协议行为；仓库与文件工具用 `tempfile`；Shell 必须调用真实 Git Bash，不用 Mock 代替 Job Object 验证。
3. 每个阶段新增行为必须能通过 Host 公共接口做一次集成测试，不能只测试内部函数。
4. 自动化测试不得使用真实 API Key；真实模型验证使用本地环境变量，且不得把对话或密钥写入测试产物和日志。
5. 不提前实现范围外能力：后台 shell、自动压缩/摘要、MCP、多 Agent、`todowrite`、沙箱、跨重启持久化均不进入后端计划。

## 6. 主要风险与应对

| 风险 | 处理 |
|---|---|
| Windows 进程树清理、stdout/stderr 合并顺序、UTF-8 分块截断、取消竞态 | I3 独立验证；用真实子进程、后台孙进程、大输出和取消压力测试；Job 句柄与读取任务在所有退出路径回收 |
| Agent 历史在断流、取消、工具失败、审批拒绝下出现孤立 `tool_calls` | 将 Turn 提交实现为明确事务；对每个取消点、失败点和多工具串行执行做 Mock 集成测试 |
| `patch` 原子性与 Windows 文件替换行为 | 全部内容和冲突先在内存校验；同目录临时文件替换；保存回滚所需原内容；注入提交失败测试 |
| Git 临时 index/写 tree 污染仓库对象库，或清理失败 | 使用隔离临时对象目录并通过 alternates 读取仓库对象，Session 结束整体删除；覆盖已有脏工作区、未跟踪文件和用户暂存区不被改动的测试 |
| SSE 与工具调用供应商差异 | 解析器按规范容忍分片、多行 data、未知字段、缺失 Usage 和扩展字段；`wiremock` 固定边界行为，真实供应商只做补充冒烟 |
| Headless 临时入口演变成第二产品入口 | 单独开发二进制、共用 Host API；TUI 完成后隐藏或移除，不写入正式 CLI 文档 |
| 范围膨胀 | 严格按设计文档基线交付；成本显示、标题生成等未定义项先采用最小默认，不追加新模型调用 |

## 7. 待决事项与默认行为

以下默认行为用于推进实现；若产品决定不同，应在进入对应迭代前通过新 ADR 或修订计划确认：

- **steer 注入：** 默认在当前工具批次结束、下一次请求模型前注入；若此时没有后续模型请求，则自动作为下一 Turn 立即执行，不打断正在生成的最终答复。
- **Esc 与队列：** 默认 `Esc` 只取消当前 Turn，已排队输入继续按顺序执行；退出应用时丢弃队列。若希望 `Esc` 同时清空队列，需要在 I6 前调整。
- **成本与标题：** 当前配置没有价格字段，费用默认不显示（不猜测价格）；缓存命中数仅在接口返回时展示。Session 标题默认由首条用户输入截断派生，不额外调用模型。
- **Headless 入口：** 采用独立 `fulc-headless` 开发二进制，不占用正式 `fulc` 命令面。

## 8. 变更记录

| 日期 | 变化 | 原因 |
|---|---|---|
| 2026-12-19 | 初稿建立 | 按 ADR-0001 后端优先与 ADR-0002 共用 Host 接口制定执行计划 |
| 2026-12-19 | I0 完成；workspace 调整为四 crate 分层 | 按 ADR-0004 建立 `agent-protocol`、`fulcrum-host`、`fulc`；配置、协议 v0、Host Channel 与 Headless 冒烟已通过测试 |
| 2026-12-20 | I1 完成 | 新增 `fulcrum-host::model`：Chat Completions 流式请求、SSE 解析、Tool Call 组装、Usage、429/5xx 重试、超时与取消；设计与验证见 `docs/designs/0002-model-client.md` |
| 2026-12-20 | I2 完成 | 新增 `fulcrum-host::tools`：Tool Registry、参数校验、输出截断与事务外取消检查，以及 `read`/`edit`/`write` 基础文件工具；设计与验证见 `docs/designs/0003-tool-registry-and-basic-file-tools.md` |
| 2026-12-20 | I3 完成 | 新增 `shell` 工具与 `tools::shell` 运行时：Git Bash 探测/校验、`CreateProcessW` 挂起创建 + Job Object、合并管道输出、超时/取消/进程树清理、两层输出上限、环境变量隔离、破坏性规则与审批挂起接口；设计与验证见 `docs/designs/0004-shell-runtime-and-git-bash.md` |
| 2026-12-20 | I4 完成 | 新增 `prompt`、`agent`、真实 Host Actor 与 Headless 交互：内置 System Prompt、环境段/项目约定注入、Agent Loop、历史事务、Usage 估算、工具事件、审批确认、Interrupt/Shutdown；`fulc-headless` 支持提示、流式回复、审批 y/N、Ctrl+C 中断；设计与验证见 `docs/designs/0005-agent-loop-and-headless.md` |
| 2026-12-22 | I5 完成 | `glob`/`grep`/`patch` 补齐边界验收：`grep` 长行窗口预览与单文件路径、`patch` 冲突/失败回滚与提交失败回滚测试；设计与验证见 `docs/designs/0006-search-and-patch-tools.md` |
| 2026-12-22 | I6 完成 | 修复 steer inbox 默认关闭导致 steer 退化为排队的问题；补齐队列/取消/失败/Shutdown/NewSession/Retry/审批取消竞态与 Footer 数据测试；`docs/designs/0007-host-control-semantics.md` 定稿为 accepted |
| 2026-12-22 | I7 完成 | 新增 `fulcrum-host::tracker`：Git 临时 index/隔离对象基线、非 Git 元数据快照与哈希确认、过滤/二进制/大文件摘要、结构化 Diff；Host 接入 200ms 防抖刷新、`FileChangesUpdated`、`RequestDiff` 与 NewSession 重置；设计与验证见 `docs/designs/0008-file-tracker-and-diff.md` |
| 2026-12-22 | I8 完成 | 新增 `fulc::logging` 文件日志与 5 MiB × 3 滚动、日志边界脱敏与全路径脱敏测试；Host 对 tracker/基线失败发送明确错误且保持响应；补充写入失败与重复取消压力测试；新增根目录 `README.md` 安全边界声明与 `config.example.toml` 注释；设计与验证见 `docs/designs/0009-security-observability-and-startup-hardening.md` |
| 2026-12-22 | I9 实现与自动化验收完成 | 冻结协议 v1（`PROTOCOL_VERSION`/`HostInfo.protocol_version`）；实现 shell `ToolOutput` 流式转发、`RequestFileCompletions` 文件补全、Host 侧 Todo 解析与 `TodoUpdated`；Headless 增加 `/retry`、`/queue`、`/new` 与运行中 steer；新增 11 个 v1 事件夹具、夹具校验与回放示例；新增七工具端到端 Mock 场景与真实 Git Bash 回归；见 `docs/decisions/0005-todo-extraction-owned-by-host.md`、`docs/designs/0010-host-protocol-v1.md`、`docs/designs/0011-i9-acceptance-report.md` |
| 2026-12-23 | I9 真实模型手工验收完成 | 真实模型连接冒烟与 7 项手工场景（功能开发、Bug 修复、重构、长命令取消/`/retry`、破坏性命令拒绝、上下文超限/`/new`、密钥泄漏检查）通过；修复 Ark `Input exceeds the context limit` 错误被误分类为 `protocol` 的问题，补充单测；验收证据更新到 `docs/designs/0011-i9-acceptance-report.md` |
