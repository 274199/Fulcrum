# Host Control Semantics

> 性质：技术方案（design）  
> 状态：草案（draft）  
> 编号：0007  
> 最后更新：2026-12-22  
> 关联：后端开发计划 I6、Host 协议 v0

## 1. 目标

定义提交、steer、queue、retry、中断和 NewSession 在 Host Actor 与 Agent Loop 中的状态转换。会话历史仍由 Host 独占，客户端只根据事件更新展示。

## 2. 当前落地

- `Queue` 输入在活动 Turn 结束后按 FIFO 顺序启动，并发送 `QueuedInputsUpdated`。
- `SendOrSteer` 输入通过 Turn 边界通道注入；最终回答完成时若已有 steer，则保留该回答并在同一 Turn 发起下一次模型请求。
- `Retry` 截取最近一条用户消息之前的历史并重新执行该输入。
- `NewSession` 清除历史和队列；活动 Turn 先取消，结束后再发送 `SessionReset`。

## 3. 尚待验收

- steer 与模型最终回答完成边界使用锁保护 inbox 关闭与接收，延迟和完成边界测试已覆盖；工具批次后注入由下一轮边界 drain 覆盖。
- 队列在取消、失败、Shutdown 和 NewSession 时的完整事件顺序。
- Retry 目标 Turn 校验与无可重试输入时的错误已实现；还需覆盖无输入和活动 Turn 拒绝的测试。
- NewSession 活动 Turn 取消与 Session Reset 的 Host 测试已覆盖。
- Footer 模型名、耗时和 tok/s 的统一协议表示。

## 4. 验证

当前覆盖延迟模型下的 queue、steer 和 Retry；Host crate 全量测试已通过。实现完成前需要补齐本节列出的剩余验收项。
