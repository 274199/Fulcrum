# 安全、可观察性与启动加固（I8）

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0009  
> 最后更新：2026-12-22  
> 关联：后端开发计划 I8、产品设计 v0.4 §14/§16/§17、design 0004、design 0007、design 0008

## 1. 目标

补齐后端交付前的安全边界文档、文件日志与脱敏、启动顺序与异常路径加固，并确保日志与错误详情不泄露密钥、不记录完整对话或命令输出。

## 2. 文件日志与滚动

- 新增 `fulc::logging`：
  - 默认日志目录：Windows `%LOCALAPPDATA%\fulcrum`，Unix `~/.local/state/fulcrum`；支持 `FULCRUM_LOG_DIR` 覆盖（测试与特殊部署）。
  - `RollingFileWriter` 在写入前检查大小，单文件上限 5 MiB，超过时轮转为 `fulcrum.log.1`–`.3`，仅保留 3 个滚动备份；`max_bytes` 与 `keep_files` 可注入用于测试。
  - `LogWriter` 按完整行缓冲并在写入前脱敏，再交给滚动 writer；`MakeWriter` 使其可直接作为 `tracing_subscriber` 的输出。
- 默认 `info` 级别；`RUST_LOG` 可覆盖。`info` 仅记录状态元数据：
  - `logging initialized`（日志路径）
  - `host ready`（版本、模型名）
  - `turn started` / `turn finished`（Turn ID、完成状态）
  - `tool started` / `tool finished`（工具名、状态、耗时）
  - `approval requested` / `approval resolved`（审批 ID、决定）
  - 不记录对话原文、命令文本、命令输出、工具参数或完整配置。

## 3. 脱敏

- `fulcrum-host::redact::sanitize_log_text(message, secrets)` 在 `redact_all` 基础上额外匹配并替换：
  - `Authorization: ...` / `Authorization=...` 整段
  - `Bearer <token>`
  - `api_key = "..."` / `api_key: ...`
  - `FULCRUM_API_KEY=...`
  - `x-api-key: ...`
  - 裸 `sk-...` 令牌
- 精确的当前 API Key 始终先替换为 `[REDACTED]`。
- 日志写入层强制经过该函数；配置错误、模型错误、Headless stderr 与工具错误继续使用既有脱敏路径。
- 配置解析失败、Git Bash 预检失败、模型客户端构造失败均在 `HostReady` 前以非零退出码结束并输出明确错误。

## 4. 启动顺序与异常路径

启动顺序：`参数解析 → 配置加载/校验（含项目根）→ 日志初始化 → Git Bash 探测 → ModelClient 构造 → Host Session → FileTracker 基线 → HostReady → 交互`。

- FileTracker 基线失败：Host 记录脱敏日志，并在 `HostReady` 后发送非致命 `HostEvent::Error`（`category = internal`）；tracker 保持不可用，`RequestDiff` 返回 `FileDiffFailed`，对话与工具继续可用。
- Session 期间项目目录被删除或 tracker 刷新失败：Host 发送脱敏 `HostEvent::Error`（相同错误去重），不崩溃并继续响应命令；文件工具返回明确 tool error；纯非 Git tracker 对删除目录呈现为基线文件全部删除。
- `shell` 启动失败/无效 workdir 返回结构化 tool error；文件写入失败（父路径被文件占用、权限等）返回 tool error，不修改已有文件、不破坏 Turn。
- 多次取消与超时继续通过真实 Git Bash + Job Object 终止整棵进程树；新增重复取消压力回归验证无残留子进程。

## 5. 文档与安全边界声明

- 新增根目录 `README.md`：构建/运行、配置与 API Key 风险、无沙箱声明、工作区外访问、破坏性确认规则摘要、日志位置与滚动/脱敏/无遥测说明。
- `config.example.toml` 增加安全边界、API Key 与日志说明注释。
- 破坏性规则清单以 `crates/fulcrum-host/src/tools/shell/destructive.rs` 为准，并在 `docs/designs/0004-shell-runtime-and-git-bash.md` §7 维护完整规则表；README 同步摘要，明确其仅为启发式提示而非安全边界。

## 6. 验证

- `crates/fulc/src/logging.rs` 单元测试：滚动轮转与 3 个备份上限、日志写入脱敏（Authorization/Bearer/api_key/FULCRUM_API_KEY/精确密钥）。
- `crates/fulcrum-host/src/redact.rs` 单元测试：多种凭据形态脱敏。
- `crates/fulc/tests/headless_e2e.rs`：真实 Headless + mock 模型 + shell 工具调用后扫描日志文件与 stderr，确认不含 API Key、Authorization、Bearer、用户输入、助手回复与命令输出，且包含 INFO 状态日志。
- `crates/fulcrum-host/tests/tracker.rs`：删除项目目录时 tracker/Host 行为；Host 在 tracker 刷新失败后仍可继续处理下一 Turn。
- `crates/fulcrum-host/tests/tools.rs`：写入失败返回 tool error 且不破坏现有文件。
- `crates/fulcrum-host/tests/shell.rs`：重复取消后无残留子进程。
- 门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`。
