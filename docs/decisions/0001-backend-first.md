# ADR-0001：后端最小闭环优先于完整 TUI

> 性质：决策记录（adr）  
> 状态：已接受（accepted）  
> 日期：2026-12-19

## 背景

项目处于启动阶段，只有设计文档，没有源码。完整 TUI 工作量较大，但 TUI 只消费 Host 的事件与动作；产品能否成立主要取决于后端能否可靠完成模型调用、Tool Call 组装、工具执行、文件修改与取消/恢复，尤其是 Windows + Git Bash 下的进程树与输出控制。先以模拟后端开发完整 TUI，会推迟真实能力验证并增加契约返工风险。

## 决策

1. **先交付后端最小可运行闭环：** Model Client、Agent Loop、`read` / `write` / `edit` / `shell` 与临时 Headless 开发客户端；真实模型能够完成一次“理解 → 修改 → 运行检查 → 最终答复”。
2. 随后补齐 `glob` / `grep` / `patch`、steer/queue/retry 等控制语义、File Tracker / Diff 服务、安全与可观察性加固。
3. **TUI 全面开发放在后端事件与协议稳定之后。** 后端接口和真实事件稳定后，可并行启动不依赖业务数据的 TUI 基础工作（终端生命周期、主题、布局、编辑器）；流式对话、Tool Block、Sidebar、Diff Viewer 必须基于真实事件契约，不用模拟数据冻结业务契约。
4. 临时 Headless 入口仅作为开发与验收客户端，TUI 完成后隐藏或移除，不进入正式 `fulc` 命令面。

## 备选方案

- **TUI 先行：** 未采用。终端、主题、编辑器和布局可以独立开发，但完整 TUI 依赖的大量数据形态尚不存在，容易形成猜测契约和返工。
- **后端全部完成后再启动任何 TUI 工作：** 不作为强制要求。允许在后端事件稳定后并行推进 TUI 基础设施，以缩短总周期；但不得反向阻塞后端闭环或改变本 ADR 的第 1–3 条顺序。

## 后果

- 当前执行计划为 [`docs/plans/backend/backend-development-plan.md`](../plans/backend/backend-development-plan.md)。
- 较晚才能提供正式的全屏交互入口；期间使用临时 Headless 客户端验收后端。
- TUI 计划保持草案，启动前需基于真实协议重新核对；`docs/specs/tui_design.md` 的验收基线不变。

## 关联

- [ADR-0002：Host 与界面客户端共用命令/事件接口](0002-shared-host-interface.md)
- [产品设计文档](../specs/fulcrum_product_design_v0.4.md) 第 19 章（实施顺序以本 ADR 为准调整）
- [TUI 设计方案](../specs/tui_design.md)
