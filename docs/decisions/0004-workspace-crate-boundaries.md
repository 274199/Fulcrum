# ADR-0004：Workspace crate 分层：协议、Host、TUI、组合根

> 性质：决策记录（adr）  
> 状态：已接受（accepted）  
> 日期：2026-12-19

## 背景

产品设计文档 §11.3 最初建议使用根包（Host + 二进制）+ `agent-tui` 的两包布局。该方案下共享命令/事件类型没有干净的归属：

- 放在根包里，`agent-tui` 必须依赖整个后端库，违反 ADR-0002 的独立 UI 边界；
- 放在 `agent-tui` 里，Host 反过来依赖 UI crate；
- 两边各定义一套再做转换，会增加重复类型与语义漂移风险。

同时需要避免走向另一个极端：把 Model Client、Agent Loop、Tool Runtime、File Tracker、Config 全部拆成独立 crate。这些服务共享上下文、消息、工具结果和文件追踪等类型，过早拆分会迫使内部类型公开或产生 `common` 垃圾桶，并引入不必要的抽象层。

## 决策

采用虚拟 Cargo workspace，按以下四个边界划分 crate：

```text
crates/
├── agent-protocol/   # 仅 ID、命令、事件、结构化视图数据；只依赖 serde
├── fulcrum-host/     # 配置、Model Client、Agent Loop、工具、Shell、File Tracker、Host
├── agent-tui/        # 只负责展示与输入；TUI 阶段再创建
└── fulc/             # 组合根与二进制入口
```

依赖方向固定为：

```text
fulc ──> fulcrum-host ──> agent-protocol
  └────> agent-tui ─────> agent-protocol
```

1. **`agent-protocol`：** 共享命令/事件契约与结构化视图类型，不依赖 Tokio、Reqwest、Ratatui 或 Windows API。
2. **`fulcrum-host`：** 承载全部 Host 侧后端，内部按模块划分（`config`、`model`、`agent`、`tools`（含 `shell`）、`tracker`、`host` 等），不再按服务拆分 crate。
3. **`agent-tui`：** 仅依赖协议和 UI 库；不得依赖 `fulcrum-host`，不得持有模型、工具、文件追踪或 diff 计算逻辑。
4. **`fulc`：** 仅作为组合根与二进制入口，负责参数解析、启动前装配和连接 Host 与客户端；I0 只提供开发用 `fulc-headless`，TUI 阶段再增加 `fulc` 并接入 `agent-tui`。
5. **`agent-tui` 在 TUI 启动时创建**，不在 I0 放置空骨架。workspace 使用 `members = ["crates/*"]`，届时自动纳入。
6. **后续拆分门槛：** 只有当独立编译/测试、平台隔离或明确复用需求出现时，才从 `fulcrum-host` 拆出新的 crate（例如 Windows 专用 shell 代码），不预先按服务数量拆分。

## 备选方案

- **保留根包 + `agent-tui` 两包布局：** 未采用。协议类型无干净归属，Host 与二进制入口的依赖边界也无法由 Cargo 强制。
- **三包布局（根包承载 Host 与二进制 + `agent-protocol` + `agent-tui`）：** 未采用。少一个清单，但 `fulc` 作为组合根依赖 TUI 时，Host 库与 UI 依赖仍在同一个包内，无法由 Cargo 强制 Host 不依赖 TUI。
- **每个后端服务一个 crate：** 未采用。当前服务之间共享大量内部类型，拆分会带来循环依赖、公开面膨胀和人为 Trait 抽象，收益不足。

## 后果

- 产品设计文档 §11.3 的目录示意按本 ADR 更新；后端与 TUI 计划中的路径和命令以 `crates/*` 为准。
- 提交前验证命令为 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`，聚焦测试使用 `cargo test -p agent-protocol`、`cargo test -p fulcrum-host`、`cargo test -p fulc`。
- `agent-protocol` 的类型变更同时影响 Host 与 TUI；v0 阶段允许带测试演进，v1 在 I9 冻结。
- `agent-tui` 的创建推迟到 TUI 迭代，I0 不增加空 crate 和未使用依赖。

## 关联

- [ADR-0002：Host 与界面客户端共用命令/事件接口](0002-shared-host-interface.md)
- [Host 命令/事件契约 v0](../designs/0001-host-protocol-v0.md)
- [后端开发计划](../plans/backend/backend-development-plan.md)
- [产品设计文档 §11.3](../specs/fulcrum_product_design_v0.4.md)
