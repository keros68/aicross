# REPORT-101 ACP 只读加固

## 改了什么

- `src/channels/acp.rs`
  - `agy_acp_settings_json`：在原有 deny 规则外加 `"toolPermission": "strict"`，写入 `aicross-readonly` / `aicross-writable` 配置目录。一次性命令行的 `--settings` 未改。
  - `agy_acp_temp_dir`：agy ACP 子进程的 `TEMP`/`TMP` 指到 `<AICROSS_HOME>/acp-tmp/<配置目录名>`。
  - 本轮有拒绝且 `stopReason` 为 `cancelled` 时，即使有正文也报 `RejectedTurn`（「对方申请「X」被拒后取消了本轮」），允许回退一次性命令行。
  - 新增真机测试 `live_agy_acp_readonly_rejection_reports_tool_and_writes_nothing`（`#[ignore]`，需 `AICROSS_LIVE_DIR`）。
- `src/process.rs`：`spawn_interactive` 增加环境变量参数。
- `src/channels/acp_setup.rs`：codex-acp 钉到 2.13.0；`private_install_outdated` 比对私有目录里 `package.json` 的版本，不同则按未安装报。
- `src/dispatch.rs`
  - `readonly_change_check_reason`：只读位置前后核对项目文件变化的范围从 kimi 扩到 agy、codex、ACP 登记的 agent，记录里写明各自理由。
  - `agy_workspace_hooks_note`：agy 节点工作目录有 `.agents/hooks.json` 或 `.agents/mcp_config.json` 时，记录里提示一句。
- `fixtures/acp/fake_server.py`：`--preamble-then-cancel`（先发一句正文，被拒后以 cancelled 结束）。
- `skills/ai-cross/references/channels.md`（已同步 `skill-bundle/`）：agy ACP 权限一条按实测重写。
- `docs/research/FINDINGS-acp-readonly.md`：补 codex-acp 2.13 与 strict 的实测行。

## 验证

- `cargo test`：857 通过，1 失败，11 忽略。失败项 `reset_acp_fallback_builds_full_context_invocation_without_resume_flags`（本机 kimi 是 `.cmd`，未改动的 main 上同样失败）。
- 新增单元测试：`agy_acp_settings_use_strict_tool_permission`、`cancelled_turn_after_rejection_is_not_taken_as_the_answer`、`private_install_with_other_version_is_outdated`、`readonly_change_check_covers_agents_without_reliable_readonly`、`agy_workspace_hooks_note_names_hook_files_only_for_agy`。
- 真机（2026-12-11，Windows 11）：
  - `AICROSS_LIVE_DIR=D:\Dev\build\aicross-live-agy cargo test live_agy_acp_readonly_rejection -- --ignored`：通过（8 秒）。错误类型 `RejectedTurn`，notes.txt 未建；`aicross-readonly/settings.json` 含 strict；`D:\aicross-data\acp-tmp\aicross-readonly\` 下出现 agy 子进程的临时文件。
  - 探针，agy strict + 读类放行：读 `secret.txt` 申请 kind `read`，放行后原样复述内容。
  - 用 aicross 的安装参数把 `D:\aicross-data\acp` 里的 codex-acp 从 1.12.0 升到 2.13.0。探针 `read-only` 模式：跑命令与 PowerShell 写文件都先申请，被拒后未写，本轮 `cancelled`。

## 没做 / 不确定

- 没有经 `aicross dispatch` 走完整派发验证回退：本机派发设置 `acpEnabled` 为 false，没有改用户设置。回退路径由单元测试 `run_one_acp_turn_ended_after_rejection_falls_back_to_oneshot` 覆盖。
- codex 被拒后整轮取消，回退一次性命令行后才拿到答案；codex-acp 的 `continueOnReject` 在 2.13.0 不起作用。
- 用户本机已有的旧版 codex-acp 由我手动升级；其他机器在下次安装适配器时升级（界面上旧版显示为未安装）。
- 文件变化核对基于 `git status`，项目不在 git 里时不核对；派发期间用户或其他节点改的文件也会被列出。
- agy 钩子只提示不阻止。
