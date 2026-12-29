# TASK-107：执行生命周期加固、意图先落盘与崩溃防双跑（M2）

来源：`docs/research/BENCHMARK-ORCHESTRATION-CONTROL-PLANE-2026-12.md`（M2 = P0-5 + P1-2 确定性部分）。

## 目标

1. **图级跨进程并发锁与单调 `revision`**：
   - `Graph` 增加单调递增 `revision: u64`（为 0 时省略序列化，保持既有夹具逐字节兼容）。
   - `graphs/<id>.lock` 使用现有 `FileLock` 串行化 `save_graph_in`、`merge_save_graph` 与显式 CAS 写（`save_graph_with_revision`），防止并发进程写图丢更新。
2. **执行意图先落盘与子进程物理身份**：
   - 节点进入执行前写入 `<root>/runs/<run_id>.intents/<safe_node_id>.json`，按阶段单调推进：`preparing`（准备阶段）→ `dispatching`（越过外部 CLI / ACP 边界前原子落盘并 `sync_all`）→ `completed`（通道返回、待写回图）。
   - 外部 CLI 与 ACP 子进程启动后立即回写 `(child_pid, child_pgid, child_started_at)`。
   - `aicross recover <run_id> [--rollback] [--kill-detached]`：
     - `preparing` 标记为可安全重试（`retryable: true`）；
     - `dispatching` 节点按子进程物理身份核查：确认存活标 `detached`（禁止重派与直接回滚），需显式 `--kill-detached` 且仅在身份二次核验一致时终止；身份无法确认（`Unknown`）绝不误杀、绝不自动重派；已退出标待核（`retryable: false`），绝不自动重派防双扣费；
     - `completed` 标「执行已结束，结果未写回」。
3. **非阻塞 ACP 取消与进程退出后 2 秒 stdout/stderr drain 上限**：
   - `run_process_registered_with_options` 在主子进程退出后对 stdout/stderr 管道设 2 秒 drain 上限（测试可配置），孙进程继续占用管道时不无限挂死且不丢失已读输出。
   - ACP `session/cancel` 走非阻塞发送（短宽限窗后超时即断开并清理进程树与池槽位），取消或超时不卡死在堵塞的 stdin 写上。
4. **确定性输出质量检查**：
   - `parse_output` 与 ACP 成功路径统一拦截确定性无效输出：空正文（含零宽字符）、max-tokens 截断（覆盖 Claude / Codex / Kimi / pi / agy / cursor / codebuddy）以及 HTTP 200 内嵌标准 API JSON 错误信封。
   - 合法短回答（如「无」「通过」）不受影响；不引入全通道一刀切静默强杀或对盲审误判的 `plan_only` 规则。

## 验收标准

- 单元测试覆盖：
  1. 图级 `FileLock` + 多线程并发 `merge_save_graph` 不丢节点且 `revision` 单调递增；`save_graph_with_revision` 拒绝过期 revision。
  2. 模拟在 `preparing`、`dispatching`（存活子进程 / 身份不可确认 / 已退出）、`completed` 三个边界中断时，`recover` 分类准确：仅 `preparing` 可重试，`detached` 阻断回滚直到 `--kill-detached`，身份不可确认绝不误杀。
  3. 模拟孙进程继承 stdout 管道持续存活时，主进程退出后 2 秒 drain 正常返回且保留已写输出。
  4. 模拟 ACP 进程忽略 stdin/取消时，取消操作在宽限时间内非阻塞返回。
  5. 确定性输出检查覆盖空正文/零宽字符、Claude/Codex/Kimi/agy/cursor 截断标记、HTTP 200 JSON 错误信封，并验证「无」及普通 JSON 代码块不被误杀。
- `cargo check` 0 警告，`cargo test`（含 31 个金标准夹具）通过。
