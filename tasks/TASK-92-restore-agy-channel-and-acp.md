# TASK-92 恢复 Antigravity 自动派发通道并接入原生 `agy acp`

## 背景

1. 最新 Google Antigravity 附加服务条款明确允许通过官方支持的接口运行未修改的 Antigravity harness，包括：以第三方 UI 包装（如 ACP / Agent Client Protocol）、作为工具或子代理从另一个 harness 调用、使用 Antigravity CLI 无头模式，以及通过官方支持的扩展机制配置；禁止直接使用 OAuth token 等凭据绕过官方运行时、修改/绕过运行时、将 harness 改造为外部 agent loop 的 raw model proxy，或多人共享/池化/转售个人权益。
2. `aicross` 原先调用 `agy` 的方式（拉起用户本机未修改的官方 `agy` 可执行文件、不接触凭据、不做 raw model proxy）完全位于条款允许范围内；且本机 `agy 1.5.21` 已原生内置 `agy acp --stdio` 子命令（无需额外 npm 适配器）。

## 要做

1. **恢复 `agy` 无头 CLI 自动派发通道与 skill 支持**（反向恢复 TASK-91 提交 `1e0e94d`，保留其后的发版工作流与版本号 `2.0.1`）：
   - 恢复 `src/agent_catalog.rs`、`src/resources.rs`、`src/channels/cli_agents.rs`、`src/channels/mod.rs`、`src/dispatch.rs`、`src/engine/mod.rs`、`src/console_cli.rs`、`src/blind_slot.rs`、`src/recommend.rs` 及对应单测。
   - 恢复 `skills/ai-cross/` 中的 `agy` 探测、派发与说明文档，运行 `python scripts/sync-skill.py` 同步到 `skill-bundle/ai-cross/`。
   - 恢复前端单测 `src-ui/src/config/__tests__/config-view.test.ts`。
2. **真机探测并接入原生 `agy acp` 通道**：
   - 真机核实 `agy acp --stdio` 的 `initialize`、`session/new`、`configOptions`、`session/set_config_option`、`session/request_permission`、`session/resume`、`usage` 与 `trustedWorkspaces` 写保护行为。
   - 在 `src/channels/acp.rs` 与 `src/channels/cli_agents.rs` 接入原生 `agy acp --stdio`：
     - 使用官方 `--cli_dir_name` 隔离设置目录（`aicross-readonly` 与 `aicross-writable`），写入独立的 `settings.json`（不含 `trustedWorkspaces`），避免受用户全局放行或工作区信任配置影响；只读/盲/interactive 禁止 `write_file(*)`、`command(*)`、`mcp(*)`，单写者禁止 `command(*)`、`mcp(*)` 且写文件经 `session/request_permission` 按次放行。
     - 进程池键 `pool_key` 对 `agy` 区分只读与单写者，防止进程串用不同权限配置。
     - `resolve_model_value` 支持剥离 `agy models` 模型 ID 末尾的档位后缀（`-low`/`-medium`/`-high`/`-xhigh`/`-max`）以匹配 `agy acp` 的基础模型名；`configure_session` 对自带档位后缀的 `agy` 模型优先锁定该后缀为 `thought_level`，不带后缀的模型按位置 `thinking` 映射。
     - 支持跨进程 `session/resume`；本机若为不支持 `acp` 子命令的旧版 `agy`，启动失败自动回退一次性无头 CLI。
   - 扩展 `fixtures/acp/fake_server.py`（`--agy-config`）并补充 `agy` ACP 单测与 `#[ignore]` 真机测试 `live_agy_acp_two_turn_continuation`。
3. **文档更新**：
   - 更新 `docs/PRODUCT.md`、`docs/CONSOLE-CHANNEL.md`、`docs/MANUAL.md`，同步无头 CLI 与原生 `agy acp` 的实现说明与合规边界。

## 不做

- 不修改 `.github/workflows/release.yml` 与既有版本号（`2.0.1`）。
- 不动本机既有未跟踪文件 `tasks/REPORT-84-windows.md`。
- 不自动 `git push`。

## 验证

- `cargo test channels::acp`
- `cargo test live_agy_acp_two_turn_continuation -- --ignored --nocapture`
- `cargo test`
- `cd src-ui && npm run test && npm run build`
- `python scripts/sync-skill.py && python -m unittest discover -s skills/ai-cross/tests`
- `python scripts/copy-audit.py`
- 真机验证：`agy 1.5.21` 无头 `--settings` 只读保护、`agy acp --cli_dir_name` 在 `trustedWorkspaces` 下的写文件与命令拦截、跨进程 `session/resume`，以及 `aicross resources detect` 与 `inventory.py detect`
