# TASK-91 下线 Antigravity 自动派发通道，补充双平台 GitHub Actions 发版

## 背景

1. Google Antigravity 官方 FAQ（`https://antigravity.google/docs/faq`）与 Terms of Service 明确限制：消费套餐下不支持把 `agy` 无头模式（`agy -p` / `--input-format stream-json`）包装进第三方 coding agent 或外部应用中调用，违反条款可能触发账号停用或封禁；社区亦在 1.5.17+ 反馈自定义/非默认链路存在额外额度消耗。
2. Antigravity 作为用户直接交互的主宿主（在 `agy` 中安装 `ai-cross` skill 并向其他厂商派发）仍在官方允许范围内。
3. 目前 `aicross` 每次发版需要在 Windows 和 macOS 两台机器分别运行打包脚本再手动合并 `latest.json`；需要与 `metrik` 一致，通过 GitHub Actions 实现单次推 tag 自动双平台构建、签名并合并 `latest.json`。

## 要做

1. **后端下线 `agy` 自动派发通道（保留宿主身份与历史清理）**：
   - `agent_catalog.rs`：将 `agy` 移出 `SUPPORTED_AGENTS`；新增 `is_retired_agy` 与 `AGY_RETIRED_REASON`，在位置硬规则校验中拒绝旧配置里的 `agy` 并给出中性原因说明（消费套餐不支持外部应用无头调用，已下线自动派发通道；请改选其他模型，或在 Antigravity 内作主宿主使用）。
   - `resources.rs`：`ensure_agents` 迁移移除旧资源库中的 `agy` 条目；移除 `detect_agy`、`parse_agy_models` 与 `agy` 原生冒烟特例；若旧调用路径触发 `agy` 冒烟，直接返回 `AGY_RETIRED_REASON`。
   - `channels/cli_agents.rs`、`channels/mod.rs`、`dispatch.rs`、`engine/mod.rs`、`console_cli.rs`、`blind_slot.rs`：移除 `agy` 无头执行分支、`AgyToolMode`、`--settings` 拼装与 `agy` 盲审槽位分配；遇到旧配置中残留的 `agy` 派发目标时在调用前明确拒绝并给出 `AGY_RETIRED_REASON`，不启动 `agy` 进程。
   - `recommend.rs`：移除 `agy` 推荐特例并确保任何情况下不推荐 `agy`。
   - **保留**：`hosts.rs`、`skill_install.rs`（Antigravity 作为主宿主安装 skill、识别 `--host agy`）、`leftovers.rs`（清理历史版本留下的 `blind/agy-*` 与 `last_conversations.json` 残留）、前端图标与历史记录展示。
2. **Skill 同步下线 `agy` 下游通道并重建内置包**：
   - `skills/ai-cross/references/inventory.py`：`detect()` 不再探测 `agy` 作为下游派发通道（保留 `HOST_VENDOR` 中 `antigravity` / `agy` 宿主厂商映射）。
   - `skills/ai-cross/references/dispatch.py`：移除 `call_agy` 与 `agy_blind_slot`；旧 manifest 含 `channel == "agy"` 时直接报错说明已下线并提示改用其他通道或手动提问。
   - `skills/ai-cross/references/rules.md`、`channels.md`、`setup.md`、`SKILL.md`：移除「优先用 Antigravity 订阅做盲审」的引导，改为事实说明（Antigravity 仅作宿主支持，不做无头自动派发；自动调用 Gemini 走 API Key / `pi` 通道）。
   - 运行 `python scripts/sync-skill.py` 同步到 `skill-bundle/`。
3. **文档与前端单测同步**：
   - 更新 `docs/PRODUCT.md`、`docs/CONSOLE-CHANNEL.md`、`docs/MANUAL.md`。
   - 更新受影响的 Rust / Vitest / Python 单测。
4. **新增双平台 GitHub Actions 发版工作流**：
   - 新增 `.github/workflows/release.yml`：`build-windows`（`windows-latest`）与 `build-macos`（`macos-latest`，`aarch64-apple-darwin`）并行构建并签名上传 artifact，再由单 `publish` job 合并生成双平台 `latest.json` 并统一创建/更新 Draft Release（避免双 job 并发建 Draft 竞态；支持 `workflow_dispatch` 可选直接发布）。
   - 使用仓库 Secrets `TAURI_SIGNING_PRIVATE_KEY` 与 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（不打印、不落盘）。

## 不做

- 不移除 Antigravity 宿主身份与历史查看页图标。
- 不移除 `leftovers.rs` 对老版本 `agy` 索引残留的清理能力。
- 不修改本次任务之外的 UI 布局，不自动 push。

## 验证

- `cargo check && cargo test`
- `cd src-ui && npm run test && npm run build`
- `python -m unittest discover -s skills/ai-cross/tests`
- `python scripts/sync-skill.py` 后检查 `skill-bundle/` 同步一致
- `python scripts/copy-audit.py`（如适用）
- 校验 `.github/workflows/release.yml` YAML 语法与 job 依赖逻辑
