# ADR-0005：Todo Checklist 由 Host 解析并推送

> 性质：决策记录（adr）  
> 状态：已接受（accepted）  
> 日期：2026-12-22

## 背景

产品设计 §9 原先写“TUI 解析助手 Markdown Checklist 并展示”，但 ADR-0002 规定 Host 独占会话状态与展示视图数据提取，TUI 设计 §8.4 和 Host 协议设计也将 `TodoUpdated` 定义为 Host 事件。两处规范冲突会导致 TUI 与 Host 重复解析或状态不一致。

## 决策

1. **Host 负责从助手文本中提取 Checklist。** 在模型响应完成时（含中断保留文本的结束路径）解析最近一条包含 Checklist 的助手消息，解析失败或消息不含 Checklist 时保留上一版。
2. **Host 通过 `TodoUpdated` 推送展示数据。** 仅内容变化时发送；`NewSession` 清空状态并发送空列表；不新增 Todo 工具，也不把 Todo 当作执行事实。
3. **TUI 只展示 Host 提供的数据。** TUI 不解析助手 Markdown Checklist，不自行维护冲突的任务状态。
4. **同步修订规范。** 产品设计 §9 改为 Host 解析并经 `TodoUpdated` 下发的表述；协议字段与时序在协议 v1 设计中冻结。

## 备选方案

- **TUI 解析 Markdown：** 符合原产品设计 §9，但与 ADR-0002、TUI 设计及协议设计冲突，且 Headless/未来客户端需要各自重复实现解析。未采用。
- **TUI 与 Host 都解析并由 Host 覆盖：** 会产生两份解析规则与竞态，未采用。

## 后果

- 正面影响：所有客户端看到一致的 Todo 展示；业务解析留在 Host，TUI 保持纯展示与输入。
- 代价与约束：产品设计 §9 需要同步修订；解析规则受限于简单 Markdown Checklist，不承诺完整 Markdown AST。
- 后续需要同步更新的文档或索引：产品设计 §9、TUI 设计数据来源说明、`docs/designs/0010-host-protocol-v1.md`、决策索引。

## 关联

- 规范：[产品设计文档 §9](../specs/fulcrum_product_design_v0.4.md)、[TUI 设计方案 §8.4](../specs/tui_design.md)
- 计划/方案：[Host 命令/事件契约 v1](../designs/0010-host-protocol-v1.md)
- 其他 ADR：[ADR-0002 共用 Host 接口](0002-shared-host-interface.md)
