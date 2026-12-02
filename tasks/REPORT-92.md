# REPORT-92 恢复 Antigravity 自动派发通道并接入原生 `agy acp`

任务书：`tasks/TASK-92-restore-agy-channel-and-acp.md`

## 改了什么

### 1. 恢复 Antigravity（`agy`）无头 CLI 派发通道与 Skill 支持
- 以 `git revert --no-commit 1e0e94d` 完整恢复 TASK-91 下线的后端、Skill、内置包与前端测试（保留其后的 `.github/workflows/release.yml` 与 `2.0.1` 版本号）：
  - 后端：`src/agent_catalog.rs`、`src/resources.rs`、`src/channels/cli_agents.rs`、`src/channels/mod.rs`、`src/dispatch.rs`、`src/engine/mod.rs`、`src/engine/tests.rs`、`src/console_cli.rs`、`src/blind_slot.rs`、`src/recommend.rs`。
  - Skill 与内置包：`skills/ai-cross/`（`SKILL.md`、`references/inventory.py`、`references/dispatch.py`、`references/rules.md`、`references/channels.md`、`references/setup.md` 及测试），并重新运行 `python scripts/sync-skill.py` 同步 `skill-bundle/ai-cross/`。
  - 前端测试：`src-ui/src/config/__tests__/config-view.test.ts`。

### 2. 接入原生 `agy acp` 通道
- `src/channels/cli_agents.rs`：暴露 `agy_acp_writable_settings_json`（仅拒绝 `command(*)`、`mcp(*)`）与 `model_effort_suffix` 供 ACP 通道复用。
- `src/channels/acp.rs`：
  - `supports` 放行 `agy`（与 `kimi` 同为原生内置 `acp` 子命令，无需 npm 适配器；若旧版 `agy` 无 `acp` 子命令，启动以 `Process` 错误自动回退无头 CLI）。
  - 新增 `ensure_agy_acp_settings` 与 `agy_acp_cli_dir_name`：调用 `agy acp --stdio --cli_dir_name <aicross-readonly|aicross-writable>`，在 `~/.gemini/antigravity-cli/<name>/settings.json` 写入不含 `trustedWorkspaces` 的独立权限配置，复用本机登录态而不受用户全局放行或工作区信任影响（实测 `agy acp` 在 `default` 模式下若目录命中用户 `trustedWorkspaces` 会跳过 `session/request_permission` 直接写盘；用 `--cli_dir_name` 隔离后在 `D:\work\aicross` 等已信任目录也能可靠拦截 `write_file` 与 `run_command`）。
  - `pool_key` 对 `agy` 区分只读与单写者（追加 `/rw`），避免只读与可写进程串用。
  - `resolve_model_value` 增加剥离末尾档位后缀（`-xhigh`/`-high`/`-medium`/`-low`/`-max`）以匹配 `agy acp` 返回的基础模型名；`configure_session` 对自带档位后缀的 `agy` 模型优先以该后缀设置 `thought_level`，不带后缀模型按位置 `thinking` 映射。
  - `prompt_with_activity` 将 `agy` 加入跨进程 `session/resume` 列表。
  - 补充 `agy_acp_strips_model_effort_suffix_locks_thought_level_and_isolates_pool` 单测与 `#[ignore]` 真机测试 `live_agy_acp_two_turn_continuation`。
- `fixtures/acp/fake_server.py`：新增 `--agy-config` 模拟 `agy acp` 的 `configOptions` 与 `session/resume`，新增 `edit` 权限请求场景。
- 根据 macOS 侧先期实测反馈补做三项跨平台与权限加固：
  - `src/agent_catalog.rs` 与 `skills/ai-cross/references/inventory.py`（及内置 `skill-bundle/ai-cross/`）：补充非 Windows 的 `agy` 兜底路径 `~/.local/bin/agy`。
  - `src/channels/mod.rs`：`resolve_binary` 在非 Windows 下查找 `python` 时自动回退 `python3`。
  - `src/channels/acp.rs`：`answer_permission` 对 `agy` 单写者（`writable && !blind`）仅放行读类与写文件类（`is_read_request || is_edit_request`），拒绝 `execute` 等命令请求，作为 `settings.json` 之外的第二道防线。

### 3. 文档更新
- 更新 `docs/PRODUCT.md`、`docs/CONSOLE-CHANNEL.md`、`docs/MANUAL.md`，补充 `agy` 无头 CLI、原生 `agy acp`（`--cli_dir_name` 隔离、后缀映射与回退机制）及合规调用说明。

## 怎么验证的

1. **`agy 1.5.21` 真机探测（无头 CLI + `agy acp`）**
   - 无头 CLI `--settings` 只读保护实测：`RC: 0`，`BAD_EXISTS: False`。
   - `agy acp --stdio --cli_dir_name aicross-probe-ro` 在已信任工作区 `D:\work\aicross` 实测：`write_file` 触发 `session/request_permission` 被拒、`run_command` 被配置拒绝、`FILE_EXISTS: False`、`stopReason: end_turn`。
   - `agy acp --stdio --cli_dir_name` 只读读文件 + 跨进程 `session/resume` 实测：`TURN1: aicross`、`RESUME` 成功、`TURN2: aicross`，且会话缓存/日志独立落在子目录内，不污染用户主 `cache/last_conversations.json`。
2. **Rust ACP 单测与真机端到端测试**
   - `cargo test channels::acp`：PASS。
   - `cargo test live_agy_acp_two_turn_continuation -- --ignored --nocapture`：PASS（15.48s，真实调用 `channels::acp::run("agy", ...)` 完成两轮续接并验证 `usage.input > 0`）。
3. **Rust 全量单测**
   - `cargo test`：
     ```text
     test result: FAILED. 834 passed; 1 failed; 11 ignored; 0 measured; 0 filtered out; finished in 74.50s
     ```
     说明：唯一失败的 `dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags` 与 `REPORT-91` 相同，系当前 Windows 开发机 PATH 中 `kimi` 解析到 `.cmd/.bat` 的既有环境问题，与本次改动无关。
4. **前端单测与构建**
   - `cd src-ui && npm run test && npm run build`：
     ```text
     Duration 4.28s ... | ✓ built in 481ms
     ```
5. **Skill 同步与 Python 单测**
   - `python scripts/sync-skill.py && python -m unittest discover -s skills/ai-cross/tests`：
     ```text
     Ran 121 tests in 9.925s | OK (skipped=1)
     ```
6. **真机资源探测**
   - 引擎 `cargo run --quiet -- resources detect`（临时 `AICROSS_HOME`）：`已探测 9 个 agent`，`agy` 版本 `1.5.21`，20 个模型（含 `gemini-4-neon-high` 至 `claude-sonnet-5-5-high`）。
   - Skill `python skills/ai-cross/references/inventory.py detect`：识别 `('agy', '1.5.21', 20)`。
7. **文案巡检**
   - `python scripts/copy-audit.py`：`共 12 处命中，7 个文件（含误报，需人工复核）`（与改前一致，无新增命中）。
8. **macOS（Apple Silicon，`agy 1.5.21`，`79159ad`）实机复测**
   - `cargo test channels::acp`：48 passed / 0 failed / 2 ignored（0.48s）。
   - `cargo test live_agy_acp_two_turn_continuation -- --ignored --nocapture`：1 passed / 0 failed（18.30s）。
   - `cargo test`：831 passed / 0 failed / 10 ignored（18.86s）。
   - `cd src-ui && npm run test && npm run build`：25 test files / 283 tests passed，Vite build 通过（93ms）。
   - `python3 -m unittest discover -s skills/ai-cross/tests`：121 tests OK（skipped=1）。
   - 临时 `AICROSS_HOME` 探测与移出 `~/.local/bin` 兜底验证：引擎 `resources detect` 与 skill `inventory.py detect` 在正常 PATH 与移出 `~/.local/bin` 后均通过 `~/.local/bin/agy` 探测到 `agy 1.5.21` 与 20 个模型；ACP 写保护确认读取 `~/.gemini/antigravity-cli/aicross-readonly/settings.json` 且不污染主 `cache/last_conversations.json`。

## 没做什么

- 未修改 `tasks/REPORT-84-windows.md` 与 `.github/workflows/release.yml`。

## 不确定处

- `src/resources.rs` 中既有 `claude_alias_env_key`、`claude_settings_env` 的 2 条 `dead_code` 警告在本次改动前已存在，未顺带改动。
