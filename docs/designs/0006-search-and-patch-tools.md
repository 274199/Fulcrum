# Search and Patch Tools

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0006  
> 最后更新：2026-12-22  
> 关联：产品设计 v0.4 §6.2、§7.5，后端开发计划 I5

## 1. 范围

为 `ToolRegistry` 增加 `glob`、`grep`、`patch`，沿用既有 `ToolContext` 的取消令牌、搜索限制和模型输出限制。搜索使用 `ignore` 遍历并尊重 `.gitignore`；文件访问仍允许项目根之外的路径。

## 2. 搜索行为

- `glob` 以 `pattern` 匹配相对搜索根的路径，默认跳过隐藏项，可通过 `hidden` 启用；按 `.gitignore` 过滤，排序后输出，受配置 limit 与超时约束。
- `grep` 支持 regex 或 `literal`、`caseSensitive`、`include` 文件名 glob；跳过二进制与非 UTF-8 文件，输出路径、行号和最多 400 字符预览。
- 两个搜索工具都响应取消并报告部分结果；统一结果截断由 Registry 执行。

## 3. Patch 行为

输入使用 `*** Begin Patch` / `*** End Patch`，支持 Add、Update、Move、Delete 指令和 `@@` 上下文 hunk。先解析所有指令并在内存中验证来源和 hunk 唯一匹配，再进入文件提交阶段；错误作为 tool error 返回。

## 4. 验证

- 集成测试覆盖 `.gitignore`、路径/隐藏/limit/无结果/项目根外、grep 字面量/大小写/`include`/单文件路径/长行窗口预览/非法参数、`patch` Add/Update/Delete/Move、上下文 hunk 与偏移、冲突与重复路径、失败 hunk 不修改文件、提交阶段失败后的 Move/Delete 回滚。
- `cargo test -p fulcrum-host --test tools`

## 5. 已知限制

提交阶段的多文件回滚为尽力恢复（磁盘级故障不保证）；单文件替换使用同目录临时文件，不提供跨卷原子保证。
