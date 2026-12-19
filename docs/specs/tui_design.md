# Fulcrum TUI 设计方案

**版本：** v0.2（对应产品设计文档 v0.4）  
**状态：** TUI 设计基线  
**参考基线：** OpenCode V2 CLI TUI（全屏 `opencode` 界面）  
**实现技术：** Rust `ratatui` + `crossterm`，独立 `agent-tui` crate

> 性质：规范（spec）  
> 状态：有效（active）

---

## 1. 概述与基线

### 1.1 设计目标

Fulcrum 第一版采用全屏 TUI，作为唯一交互入口。TUI 的布局、组件语义、配色体系和交互方式**完全参考 OpenCode V2 CLI TUI**，由 Fulcrum 团队以 Rust 重写实现，不引用 OpenCode 源码。

TUI 只负责展示与输入，不直接执行业务逻辑；所有会话状态由 Host（Agent Loop / Tool Runtime）维护，通过事件与动作通道与 TUI 通信。

### 1.2 参考来源

| 来源 | 用途 |
|---|---|
| OpenCode V2 文档：CLI TUI（`docs/cli/tui`） | 首页、会话界面、Prompt、侧栏、`@`/`/`/`!`、权限与工作流交互 |
| OpenCode V2 文档：Theme（`docs/cli/theme`）、Themes（`docs/themes`） | 主题 token 结构、hue 色板、状态与语义分组、默认主题 |
| OpenCode V2 文档：Keybinds（`docs/cli/keybinds`）、Settings（`docs/cli/config`） | 默认键位、leader 键、设置项语义 |
| OpenCode 仓库 `anomalyco/opencode`（分支 `dev`）`packages/tui/src` | 布局常量、默认主题 `theme/assets/v2/opencode.json`、组件结构与键位实现 |

### 1.3 设计原则

- **视觉对齐**：布局槽位、组件外观、配色 token 和默认键位与 OpenCode 保持一致；不自行发明独立视觉风格。
- **键盘优先、鼠标可选**：所有鼠标交互都有键盘等价操作。
- **状态驱动**：TUI 渲染只依赖可序列化的 UI 状态，事件驱动增量更新。
- **中文与 Windows 友好**：CJK 宽度计算、IME 组合输入、Windows Terminal 与 Git Bash 环境优先。
- **裁剪而不改形**：OpenCode 中超出 Fulcrum v1 范围的能力不在第一版交付，但布局槽位与组件模型保留扩展空间。

---

## 2. 范围与裁剪

### 2.1 v1 采纳（对齐 OpenCode）

- 全屏 TUI、Home 与 Session 两种屏幕
- 左侧连续 Transcript（Scrollback）+ 右侧 Sidebar + 底部 Prompt + Hints 的会话布局
- 主题 token 体系与默认 `opencode` 主题（深色 / 浅色）
- 连续对话流：User / Assistant（Markdown 渲染）/ 通用 Tool Block（`read`/`glob`/`grep`/`edit`/`write`/`patch`/`shell`）/ 错误与系统消息 / Assistant Footer
- Prompt Widget：多行输入、选区、undo/redo、IME、长粘贴 chip、外部编辑器回填
- `@` 文件路径补全、`/` 斜杠命令、`Ctrl+P` 命令面板、`Ctrl+X` leader 键
- 运行中 steer 与排队提交、中断当前 Turn
- Sidebar：Session Title、Context、Todo、Modified Files
- 全屏 Diff Viewer（文件树 + unified/split patch + 已读标记）
- 内联 Permission Prompt（Fulcrum 适配：仅 `shell` 破坏性命令确认）
- Dialog、Toast、Help、外部编辑器、终端标题
- 键位可配置（与 OpenCode `keybinds` 结构一致）

### 2.2 v1 裁剪（OpenCode 有、Fulcrum 暂不建设）

| 能力 | 处理 |
|---|---|
| 多 Session Tabs / 最近会话 / 会话恢复与持久化 | 不交付；左侧标签栏槽位保留 |
| Undo / Redo（回滚代码）、Fork、Compact、`/btw` 旁问 | 不交付；依赖检查点或上下文压缩机制 |
| 多 Agent、模型切换、Provider 切换、Variant | 不交付；单模型单 Agent |
| Subagent、MCP、插件、Composer 多标签（Shell/Jobs/Subagents/Terminals）、终端面板 | 不交付 |
| 图片 / 视频附件预览 | 不交付；纯文本 v1 |
| `opencode mini` / `opencode run` 非全屏模式 | 不交付；v1 仅全屏 TUI（阶段一验收可临时提供非 TUI 入口） |
| Shell 模式 `!` | P1 可选；复用 Shell Runtime（`shell` 工具），可在 v1 后期加入 |
| 自定义主题目录与在线主题切换 | 主题 JSON 结构兼容并预留目录加载；v1 仅内置 `opencode` 明/暗与 `system` |

---

## 3. 布局

### 3.1 全局约定

- 启动 `fulc` 进入 alternate screen；退出、panic 或异常路径均需恢复光标、终端模式、鼠标捕获与窗口标题。
- 最小可用终端尺寸 **60×16**；低于最小值时不绘制界面，仅提示 `Terminal too small — resize to at least 60×16`。
- 推荐尺寸 ≥100×30。
- 颜色能力：truecolor 优先（Windows Terminal 支持），降级到 256 色、16 色。
- 所有文本按显示宽度换行与截断（`unicode-width` / `unicode-segmentation`），CJK 与 emoji 不按字节或码点切分。
- 动画与重绘帧率 30–60Hz，仅在状态变化（dirty）时重绘；流式文本和命令输出按时间窗合并刷新。

### 3.2 Home 屏幕

启动后、首次提交输入前的屏幕，对应 OpenCode 首页：

```text
┌────────────────────────────────────────────────────────────────┐
│                                                                │
│                    ▟▙  Fulcrum                                 │  ← 块状 ASCII 词标
│              minimal coding agent · v0.1.0                     │  ← muted 副标题
│                                                                │
│                                                                │
│   ┃ ╭──────────────────────────────────────────────────────╮   │
│   ┃ │ ❯ 描述你要完成的开发任务……                           │   │  ← Prompt Widget
│   ┃ │                                                      │   │
│   ┃ │ model · provider                       42k/128k 33%  │   │  ← Metadata row
│   ┃ ╰──────────────────────────────────────────────────────╯   │
│   ┃                                                            │
│   Enter send · Shift+Enter newline · Ctrl+P commands           │  ← Hints row
│   ~/code/project                                               │  ← cwd（muted）
└────────────────────────────────────────────────────────────────┘
```

- 纵向居中：logo 在上、Prompt 在下，底部保留 Hints 与 cwd。
- logo 采用与 OpenCode 相同的块状 ASCII 风格，替换为 Fulcrum 词标与版本号；高度不足 20 行时隐藏副标题，极窄终端仅保留词标。
- 首次 `Enter` 成功提交后创建 Session，进入 Session 屏幕；空输入不提交。
- 支持 `?` / `/help` 打开帮助对话框、`Ctrl+P` 打开命令面板。

### 3.3 Session 屏幕

对应 OpenCode 会话主界面：左侧为 Transcript + Prompt + Hints 的主列，右侧为全高 Sidebar。

```text
┌──────────────────────────────────────────────────────────┬──────────────────────────────┐
│ User                                                     │ Session title                │
│ 请为项目增加……                                           │ (shimmer while generating)   │
│                                                          │                              │
│ Assistant                                                │ Context                      │
│ 我先检查项目现有结构。                                   │ 42,000 tokens                │
│                                                          │ 33% used · 97% cached        │
│  ▎ shell ✓ 0.2s                                          │ $0.12 spent                  │
│  ▎ $ find . -maxdepth 2 -type f                          │                              │
│  ▎ ./Cargo.toml                                          │ Todo                         │
│  ▎ …  (collapsed · 14 more lines · Enter to expand)      │ □ 理解现有结构               │
│                                                          │ ✓ 设计实现方案               │
│ Assistant                                                │ □ 实现功能                   │
│ 接下来修改 src/main.rs。                                 │ ◐ 运行测试                   │
│ ─────────────────────────────────────────────            │                              │
│ build · your-model · 12.3s · 80 tok/s                    │ Modified Files               │
│                                                          │ M src/main.rs      +12 −4    │
│                                                          │ A src/feature.rs   +80       │
│                                                          │ D old_file.rs      −20       │
│                                                          │                              │
│                                                          │ ~/code/project               │
├──────────────────────────────────────────────────────────┴──────────────────────────────┤
│  ┃ ╭────────────────────────────────────────────────────────────────────────────────╮  │
│  ┃ │ ❯ 输入任务……                                                                   │  │
│  ┃ │   [Pasted text #1 · 120 lines]                                                 │  │
│  ┃ │ model · auto                                   42k/128k 33% · $0.12            │  │  ← Metadata row
│  ┃ ╰────────────────────────────────────────────────────────────────────────────────╯  │
│  ┃ Enter send · Shift+Enter newline · @ files · / commands · Esc interrupt                │  ← Hints
│  ~/code/project                              Ctrl+P commands · Ctrl+X b sidebar · ? help │
└──────────────────────────────────────────────────────────────────────────────────────────┘
```

- Sidebar 占满右侧全高；主列自上而下为 Transcript → Prompt → Hints。
- 运行中的活动状态（spinner、`Working…`、耗时）显示在 Prompt 底部状态区（Prompt Footer），不额外占用独立行；空闲时隐藏动画与中断提示。
- 每条 Assistant 消息底部显示简短 footer：`agent · model · 耗时 · 输出速度`；被中断时追加 `interrupted`。
- 差异统计、文件状态、待确认权限等都以组件形式嵌入上述槽位，不改变整体骨架。

### 3.4 布局规则与常量

直接采用 OpenCode `packages/tui/src/ui/layout.ts` 的默认值：

| 常量 | 值 | 含义 |
|---|---|---|
| `SESSION_SIDEBAR_WIDTH` | 42 | Sidebar 默认宽度（列） |
| `SESSION_SIDEBAR_MAX_WIDTH` | 72 | Sidebar 最大宽度 |
| `SESSION_CONTENT_MIN_WIDTH` | 44 | 对话主列最小宽度 |
| `SESSION_CONTENT_PREFERRED_WIDTH` | 64 | 对话主列首选宽度 |
| `SESSION_PANEL_SPLIT_MIN_WIDTH` | 108 | 并排停靠的最低总宽度（64 + 44） |
| `SESSION_TABS_COMPACT_WIDTH` | 5 | 会话标签栏紧凑模式宽度（v1 不使用） |
| `SESSION_TABS_COMPACT_BREAKPOINT` | 12 | 会话标签栏紧凑断点（v1 不使用） |
| `DIALOG_WIDTH` | 60 / 88 / 116 | 对话框 medium / large / xlarge 宽度 |
| `DIALOG_INSET` | 3 | 对话框左右内缩 |
| `dialogTopGap` | 行高 / 4 | 对话框默认顶部留白（内容超高时上移适配） |

**Sidebar 区块顺序（v1）**：Session Title → Context → Todo → Modified Files → 底部 cwd。

**响应式规则**

| 条件 | 行为 |
|---|---|
| 总宽 ≥ 108 且 `sidebar = auto` | 对话主列 ≥64 列 + 右侧 Sidebar 42 列并排 |
| 86 ≤ 总宽 < 108 | Sidebar 接管/隐藏，不压缩对话主列至 44 列以下；`Ctrl+X b` 可手动呼出 |
| 60 ≤ 总宽 < 86 且高度 ≥ 16 | Sidebar 隐藏；Prompt 满宽；Hints 进入紧凑模式；Metadata 截断次要信息 |
| 总宽 < 60 或高度 < 16 | 不绘制主界面，显示 resize 提示 |
| 高度 < 22 | 隐藏非必要装饰（如 onboarding/提示卡片） |
| 任意尺寸 | Transcript 始终保持最小可视高度；Prompt 最大 12 行或终端高度 40%，超出内部滚动 |
| 终端 resize | 立即重排；Transcript 按新宽度重算换行并保持底部跟随或原位置 |

---

## 4. 配色与主题系统

### 4.1 主题模型（沿用 OpenCode V2）

- 主题由三部分组成：`base`（所有模式共享的完整语义 token 树）+ `light` / `dark`（完整 9 阶 hue 色板及可选 token 覆盖）。模式只继承同一文件的 `base`，不继承内置主题或彼此。
- 颜色取值：hex（3/4/6/8 位）、`transparent`，或引用 `$hue.<name>.<step>`、`$token.path`。
- 8 个基础色相：`gray、red、orange、yellow、green、cyan、blue、purple`；3 个别名：`accent、interactive、neutral`；每色相 9 阶（100→900）。`categorical` 是有序色相数组，用于区分重复或并排项。
- 语义 token 分组：

| 分组 | 用途 |
|---|---|
| `text` | base、muted、faint、selection、action（primary/secondary/destructive）、formfield、feedback（error/warning/success/info） |
| `background` | base、selection、raised（base/high/max）、action、formfield、feedback |
| `border` / `scrollbar` | 边框与滚动条 |
| `diff` | text（added/removed/context/hunkHeader）、background、highlight、lineNumber |
| `syntax` | comment、keyword、function、variable、string、number、type、operator、punctuation |
| `markdown` | text、heading、link、linkText、code、blockQuote、emphasis、strong、horizontalRule、listItem、listEnumeration、image、imageText、codeBlock |
| `@dialog` | 对话框上下文内对任意分组的覆盖（如背景提升到 `background.raised.base`） |

- 交互状态键：`$hovered`、`$focused`、`$pressed`、`$selected`、`$disabled`；未指定的状态回退到 `base` 或最近一层。
- **所有组件只使用语义 token，不在组件中硬编码颜色。**
- 默认内置主题：`opencode`（深色/浅色双模式）。配置示例：

```toml
[ui]
theme = "opencode"        # 内置主题名；system 表示跟随终端
theme_mode = "system"     # system | dark | light
sidebar = "auto"          # auto | hide
mouse = true
animations = true
```

- 主题 JSON 结构与 OpenCode 兼容，为后续从 `~/.config/fulcrum/themes/<name>.json` 加载同名格式自定义主题预留（v1 默认仅内置 `opencode` 与 `system`）。
- 颜色量化：truecolor 直接输出；256 色映射到最近 xterm 索引；16 色映射到最近 ANSI 颜色；映射结果按主题缓存。

### 4.2 默认主题 `opencode` 关键色值

以下数值取自 OpenCode 仓库默认主题 `packages/tui/src/theme/assets/v2/opencode.json`（v2），Fulcrum 内置主题直接复刻。

**基础语义色（base 共享 + 模式差异）**

| Token | Dark | Light | 用途 |
|---|---|---|---|
| `text.base` | `#ffffff` | `#101010` | 主文字 |
| `text.muted` | `#808080` | `#808080` | 次要文字、标签、Hints 动作名 |
| `text.faint` | = muted | = muted | 取消态、弱化标记 |
| `text.selection` / `background.selection` | `#7699fe` / `#7699fe` | `#6c8ffe` / `#6c8ffe` | 文本选中 |
| `text.feedback.error` | `#ef6c6c` | `#ec6262` | 错误、删除、失败 |
| `text.feedback.warning` | `#f5a742` | `#d68c27` | 警告、进行中（in_progress） |
| `text.feedback.success` | `#9ee77a` | `#62ec62` | 成功、完成 |
| `text.feedback.info` | `#7699fe` | `#6c8ffe` | 信息、聚焦 |
| `background.base` | `#080808` | `#ffffff` | 全局背景 |
| `background.raised.base` | `#141414` | `#f2f2f2` | Sidebar、对话框、面板底色 |
| `background.raised.high` | `#202020` | `#eeeeee` | 弹窗内更高一层表面 |
| `background.raised.max` | `#303030` | `#e6e6e6` | 最高层表面、hover 填充 |
| `background.action.primary.$focused` | `#23344b` | `#d3ddf8` | 主操作聚焦背景 |
| `background.action.destructive` | `#ef6c6c` | `#ec6262` | 危险按钮背景 |
| `text.action.destructive` | `#080808` | `#101010` | 危险按钮文字 |
| `border.base` | `#484848` | `#b8b8b8` | 边框、Prompt 竖线 |
| `scrollbar.base` | `#606060` | `#a0a0a0` | 滚动条 |
| `text.action.primary.$selected` | `#7699fe` | `#6c8ffe` | 主操作选中文字（interactive.400） |
| `text.action.secondary.$focused` | `#93a2b7` | `#6e7380` | 次操作聚焦（interactive.200） |

**Diff**

| Key | Dark | Light |
|---|---|---|
| `diff.text.added` | `#4fd6be` | `#1e725c` |
| `diff.text.removed` | `#c53b53` | `#c53b53` |
| `diff.text.context` / `hunkHeader` | `#828bb8` | `#7086b5` |
| `diff.background.added` | `#20303b` | `#d5e5d5` |
| `diff.background.removed` | `#37222c` | `#f7d8db` |
| `diff.background.context` | `#141414`（neutral.700） | `#f2f2f2`（neutral.700） |
| `diff.highlight.added` | `#b8db87` | `#4db380` |
| `diff.highlight.removed` | `#e26a75` | `#f52a65` |
| `diff.lineNumber.text` | `#8f8f8f` | `#595959` |
| `diff.lineNumber.background.added` | `#1b2b34` | `#c5d5c5` |
| `diff.lineNumber.background.removed` | `#2d1f26` | `#e7c8cb` |

**Syntax**

| Key | Dark | Light |
|---|---|---|
| comment | `#808080` | `#8a8a8a` |
| keyword | `#9d7cd8` | `#d68c27` |
| function | `#fab283` | `#3b7dd8` |
| variable | `#e06c75` | `#d1383d` |
| string | `#7fd88f` | `#3d9a57` |
| number | `#f5a742` | `#d68c27` |
| type | `#e5c07b` | `#b0851f` |
| operator | `#56b6c2` | `#318795` |
| punctuation | `#eeeeee` | `#1a1a1a` |

**Markdown（Dark；Light 由内置主题文件提供）**

| Key | Dark | Key | Dark |
|---|---|---|---|
| text | `#eeeeee` | heading | `#9d7cd8` |
| link | `#fab283` | linkText | `#56b6c2` |
| code | `#7fd88f` | blockQuote | `#e5c07b` |
| emphasis | `#e5c07b` | strong | `#f5a742` |
| horizontalRule | `#808080` | listItem | `#fab283` |
| listEnumeration | `#56b6c2` | image | `#fab283` |
| imageText | `#56b6c2` | codeBlock | `#eeeeee` |

**Dark hue 色板（`opencode` 主题实际覆写的色相；Light 同理保存在主题文件）**

```text
gray   : 100 #ffffff  200 #b0b0b0  300 #808080  400 #444444  500 #303030  600 #202020  700 #141414  800 #101010  900 #080808
blue   : 100 #f1f4ff  200 #93a2b7  300 #6d7a8d  400 #7699fe  500 #426097  600 #23344b  700 #162333  800 #0d1621  900 #050a12
orange : 100 #f6f0eb  200 #b09c8d  300 #807770  400 #ecb081  500 #896b50  600 #42372c  700 #2c241d  800 #1b1612  900 #0d0907
purple : 100 #f7f2ff  200 #af9eba  300 #7d7492  400 #a383e2  500 #685588  600 #3b3347  700 #241e2c  800 #130f18  900 #0c080e
red    : 100 #fff2f2  200 #b09492  300 #90706f  400 #ef6c6c  500 #90494a  600 #4a2e2e  700 #2e1f1f  800 #1a1313  900 #0d0909
green  : 100 #f1f1f1  200 #c5cfc5  300 #8f9c8f  400 #9ee77a  500 #499049  600 #2c422c  700 #1f2e1f  800 #131a13  900 #090d09
别名    : accent = $hue.blue   interactive = $hue.blue   neutral = $hue.gray
```

> 说明：内置 `opencode` 主题只覆写上述 6 个基础色相与 3 个别名，未使用 `yellow` / `cyan`；自定义主题可按 OpenCode 规范定义全部 8 个色相。

**对话框表面（`@dialog`）**

- 背景：`@dialog.background.base = $background.raised.base`（Dark `#141414`，Light `#fafafa`）。
- 对话框内 hover：primary / secondary 用 `background.raised.max`（Dark `#303030`）。
- 对话框 footer 次要文字：`text.muted = $hue.neutral.200`（Dark `#b0b0b0`）。
- 对话框提升层级时使用 `raised.high` / `raised.max`，不另造颜色。

### 4.3 组件取色约定

| 组件 | Token 用法 |
|---|---|
| Prompt 边框 `┃` | 聚焦 `text.formfield.$focused`（`#7699fe`）；失焦 `border.base`；Shell 模式可用 `text.feedback.warning` |
| Hints 行 | 按键名 `text.base` 粗体；动作标签 `text.muted`；禁用/失焦时用 `text.action.primary.$disabled` 并 DIM |
| 选中行/文件树选中 | 背景或标记使用 `text.selection` / `background.selection`（`#7699fe`） |
| Session Title | `text.base` 粗体；生成标题期间 shimmer 动画以 `background.raised.base` 为底 |
| Context Pane | 标题 `text.base` 粗体；数值 `text.muted`；≥80% 用 `text.feedback.warning`，≥95% 用 `text.feedback.error` |
| Todo | pending `text.muted`；in_progress `text.feedback.warning`；completed 淡化为 `text.faint`；cancelled `text.faint` + 删除线 |
| Modified Files | 状态字母 `M/A/D` 与 `+n/−n` 使用 diff added/removed 语义色；路径 `text.base`；选中行高亮 |
| Tool Block | 标题/参数摘要 `text.base`；正文输出 `text.muted`；错误输出 `text.feedback.error`；成功状态 `text.feedback.success`；左侧强调条 `border.base` 或运行中 `text.feedback.info`；文件增删行数用 diff added/removed 语义色 |
| 错误消息 | `text.feedback.error`；警告 `text.feedback.warning`；提示 `text.feedback.info` |
| Toast | info `text.feedback.info`、success `text.feedback.success`、warning `text.feedback.warning`、error `text.feedback.error`；底色 `background.raised.high` |
| Dialog | `@dialog` surface；列表选中行用 `▌` 标记或 `background.raised.max` |
| Diff Viewer | 全部使用 `diff.*` 与 `syntax.*`，标题栏 `text.muted`，已读标记 `text.feedback.success` |
| Permission Prompt | 标题 `text.feedback.warning`；危险命令文本 `text.base`；Confirm 选项用 `background.action.destructive` + `text.action.destructive`；Cancel 为默认焦点（`text.action.primary.$selected` 或高亮条） |

---

## 5. AI Coding 组件清单

### 5.1 全局与消息流

| # | 组件 | 形态与内容 | 关键状态 | v1 |
|---|---|---|---|---|
| 1 | **Logo / Home** | 块状 ASCII 词标 + 版本 + 副标题 + Prompt + Hints + cwd | 窄屏降级 | ✅ |
| 2 | **Session Tabs Rail** | 水平/垂直会话标签、状态图标 | — | ❌ 槽位保留 |
| 3 | **Transcript（Scrollback）** | 连续对话流，无气泡；自动贴底，用户上滚后暂停跟随；可选滚动条（默认关） | 流式中 / 空闲 / 错误 | ✅ |
| 4 | **User Message** | 文本 + 粘贴 chip；无气泡，左对齐条目式排版 | 折叠 / 展开 | ✅ |
| 5 | **Assistant Message** | Markdown 渲染（标题、列表、代码块、链接、引用、表格等）；流式增量输出；Thinking/Reasoning 块默认隐藏（v1 不展示） | streaming / done / interrupted | ✅ |
| 6 | **Assistant Footer** | `agent · model · 12.3s · 80 tok/s`；被中断时追加 `interrupted`；tps 可配置关闭 | — | ✅ |
| 7 | **Tool Block（通用）** | 左侧 `▎` 强调条；标题行含工具名 + 参数摘要 + 状态图标/spinner + 耗时 + 结果统计；正文按工具类型渲染（见 5.1.1）；运行中显示末尾 N 行，完成后超过 10 行默认折叠为 `… K more lines · Enter to expand`；错误时自动展开错误尾部；可 `Enter` 展开/折叠，修改类工具可打开 diff 预览 | running / success / error / cancelled / timed_out / truncated | ✅ |
| 8 | **Working / Turn Status** | 位于 Prompt Footer：spinner + `Working…` 或活动标签 + 已耗时；右侧显示 `42k/128k 33% · $0.12`；空闲时隐藏 | busy / idle / cancelling | ✅ |
| 9 | **Queued / Steering 提示** | 运行中提交的输入：`Enter` = steer（当前 Turn 内尽快注入），`Ctrl+X Enter` = queue（当前 Turn 结束后发送）；显示 `1 queued` | 空 / 非空 | ✅ |
| 10 | **错误 / 重试块** | 网络失败、API 错误、SSE 异常等：错误摘要 + 可展开详情 + `Enter` 重试（若可重试）+ `Esc` 关闭 | — | ✅ |

#### 5.1.1 Tool Block 按工具的渲染样式

| 工具 | 标题行摘要 | 正文（折叠时 / 展开后） |
|---|---|---|
| `read` | `read  src/main.rs (120–200)` + 状态 + 耗时 | 带行号文本；超过 10 行默认折叠，`Enter` 展开查看当前页；错误显示原因 |
| `glob` | `glob  **/*.ts · 12 files` + 状态 | 路径列表；超过 10 行默认折叠 |
| `grep` | `grep  "timeout" in src · 8 matches` + 状态 | 按文件分组的 `路径:行号: 预览`，命中高亮；超过 10 行折叠 |
| `edit` | `edit  src/main.rs  +3 −1` + 状态 | unified diff 预览（增删背景、行号、语法高亮）；失败显示匹配错误 |
| `write` | `write  docs/a.md  created · 42 lines`（或 `overwritten`） | 内容预览前 N 行；默认折叠 |
| `patch` | `patch  3 files  +12 −4` + 状态 | 逐文件 `M/A/D/moved` + 增删行数；展开为逐文件 diff |
| `shell` | `shell  $ cargo test` + spinner/状态 + 耗时 + exit code | 合并输出流式显示末尾 N 行；完成后超过 10 行折叠；末尾展示 `exit code`、`timed out`、`truncated`；错误自动展开 |

- 修改类工具（`edit`/`write`/`patch`）的 diff 内容来自 `ToolFinished` 摘要或按需请求（`FileDiffRequested`），`Enter` 可展开/折叠或打开 Diff Viewer（`d`/快捷键见 6.6）。
- Tool Block 的展开/折叠为本地行为，不发起新的模型请求。

### 5.2 输入与 Prompt

| # | 组件 | 形态与内容 | 关键状态 | v1 |
|---|---|---|---|---|
| 11 | **Prompt Widget（Composer）** | 多行 textarea，自动增高（上限 12 行或 40% 高度，超过内滚）；placeholder 随机示例；光标/选区/undo-redo；IME 组合输入；粘贴 chip `[Pasted text #N · 120 lines]`；`Ctrl+X e` 外部编辑器回填 | 空闲 / 输入中 / 补全弹出 / 运行中可编辑 | ✅ |
| 12 | **Prompt Metadata Row** | 左侧 `model · auto`（Shell 模式显示 `Shell`）；右侧 context 使用率与费用；宽度不足时逐项截断 | — | ✅ |
| 13 | **Prompt Footer / Hints Bar** | 情境化提示：空闲 `Enter send · Shift+Enter newline · @ files · / commands`；运行中 `Enter steer · Ctrl+X Enter queue · Esc interrupt`；Shell 模式 `Esc exit shell mode`；leader 按下后显示 `Ctrl+X …` 等待提示；右侧 `Ctrl+P commands` 等 | idle / busy / shell / pending leader | ✅ |
| 14 | **Autocomplete Popup** | Prompt 上方浮层：`/` 斜杠命令、`@` 文件路径（支持 `#行范围`）；模糊过滤；选中行标记 `▌` 或高亮条；`Esc` 隐藏 | 打开 / 过滤 / 无结果 | ✅ |
| 15 | **Command Palette（`Ctrl+P`）** | 可搜索的全部动作列表，按组展示，最近使用优先 | — | ✅ |
| 16 | **External Editor Bridge** | `Ctrl+X e` 调用 `$VISUAL/$EDITOR` 编辑当前草稿，保存退出后回填；未设置时 toast 提示 | — | ✅ |
| 17 | **Shell 模式（`!`）** | 空 Prompt 输入 `!` 进入；命令直接由 Shell Runtime（`shell` 工具）执行，输出作为会话条目；`Esc` 退出不执行 | — | P1 可选 |

### 5.3 Sidebar

| # | 组件 | 形态与内容 | 关键状态 | v1 |
|---|---|---|---|---|
| 18 | **Sidebar 容器** | 右侧宽 42 列，`background.raised.base`，padding 左右 2；全高；内容可滚动 | 自动 / 隐藏 / 手动切换 | ✅ |
| 19 | **Session Title** | 会话标题；生成中 shimmer 动画；重命名（可选） | 待生成 / 生成中 / 完成 | ✅ |
| 20 | **Context Pane** | `42,000 tokens`、`33% used`、`97% cached`（可选）、`$0.12 spent`（有价格时）；无真实 usage 显示 `≈ 42k (est.)`；≥80% warning、≥95% error | 正常 / 警告 / 估算 | ✅ |
| 21 | **Todo Pane** | 解析助手 Markdown Checklist；`□` pending、`◐` in_progress、`✓` completed、`✗` cancelled；>2 项可折叠并显示 `(K remaining)`；仅展示，不参与执行状态 | 空 / 展开 / 折叠 | ✅ |
| 22 | **Modified Files Pane** | 相对 Session 基线的新增/修改/删除文件：`M/A/D path +n −n`；键盘可选，`Enter` 打开 Diff；无变化时隐藏 | 空 / 有文件 / 选中 | ✅ |
| 23 | **Sidebar Footer** | 当前工作目录 `~/code/project`；上下文接近上限时的 limit 提示 | — | ✅ |

### 5.4 Overlay、对话框与反馈

| # | 组件 | 形态与内容 | 关键状态 | v1 |
|---|---|---|---|---|
| 24 | **Diff Viewer** | 全屏面板：文件树（可 `b` 开关）+ unified/split patch；语法高亮、行号、增删背景与高亮；超过 3000 行分片虚拟渲染（每片 128 行）；顶部 scope 标识（v1：`Last turn` / `Session baseline`） | 打开 / 滚动 / 标记已读 / 关闭 | ✅ |
| 25 | **Permission Prompt** | 仅由 `shell` 工具的破坏性命令触发；内联在 Prompt 上方：标题 `Confirm destructive command`、命令预览（可滚动）、选项 `[Cancel] [Confirm]`（默认焦点 Cancel）；`Ctrl+F` 切换全屏预览 | 显示 / 全屏 / 确认 / 取消 | ✅ |
| 26 | **DialogSelect** | 选择列表对话框：标题、过滤输入、列表、footer hints；用于主题、帮助、设置等 | — | ✅ |
| 27 | **DialogConfirm / DialogAlert / DialogPrompt** | 确认框（危险操作默认焦点取消）、错误/告警详情（可滚动）、单行输入（校验错误就地显示） | — | ✅ |
| 28 | **DialogHelp** | 当前上下文按键表，分组展示，可滚动 | — | ✅ |
| 29 | **Toasts** | 右下角、Prompt 上方；info/success/warning/error；3–5 秒自动消失，error 停留更久或 `Enter` 展开详情 | 自动消失 / 手动关闭 | ✅ |
| 30 | **Terminal Title** | 设置窗口标题 `Fulcrum · <project>`；退出恢复 | — | ✅ |

---

## 6. 交互方式

### 6.1 通用约定

- **Leader 键 = `Ctrl+X`**，超时 2000ms（可配置 `leader.timeout`）。按下 leader 后 Hints 区显示 `Ctrl+X …` 等待提示；超时或按下未绑定键则取消本次组合。
- **键盘优先**：所有鼠标操作都有键盘等价操作。鼠标默认开启（`mouse = true`，OpenCode 默认行为；可设为 `false` 关闭）；滚轮 3 行/格（`scroll.speed = 3`，可配置，默认不加速）。开启鼠标捕获时，终端原生文本选择使用 `Shift+拖动`，或设置 `terminal.copy = select | manual`（Windows 默认 `manual`）。
- **焦点栈**（从高到低）：`Permission Prompt` → `Dialog` → `Diff Viewer` → `Autocomplete Popup` → `Sidebar 文件列表` → `Prompt`（默认焦点）。
- **Esc 统一语义**：关闭最上层（Dialog / Diff Viewer / Autocomplete / 取消 Permission）→ 若运行中则中断当前 Turn → 若空闲且输入非空则清空输入 → 否则无操作。
- **Ctrl+C 统一语义**：输入非空 → 清空输入；输入为空且运行中 → 第一次中断当前 Turn 并显示 `Ctrl+C: press again to quit`，2 秒内第二次按下退出；输入为空且空闲 → 2 秒内双击退出。
- **键位可配置**：配置中按 command ID 重绑定，支持字符串、字符串数组或 `{ key, preventDefault }` 对象；`"none"` 或 `false` 禁用；`<leader>` 引用 leader 键。command ID 命名与 OpenCode 对齐（见 6.9）。

### 6.2 Prompt 输入与编辑

| 动作 | 默认键 | 说明 |
|---|---|---|
| 提交 | `Enter` | 空闲时发送并创建/继续会话；运行中为 **steer** 当前会话 |
| 换行 | `Shift+Enter` / `Ctrl+Enter` / `Alt+Enter` / `Ctrl+J` | 多行输入 |
| 排队提交 | `Ctrl+X` 然后 `Enter` | 当前 Turn 结束后自动发送；Prompt Footer 显示 queued 数量 |
| 光标移动 | `←/→/↑/↓`、`Ctrl+B/F` | 字符/行移动 |
| 按词移动 | `Alt+B/F`、`Alt+←/→`、`Ctrl+←/→` | — |
| 行首/行尾 | `Ctrl+A` / `Ctrl+E` | 逻辑行 |
| 视觉行首尾 | `Alt+A` / `Alt+E` | 折行后的视觉行 |
| 选区 | `Shift+←→↑↓`、`Ctrl+Shift+A/E`、`Alt+Shift+A/E`、`Alt+Shift+←→` | 选区文本可复制/删除/替换 |
| 按词选区 | `Alt+Shift+B/F`、`Alt+Shift+←/→` | — |
| 删除字符 | `Backspace`、`Delete` / `Ctrl+D` / `Shift+Delete` | 有选区时删除选区 |
| 删前词 | `Ctrl+W` / `Ctrl+Backspace` / `Alt+Backspace` | — |
| 删后词 | `Alt+D` / `Alt+Delete` / `Ctrl+Delete` | — |
| 删到行尾/行首 | `Ctrl+K` / `Ctrl+U` | — |
| 删除整行 | `Ctrl+Shift+D` | — |
| 撤销 / 重做 | `Ctrl+-` / `Ctrl+.` | 仅输入区历史，不是文件回滚 |
| 历史上/下一条 | `↑` / `↓` | 自动补全未打开时；记录当前 Session 已提交输入 |
| 粘贴 | `Ctrl+V`（不拦截终端默认粘贴） | 长文本折叠为 chip；chip 作为整体删除 |
| 外部编辑器 | `Ctrl+X` 然后 `E` | 调用 `$VISUAL` / `$EDITOR`；保存退出后回填，`Enter` 发送 |
| 清空输入 | `Ctrl+C` | 输入非空时；不影响运行中的 Turn |
| 运行中编辑 | 直接输入 | 模型/命令输出期间输入区始终可编辑 |
| 中文输入法 | — | IME 组合期间不触发单键快捷键；提交按 Unicode 文本 |
| 全选 | `Super+A`（终端支持时）；否则用选区组合键 | 可选 |

- 长粘贴判定：粘贴文本超过 3 行或超过 500 字符时折叠为 `[Pasted text #N · K lines]` chip；提交时展开为完整文本；`prompt.paste = compact | full` 可配置。
- 输入区永不阻塞：模型流式输出、`shell` 命令执行、文件工具执行与 Diff Viewer 打开前均保持草稿内容与光标位置。

### 6.3 补全、命令与模式

| 触发 | 行为 |
|---|---|
| 空输入或词首输入 `/` | 弹出斜杠命令面板并随输入过滤。v1 命令：`/new`、`/diff`、`/theme`、`/help`、`/quit`；选中后 `Enter` 执行 |
| 任意位置输入 `@` | 文件路径模糊搜索弹窗；继续输入缩小范围；选中后插入路径引用，支持 `@src/main.rs#20-45` 行范围；`Esc` 取消 |
| 空输入输入 `!`（P1 可选） | 进入 Shell 模式：placeholder 切换为命令提示；`Enter` 直接执行；`Esc` 退出 Shell 模式不执行；输出以会话条目形式留在 Transcript |
| `Ctrl+P`（或 `Ctrl+Shift+P`） | 打开命令面板：列出当前上下文所有可执行动作；支持输入过滤；`Enter` 执行 |
| `?`（Prompt 空且非运行态）或 `/help` | 打开帮助对话框 |
| 补全弹窗按键 | `↑/↓` 或 `Ctrl+P/N` 前/后移动，`PageUp/PageDown` 翻页，`Home/End` 首尾，`Enter` 确认，`Tab` 补全，`Esc` 隐藏 |
| 运行中 `Enter`（steer） | 输入不丢弃，作为用户消息在当前 Turn 内尽快注入（当前工具步骤结束后优先处理），输入区清空 |
| 运行中 `Ctrl+X Enter`（queue） | 输入进入待发送队列，当前 Turn 结束后按顺序发送；再次 `Ctrl+X Enter` 可继续追加；`Ctrl+X Q` 管理队列（P1） |

- `/new`：新建会话。v1 不持久化，执行前若运行中或已有历史需确认；确认后清空内存会话并回到 Home 屏幕。
- `/diff`：打开 Diff Viewer，默认 scope 为 `Last turn`。
- `/theme`：在 `opencode`（dark/light）与 `system` 间选择；只影响 TUI，不写入模型配置。
- `/help`：打开帮助对话框。
- `/quit`：等同退出（运行中先中断并确认）。

### 6.4 会话与运行控制

| 动作 | 默认键 | 说明 |
|---|---|---|
| 中断当前 Turn | `Esc`（`session.interrupt`） | 取消模型请求 + 终止当前 `shell` 进程树（Job Object）+ 文件工具在写入提交前中止；Turn 标记 `interrupted`；不退出 TUI；已完成的助手文本保留，未闭合的 tool call 不写入历史 |
| 退出应用 | `Ctrl+C` 双击 / `Ctrl+D`（空输入）/ `Ctrl+X` 然后 `Q` | 运行中先中断；退出恢复终端并释放资源 |
| 新建会话 | `Ctrl+X` 然后 `N` 或 `/new` | 清空当前内存会话，回到 Home |
| 切换 Sidebar | `Ctrl+X` 然后 `B` | 手动显示/隐藏；`sidebar = auto` 仍受宽度规则约束 |
| 聚焦 Sidebar | `Ctrl+X` 然后 `→` | 焦点进入 Modified Files 列表：`↑/↓` 选择文件，`Enter` 打开该文件 Diff，`Esc` 或 `Ctrl+X ←` 返回 Prompt |
| 聚焦 Prompt | `Ctrl+X` 然后 `←` | 返回输入区 |
| 滚动 Transcript | `PageUp` / `PageDown` | 上/下翻一页 |
| 按行滚动 | `Ctrl+Alt+Y` / `Ctrl+Alt+E` | 上/下一行 |
| 半页滚动 | `Ctrl+Alt+U` / `Ctrl+Alt+D` | 上/下半页 |
| 跳到首/尾 | `Ctrl+G` / `Home` / `Alt+Home`；`Ctrl+Alt+G` / `End` | 首条消息 / 最后位置 |
| 跳到最近一条用户消息 | `Alt+End` | — |
| 自动跟随 | 滚到底部或发送新输入 | 用户上滚后暂停自动贴底，`End` 或再次发送恢复 |
| 切换主题 | `/theme` | 内置明/暗/跟随系统 |
| 滚动条开关 | 不提供快捷键（配置项 `session.scrollbar`） | 默认关闭 |

### 6.5 权限确认提示（Fulcrum 适配）

- 触发：仅 `shell` 工具，Shell Runtime 启发式规则命中高破坏性命令（如 `rm -rf` 指向根/家/工作区、`mkfs`、`dd` 写块设备、`git push --force` 等；规则清单在 Runtime 中集中维护）。
- 形态：内联面板出现在 Prompt 上方；焦点自动进入面板，Prompt 暂时失焦并屏蔽输入；其余快捷键（除退出保护）不生效。
- 键位：
  - `←` / `→` 或 `h` / `l`：在 `Cancel`、`Confirm` 间切换；默认焦点 `Cancel`。
  - `Enter`：确认当前选项。
  - `Esc`：等同选择 `Cancel` 并关闭。
  - `Ctrl+F`：切换全屏预览；全屏时 `j/k`、`↑/↓`、`PgUp/PgDn` 滚动命令/预览内容，`Esc` 退出全屏。
  - `Ctrl+C`：仍按全局保护（第一次取消并提示，第二次退出）。
- 结果：`Confirm` 后由 Runtime 执行命令；`Cancel` 后不执行，向模型返回 tool error（`permission denied by user`），Turn 继续。
- 普通 `shell` 命令零打断；文件工具（`read`/`glob`/`grep`/`edit`/`write`/`patch`）不触发确认，包括工作区外路径。

### 6.6 Diff Viewer 键位（对齐 OpenCode 默认）

| 动作 | 键 | 说明 |
|---|---|---|
| 关闭 | `Esc` / `q`（`diff.close`） | 返回 Session 屏幕 |
| 上/下滚动 | `k` / `j`、`↑` / `↓` | — |
| 翻页 | `PageDown` / `PageUp`、`Ctrl+F` / `Ctrl+B` | — |
| 半页 | `Ctrl+D` / `Ctrl+U` | — |
| 首/尾 | `gg` / `Home`；`Shift+G` / `End` | — |
| 上/下一个 hunk | `[` / `]` | — |
| 上/下一个文件 | `p` / `n`（或 `Alt+↑/↓`） | — |
| 切换文件树 | `b` | 文件树内方向键展开/折叠，点击亦可 |
| 单文件 patch 视图 | `s` | — |
| 切换 unified / split | `v` | 宽度 >120 默认 split，`auto` 可配置 |
| 全屏切换 | `f` | — |
| 切换比较范围 | `d`（`diff.switch_source`） | v1 可选：`Last turn` / `Session baseline` |
| 标记已读/未读 | `m`（`diff.mark_reviewed`） | 单文件视图标记后自动跳到下一文件，不循环 |
| 帮助 | `?`（`diff.help`） | 显示完整 Diff 快捷键 |

### 6.7 对话框、Toast 与帮助

- 对话框焦点内：`↑/↓` 或 `Ctrl+P/N` 移动，`PageUp/PageDown` 翻页，`Home/End` 首尾，`Enter` 提交，`Esc` 关闭，`Ctrl+C` 关闭；确认框/危险操作默认焦点在取消项。
- 列表过滤输入直接键入；无结果时显示空态提示；输入校验错误就地显示且不关闭对话框。
- 长内容/错误详情可滚动；`C` 复制（若终端剪贴板可用）。
- Toast 不抢焦点、不阻塞输入；error toast 可按 `Enter` 展开详情。
- Dialog 宽度：medium 60、large 88、xlarge 116；左右内缩 3；默认顶部留白为终端高度 1/4，内容超出时自动上移或全屏适配。

### 6.8 运行时体验约束

| 场景 | 要求 |
|---|---|
| 模型流式输出期间 | Prompt 保持可编辑、可输入、可粘贴；`AssistantDelta` 按 30–60ms 窗口合并刷新 |
| `shell` 命令执行期间 | shell Tool Block 显示 spinner 与已耗时；Prompt Footer 显示 `Esc interrupt`；用户可继续编辑下一条输入 |
| 文件工具执行期间 | Tool Block 显示工具名与 spinner；完成后展示摘要（diff/路径数）并刷新 Modified Files |
| 高频命令输出 | Tool Block 合并刷新；折叠状态下只渲染尾部 N 行 |
| 终端 resize | 立即重排；Transcript 按新宽度重算换行；小于最小尺寸时暂停绘制并显示提示 |
| 取消 Turn | 立即更新状态为中断中→已中断；保留已输出文本；清理进程树并中止未提交的文件修改；不退出 TUI |
| 异常退出（panic / 信号） | panic hook 与退出 guard 恢复终端 raw mode、光标、鼠标捕获、alternate screen |
| 无障碍与纯文本 | 所有信息不只靠颜色区分（状态同时有图标/文字）；`NO_COLOR` 时可降级为单色 |

### 6.9 默认键位表（command ID 对齐 OpenCode）

| Command ID | 默认键 | 作用 |
|---|---|---|
| `leader` | `Ctrl+X` | Leader 键 |
| `app.exit` | `Ctrl+C`、`Ctrl+D`、`<leader>q` | 退出（按全局 Ctrl+C/Ctrl+D 语义） |
| `command.palette.show` | `Ctrl+P`、`Ctrl+Shift+P` | 命令面板 |
| `help.show` | `?`（输入框为空时） | 帮助 |
| `prompt.submit` / `input.submit` | `Enter` | 提交 / steer |
| `prompt.queue` | `<leader>Enter` | 排队提交 |
| `input.newline` | `Shift+Enter`、`Ctrl+Enter`、`Alt+Enter`、`Ctrl+J` | 换行 |
| `prompt.paste` | `Ctrl+V`（`preventDefault: false`） | 粘贴 |
| `prompt.editor` | `<leader>e` | 外部编辑器 |
| `prompt.clear` | `Ctrl+C` | 清空非空输入 |
| `prompt.autocomplete.prev/next/hide/select/complete` | `↑`/`Ctrl+P`；`↓`/`Ctrl+N`；`Esc`；`Enter`；`Tab` | 补全弹窗 |
| `session.interrupt` | `Esc` | 中断当前 Turn |
| `session.new` | `<leader>n` | 新建会话（清空后回 Home） |
| `session.sidebar.toggle` | `<leader>b` | 切换 Sidebar |
| `pane.focus.left` / `pane.focus.right` | `<leader>←` / `<leader>→` | Prompt / Sidebar 焦点切换 |
| `session.page.up/down` | `PageUp` / `PageDown` | Transcript 翻页 |
| `session.line.up/down` | `Ctrl+Alt+Y` / `Ctrl+Alt+E` | 逐行滚动 |
| `session.half.page.up/down` | `Ctrl+Alt+U` / `Ctrl+Alt+D` | 半页滚动 |
| `session.first` / `session.last` | `Ctrl+G`、`Home`、`Alt+Home` / `Ctrl+Alt+G`、`End` | 首 / 尾 |
| `session.messages_last_user` | `Alt+End` | 最近用户消息 |
| `diff.close` | `Esc`、`q` | 关闭 Diff Viewer |
| `diff.down/up` | `j`、`↓` / `k`、`↑` | Diff 滚动 |
| `diff.page.down/up` | `PageDown`、`Ctrl+F` / `PageUp`、`Ctrl+B` | Diff 翻页 |
| `diff.half_page.down/up` | `Ctrl+D` / `Ctrl+U` | Diff 半页 |
| `diff.first` / `diff.last` | `gg`、`Home` / `Shift+G`、`End` | Diff 首尾 |
| `diff.next_hunk` / `diff.previous_hunk` | `]` / `[` | hunk 跳转 |
| `diff.next_file` / `diff.previous_file` | `n`、`Alt+↓` / `p`、`Alt+↑` | 文件跳转 |
| `diff.toggle_file_tree` | `b` | 文件树开关 |
| `diff.single_patch` | `s` | 单文件视图 |
| `diff.switch_source` | `d` | 切换比较范围 |
| `diff.toggle_view` | `v` | unified / split |
| `diff.toggle_fullscreen` | `f` | 全屏切换 |
| `diff.mark_reviewed` | `m` | 标记已读 |
| `diff.help` | `?`、`Shift+?`、`Shift+/` | Diff 帮助 |
| `dialog.select.prev/next/page_up/page_down/home/end/submit` | `↑`/`Ctrl+P`；`↓`/`Ctrl+N`；`PageUp`/`PageDown`；`Home`/`End`；`Enter` | 对话框选择 |
| `permission.prompt.fullscreen` | `Ctrl+F` | 权限提示全屏 |

> 未列出的 OpenCode 默认键位（Session/Agent/Model 切换、Tabs、撤销重做、Composer 多标签、MCP、图片附件等）在 v1 中不绑定或对应功能不存在。v1 不实现 `Ctrl+B` 后台化、`Shift+Tab` 切换 Agent、`F2` 切换模型。

---

## 7. OpenCode → Fulcrum v1 对照

| OpenCode 能力 | Fulcrum v1 | 说明 |
|---|---|---|
| Home + Prompt 首页 | ✅ | Logo / placeholder / hints 保留 |
| Session 三明治布局（Transcript + Sidebar + Prompt + Hints） | ✅ | Sidebar 固定右侧全高；区块按 Fulcrum 需求排列 |
| 主题 token 体系与 `opencode` 默认主题 | ✅ | 同结构 JSON，默认内置 |
| 命令面板、`/`、`@`、长粘贴 chip、外部编辑器 | ✅ | 斜杠命令收窄为 v1 集合 |
| Diff Viewer | ✅ | 数据源为 Session 基线 diff；不做分支 Base 切换 |
| Permission Prompt | ✅ | 仅 `shell` 的破坏性命令确认（Cancel / Confirm） |
| 工具调用展示（Tool Block） | ✅ | 通用 Tool Block 渲染 `read`/`glob`/`grep`/`edit`/`write`/`patch`/`shell` 摘要与展开 |
| 键盘可配置 keybinds | ✅ | command ID 对齐 OpenCode 命名 |
| 鼠标、滚动、Toast、resize、终端标题 | ✅ | 鼠标默认开启，可关闭 |
| Session Tabs / 持久化会话 / 恢复 | ❌ | v1 内存单会话；槽位保留 |
| Undo / Redo（回滚代码）、Fork、Compact、`/btw` | ❌ | 需要检查点或上下文压缩机制 |
| 多 Agent、模型切换、Provider 切换、Variant | ❌ | 单一配置模型与单一 Agent |
| Subagent、MCP、Composer 多标签、终端面板、Jobs | ❌ | 非目标能力 |
| 图片 / 视频附件预览 | ❌ | 纯文本 v1 |
| `opencode mini` / `opencode run` 非全屏模式 | ❌ | v1 仅全屏 TUI；阶段一验收可临时提供非 TUI 入口 |
| Shell 模式 `!` | P1 可选 | 复用 Shell Runtime（`shell` 工具），交互简单 |
| 自定义主题目录 | ❌ 后续 | 主题 JSON 结构兼容，目录加载预留 |

---

## 8. 实现要点（`agent-tui` crate）

### 8.1 推荐依赖

| 依赖 | 用途 |
|---|---|
| `ratatui`、`crossterm` | TUI 布局、渲染、终端事件与模式控制（已在产品文档依赖基线中） |
| `unicode-width`、`unicode-segmentation` | CJK / emoji 显示宽度、字素光标移动、截断与换行 |
| `pulldown-cmark` | Markdown 解析，用于 Assistant 消息与 Markdown token 渲染 |
| `similar` | 文本 diff 计算（与 Runtime 文件追踪、`edit`/`write`/`patch` diff 摘要共用） |
| `serde`、`serde_json` | 主题 JSON 加载与解析 |
| 可选：`syntect` / 轻量高亮器 | 代码块与 Diff 语法高亮（按 `syntax.*` token 取色） |

### 8.2 模块划分

```text
agent-tui/src/
├── lib.rs
├── model.rs          # UI 状态：Screen、Focus、PromptState、TranscriptItem、Dialog、Toast…
├── layout.rs         # 布局常量与响应式计算（3.4 表）
├── theme.rs          # 主题 JSON 加载、$hue/$token 引用解析、ResolvedTheme、颜色量化
├── glyphs.rs         # 图标/符号集（□ ◐ ✓ ✗ ▎ ┃ ❯ …）
├── term.rs           # 终端初始化、raw mode、alternate screen、鼠标捕获、panic/退出恢复、resize
├── editor.rs         # PromptEditor：多行缓冲、字素光标、选区、undo/redo、粘贴 chip、IME
├── complete.rs       # '@' 文件、'/' 命令、历史补全弹窗状态机
├── keymap.rs         # command ID ↔ 默认键位、leader 组合、配置覆盖
├── event.rs          # 键盘/鼠标/粘贴/resize → UI Action
└── view/
    ├── status_bar.rs
    ├── panes.rs
    ├── scrollback.rs
    ├── prompt.rs
    ├── turn_status.rs
    └── shortcuts_bar.rs
```

### 8.3 渲染架构

- **单向数据流**：Host 通过事件通道发送 `AgentEvent`，TUI 更新 `UiState`；键盘/鼠标事件转换为 `UiAction` 发回 Host 或本地处理（滚动、焦点、对话框）。
- **dirty 重绘**：只在状态变化、resize、动画帧或定时刷新时重绘；空闲无动画时不产生重绘。
- **合并刷新**：`AssistantDelta` 与 `ToolOutput` 在 30–60ms 窗口内合并后触发一帧渲染。
- **Transcript 缓存**：每个消息/工具块缓存已排版的行（含样式 span），宽度变化时重建；长对话按可视区虚拟化渲染。
- **布局模型**：按 3.4 常量实现 `compute_layout(area, state) -> Layout`，输出各槽位 `Rect`；单元测试覆盖 60×16、80×24、100×30、120×40、200×60 等尺寸。
- **主题解析**：`ThemeFile { base, light, dark }` → 选定 mode → 解析 `$` 引用 → `ResolvedTheme`；提供 `quantize(Color, ColorCapability)`。

### 8.4 数据来源映射

| 组件 | 数据/事件 |
|---|---|
| Transcript 条目 | `TurnStarted`、`AssistantStarted`、`AssistantDelta`、`AssistantFinished`、`ToolCallStarted`、`ToolOutput`、`ToolFinished`、`TurnCancelled`、`Error`、`Completed` |
| Prompt Footer（活动/耗时） | Turn 状态机与计时器（TUI 本地计时 + Host 事件校正） |
| Context Pane / Metadata | `ContextUpdated`（tokens、百分比、cache、cost） |
| Todo Pane | `TodoUpdated`（从助手 Markdown Checklist 解析） |
| Modified Files Pane | `FileChangesUpdated`（文件列表与增删行数） |
| Diff Viewer | 按需向 Host 请求文件 patch（`FileDiffRequested`） |
| Permission Prompt | `ApprovalRequested` / `ApprovalResolved`（仅 `shell` 破坏性命令） |
| Prompt 元数据（model） | 启动配置 / `SessionStarted` |

---

## 9. 验收要点

1. 布局与 OpenCode V2 TUI 基线一致：Home 与 Session 两态；Session 为左 Transcript + 右 Sidebar + 底部 Prompt + Hints；在 60×16、80×24、120×40 下不重叠、不越界、不挤压 Transcript 最小可视区。
2. 配色全部来自语义 token；默认主题色值与 4.2 表一致；无组件硬编码颜色；256/16 色降级可用。
3. 所有 v1 组件（第 5 章标 ✅）可用，状态展示与 4.3 节一致；7 种工具的 Tool Block 均按 5.1.1 渲染、折叠与展开。
4. 第 6 章键位全部可用且可在配置中重绑定；leader 组合有等待提示；Esc/Ctrl+C 优先级符合 6.1。
5. 流式输出期间输入区可编辑、可提交 steer/queue、可按 Esc 中断；中断后终端与进程状态正确恢复。
6. Diff Viewer 键位（6.6）与 Permission Prompt（6.5，仅 `shell` 破坏性命令）交互符合规范。
7. 终端 resize、异常退出（panic hook）与正常退出均恢复 raw mode/光标/鼠标/标题。
8. 中文输入、CJK 宽度、长粘贴 chip 与折叠展开行为正确。

---

## 10. 后续可扩展（非 v1）

- 多 Session Tabs（水平/垂直标签栏，槽位已预留）
- 跨重启会话持久化与恢复
- Undo/Redo 检查点（基于 Session 基线）
- Shell 模式 `!` 与 Composer 多标签（Shell / Jobs）
- 自定义主题目录加载与主题热加载
- 图片附件预览与多模态
- `fulc mini` / `fulc run` 非全屏输出模式
