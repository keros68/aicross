# REPORT-100 ACP 权限被拒后空回复改走一次性命令行

## 改了什么

- `src/channels/acp.rs`
  - `AcpErrorKind::RejectedTurn`：本轮有权限请求被拒、随后回复正文为空。`permits_fallback()` 包含它，派发层按已有的「ACP 会话已重置，改一次性完整上下文：<原因>」路径改走一次性命令行。
  - `AcpClient.rejected_tools`：每轮 `session/prompt` 前清空；`answer_permission` 选拒绝、`reject_permission_request` 时按工具标题（没有标题用 kind）记下，同名只记一次。
  - `AcpError.raw`：空回复错误带上本轮原始输出。ACP 登记表 agent 把可回退错误转为本轮失败时保留原始输出。
- `src/dispatch.rs`：ACP 失败且不回退时，把 `acp_error.raw` 写入记录的原始输出。
- `fixtures/acp/fake_server.py`：`--cancel-on-reject`，权限被拒时回 `stopReason: cancelled` 且不发正文。
- `skills/ai-cross/references/channels.md`（已 `sync-skill.py` 同步到 `skill-bundle/`）：agy 节补「ACP 下权限被拒会结束整轮」。

## 验证

- 新增测试：
  - `empty_turn_after_rejected_permission_names_the_tool_and_permits_fallback`
  - `empty_turn_without_rejection_stays_a_turn_error_with_raw_output`
  - `run_one_acp_turn_ended_after_rejection_falls_back_to_oneshot`
- 既有测试调整：
  - `late_session_update_is_drained_before_next_prompt` 首轮是被拒的执行类请求，错误类型断言改为 `RejectedTurn`。
  - `run_one_acp_turn_failure_stays_acp_and_never_calls_oneshot` 改用单写者节点（权限放行、无拒绝），仍覆盖普通空回复不回退；另断言原始输出非空。
- `cargo test`：852 通过，1 失败，11 忽略。失败项 `reset_acp_fallback_builds_full_context_invocation_without_resume_flags` 报「Kimi 需要原生 kimi.exe，不能通过 .cmd/.bat 启动」，在未改动的 main 上同样失败，是本机 kimi 安装形态所致。

## 没做 / 不确定

- 没有用真实 agy 重跑那两次派发；回退路径只在 fake 服务端上验证。
- 其他 ACP agent 被拒后是否同样结束整轮没有实测；新逻辑只看「有拒绝且回复为空」，对哪家都一样。
- 没有处理源头：agy 只读配置目录里关掉插件或 MCP 能否让模型看不到这类工具，未核实。
