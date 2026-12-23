# agent-tui T1 终端、主题与布局底座

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0013  
> 最后更新：2026-12-23  
> 关联：[TUI 设计方案](../specs/tui_design.md)、[TUI 开发计划](../plans/tui/tui-development-plan.md)、[agent-tui T0](0012-agent-tui-t0-contract-and-test-skeleton.md)

## 1. 背景

T0 已建立 `agent-tui` 的协议消费与测试骨架，但尚未提供真实终端生命周期、主题 token 解析、颜色降级与响应式布局。T1 按 TUI 设计第 3、4、8 章补齐这些底座，并生成首套响应式静态骨架快照。

## 2. 目标与非目标

- 目标：终端 raw mode、alternate screen、鼠标捕获、窗口标题、panic 清理与退出恢复；内置 `opencode` 主题 JSON 解析、`$hue`/`$token`/状态引用、truecolor/256/16/NO_COLOR 降级与 `system` 回退；全部 3.4 断点的 `compute_layout`；Home/Session 静态骨架和 glyphs。
- 非目标：完整按键/输入事件循环、PromptEditor 编辑能力、Markdown/Tool Block 完整渲染、Sidebar 交互与 Diff Viewer（T2–T5）。

## 3. 方案

### 3.1 模块

| 模块 | 职责 |
|---|---|
| `term.rs` | `TerminalControl` 抽象、`CrosstermControl` 实现、`TerminalGuard` 进入/恢复/失败回滚、panic hook 清理 |
| `theme.rs` | `ThemeFile` JSON 解析、引用解析、`ResolvedTheme`、`ThemeRenderer` 量化缓存、颜色能力与系统模式探测 |
| `assets/theme/opencode.json` | 内置 `opencode` 主题的 `base` + `dark`/`light` hue 色板与覆盖 |
| `layout.rs` | 3.4 常量、`LayoutOptions`、`compute_layout`、布局类型与 `prompt_max_height` |
| `glyphs.rs` | 词标、Prompt 边框、Tool/选区/状态图标 |
| `view.rs` | 保留 T0 探针；新增 `render_app` / `render_app_snapshot` / `render_app_buffer` 静态骨架渲染 |

### 3.2 终端生命周期

- `TerminalControl` 抽象 raw mode、alternate screen、鼠标捕获、标题与尺寸，便于注入测试替身。
- `TerminalGuard::enter` 依次启用 raw mode、进入 alternate screen、可选启用鼠标捕获、设置标题；任一步失败立即回滚已完成步骤。
- `restore` 幂等，按 `disable mouse → leave alternate → disable raw → restore title` 顺序执行；`Drop` 保底调用。
- panic hook 通过 `make_panic_hook` 将终端清理放在前一个 hook 之前；`cleanup_stdout_best_effort` 仅在终端处于活动状态时执行清理。
- 真实 Windows Terminal/ConPTY 的交互式验收留到后续接入入口时执行；T1 用可注入控制验证顺序、回滚、panic 清理与尺寸 resize 重排。

### 3.3 主题与量化

- `ThemeFile` 将 `base` 与模式覆盖展平为 token 表，将 `dark`/`light` 的 `hue` 分离为 hue 表。
- 支持 hex 3/4/6/8 位、`transparent`、`$hue.<name>.<step>`、`$token.path`；别名 `accent`/`interactive` → `blue`，`neutral` → `gray`；检测缺失引用、缺失 hue 与循环引用。
- 状态键按 `$hovered`/`$focused`/`$pressed`/`$selected`/`$disabled` 查找覆盖，缺省回退到基础 token。
- `ColorCapability` 支持 `TrueColor`、`Ansi256`、`Ansi16`、`NoColor`；`NO_COLOR` 非空时输出 `Color::Reset`；`ThemeRenderer` 缓存 `(path, state)` 量化结果。
- `ThemeMode::System` 在探测缺失时回退暗色；`COLORFGBG` 解析支持明暗探测。

### 3.4 布局与静态骨架

- 断点：宽度 `<60` 或高度 `<16` 只显示 `Terminal too small — resize to at least 60×16`；`≥108` 自动并排 Sidebar 42 列、主列 ≥64 列；`<108` 隐藏 Sidebar（`sidebar = hide` 在任意宽度隐藏）；宽度 `<86` 使用紧凑 Hints；高度 `<22` 隐藏副标题等装饰。
- Session 主列自上而下为 Transcript → Prompt → Hints → 状态栏；Sidebar 全高，内容含 Session Title、Context（80%/95% 阈值）、Todo、Modified Files 与底部 cwd。Prompt 高度至少 4 行且不超过 `min(12, 40% 高度)`。
- 组件只调用语义 token 颜色，不在 `view.rs` 中出现 `Color::` 字面量；`view_source_does_not_hardcode_colors` 测试守护该约定。

## 4. 验证方式

- `cargo test -p agent-tui`：
  - T0 原 10 个契约测试继续通过；
  - `t1_theme`（5）：内置主题暗/亮关键 token、状态覆盖与 hue、hex/引用/错误、颜色能力与 `NO_COLOR`、`system` 回退；
  - `t1_layout`（5）：8 个断点 × Home/Session × Sidebar 模式的越界/重叠检查、断点行为、过小终端、Prompt 高度上限；
  - `t1_view`（6）：Home 80×24 与 Session 8 个断点快照、明暗与 256/16/NO_COLOR 渲染、Context 阈值色、过小提示、resize 重排、无硬编码颜色；
  - `t1_term`（4）：进入/恢复顺序与幂等、无鼠标/标题恢复、失败回滚、panic hook 清理顺序。
- 快照位于 `crates/agent-tui/tests/snapshots/t1_*.snap`；更新方式为 `UPDATE_T1_SNAPSHOTS=1 cargo test -p agent-tui --test t1_view`。
- 质量门禁：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

## 5. 影响与风险

- 引入直接依赖 `crossterm 0.28`（与 `ratatui 0.29` 匹配），主题 JSON 资源随 crate 编译嵌入。
- 真实 Windows Terminal 的 raw mode/鼠标/标题行为仍需在接入可运行入口时手工确认；异常路径已有可注入测试覆盖。
- 当前静态骨架只展示基础文本条目，完整 Markdown/Tool Block 由 T4 承接。

## 6. 关联文档

- `docs/specs/tui_design.md` §3–§4、§8–§9
- `docs/plans/tui/tui-development-plan.md`
- `docs/designs/0012-agent-tui-t0-contract-and-test-skeleton.md`
