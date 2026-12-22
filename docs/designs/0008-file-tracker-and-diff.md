# File Tracker 与 Diff 服务

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0008  
> 最后更新：2026-12-22  
> 关联：后端开发计划 I7、产品设计 v0.4 §10、Host 协议 v0（design 0001）

## 1. 目标

Host 独占会话级文件变化追踪：在 Session 开始时记录项目基线，之后只报告相对基线的变化，并为 Modified Files Pane 与 Diff Viewer 提供结构化数据。实现位于 `fulcrum-host::tracker`，Host Actor 负责刷新防抖、`FileChangesUpdated` 与 `RequestDiff` 命令处理。

## 2. Git 项目

- 通过 `git rev-parse --is-inside-work-tree` 检测 Git 项目，并支持项目根为仓库子目录（按 `--show-toplevel` 计算前缀并过滤路径）。
- 使用会话级临时目录保存 `GIT_INDEX_FILE`、隔离的 `GIT_OBJECT_DIRECTORY`，通过 `GIT_ALTERNATE_OBJECT_DIRECTORIES` 读取仓库已有对象。
- 基线通过 `git add -A` + `git write-tree` 生成；刷新时重新生成当前 tree。整个过程不触碰用户 index、暂存区与仓库对象库。
- 变化列表使用 `git diff --name-status -z -M` 与 `git diff --numstat -z -M`；重命名映射为新路径的 `modified`，并在 `FileDiffView.old_path` 保留旧路径。
- Diff 懒取基线/当前 tree 中的 blob（`git cat-file -s` / `git show`），使用 `similar` 生成结构化 hunk，避免直接解析 Git patch 文本，同时规避 `core.autocrlf` 造成的磁盘与 blob 行尾差异。
- `TempDir` 在 Session 结束或 tracker 释放时清理临时 index 与隔离对象。

## 3. 非 Git 项目

- 遍历项目根（跳过默认排除目录），记录路径、大小、mtime、内容哈希与基线文本备份（限制 1 MiB）。
- 刷新时先比较元数据；对疑似变化文件计算哈希确认，mtime 变化但内容相同不产生变化项。
- 修改/删除的文本 Diff 使用基线备份与当前内容通过 `similar` 计算；二进制文件只显示大小摘要，超 1 MiB 或 20000 行只显示摘要与增删统计。
- 与规范“基线不读取文件内容”的表述存在取舍：为支持 Session 基线文本 Diff 与哈希确认，基线阶段读取不超过 1 MiB 的文件并写入会话临时目录；该临时副本随 tracker 释放清理。

## 4. 过滤与 Diff 语义

- 默认排除目录（任意层级）：`.git`、`target`、`node_modules`、`.venv`、`dist`、`build`、`.cache`、`.next`、`.turbo`、`coverage`、`__pycache__`、`.pytest_cache`、`.mypy_cache`、`.idea`、`.vscode`；Git 项目同时遵循 `.gitignore`。
- 仅跟踪项目根内路径；项目根外修改不进入列表。
- 二进制判定：前 8 KiB 含 NUL 或非合法 UTF-8；不生成 hunk，`binary = true` 并附带大小变化说明。
- 大文件：任一侧超过 1 MiB 或任一侧超过 20000 行；不生成 hunk，`too_large = true` 并附带说明。
- `DiffScope::SessionBaseline` 对比 Session 基线；`DiffScope::LastTurn` 对比最近一次 Turn 开始时的基线。
- `RequestDiff.file` 为 `None` 时选择按路径排序后的第一个变化文件；找不到文件、范围无基线或无变化时返回 `FileDiffFailed`。

## 5. Host 集成

- Host 在发送 `HostReady` 前创建 tracker 基线；创建失败时记录告警并让相关请求返回 `FileDiffFailed`。
- Turn 开始时捕获 `LastTurn` 基线；Agent Loop 在每个工具调用结束后和 Turn 结束时通过内部通道触发刷新。
- Host Actor 统一做 200ms 防抖（阻塞 Git/文件操作在 `spawn_blocking` 中执行）；仅当文件列表或增删行数变化时发送 `FileChangesUpdated`。
- `NewSession` 重建 Session 基线、清空 `LastTurn` 基线与已发送变化；若之前有变化则发送空 `FileChangesUpdated`。

## 6. 验证

- `crates/fulcrum-host/tests/tracker.rs` 覆盖：Session 前已有未提交/暂存修改不归因、新增/修改/删除/重命名、`.gitignore` 与默认排除、二进制/大文件、非 Git 元数据与 mtime-only 哈希确认、`LastTurn` 与 `SessionBaseline`、`NewSession` 重置、用户暂存区与仓库对象库不被污染，以及 Host 的 `FileChangesUpdated`/`RequestDiff` 集成流程。
- `cargo test -p fulcrum-host --test tracker`

## 7. 已知限制

- 非 Git 基线会读取不超过 1 MiB 的文件内容并保存会话级备份；超过 1 MiB 的非 Git 文件无法计算准确增删行数，仅给出变化摘要。
- 用户与 Agent 在 Session 期间同时修改同一文件时，只如实呈现检测到的差异，不做归因区分。
- 不提供跨重启持久化、后台文件监控守护进程或跨卷原子快照。
