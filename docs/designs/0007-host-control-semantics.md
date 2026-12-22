# Host Control Semantics

> 性质：技术方案（design）  
> 状态：已接受（accepted）  
> 编号：0007  
> 最后更新：2026-12-22  
> 关联：后端开发计划 I6、Host 协议 v0

## 1. 目标

定义提交、steer、queue、retry、中断、审批与 NewSession 在 Host Actor 与 Agent Loop 中的状态转换。会话历史仍由 Host 独占，客户端只根据事件更新展示。

## 2. 语义与事件约定

- `SendOrSteer`：活动 Turn 的 steer inbox 默认开放，Host 接受后发送 `InputAccepted`。Agent Loop 在每个模型请求前以及最终回答完成时取出 inbox：工具批次后注入的消息随下一次模型请求发送；最终回答边界到达的 steer 会保留该回答并在同一 Turn 继续请求。inbox 关闭后提交的输入回退到队列。
- `Queue`：活动 Turn 结束后按 FIFO 顺序启动；入队与出队发送 `QueuedInputsUpdated`，开始执行时发送 `InputAccepted`（`mode = queue`）。当前 Turn 取消或失败不会丢弃已排队输入。
- `Interrupt`：只取消当前 Turn，不打断已排队输入；若审批挂起，先发送 `ApprovalResolved { decision: cancel }`，工具以取消或 `permission denied by user` 结束，不执行命令。
- `Retry`：仅在空闲且目标（若给出）为最近完成的 Turn 时允许，截取最近一条用户消息及之前的历史重新执行，不重复追加用户消息；活动 Turn、过期 Turn ID 或无可重试输入时返回明确错误。
- `NewSession`：立即清空队列；活动 Turn 先取消并等待完成，再清空历史与标题、切换 Session ID，随后发送 `SessionReset` 与空 `QueuedInputsUpdated`。审批挂起时同样先发送 `ApprovalResolved { decision: cancel }`。
- `Shutdown`：取消活动 Turn、取消挂起审批、丢弃队列；空闲时立即退出，活动时等待 Turn 结束后退出。
- Footer 数据：模型名由 `HostReady.host.model` 提供；每次模型响应以 `AssistantFinished { duration_ms, tokens_per_second }` 汇总耗时与速度。Usage 缺失、取消或失败时 `tokens_per_second = None`。

## 3. 验证

- 集成测试覆盖：延迟模型下的 steer 注入与完成边界、工具执行中多个 steer 保序、FIFO 连续排队、取消/失败后队列继续执行、Shutdown 与 NewSession 清空队列、Retry 无输入/活动 Turn/过期目标拒绝、审批挂起时 Interrupt/Shutdown/NewSession 取消、Footer 耗时与 tok/s 有无 Usage 的场景。
- `cargo test -p fulcrum-host --test agent_loop`
