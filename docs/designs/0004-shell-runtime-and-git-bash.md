# Shell Runtime 与 Git Bash（I3）

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0004  
> 最后更新：2026-12-22  
> 关联：[产品设计文档 §6.2、§7.2–§7.4、§16.2–§16.3](../specs/fulcrum_product_design_v0.4.md)、[ADR-0002](../decisions/0002-shared-host-interface.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

本文档记录 I3 落地的 `shell` 工具、Git Bash 探测、Windows Job Object 进程管理、输出采集、环境变量隔离与破坏性命令审批挂起接口。Agent Loop 与 Host 审批事件接线在 I4 完成。

## 1. 模块与公开接口

`crates/fulcrum-host/src/tools/shell/`：

| 文件 | 职责 |
|---|---|
| `mod.rs` | `shell` 参数 schema、参数校验、审批挂起、环境变量过滤、JSON 结果渲染与输出上限 |
| `git_bash.rs` | Git Bash 发现与校验（`discover_git_bash`、`validate_git_bash`、`BashEnvironment`、`BashDiscoveryError`） |
| `destructive.rs` | 集中维护的破坏性命令启发式规则（`detect_destructive`、`DestructiveMatch`） |
| `process.rs` | 跨平台入口；Windows 实现使用 `CreateProcessW` + Job Object + 原始管道与线程收尾 |

`ToolRegistry` 现在提供 `read`、`edit`、`write`、`shell` 四个工具定义。`shell` 通过 `ToolContext::runtime()` 读取运行时配置；`ToolContext::from_config` 与 `with_runtime` 会保存完整 `RuntimeConfig`。审批通过 `ToolContext::with_approval_handler(Arc<dyn ApprovalHandler>)` 注入；未注入时破坏性命令**默认拒绝**（fail closed）。

`ApprovalHandler::request_approval(ApprovalPrompt) -> ApprovalOutcome::{Confirmed, Denied}` 返回 boxed future；`ApprovalPrompt` 包含 `rule`、`command`、`reason`，供 I4 映射为 `ApprovalRequested` 事件。等待审批期间可通过 `ToolContext` 的取消令牌中止；此时不执行命令并返回取消结果。

## 2. Git Bash 发现与校验

发现优先级（`discover_git_bash(&RuntimeConfig)`）：

1. `runtime.bash_path` 非空：只校验该路径；失败不继续回退。
2. 环境变量 `FULCRUM_BASH` 非空：只校验该路径；失败不回退。
3. `%ProgramFiles%\Git\bin\bash.exe`
4. `%LOCALAPPDATA%\Programs\Git\bin\bash.exe`
5. `PATH` 中的 `bash.exe`（允许带引号的 PATH 项，去重）

自动候选按顺序尝试，不存在或校验失败的候选跳过；路径中任意目录组件为 `System32` / `SysWOW64` 的候选一律视为 WSL 占位并排除（显式配置或环境变量指向它则直接报错）。

校验（`validate_git_bash`）：

- `bash.exe --version` 成功且输出包含 `bash`；
- `bash.exe -c "uname -s"` 输出包含 `MINGW` 或 `MSYS`；
- 子进程 `stdin = null`，使用 `CREATE_NO_WINDOW` 不弹控制台。

## 3. 进程模型（Windows）

每次 `shell` 调用启动独立 Git Bash 进程，不保留 `cd`、变量或函数：

- 命令行：`"<bash.exe>" --noprofile --norc -c "<command>"`，按 Windows CRT/CommandLineToArgvW 规则进行参数引用（空格、引号、换行、末尾反斜杠）。
- `stdin`：打开 `NUL` 设备作为 `hStdInput`，立即 EOF，交互式子进程不会人工挂起。
- `stdout` / `stderr`：指向同一个匿名管道写端，保证合并输出在同一管道内按写入顺序排列；父进程之间只保留读端，写端与 NUL 句柄在创建成功后关闭。
- `workdir`：缺省项目根；相对路径按项目根解析，允许绝对路径与项目根外路径；子进程启动前去除 `\\?\` 前缀以兼容 MSYS 程序。
- 创建顺序：
  1. `CreateJobObjectW` 并设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`；
  2. 创建管道、NUL 句柄，读端设为不可继承；
  3. `CreateProcessW`，`CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT`；
  4. `AssignProcessToJobObject` 分配进程后再 `ResumeThread`；任一步失败都会终止进程/关闭句柄并返回结构化启动错误；
  5. 关闭线程句柄与父进程持有的 stdin/管道写端句柄。
- 进程与输出收尾：
  - 独立读线程持续 `ReadFile` 管道并通过有界 channel 送入收集器；
  - 独立等待线程 `WaitForSingleObject` + `GetExitCodeProcess`，发送退出码；
  - 取消或超时：`TerminateJobObject` 终止整棵进程树，等待退出与管道排空，最多 1 秒宽限期以防异常管道持有者永久阻塞；
  - 主进程正常退出后也调用 `TerminateJobObject`，确保 v1 不留下后台子进程或继承管道；随后排空已写入管道的输出。
- 句柄所有权：`SendHandle` 在 Drop 时 `CloseHandle`；Job 句柄关闭时 `KILL_ON_JOB_CLOSE` 兜底。

## 4. 环境变量隔离

子进程使用显式构造的 Unicode 环境块（按变量名不区分大小写排序，双空字符结尾），不继承父进程环境块原样：

- 过滤显式列表：`FULCRUM_API_KEY`、`OPENAI_API_KEY`、`ANTHROPIC_API_KEY`、`AZURE_OPENAI_API_KEY`、`GEMINI_API_KEY`、`GOOGLE_API_KEY`、`DEEPSEEK_API_KEY`、`DASHSCOPE_API_KEY`、`OPENROUTER_API_KEY`、`MISTRAL_API_KEY`；
- 额外按后缀过滤任意 `*_API_KEY` 与 `*_AUTH_TOKEN`（不区分大小写），覆盖 `ZHIPUAI_API_KEY`、`ANTHROPIC_AUTH_TOKEN` 等供应商变量；
- 其余变量（`PATH`、`SYSTEMROOT`、`HOME`、用户配置等）保留；
- 过滤在发送给执行器的路径上强制执行，即使调用方传入已收集的完整环境也不会泄漏。

## 5. 参数与 JSON 结果

输入（`additionalProperties: false`）：

- `command: string`：必填，去除首尾空白后不能为空；
- `workdir?: string`：显式空字符串非法；缺省项目根；不存在/不是目录返回结构化错误；
- `timeout?: integer`（毫秒，最小 1）：缺省 `runtime.default_timeout_seconds × 1000`；超过 `runtime.max_timeout_seconds × 1000` 时截断到上限并在结果中写 `"timeoutClamped": true`；0、负数、非整数均返回 `invalid arguments for tool "shell"`。

返回给模型的 `content` 是紧凑 JSON（字段按出现顺序）：

```json
{
  "exitCode": 0,
  "output": "...",
  "timedOut": false,
  "truncated": false,
  "wallTimeSeconds": 0.123,
  "timeoutClamped": true,
  "error": "..."
}
```

- `timeoutClamped` 仅在超限截断时出现；`error` 仅在取消、启动失败、workdir 错误、权限拒绝、退出码读取失败等异常时出现。
- `exitCode`：正常退出（含非零退出码）为进程退出码（u32 按 `i32` 转换）；超时、取消、启动失败、权限拒绝时为 `null`。
- `timedOut`：超时为 `true`；`truncated`：采集上限丢弃过字节或模型输出被截断时为 `true`。
- `wallTimeSeconds`：从实际启动过程到结束的墙钟时间（四舍五入到毫秒），不含审批等待。
- 状态映射：`ToolStatus::Success`（含非零退出码）、`TimedOut`、`Error`（启动失败、无效 workdir、权限拒绝等）、`Cancelled`。

权限拒绝输出 `"error": "permission denied by user"`，`exitCode: null`；取消输出 `"error": "cancelled"`。这些结果仍作为对应 tool_call_id 的 tool 结果返回模型（取消场景由 Agent Loop 决定是否回填；I4 处理）。

## 6. 输出两层上限

- **采集上限 `max_capture_bytes`（默认 1 MiB）**：读线程与事件循环持续排空管道；采集缓冲写满后继续读取并丢弃多余字节，`capture_truncated = true`。被采集的是输出的最前 `max_capture_bytes` 字节，随后做 lossy UTF-8 解码。
- **模型上限 `max_model_output_bytes`（默认 64 KiB）**：保证**整个 JSON 字符串**不超过该字节数。将 `output` 以 75% 头部 / 25% 尾部截断并加省略标记（`truncate_model_output`），序列化后若仍超过上限则按超出量继续收缩 `output` 预算再序列化，直到 JSON 合规或预算为 0；该过程计入 `truncated = true`。
- 因此输出字段字节数略小于上限（为 JSON 字段与转义留出空间），但模型收到的 tool 消息总大小不会超过 `max_model_output_bytes`。

## 7. 破坏性命令启发式与审批

规则集中维护在 `destructive.rs`，仅用于提示明显误操作，**不是安全边界**。先把命令拆成管道/分隔段（处理单双引号、`&&`、`||`、`;`、`|`、换行），跳过环境变量前缀与 `sudo`/`command`/`env`/`nohup` 包装，再按程序 basename 匹配：

| 规则 | 触发条件 |
|---|---|
| `rm_recursive_force_high_impact` | `rm` 同时带递归与强制选项（`-r/-R/-f` 组合或长选项），且任一目标为 `/`、`/*`、盘符根、`~`/`$HOME` 及其根下通配、`/home/<user>`、`/Users/<user>`、`/c/Users/<user>`、`.`/`..`/`*`、当前项目根（Windows 路径或 MSYS `/c/...` 形式，含尾斜杠或 `/*`） |
| `mkfs` | `mkfs`、`mkfs.*`、`mke2fs` |
| `dd_block_device` | `dd` 的 `of=` 指向 `/dev/` 下非安全伪设备（允许 `/dev/null`、`/dev/zero`、`/dev/random`、`/dev/urandom`、`/dev/stdout`、`/dev/stderr`） |
| `git_push_force` | `git ... push` 后出现 `--force`、`-f`、短选项组合含 `f`（如 `-uf`）或 `--force-with-*` |

命中后：

1. 记录 `tracing::warn!(rule = ..., ...)`，不记录完整命令文本；
2. 有审批处理器时等待 `request_approval`，可被取消令牌中断；
3. 确认则执行；拒绝或没有处理器时返回 `error: permission denied by user`，不启动进程，不修改任何状态。

非破坏性命令不触发审批，直接执行。

## 8. 验证

- 单元测试（`tools::shell` 内）：Git Bash 发现优先级、显式路径失败不回退、System32 占位排除、自动候选跳过与错误汇总、真实 Git Bash 发现与校验、破坏性规则正反例（含引号、sudo、管道、项目根匹配）、Windows 参数引用、环境块排序/双 null、API Key 过滤逻辑，以及真实子进程环境变量隔离测试（使用最小受控环境，不打印宿主真实环境）。
- 集成测试（`crates/fulcrum-host/tests/shell.rs`，19 个）：简单命令与 JSON 结构；workdir 缺省/相对/绝对/根外；stdout/stderr 合并顺序与非零退出码；Unicode、空格路径与引号；stdin EOF 不挂起；超时与子进程树终止（延迟写文件验证无残留）；超时默认值与上限截断标记；运行中取消与重复取消压力回归（无残留子进程）；大输出模型上限截断与 JSON 总长限制；采集上限丢弃但持续排空；无效 workdir / 无效 Git Bash 的结构化错误；非法参数；无处理器/拒绝/确认三种审批路径；安全命令不触发审批；等待审批期间取消不执行。

## 9. 当前限制与后续

- I3 只实现单次调用并等待结束，不支持后台任务、输出轮询或交互输入。
- 审批处理器目前由测试注入；I4 将它接到 Host 的 `ApprovalRequested` / `ResolveApproval` 事件流，并由 Headless 输出确认提示。
- Shell 的 Host 协议事件（`ToolCallStarted`、`ToolOutput`、`ToolFinished` 中的 Shell 视图）与 Turn 取消行为在 I4 映射。
- 破坏性规则是启发式；脚本封装、别名、命令替换、编码绕过等不在保证范围内，README 与界面必须如实声明产品没有沙箱。
