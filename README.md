# Fulcrum

Fulcrum 是一个用 Rust 实现的极简 AI Code Agent，目标平台为 Windows 10/11 x64 + Windows Terminal + Git Bash。当前后端已完成 I0–I9 实现、自动化验收与真实模型手工验收（模型客户端、7 个工具、Shell Runtime、Agent Loop、控制语义、File Tracker/Diff、安全加固、协议 v1 与夹具/TUI 交接）。TUI 已完成 T0–T2（契约骨架、终端生命周期、主题与响应式布局静态骨架、Home → Session → 流式回复纵向切片）；`fulc-headless` 与 `fulc-tui` 是临时开发入口，不进入正式 `fulc` 命令面。

## 构建与运行

```bash
cargo build
cargo run -p fulc --bin fulc-headless -- --help
cargo run -p fulc --bin fulc-tui -- --help
```

运行 `fulc-headless` 或 `fulc-tui` 需要配置文件（项目 `fulcrum.toml`、用户配置或 `--config`）与模型 API Key。示例见 `config.example.toml`。

`fulc-tui` 当前支持基础单行 Prompt：Enter 提交或在运行中 steer，Ctrl+X Enter 排队，Esc 在运行中中断、空闲时清空输入，Ctrl+X q 退出；完整编辑器、命令补全与覆盖层在 T3–T8 补齐。

## 配置与 API Key

- 推荐通过环境变量 `FULCRUM_API_KEY` 提供 API Key；它优先于配置文件中的 `model.api_key`。
- 如果用户把 API Key 写入配置文件，模型仍可能通过 `shell` 或 `read` 工具读取该文件。不要提交包含真实 Key 的配置，推荐使用环境变量。
- API Key 不会进入日志、错误详情或 `shell` 子进程环境（子进程环境会移除 `FULCRUM_API_KEY` 及常见模型鉴权变量）。

## 安全边界（重要）

- **没有沙箱。** `shell` 命令以当前 Windows 用户的完整权限执行；文件工具（`read`/`glob`/`grep`/`edit`/`write`/`patch`）可以读写当前用户可访问的任意路径，包括项目根之外的路径，且不会逐条确认。
- **工作区外修改不进入 Modified Files。** 文件追踪仅展示项目根内的变化，这不是访问控制。
- **破坏性命令确认只是启发式提示，不是安全边界。** 仅 `shell` 明显高破坏性的命令会通过一次确认（默认焦点取消）：
  - `rm_recursive_force_high_impact`：`rm -rf` / `rm -r -f` 等指向根目录、盘符根、家目录、当前项目根等高风险目标；
  - `mkfs` / `mkfs.*` / `mke2fs`；
  - `dd_block_device`：`dd of=` 指向 `/dev/` 下非安全伪设备；
  - `git_push_force`：`git push` 带 `--force`、`-f`、短选项组合含 `f` 或 `--force-with-*`。
- 规则集中在 `crates/fulcrum-host/src/tools/shell/destructive.rs`，清单与匹配细节见 `docs/designs/0004-shell-runtime-and-git-bash.md`。脚本封装、别名、命令替换等不在覆盖范围内；其余命令以当前用户权限全权执行。
- 第一版不提供命令级沙箱、工作区外访问隔离、遥测或远程日志。

## 日志与可观察性

- 默认日志级别 `info`，写入用户状态目录：
  - Windows：`%LOCALAPPDATA%\fulcrum\fulcrum.log`
  - Unix：`~/.local/state/fulcrum/fulcrum.log`
  - 测试或特殊环境可用 `FULCRUM_LOG_DIR` 覆盖日志目录。
- 单文件上限 5 MB，保留 3 个滚动备份（`fulcrum.log.1`–`.3`）。
- `info` 只记录状态元数据（Turn/工具/审批状态与耗时），不记录完整对话原文与命令输出；需要时通过 `RUST_LOG=debug` 显式开启。
- 日志与错误输出在写入前脱敏 API Key、`Authorization`、`Bearer`、`api_key` 赋值、`FULCRUM_API_KEY` 赋值及 `sk-...` 令牌。
- 可通过 `RUST_LOG` 覆盖日志级别；不发送遥测。

## 开发与检查

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

聚焦测试：

```bash
cargo test -p agent-protocol
cargo test -p fulcrum-host
cargo test -p fulc
cargo test -p fulcrum-host --test shell          # 需要真实 Git Bash
cargo test -p fulcrum-host --test real_model_smoke -- --ignored --nocapture  # 需要真实配置与 FULCRUM_API_KEY
```

开发文档与当前进度见 `AGENTS.md`、`docs/plans/README.md`；产品规范见 `docs/specs/fulcrum_product_design_v0.4.md`；协议 v1 与 TUI 交接见 `docs/designs/0010-host-protocol-v1.md` 和 `docs/designs/0011-i9-acceptance-report.md`。

## Headless 开发命令

`fulc-headless` 支持普通输入（运行中作为 steer）、`/queue <text>`、`/retry`、`/new`、审批 `y`/其他取消、Ctrl+C 中断及 `quit`/EOF 退出。协议 v1 事件夹具位于 `crates/agent-protocol/tests/fixtures/v1/`，可用开发示例回放：

```bash
cargo run -p fulc --example replay_fixture -- crates/agent-protocol/tests/fixtures/v1/tool_shell.json
```
