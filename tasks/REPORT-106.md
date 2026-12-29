# REPORT-106 路由安全红线、错误分流与硬上限、`cc-switch` 兼容修复与派发预检（M1）

> 对应任务书：`tasks/TASK-106-routing-guardrails-and-cc-switch-compat.md`
> 完成日期：2026-12-29

## 改了什么

1. **新增轻量通道健康、错误四分流、单次任务硬上限与零依赖 SHA-256 模块（`src/channel_health.rs`，挂载于 `src/main.rs`）**
   - `ErrorClass` 与 `classify_failure`：将失败清晰分为 `transient_rate_limit`（无明确重置时刻的瞬时并发 429）、`quota_exhausted`（402 / 明确配额文案 / 带 `resets_at`）、`model_or_identity_broken`（404/410/model_not_found/`identity_mismatch`）、`local_or_request_fatal`（取消/本地启动/快照回滚/参数错）与 `transient_infra`（5xx/超时）。
   - `ChannelHealthStore`（持久化于 `<AICROSS_HOME>/channel-health.json`，`FileLock` 保护）：
     - 瞬时并发 429 只对单模型短冷却（90s→180s→300s），**不连坐同 `billing_source`，不解锁按次付费备选**；
     - 确认周期额度耗尽有 `resets_at` 按恢复时刻冷却、无则保守 15m，仅对确认共享计费源按 `billing_source` 联动；
     - 模型不可用或真身不符单模型冷却 24h；
     - 普通非本地基础设施错误连续 2 次触发退避冷却（5m→15m→60m），成功一次即清零；
     - 本地错误与用户取消 **0 计入**。
   - `StageVendorRegistry`：同阶段并发原子厂商预留表，归一化并排除空/未知/已占厂商。
   - `RunBudget`：单次 run 跨主/备/修正轮原子追踪 `maxModelCalls`（默认 12，1–100）、`maxPaidCalls`（默认 0，0–50）、`maxTotalSecs`（默认 3600，60–14400），超限在拉起外部 CLI 前硬拦截。
   - `sha256_hex`：零新依赖实现标准 FIPS 180-4 SHA-256，不增加安装包体积。
   - `identity_evidence`：按官方直连 / 响应一致 / 未报告 / 真身不符记录身份证据等级。

2. **盲审并发原子排斥、付费交集保护阀与硬上限接入派发引擎（`src/dispatch.rs`、`src/engine/mod.rs`、`src/recommend.rs`）**
   - `src/recommend.rs` 暴露 `billing_of` / `is_per_call`（复用 `src/data/model-tiers.json`）。
   - `src/dispatch.rs`：
     - `dispatch_stage_core` 初始化阶段级 `StageVendorRegistry`（含被审作者/宿主厂商及同轮各盲审主厂商）与共享 `RunBudget`，传入并发工作线程 `run_one_with_guards`；
     - 严格盲审位置降级前硬跳过未知厂商与被占厂商，命中异厂商时原子预留，无可用异厂商备选时 **fail-closed 终止**（零违规启动，`fallback_skipped = "无异厂商备选"`）；
     - 按次计费备选强制交集校验：必须同时满足已显式授权且前置失败确属 `quota_exhausted`；
     - `run_one_attempt` 在拉起首次验证与外部 CLI 前执行 `RunBudget::try_acquire`，并记录 `identity_evidence`、`error_class` 与 `channel-health.json` 状态；
     - 新增字段均配置 `skip_serializing` / `skip_serializing_if`，全部 31 份金标准夹具保持兼容。
   - `src/engine/mod.rs`：
     - `EngineSettings` / `EngineRun` / `DispatchInput` 补齐 `maxModelCalls`、`maxPaidCalls`、`maxTotalSecs`、`allow_paid_fallback`、`allow_non_independent`、`confirm_plan`；
     - `run_pipeline` 为整次 run 创建共享 `Arc<RunBudget>` 跨阶段传递；
     - 新增纯函数 `dry_run_dispatch` 与 `build_plan_summary`（不落图、不写 run、不起后台进程），计算覆盖任务正文、附件内容哈希、项目 `HEAD`、`decided.md`、模型/备选、计费类型与验证命令的 `plan_hash` 及 `risk_flags`；`start_dispatch_with` 在传入 `--confirm-plan <hash>` 时实时校验防漂移。

3. **命令行入口扩展（`src/console_cli.rs`）**
   - `aicross dispatch` 新增 `--dry-run`、`--confirm-plan <hash>`、`--allow-paid-fallback`、`--allow-non-independent`；
   - `aicross resources health [--clear [<key>]]` 查看与清理通道冷却记录；
   - `aicross config set` 新增支持 `maxModelCalls`、`maxPaidCalls`、`maxTotalSecs`。

4. **`cc-switch` 桥修复、资源发现补齐与 `dispatch.py` 双路径对齐**
   - `skills/ai-cross/references/cc_switch.py`：支持 `--provider-id` 稳定定位；`--provider` 强制限定 `AND app_type='claude'` 且同应用重名直接拒绝不猜；端点按 `(provider_id, app_type)` 归组；容错读取 `providers.meta`（旧库缺失 `meta`/`apiFormat` 向后兼容放行，显式非 `anthropic` 协议或 `managed_account` 明确拒绝）；按 `meta.apiKeyField` 注入并双向清理 `ANTHROPIC_API_KEY` / `ANTHROPIC_AUTH_TOKEN`，同时覆写 `ANTHROPIC_BASE_URL`；补抽 `ANTHROPIC_DEFAULT_FABLE_MODEL` / `CLAUDE_CODE_SUBAGENT_MODEL` / `ANTHROPIC_MODEL`。
   - `src/resources.rs`：`RawCcProvider` 与 `parse_cc_switch_hints` 补充纳入 `extra_models` 与 `default_model`。
   - `skills/ai-cross/references/dispatch.py`：严格盲审点名 `--entry` 默认拒绝与宿主/作者同厂商、未知厂商或多路重复厂商（零启动，退出 1），需显式 `--allow-non-independent` 才按非独立复核放行。
   - `skills/ai-cross/SKILL.md` 版本升至 `2.1.11`，同步更新 `skills/ai-cross/references/channels.md`、`docs/CONSOLE-CHANNEL.md`、`docs/MANUAL.md`，并执行 `python scripts/sync-skill.py` 同步至 `skill-bundle/ai-cross`。

## 怎么验证的（命令与结果原文）

1. **Skill 同步与文案审计**
   ```
   $ python scripts/sync-skill.py
   已同步 23 个文件：D:\work\aicross\skills\ai-cross -> D:\work\aicross\skill-bundle\ai-cross
   $ python scripts/copy-audit.py
   共 13 处命中，7 个文件（含误报，需人工复核）  # 均在既有前端文件，本期改动文件零新增命中
   ```

2. **Python Skill 全量单测（含新增 `test_cc_switch.py` 跨 `app_type`/重名/`meta` 缺失/双向清 env/哨兵凭据零泄漏与 `test_dispatch.py` 严格盲审拒绝用例）**
   ```
   $ python -m unittest discover -s skills/ai-cross/tests
   Ran 162 tests in 30.085s
   OK (skipped=1)
   ```

3. **前端类型检查与单测回归**
   ```
   $ cd src-ui && npx tsc --noEmit && npx vitest run
   Test Files  26 passed (26)
   Tests       292 passed (292)
   ```

4. **Rust 定向单测（`TASK-106`、`channel_health`、盲审备选）**
   ```
   $ cargo test task106
   test console_cli::tests::task106_dry_run_plan_hash_drift_and_resources_health_and_caps ... ok
   test dispatch::tests::task106_blind_fallback_blocks_same_and_unknown_vendor_with_zero_launches ... ok
   test dispatch::tests::task106_paid_fallback_intersection_and_transient_429_and_budget_cap ... ok
   test dispatch::tests::task106_parallel_blind_fallback_atomically_reserves_vendor ... ok
   $ cargo test channel_health
   5 passed; 0 failed
   ```

5. **Rust 全量检查与全量测试**
   ```
   $ cargo check
   Finished `dev` profile [unoptimized + debuginfo] target(s) in ... (exit 0)
   $ cargo test
   test result: FAILED. 866 passed; 1 failed; 12 ignored
   failures:
       dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags
       (panic: "Kimi 需要原生 kimi.exe，不能通过 .cmd/.bat 启动" — 本机 PATH 中既有 kimi.cmd 环境问题，与本期改动无关)
   ```

## 没做什么

- 未实现 Worktree 冻结快照提交、合并或回收命令（按路线图归 M3）。
- 未实现执行意图先落盘（`preparing`/`dispatching`）、子进程 `pid/pgid` 追踪与跨进程图文件锁（归 M2）。
- 未修改桌面端 UI（`src-ui/` 仅做回归验证；Diff 审阅归 M4）。
- 未引入新 Cargo 依赖，未提交 git commit 或 push。

## 不确定处

- `dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags` 因当前 Windows 开发机 PATH 优先解析到 `kimi.cmd` 而失败，未在原生 `kimi.exe` 环境中重跑该条既有测试。
- 本期在 `TASK-106` 内新增的 `maxModelCalls` / `maxPaidCalls` / `maxTotalSecs` 尚未加入桌面端 `SettingsDialog.tsx` 表单（命令行 `aicross config set` 已可直接读写，按需可在后续 M4 同步暴露）。
- 未在 macOS（Apple Silicon）上实跑 `cargo test`。
