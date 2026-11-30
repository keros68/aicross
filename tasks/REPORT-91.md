# REPORT-91 下线 Antigravity 自动派发通道与双平台 GitHub Actions 发版

任务书：`tasks/TASK-91-retire-agy-channel-and-ci-release.md`

## 改了什么

### 1. 下线后端 Antigravity（`agy`）自动派发通道，保留宿主身份与历史清理
- `src/agent_catalog.rs`：将 `agy` 移出 `SUPPORTED_AGENTS`；新增 `is_retired_agy` 与 `AGY_RETIRED_REASON`（`Antigravity 个人消费套餐不支持外部应用无头调用，已下线自动派发通道；请改选其他模型，或在 Antigravity 内作主宿主使用`）；`seat_violation_for` / `position_violation_for` 对已下线的 `agy` 一律拒绝；移除 `ModelSource::AgyModels`、`FallbackBase::LocalAppData` 与分版本特例。
- `src/channels/cli_agents.rs`、`src/channels/mod.rs`：移除 `agy` 无头命令构造、`AgyToolMode`、`--settings` 生成与 `parse_agy`；调用 `spec` / `parse` 遇到 `agy` 直接返回 `AGY_RETIRED_REASON`，不拉起子进程。
- `src/resources.rs`：`ensure_agents` 迁移移除旧 `resources.json` 中的 `agy` 条目；移除 `detect_agy`、`parse_agy_models` 与 `agy` 冒烟特例；`run_smoke_registered` 遇到 `agy` 直接返回 `AGY_RETIRED_REASON`。
- `src/recommend.rs`：`candidate_pool` 显式跳过已下线的 `agy`，移除 `agy_is_high_variant` 特例。
- `src/dispatch.rs`、`src/engine/mod.rs`、`src/console_cli.rs`、`src/blind_slot.rs`：移除 `agy` 盲审槽位分配、`--settings` 写入、收尾句拼接与版本门控；老配置残留 `agy` 时在 `set-role` / `set-seat` / `config show` / 派发前均明确给出 `AGY_RETIRED_REASON`。
- **保留不变**：`src/hosts.rs`、`src/skill_install.rs`（Antigravity 主宿主识别与 `~/.gemini/antigravity/skills` 安装）、`src/leftovers.rs`（清理历史 `blind/agy-*` 与 `last_conversations.json` 残留）、前端图标与历史记录展示。

### 2. 更新 Skill 并重建内置包
- `skills/ai-cross/references/inventory.py`：`detect()` 不再探测 `agy`；`build_entry` 拒绝写入 `agy`；`choose_reviewers` 自动跳过旧 manifest 中的 `agy`；保留 `HOST_VENDOR` 中 `antigravity` / `agy` 宿主映射。
- `skills/ai-cross/references/dispatch.py`：移除 `agy_blind_slot`、`agy_at_least_1_5`、`call_agy` 无头执行逻辑；旧 manifest 命中 `agy` 时直接报错返回 `AGY_RETIRED_REASON` 且不启动子进程。
- `skills/ai-cross/references/rules.md`、`channels.md`、`setup.md`、`SKILL.md`：撤除「优先用 Antigravity 消费订阅」的推荐文案，改为事实说明。
- 运行 `python scripts/sync-skill.py` 同步 `skill-bundle/ai-cross/`。

### 3. 文档与测试
- 更新 `docs/PRODUCT.md`、`docs/CONSOLE-CHANNEL.md`、`docs/MANUAL.md`。
- 更新 `src/agent_catalog.rs`、`src/blind_slot.rs`、`src/channels/cli_agents.rs`、`src/console_cli.rs`、`src/dispatch.rs`、`src/engine/tests.rs`、`src/recommend.rs`、`src/resources.rs`、`src-ui/src/config/__tests__/config-view.test.ts`、`skills/ai-cross/tests/test_dispatch.py`、`skills/ai-cross/tests/test_inventory.py`。

### 4. 新增双平台 GitHub Actions 发版工作流与 Secrets
- 新增 `.github/workflows/release.yml`：`prepare` 校验 `tauri.conf.json` / `src-ui/package.json` / `Cargo.toml` 版本号与 tag 一致 → `build-windows`（`windows-latest`）与 `build-macos`（`macos-latest`，`aarch64-apple-darwin`）并行构建签名并上传 artifact → `publish` 单 job 合并生成双平台 `latest.json` 并统一创建/更新 Draft Release（支持 `workflow_dispatch` 选填 `publish=true` 直接发布），避免并行建 Draft 竞态。
- 已通过管道将本机签名密钥与密码写入 `keros68/aicross` 仓库 Secrets（`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`），不落盘、不打印。

## 怎么验证的

1. `cargo check`
   ```text
   warning: `aicross` (bin "aicross") generated 3 warnings
   Finished `dev` profile [unoptimized + debuginfo] target(s) in 11.73s
   ```
2. `cargo test -- --skip reset_acp_fallback_builds_full_context_invocation_without_resume_flags`
   ```text
   Finished `test` profile [unoptimized + debuginfo] target(s) in 21.32s
   PASS (101607ms)
   ```
   说明：全量运行时 `dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags` 因当前 Windows 开发机 PATH 中 `kimi` 解析到 `.cmd/.bat`（`Kimi 需要原生 kimi.exe，不能通过 .cmd/.bat 启动`）失败，与本次改动无关，未改动该测试。
3. `cd src-ui && npm run test && npm run build`
   ```text
   PASS (6709ms)
   Duration 1.27s ... | ✓ built in 193ms
   ```
4. `python scripts/sync-skill.py && python -m unittest discover -s skills/ai-cross/tests`
   ```text
   已同步 21 个文件：D:\work\aicross\skills\ai-cross -> D:\work\aicross\skill-bundle\ai-cross
   Ran 118 tests in 8.454s
   OK (skipped=1)
   ```
5. `python scripts/copy-audit.py`
   ```text
   共 12 处命中，7 个文件（含误报，需人工复核）
   ```

## 没做什么

- 未 push 到远端（按仓库约定由用户执行 push 与打新版本 tag）。
- 未修改本机既有未跟踪文件 `tasks/REPORT-84-windows.md`。
- 未在本机实机触发 GitHub Actions 工作流运行。

## 不确定处

- `.github/workflows/release.yml` 已在本地核查字段、路径与脚本逻辑（307 行），但尚未在 GitHub Actions 真实跑过一轮 Windows + macOS 构建；首次推送并打 `v2.0.1`（或手动 `workflow_dispatch`）时需在 GitHub Actions 页面确认 `build-windows`、`build-macos`、`publish` 三个阶段全绿，特别是 `macos-latest` 的 `.dmg` 文件名匹配与签名上传结果。
- `src/resources.rs` 中的 `agent_version_from_root` 与既有 `claude_alias_env_key`/`claude_settings_env` 存在 3 条未使用的 `dead_code` 警告，不影响功能，后续可顺手清理。
