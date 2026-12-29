# REPORT-107：执行生命周期加固、意图先落盘与崩溃防双跑（M2）

## 改了什么

1. **图级跨进程文件锁与单调 `revision`**：
   - `src/orchestration.rs`：`Graph` 新增 `revision: u64`（为 0 时 `skip_serializing_if` 省略序列化，保持既有金标准夹具逐字节兼容）；新增 `graph_lock_path`、`update_graph_locked` 与显式 CAS 写 `save_graph_with_revision`；`save_graph_in` 与 `merge_save_graph` 全程走 `graphs/<id>.lock` 文件锁保护，避免多进程写图丢失节点。
2. **执行意图先落盘、子进程物理身份与 `detached` 防双跑**：
   - `src/dispatch.rs`：新增 `NodeExecutionIntent` 持久化至 `<root>/runs/<run_id>.intents/<safe_node_id>.json`；`run_one_attempt` 按顺序落盘 `preparing` → 越过外部 CLI / ACP 派发边界前先落 `dispatching` → `SpawnHook` 收到 PID 后立刻回写 `(child_pid, child_pgid, child_started_at)` → 通道返回后落 `completed`。
   - `src/process.rs`：新增 `SpawnHook`、`ChildLiveness`（`Alive` / `Dead` / `Unknown`）、`process_started_at_by_pid`、`process_pgid`、`verify_child_liveness` 与 `terminate_verified_child`（物理身份无法确认时拒绝误杀）。
   - `src/engine/mod.rs` & `src/console_cli.rs`：`recover_with_options` 读取节点执行意图区分 `preparing`（`retryable: true`）、`dispatching` + 存活子进程（标 `detached`，退出 1 阻断重派与直接回滚）、`dispatching` + 身份不可确认（标 `unknown`，绝不误杀或重派）、`dispatching` + 已退出（标待核，`retryable: false` 防双扣费）与 `completed`；命令行新增 `aicross recover <run_id> --kill-detached` 显式终止出口。
3. **非阻塞 ACP 取消与 2 秒后退出管道 drain 上限**：
   - `src/process.rs`：`bounded_reader` 改为共享可快照缓冲，`finish_bounded_reader` 在主进程退出后默认等待 `POST_EXIT_DRAIN_TIMEOUT`（2 秒，测试可配），孙进程占用管道时截断等待并保留已读输出（`drain_timed_out: true`），并在 `src/dispatch.rs` 记录 runner_note。
   - `src/process.rs` & `src/channels/acp.rs`：`InteractiveProcess` 新增 `send_json_line_nonblocking`；ACP 取消与超时不再阻塞在已满 stdin 上，超时/取消后异步发 `session/cancel` / `session/close`、终止进程树并摘除连接池槽位；新增 `run_with_spawn_hook` 回报子进程 PID。
4. **确定性输出质量检查**：
   - `src/channels/mod.rs` & `src/channels/cli_agents.rs` & `src/dispatch.rs`：新增 `check_deterministic_output_quality` 拦截纯空白/零宽字符空正文及 HTTP 200 标准 API JSON 错误信封（合法短答案如「无」「通过」与普通 JSON 放行）；补齐 Claude / Codex / Kimi / agy / cursor / codebuddy 的 max-tokens 截断识别；ACP 成功路径同步接入确定性质量检查。
5. **文档更新**：
   - `docs/CONSOLE-CHANNEL.md` 补充阶段意图、`detached` 状态与 `--kill-detached` 用法。

## 怎么验证的

1. `cargo check`：exit 0，0 警告。
2. `cargo test task107`：6 passed, 0 failed：
   - `orchestration::tests::task107_concurrent_update_graph_locked_preserves_all_nodes_and_bumps_revision`
   - `orchestration::tests::task107_save_graph_with_revision_rejects_stale_writer`
   - `process::tests::task107_post_exit_drain_timeout_unblocks_and_preserves_stdout`
   - `process::tests::task107_verify_child_liveness_distinguishes_alive_dead_and_unknown`
   - `channels::tests::task107_deterministic_output_quality_catches_empty_envelope_and_truncation`
   - `engine::recover_cmd::task107_recover_classifies_preparing_dispatching_detached_unknown_and_completed`
3. `cargo test golden`：1 passed（31 个引擎金标准夹具全部通过）。
4. `cargo test recover`：18 passed, 0 failed。
5. `cargo test channels::tests`：50 passed, 0 failed。
6. `cargo test channels::acp::tests::cancelled_inflight_acp_prompt_returns_cancelled_and_closes_session`：1 passed, 0 failed。

## 没做什么 / 不确定处

- 本期未启用全通道一刀切静默看门狗，也未引入针对盲审文本的启发式 `plan_only` 判定，避免误杀慢思考模型（如 `agy`）或合法简短审查意见。
- 非 Windows 平台的进程启动时间核查代码（Linux `/proc/<pid>/stat`、macOS `ps -o lstart=`）已按平台条件编译编写，当前仅在 Windows 11 实机通过单测，Linux/macOS 实机待对应环境验证。
