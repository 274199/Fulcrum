# Fulcrum TUI 开发计划（草案）

> 性质：执行计划（plan）  
> 状态：有效（active）  
> 适用范围：`agent-tui` 独立 crate（终端生命周期、主题、布局、组件、输入与交互）  
> 最后更新：2026-12-23  
> 前置决策：[ADR-0001 后端优先](../../decisions/0001-backend-first.md)、[ADR-0002 共用 Host 接口](../../decisions/0002-shared-host-interface.md)、[ADR-0004 Workspace 分层](../../decisions/0004-workspace-crate-boundaries.md)  
> 验收基线：[TUI 设计方案](../../specs/tui_design.md)

> 本计划只描述执行安排，不构成产品约束。本计划已于 2026-12-23 依据已冻结的协议 v1 与 v1 事件夹具重新核对并启动；此前“TUI 先行、以完整 Mock Host 冻结契约”的草案已被 ADR-0001 取代，不再作为执行依据。
>
> **当前进度：** T0（契约消费与测试骨架）、T1（终端、主题、布局底座）与 T2（Home → Session → 流式回复纵向切片）于 2026-12-23 完成，见 [设计 0012](../../designs/0012-agent-tui-t0-contract-and-test-skeleton.md)、[设计 0013](../../designs/0013-agent-tui-t1-terminal-theme-layout.md)、[设计 0014](../../designs/0014-agent-tui-t2-vertical-slice.md)；下一迭代 T3（PromptEditor 完整编辑能力）待开始。

## 1. 目标与边界

按 `docs/specs/tui_design.md` 交付 OpenCode V2 风格全屏 TUI，作为正式 `fulc` 的唯一交互入口。`agent-tui` 只负责展示与输入，不直接调用模型、执行工具、计算 diff 或提取 Todo；所有会话状态通过 Host 命令/事件接口交互（ADR-0002）。

**不在本计划内：** Session Tabs、持久化与恢复、Undo/Redo、Fork、Compact、多 Agent、Subagent、MCP、插件、Composer 多标签、图片/视频、`fulc mini`/`fulc run`、Shell 模式 `!`（P1 可选）、自定义主题目录与热加载。

## 2. 启动条件与依赖

| 阶段 | 可以开始的条件 | 必须使用 |
|---|---|---|
| T0–T1（契约消费、终端、主题、布局） | 后端 I4 完成，真实 Host 命令/事件与协议 v0 可用 | 真实 Host 协议类型与事件夹具；脚本化 Host 仅用于 UI 自动化测试 |
| T2–T5（对话、工具块、Sidebar、Diff） | 后端对应事件与 Provider 已落地（I4/I5/I7），字段可追溯 | 真实 Host 事件；不得在 TUI 内解析原始 SSE、工具 JSON 或 Git 输出 |
| T8 验收与正式接入 | 后端 I9 完成，协议 v1 冻结；Headless 已完成后端验收 | 真实 Host + 真实模型；去掉开发态测试入口对正式启动路径的影响 |

后端开发期间不以完整 Mock Host 预先冻结业务契约；TUI 可先准备不依赖业务数据的终端、主题、布局与编辑器基础工作，前提是不阻塞后端主线。

## 3. 迭代计划

估算按单主线、理想人日给出，TUI 启动时间取决于后端进度。

| 迭代 | 核心交付 | 退出验收 | 估算 |
|---|---|---|---|
| **T0 契约消费与测试骨架** | 建立 `crates/agent-tui`（仅依赖 `agent-protocol` 与 UI 库）及测试驱动（TestBackend、脚本化事件夹具、可注入时钟）；消费后端协议 v0：启动快照、事件、动作、错误、结构化 Tool/Diff 视图、补全候选、队列确认、审批、重试、标题；`cargo test -p agent-tui` 接入质量门禁 | 一条脚本完成“启动 → 事件 → 动作 → 退出”并生成首张快照；契约缺口反馈到后端而不是在 TUI 内补业务逻辑；`fmt`/`clippy`/测试通过 | 3–4 人日 |
| **T1 终端、主题、布局底座** | 终端初始化/恢复、raw mode、alternate screen、鼠标捕获、窗口标题、panic hook、resize；主题解析器、内置 `opencode` 明暗主题、hue/token/状态引用、truecolor/256/16 色与 `NO_COLOR`、`system` 探测与回退；`compute_layout` 与 3.4 节全部断点；最小尺寸提示；Home/Session 静态骨架与 glyphs | 60×16、80×24、86、100×30、107、108、120×40、200×60 快照无越界重叠；明暗与色彩降级可用；组件无硬编码颜色；正常退出、panic、resize 恢复有自动化或明确手工证据 | 6–8 人日 |
| **T2 纵向切片：Home → Session → 流式回复** | 命令/动作通道与状态归约；基础 Prompt 输入、空输入不提交、运行中仍可编辑；Home 首次提交进入 Session；User 消息、流式 Assistant 文本、Footer、Prompt 状态区、spinner、耗时、空闲/运行/leader 提示；steer、queue、中断动作与排队数量展示；通过真实 Host 运行最小场景 | 真实 Host + 实际模型完成“输入 → 流式回复 → 运行中继续输入并 steer/queue → Esc 中断 → 完成”；动作顺序、输入不丢失、Turn 结束竞态有测试 | 5–6 人日 |
| **T3 PromptEditor 完整编辑能力** | 字素光标与 CJK 宽度；各方向选区、按词移动/选区、行首行尾、删除；undo/redo；逻辑行与视觉折行；自动增高上限 12 行或 40% 高度及内部滚动；输入历史；长粘贴 chip 与提交时展开；IME 提交路径处理 | 中文、emoji、组合字符、多行折行、选区替换、粘贴阈值、chip 整体删除、undo/redo 有单元测试和快照；提交展开后的文本与粘贴内容一致 | 6–8 人日 |
| **T4 Transcript 与 Tool Block** | 完整 Markdown 渲染（标题、列表、代码块、链接、引用、表格、Checklist 文本）与流式更新；7 种 Tool Block 的摘要、正文、所有状态、折叠展开、错误自动展开、`shell` 尾部流式输出、修改类工具 diff 预览；错误/重试块；Transcript 自动贴底、上滚暂停、滚动键、长对话虚拟化 | 7 个工具各状态夹具全部通过；超过 10 行折叠、`Enter` 展开、错误自动展开、`d` 请求 Diff；上滚不被新输出拉回；长对话滚动性能达标 | 7–9 人日 |
| **T5 Sidebar 与 Diff Viewer** | Sidebar 容器与 Session Title（生成时 shimmer）、Context（真实/估算、80%/95% 阈值）、Todo（状态、超过 2 项折叠）、Modified Files（M/A/D 与增删行数、可聚焦、Enter 打开）、cwd 与 limit 提示、窄屏隐藏/接管。Diff Viewer 文件树、unified/split、单文件、切换范围、hunk/文件跳转、`gg`/`G`、标记已读自动跳转、3000 行以上分片虚拟渲染、大文件/二进制摘要、帮助、加载与错误状态 | 各断点下 Sidebar 不挤压主列；Sidebar 选中文件与 `/diff` 打开正确 Diff；6.6 节键位全部可用；大 patch 不一次构建全部行；基础语法着色可用且不阻塞主干 | 7–9 人日 |
| **T6 输入效率、命令与可配置键位** | `/` 斜杠命令补全与执行；`@` 文件模糊补全、`#行范围`、候选加载/无结果；`Ctrl+P` 命令面板；leader 超时与提示；全部 command ID 的默认键位及配置覆盖（字符串、数组、对象、`none`/`false`、`<leader>`）；`/new`、`/diff`、`/theme`、`/help`、`/quit`；外部编辑器挂起终端、编辑并回填 | 配置重绑定测试覆盖；补全弹窗全键位可用；`/new` 在运行中或已有历史时确认；外部编辑器保存退出后回填、取消不改草稿；leader 超时无残留状态 | 7–9 人日 |
| **T7 Permission、Dialog/Toast、鼠标与焦点** | DialogSelect/Confirm/Alert/Prompt/Help；统一焦点栈与 `Esc`/`Ctrl+C` 优先级、2 秒双击退出；Toast 自动消失与错误详情展开；仅由审批事件触发的内联 Permission Prompt、全屏 `Ctrl+F`、`Cancel` 默认焦点、确认/取消动作回传；鼠标滚轮、点击选择、点击打开 Diff 与文件树；各状态情境化 Hints | 覆盖层按优先级消费按键，Permission 显示时输入不泄漏到 Prompt；Confirm/Cancel 只发出正确动作；鼠标每项操作都有键盘等价路径；Dialog 超长内容可滚动 | 6–8 人日 |
| **T8 加固、验收与交接** | dirty 重绘、30–60ms 合并刷新、空闲不重绘、动画仅需要时运行；长对话、大 Diff、高频输出性能测量；PTY/ConPTY 自动测试与 Windows Terminal 手工验收（IME、组合键、粘贴、鼠标、truecolor、resize、异常退出恢复）；无障碍与 `NO_COLOR`；全尺寸/主题快照与交互回归；接入正式 `fulc` 入口并处理 Headless 的去留；编写已知限制 | `tui_design.md` 第 9 节 8 条验收全部有证据；第 6 章键位逐项核对；正常/panic/异常路径恢复终端；输入回显延迟 < 50ms；代理平台真实全流程验收通过 | 6–8 人日 |

**合计约 53–69 人日。** 单人约 11–14 周；两人并行时主题/布局/编辑器/Diff/覆盖层可与主循环分轨，约 7–9 周，但 T0、T2 纵向切片和 T8 验收保持串行。

## 4. 里程碑

- **T0 结束：** 后端协议可被 TUI 测试驱动消费，接口缺口有清单。
- **T2 结束：** 第一条真实纵向切片：Home → Session 流式回复、steer/queue、中断。
- **T4 结束：** Transcript 与全部工具块核心完成。
- **T7 结束：** 功能完整的 TUI 候选版，v1 标 ✅ 的组件均可用。
- **T8 结束：** TUI v1 验收候选，接入正式 `fulc`，Headless 按 ADR 处理。

## 5. 质量门禁

1. `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test -p agent-tui` 通过。
2. 新增交互必须有状态归约测试或脚本化事件场景测试；纯视觉变化必须有 TestBackend 快照。
3. 涉及终端能力的改动在 Windows Terminal 手工确认，能自动化的进入 ConPTY 测试。
4. `agent-tui` 不新增业务逻辑依赖；新增数据需求先反馈到 Host 协议，不在 TUI 内解析原始数据。
5. 每个迭代保留可运行的演示脚本，后续迭代不能破坏已有场景。

## 6. 风险与应对

| 风险 | 处理 |
|---|---|
| Windows Terminal 下部分组合键、IME、粘贴事件与 crossterm 能力不完全一致 | T1 前做真实验证；终端事件先归一化为 `InputEvent` 再进入键位系统；无法区分的组合键提供明确替代键位并写入文档，必要时在适配层补 Windows 平台处理 |
| TUI 与真实 Host 的事件语义漂移 | 直接消费协议 v1 与真实事件夹具；脚本化 Host 只用于 UI 自动化测试；发现字段不足时修改契约和 Host 测试，不绕过 Host 自造状态 |
| 流式 Markdown 重排、大 Diff、长对话卡顿 | 已完成消息按宽度缓存排版结果，只重算活动消息；增量合并；Transcript 和大 Diff 虚拟化；T4/T5 加入性能夹具 |
| 范围膨胀 | 不加入 v1 明确排除项；先保证 T2 纵向切片，再补广度；语法高亮采用可替换高亮器，保持 `syntax.*` 语义 token |
| `theme = system` 的明暗探测不可用 | 带超时的能力探测并缓存，失败回退暗色；探测不阻塞启动、不吞输入事件 |
| ConPTY 自动化成本不确定 | T0 做可行性试验；自动化覆盖 raw/alternate screen 恢复、resize、退出；IME、鼠标、真实配色保留手工验收清单 |

## 7. 实现约定

- 终端总宽在 86–107 时，手动切换 Sidebar 采用“替换主列、保留 Prompt”的接管方式，不叠加在 Transcript 上；在 T1 快照评审时确认。
- Syntax highlighting 按 Diff/代码块需要的基础语法着色实现；若 `syntect` 的构建或体积成本不可接受，用轻量高亮器替换，保持 `syntax.*` 语义 token。
- 本计划不重新定义产品行为；发现的规范空白先记录，按需新增 ADR 或修订规格。

## 8. 变更记录

| 日期 | 变化 | 原因 |
|---|---|---|
| 2026-12-19 | 创建草案（基于后端优先策略重排） | 原 TUI 先行方案被 ADR-0001 取代；本草案等待后端真实协议后核对 |
| 2026-12-23 | 依据协议 v1 核对并启动；T0 完成 | 后端 I9 与协议 v1 已冻结；新增 `agent-tui` T0 契约骨架、脚本化驱动与首张快照 |
| 2026-12-23 | T1 完成 | 新增终端生命周期、内置 `opencode` 主题与颜色降级、响应式布局与 Home/Session 静态骨架；8 断点快照与 panic hook/恢复测试通过 |
| 2026-12-23 | T2 完成 | 新增输入状态机、基础 Prompt、流式展示/Footer/Prompt 状态与 leader 提示；通过真实 Host 完成 steer/queue/中断最小场景；新增临时 `fulc-tui` 入口 |
