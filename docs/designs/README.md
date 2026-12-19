# 技术方案索引

> 性质：流程规范（process）  
> 状态：有效（active）  
> 最后更新：2026-12-19

`designs/` 保存协议、模块、关键实现和功能设计等技术方案。`draft` / `review` 方案仅供参考；只有 `accepted` 的方案才可作为实现约定。方案被采纳为产品基线时，把规范内容提炼到 `docs/specs/`，不要复制整篇方案。

新建方案请使用 [`docs/templates/design.md`](../templates/design.md)，文件命名为 `NNNN-kebab-title.md`。

## 当前方案

| 编号 | 方案 | 状态 | 适用范围 | 最后更新 |
|---|---|---|---|---|
| [0001](0001-host-protocol-v0.md) | Host 命令/事件契约 v0 | 已接受（accepted） | `agent-protocol`、Host、Headless 与 TUI | 2026-12-19 |
