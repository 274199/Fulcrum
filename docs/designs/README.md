# 技术方案索引

> 性质：流程规范（process）  
> 状态：有效（active）  
> 最后更新：2026-12-23

`designs/` 保存协议、模块、关键实现和功能设计等技术方案。`draft` / `review` 方案仅供参考；只有 `accepted` 的方案才可作为实现约定。方案被采纳为产品基线时，把规范内容提炼到 `docs/specs/`，不要复制整篇方案。

新建方案请使用 [`docs/templates/design.md`](../templates/design.md)，文件命名为 `NNNN-kebab-title.md`。

## 当前方案

| 编号 | 方案 | 状态 | 适用范围 | 最后更新 |
|---|---|---|---|---|
| [0001](0001-host-protocol-v0.md) | Host 命令/事件契约 v0 | 已被取代（superseded） | `agent-protocol`、Host、Headless 与 TUI（历史） | 2026-12-22 |
| [0002](0002-model-client.md) | Model Client 与 SSE 流式解析 | 已接受（accepted） | `fulcrum-host::model` | 2026-12-20 |
| [0003](0003-tool-registry-and-basic-file-tools.md) | Tool Registry 与 read / edit / write | 已接受（accepted） | `fulcrum-host::tools` | 2026-12-20 |
| [0004](0004-shell-runtime-and-git-bash.md) | Shell Runtime 与 Git Bash | 已接受（accepted） | `fulcrum-host::tools::shell` | 2026-12-20 |
| [0005](0005-agent-loop-and-headless.md) | Agent Loop、Host Actor 与 Headless 纵向切片 | 已接受（accepted） | `fulcrum-host::{prompt,agent,host}`、`fulc-headless` | 2026-12-20 |
| [0006](0006-search-and-patch-tools.md) | Search and Patch Tools | 已接受（accepted） | `fulcrum-host::tools::{glob,grep,patch}` | 2026-12-20 |
| [0007](0007-host-control-semantics.md) | Host Control Semantics | 已接受（accepted） | `fulcrum-host::{host,agent}` | 2026-12-22 |
| [0008](0008-file-tracker-and-diff.md) | File Tracker 与 Diff 服务 | 已接受（accepted） | `fulcrum-host::tracker`、`fulcrum-host::host` | 2026-12-22 |
| [0009](0009-security-observability-and-startup-hardening.md) | 安全、可观察性与启动加固 | 已接受（accepted） | `fulc::logging`、`fulcrum-host::{redact,host}` | 2026-12-22 |
| [0010](0010-host-protocol-v1.md) | Host 命令/事件契约 v1 | 已接受（accepted） | `agent-protocol`、Host、Headless、TUI 交接 | 2026-12-22 |
| [0011](0011-i9-acceptance-report.md) | I9 验收与 TUI 交接记录 | 已接受（accepted） | I9 验收证据、真实模型验收、TUI 交接清单 | 2026-12-23 |
| [0012](0012-agent-tui-t0-contract-and-test-skeleton.md) | agent-tui T0 契约消费与测试骨架 | 已接受（accepted） | `agent-tui` 模块边界、状态归约、脚本化驱动与快照 | 2026-12-23 |
| [0013](0013-agent-tui-t1-terminal-theme-layout.md) | agent-tui T1 终端、主题与布局底座 | 已接受（accepted） | `agent-tui::{term,theme,layout,glyphs,view}` 与 T1 快照 | 2026-12-23 |
| [0014](0014-agent-tui-t2-vertical-slice.md) | agent-tui T2 纵向切片：Home → Session → 流式回复 | 已接受（accepted） | `agent-tui::{app,prompt,view}`、`fulc::tui` 与 `fulc-tui` 开发入口 | 2026-12-23 |
