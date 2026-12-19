# ADR-0002：Host 与界面客户端共用命令/事件接口

> 性质：决策记录（adr）  
> 状态：已接受（accepted）  
> 日期：2026-12-19

## 背景

后端先行期间需要临时命令行入口；后续正式入口是全屏 TUI，且 `agent-tui` 是独立 crate，只负责展示与输入。如果 Headless 与 TUI 各自驱动 Agent 逻辑，会产生两套会话状态、两种事件顺序和两套取消语义，无法保证最终产品行为一致。原始 SSE、工具 JSON 和 Git 输出也不应泄漏给界面层重复解析。

## 决策

1. **Host 是唯一会话状态持有者。** Agent Loop、Turn 状态机、历史、steer/queue、审批、File Tracker 由 Host 维护；Headless 与 TUI 都只是客户端，通过命令/事件接口交互。
2. **接口使用有界 Tokio `mpsc` 通道。** 客户端发送命令（提交输入、中断、审批、重试、Diff 请求、新建会话等），Host 发送事件（流式文本、工具状态、Context、文件变化、审批请求、完成状态、错误等）；请求带关联 ID，Host 是输入接受、排队和状态变化的唯一事实源。
3. **事件面向展示且为结构化视图数据。** SSE 解析、Tool Call 组装、工具结果 JSON、Todo 提取、文件基线与 diff 计算都在 Host 完成；事件只携带 TUI 展示所需的稳定 ID、摘要、增量、状态和错误。状态类事件不可丢失；`AssistantDelta`、`ToolOutput` 等增量可以合并或丢弃。
4. **临时 Headless 是开发客户端。** 采用独立开发二进制 `fulc-headless`，复用同一 Host 接口与 Agent Loop，不进入正式 `fulc` 命令面；TUI 完成后隐藏或移除。
5. **协议类型保持轻量。** 契约类型放在不依赖 `reqwest`、`windows-sys` 等后端重依赖的协议模块中；TUI 阶段再按需抽为共享轻量 crate。`agent-tui` 不依赖整个后端库。

接口事件的完整字段和新增项（Diff 载荷、`@` 补全、排队确认、重试、Session 标题等）在后端 I0/I6/I7 中定义并通过夹具冻结；详细技术设计放入 `docs/designs/`。

## 备选方案

- **Headless 直接调用 Agent 内部函数，TUI 另行接入：** 未采用。会出现两套控制流，且 TUI 无法复用 Headless 验证过的事件语义。
- **TUI 通过直接依赖后端库并读取内部状态：** 未采用。破坏 `agent-tui` 的独立边界，使界面与后端实现耦合。
- **所有事件均不可丢、不合并：** 未采用。高频 token 与命令输出会阻塞或淹没界面，因此状态事件与增量事件采用不同可靠性规则。

## 后果

- 后端 I0 必须先确定契约 v0；Headless 阶段形成的事件夹具可直接作为 TUI 阶段测试输入。
- 所有交互功能需要先定义 Host 语义，不能只在客户端“看起来正确”。
- 临时开发入口不得演变成第二产品入口；其生命周期受 ADR-0001 约束。

## 关联

- [ADR-0001：后端最小闭环优先于完整 TUI](0001-backend-first.md)
- [后端开发计划](../plans/backend/backend-development-plan.md)
- [产品设计文档](../specs/fulcrum_product_design_v0.4.md) 第 12 章
