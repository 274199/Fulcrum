# Tool Registry 与基础文件工具（read / edit / write）

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0003  
> 最后更新：2026-12-20  
> 关联：[产品设计文档 §6.2、§7.5、§7.6、§16.1](../specs/fulcrum_product_design_v0.4.md)、[后端开发计划](../plans/backend/backend-development-plan.md)

本文档记录 I2 落地的工具注册表与 `read`、`edit`、`write` 三个基础文件工具。`glob`、`grep`、`patch` 在 I5 加入，`shell` 在 I3 加入；截至 I2，模型可见定义只有 `read`、`edit`、`write`。

## 1. 模块与公开接口

`crates/fulcrum-host/src/tools/`：

| 文件 | 职责 |
|---|---|
| `mod.rs` | `ToolRegistry`、`ToolContext`、`ToolResult`、`ToolStatus`、`ToolError`、输出截断 |
| `read.rs` | `read` 参数 schema、文件与目录读取 |
| `edit.rs` | `edit` 参数 schema、唯一/全局替换、diff 摘要、换行与 BOM 保留 |
| `write.rs` | `write` 参数 schema、创建/覆盖、父目录创建、换行与 BOM 保留 |

`ToolRegistry`：

- `ToolRegistry::new()` / `default()` 注册当前内置工具，`definitions()` 返回 `Vec<ToolDefinition>`（`type: "function"`）供模型请求使用。
- `execute(name, arguments: serde_json::Value, ctx: &ToolContext) -> ToolResult` 是统一入口。所有失败路径都转为 `ToolResult`，不 panic、不中断 Turn。
- `ToolStatus` 为 `Success` / `Error` / `Cancelled`；`ToolResult.content` 是给模型的结果文本，错误时是错误说明。

`ToolContext` 持有：

- 规范化后的项目根（`--cwd`）；
- `[tools]` 配置（读取与搜索限制）；
- 模型输出字节上限（`runtime.max_model_output_bytes`）；
- 取消令牌 `CancellationToken`（可克隆进 `spawn_blocking`）。

`ToolContext::from_config(project_root, &Config, cancel)` 从已验证配置构造；`resolve_path(raw)` 对相对路径拼接项目根，绝对路径与 `..` 原样允许。

## 2. 参数校验与错误格式

- 每个工具的参数结构使用 `serde` 反序列化并 `deny_unknown_fields`，JSON Schema 声明 `additionalProperties: false`。
- 缺字段、类型错误、未知字段、越界值返回：

```text
invalid arguments for tool "<name>": <reason>
```

- 未知工具返回 `unknown tool: <name>`。
- 工具内部失败（文件不存在、二进制、匹配次数错误、I/O 错误等）返回面向模型的说明文本；输出统一经过截断。
- 参数校验失败、未知工具和 `ToolStatus::Cancelled` 都不执行文件写入。

`read` 额外校验：`path` 非空、`offset >= 1`、`limit >= 1`。`edit` 额外校验：`path`、`oldString` 非空，`newString` 必须与 `oldString` 不同（归一化换行后也不能相同）。

## 3. 输出上限

`ToolRegistry::execute` 对成功与错误内容统一应用 `truncate_model_output(content, max_model_output_bytes)`：

- 不超过上限时原样返回。
- 超过上限时保留约 75% 头部与 25% 尾部，中间插入：

```text
... [N bytes omitted] ...
```

预留 64 字节给标记，保证结果总字节数（UTF-8）不超过配置上限，且不切断多字节字符。
- `max_model_output_bytes` 很小（无法容纳标记）时只保留头部并截断到上限。

## 4. `read`

输入：`path`（必填）、`offset`（1-based，默认 1）、`limit`（默认并上限为 `tools.read_max_lines`，超出时截断到最大值）。

### 文件

- 只接受文本：含 NUL 字节视为二进制，返回 tool error；非法 UTF-8 同样报错。
- 去除文件头 UTF-8 BOM 后按 CRLF / LF / CR 归一化切行（与 `edit` 的行号一致）。
- 每行输出 `<原始行号>: <内容>`，从 `offset` 开始最多 `limit` 行；`offset` 超过总行数返回空字符串。
- 单行字符数超过 `tools.read_max_line_chars` 时截取前 N 个字符并追加 `… [truncated]`（按 Unicode 字符计数）。
- 输出总字节数受 `tools.read_max_bytes` 限制：整行放不下时停止添加后续行；首行本身超限时只保留放得下的前缀。
- 目录返回非递归条目列表：按名称排序、目录名追加 `/`、不展开子目录内容，同样支持 `offset` / `limit` 与 `read_max_bytes`。

## 5. `write`

输入：`path`、`content`（均必填，`content` 可为空字符串）。

- 目标不存在：自动创建缺失父目录后写入，内容按传入字节写出（不强制改写换行），返回 `created <path> (<N> lines)`。
- 目标存在且为普通文件：整体覆盖，返回 `overwritten <path> (<N> lines)`。
- 目标存在时保留原文件的换行风格与 BOM：
  - 检测原始字节的 UTF-8 BOM 与第一个换行（CRLF 或 LF，默认 LF）；
  - 将新内容换行归一化为 LF 后按原风格恢复（CRLF 文件写回 `\r\n`，LF 文件写回 `\n`）；
  - 原文件有 BOM 时写回 BOM，并避免与内容开头重复的 BOM 字符叠加。
- 行数按归一化后的逻辑行计数（空内容为 0）。
- 目标是目录或非普通文件时返回错误，不尝试覆盖。

## 6. `edit`

输入：`path`、`oldString`、`newString`、可选 `replaceAll`（默认 `false`）。

- 目标必须是已存在的普通 UTF-8 文本文件；缺失、目录、二进制或非法 UTF-8 返回错误，不写入。
- 匹配前将文件、`oldString`、`newString` 的换行统一归一化为 LF；因此跨 CRLF 文件可以使用 LF 字符串匹配。
- `oldString` 为空、`newString` 与 `oldString` 相同（含归一化后相同）属于参数错误。
- 匹配数为 0 返回 `oldString was not found in <path>`。
- `replaceAll = false` 且匹配数 > 1 返回 `oldString matched N times in <path>; provide more context or set replaceAll=true`，文件不变。
- `replaceAll = true` 替换全部非重叠匹配。
- 输出格式：

```text
edited <path> (+A -R lines)
<unified diff，3 行上下文>
```

`+A -R` 由 `similar::TextDiff::from_lines` 统计；unified diff 由同一 diff 生成。
- 写回时恢复原文件换行风格与 BOM；LF 文件写入 LF，CRLF 文件写入 CRLF。
- 写文件前再次检查取消令牌。

## 7. 并发与取消

- 文件 I/O 在 `tokio::task::spawn_blocking` 中执行，不阻塞 Tokio 工作线程。
- `ToolRegistry::execute` 在进入阻塞任务前检查取消；各工具开始与写回前再次检查；取消返回 `ToolStatus::Cancelled`，不按普通 tool error 输出。
- 取消只保证在提交前生效；若取消信号恰好在 `fs::write` 之后到达，文件可能已更新，由上层取消语义处理。

## 8. 安全边界

按产品设计 §16.1 与 §7.5：

- 三个工具都允许项目根之外的绝对路径和 `../` 路径，不逐条确认，也不弹审批；它们不是安全边界。
- `write` / `edit` 可创建任意当前用户可写的路径；本迭代尚未接入 File Tracker，工作区外与工作区内修改的归属、diff 统计和 Pane 展示在 I7 处理。
- 不自动格式化代码；不执行外部命令。

## 9. 验证

`crates/fulcrum-host/tests/tools.rs` 共 17 个集成测试：

- 注册表定义：仅 `read` / `edit` / `write`，schema、required、`additionalProperties: false`。
- 未知工具、缺字段、未知字段、空路径、非法 offset/limit、空 `oldString`、相同 old/new。
- 预取消上下文对三个工具返回 `Cancelled`，不创建/不修改文件。
- `read`：CRLF 编号与 offset/limit、行数和字节分页上限、`limit` 被配置上限截断、首行字节超限、长行按字符截断标注、目录非递归排序分页、BOM、二进制、非法 UTF-8、缺失文件。
- `write`：新建父目录、行数、空文件、覆盖时保留 CRLF/BOM、LF 文件写入 CRLF 内容后保持 LF、新文件按传入内容写入、目录目标报错。
- `edit`：唯一匹配与 unified diff 计数、多行替换计数、多处匹配报错且不写入、`replaceAll`、0 匹配、缺失/目录/二进制/非法 UTF-8、CRLF+BOM 保留、匹配时换行归一化。
- 三个工具对项目根外路径（相对 `../` 与绝对路径）的读取/写入/编辑。
- 超过 `max_model_output_bytes` 的输出被头尾截断并标记省略字节数。

## 10. 当前不在本设计内

`glob`、`grep`、`patch`、`shell` 工具；File Tracker 与 diff 归属；Agent Loop 对 `ToolResult` 到 tool 消息与协议事件的映射；权限审批。工具定义按产品 v1 顺序预留扩展位置：当前 `read`、`edit`、`write`，后续加入 `glob`、`grep`、`patch`、`shell`。
