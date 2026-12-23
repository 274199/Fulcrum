# 有效决策索引

> 性质：流程规范（process）  
> 状态：有效（active）  
> 最后更新：2026-12-22

这里只列**当前仍有效**的已接受决策（accepted）。`proposed`、`rejected` 和 `superseded` 的 ADR 不作为约束，也不进入本表；被取代的 ADR 保留原文件并标注状态，由新 ADR 替代。

| 编号 | 决策 | 状态 | 日期 | 一句话结论 |
|---|---|---|---|---|
| [ADR-0001](0001-backend-first.md) | 后端最小闭环优先于完整 TUI | 已接受 | 2026-12-19 | 先让真实模型通过工具完成任务并稳定 Host 接口，再全面开发 TUI |
| [ADR-0002](0002-shared-host-interface.md) | Host 与界面客户端共用命令/事件接口 | 已接受 | 2026-12-19 | Host 独占会话状态；Headless 与 TUI 都只是客户端；临时 Headless 为开发专用 |
| [ADR-0003](0003-document-authority-and-model-context.md) | 文档分层与模型上下文边界 | 已接受 | 2026-12-19 | 代码是现状事实源；仅 `AGENTS.md` 默认进入模型上下文，其余文档按需读取 |
| [ADR-0004](0004-workspace-crate-boundaries.md) | Workspace crate 分层 | 已接受 | 2026-12-19 | `agent-protocol`、`fulcrum-host`、`agent-tui`、`fulc` 四层；Host 内部按模块划分，不按服务拆 crate |
| [ADR-0005](0005-todo-extraction-owned-by-host.md) | Todo Checklist 由 Host 解析并推送 | 已接受 | 2026-12-22 | Host 解析助手 Markdown Checklist 并通过 `TodoUpdated` 提供，TUI 只展示 |

## 维护规则

- 新建决策使用 `docs/templates/adr.md`，编号连续递增（`NNNN-kebab-title.md`）。
- 只有状态变为 `accepted` 后才加入本表；被新 ADR 取代时从本表移除，并在旧 ADR 中写 `superseded by NNNN`。
- 本表只写一句话结论和链接，不复制 ADR 正文。
- 模型处理架构或长期取舍问题时先读本表，再按需读取对应 ADR；不要默认读取全部决策文件。
