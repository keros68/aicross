# TASK-106 路由安全红线、错误分流与硬上限、`cc-switch` 兼容修复与派发预检（M1）

> 来源：`docs/research/BENCHMARK-ORCHESTRATION-CONTROL-PLANE-2026-12.md`（经 run `d22adba8-39d3-43f3-8075-04d30d8f7993` 跨厂商盲审修订后的里程碑 M1）。

## 背景

1. **盲审降级红线缺口与双路径不一致**：
   - `src/dispatch.rs` 的 `run_one_with_activity` 在遍历显式 `fallback` 与资源库 `fallback_order` 时，未按盲审排斥厂商（被审作者/宿主厂商及同轮并行盲审已占厂商）过滤，也未拦截厂商未知候选；仅在事后由 `src/engine/mod.rs` 的 `independence_label` 标注「非独立：同一家厂商」。两路并行盲审同时撞额度时，还可能同时落到同一备选厂商。
   - 未安装桌面端时回退运行的 `skills/ai-cross/references/dispatch.py` 与引擎缺少对齐的盲审硬排斥与高风险拒绝测试集。
2. **错误分流、冷却与任务硬上限仍靠提示词软约束**：
   - 「同通道连续失败 2 次本会话拉黑」仅写在 `SKILL.md` / `rules.md`；引擎 `record_quota_hit` 仅在 `resets_at.is_some()` 时才写 `quota_exhausted_until`，遇到无明确重置时间的 429 或连续基础设施故障会反复撞墙；且须严格区分「瞬时并发 429」与「确认的周期额度/余额耗尽」，避免单路瞬时限流误连坐整个聚合订阅或未经授权开启按次付费备选。
   - 引擎当前仅有单次 `max_requests`（节点数）与 `fix_round_limit`，缺少跨降级、重试与修正轮的「单次任务最大模型调用次数、最大累计时长、按次付费调用上限」硬约束（无需美元账本）。
3. **`cc-switch` v4.0.65 集成已发生架构漂移**：
   - `skills/ai-cross/references/cc_switch.py` 查询 `WHERE name=?` 未限定 `app_type='claude'`，且端点查询未按 `(provider_id, app_type)` 归组；在 20 个 `AppType` 下易发生跨应用或同应用重名错配。
   - 未读取 `providers.meta`（`apiFormat` / `authBinding` / `apiKeyField`），可能把需本地代理转换或托管 OAuth 的卡片误作直连；注入 `ANTHROPIC_AUTH_TOKEN` 时未按 `apiKeyField` 支持 `ANTHROPIC_API_KEY` 与双向清理冲突环境变量；`src/resources.rs` 的只读发现提示漏读 `ANTHROPIC_MODEL` / `ANTHROPIC_DEFAULT_FABLE_MODEL` / `CLAUDE_CODE_SUBAGENT_MODEL`。
4. **引擎入口缺少 `--dry-run` 参数防漂移预检**：
   - `aicross dispatch` 目前直接校验并启动后台派发，缺少结构化风险清单与参数摘要（`plan_hash`）预检能力，无法在执行前对材料变更、按次付费、改文件或非独立配置做确定性核对。

## 要做

### 1. 盲审跨厂商原子排斥与双路径对齐（P0-1）

- **引擎（`src/dispatch.rs`、`src/engine/mod.rs`）**：
  - 在同阶段并发派发上下文引入原子/互斥保护的 `StageVendorRegistry`（按规范厂商名归一化），初始化包含被审作者厂商（上游执行节点厂商或已知 `host_vendor`）及同轮各盲审节点已选主厂商。
  - 当节点为严格盲审（`visibility == "盲"` 且属于验收/验证/仲裁角色）时：
    - 降级遍历 `candidates`（含显式 `node.fallback` 与资源库 `fallback_order`）前，硬过滤厂商为空/「未知」以及已存在于 `StageVendorRegistry` 的候选，在 `runner_note` 记录跳过原因；
    - 命中合规异厂商备选时，**原子登记占用该厂商**后再启动子进程，杜绝两路并行盲审同时降级到同一厂商；
    - 全部合规异厂商候选耗尽时，**fail-closed 终止**（零违规启动），明确写明「无可用异厂商备选，未降级至同厂商」。
  - 明确区分「严格盲审」与「用户显式确认的非独立复核」：显式接受同厂商时必须以复核口径记录与标示，不冒充独立盲审。
  - 保留事后响应 `model` 真身核对，并在记录/摘要中区分身份证据来源（可信官方直连 CLI / 第三方端点响应字段一致 / 未报告）。
- **独立脚本（`skills/ai-cross/references/dispatch.py`、`inventory.py`）**：
  - 对齐盲审同厂商/未知厂商硬拒绝规则（显式 `--entry` 命中被审同厂商或未知厂商时，未加明确复核标志即拒绝执行，而非仅打印提示后放行），并补齐与引擎口径一致的单元测试。

### 2. 错误四分流、保守短冷却、付费授权交集与任务硬上限（P0-2）

- **错误分类与冷却（`src/channels/mod.rs`、`src/dispatch.rs`、`src/resources.rs`）**：
  - 将通道失败明确分为四类：
    1. `transient_rate_limit`（无明确周期重置时刻的瞬时 429 / 并发限流）：仅对当前 `(agent, provider, model)` 记短冷却（默认 90s，可退避至 5m），**不连坐同 `billing_source` 其余模型，不解锁按次付费备选**；
    2. `quota_exhausted`（明确周期额度/余额耗尽 402/429，含解析到 `resets_at` 或明确周期/余额文案）：有 `resets_at` 写至恢复时刻，无 `resets_at` 写保守默认冷却（15m），**仅在确认共享额度源时按 `billing_source` 联动冷却**；
    3. `model_or_identity_broken`（模型下线 404/410、`identity_mismatch` 真身不符）：单模型长冷却（24h 或需重新冒烟），不连坐同厂商其他模型；
    4. `local_or_request_fatal`（CLI 缺失、本地回滚/目录错、用户取消 `cancelled`、请求格式错）：**严禁计入通道失败计数与冷却**。
  - 连续 2 次非本地基础设施失败记入轻量冷却状态（持久化于 `$AICROSS_HOME/channel-health.json`，`FileLock` 保护，跨会话生效），新增 `aicross resources health`（查看）与 `aicross resources health --clear [<key>]`（手动清除）命令行入口。
- **按次付费备选保护阀（交集规则）**：
  - 查 `model-tiers.json` / 资源计费标注：当备选候选为「按次」计费时，**必须同时满足「本次派发已显式允许按次备选（`--allow-paid-fallback` 或用户配置显式指定该按次备选）」且「前置失败属于 `quota_exhausted`」**才允许切入；否则跳过并写明「跳过按次计费备选（未授权或非额度耗尽）」。
- **单次任务硬上限（`src/engine/mod.rs`、`src/dispatch.rs`、`src/console_cli.rs`）**：
  - 在 `EngineSettings` / `dispatch-settings.json` 补齐计数与时长硬上限（不做美元核算）：
    - `maxModelCalls`（单次 run 跨主/备/修正轮的总模型调用硬顶，默认 12，范围 1–100）；
    - `maxPaidCalls`（单次 run 允许的按次计费调用硬顶，默认 0 或由显式授权放开，范围 0–50）；
    - `maxTotalSecs`（单次 run 累计墙钟时长上限，默认 3600s，范围 60–14400）。
  - 达到任一硬上限时在发起下一次外部调用前硬拦截，将 run/节点清晰收尾并给出原因，绝不无限循环消耗额度。

### 3. `cc-switch` 桥身份与鉴权错配修复（P0-3）

- **`skills/ai-cross/references/cc_switch.py`**：
  - `list` 输出增加稳定的 `id`（`provider_id`）、`api_format`、`auth_source`、`api_key_field` 与 `direct_usable`（布尔 + 不可直连原因），继续绝不输出明文 token。
  - `exec` 新增 `--provider-id <id>`（优先推荐），兼容 `--provider <name>` 但强制 `AND app_type='claude'`；若同 `app_type` 下存在多条同名记录直接退出报错并列出 `id`，绝不盲选第一条；端点查询按 `(provider_id, app_type)` 精确归组。
  - 解析 `providers.meta`（容错 JSON 解析）：
    - `meta` 缺失、`apiFormat` 缺失/为空 → **向后兼容按原生 Anthropic 直连放行**；
    - 显式 `apiFormat` 非 `anthropic`（如 `openai_chat` / `openai_responses` / `gemini_native`）或 `authBinding.source == "managed_account"` → 明确拒绝直连注入并说明原因（需代理或 OAuth 托管，不经此桥直连）。
  - 尊重 `meta.apiKeyField`：为 `ANTHROPIC_API_KEY` 时注入 `ANTHROPIC_API_KEY` 并 `pop("ANTHROPIC_AUTH_TOKEN")`；默认注入 `ANTHROPIC_AUTH_TOKEN` 并 `pop("ANTHROPIC_API_KEY")`；同时用该条记录的 `endpoint` 覆写 `ANTHROPIC_BASE_URL`（绝不继承宿主环境里的残留值）。
- **`src/resources.rs`**：
  - `parse_cc_switch_hints` 兼容新版 `cc_switch.py list` 输出，补充采集 `ANTHROPIC_MODEL`、`ANTHROPIC_DEFAULT_FABLE_MODEL`、`CLAUDE_CODE_SUBAGENT_MODEL` 作为只读发现提示。

### 4. 派发前风险预检 `--dry-run` 与参数防漂移（P0-4）

- **`src/console_cli.rs`、`src/engine/mod.rs`**：
  - `aicross dispatch` 新增 `--dry-run` 与 `--confirm-plan <hash>`：
    - `--dry-run` 仅运行 `plan_dispatch`（不落图、不写 run、不起后台进程），输出 JSON 计划摘要，包含：实际人选与全部备选、计费类型、隔离等级、风险标记集合（`writes_files` / `has_per_call` / `non_independent` / `extra_materials` / `has_validation_command` / `decided_bytes`）与 `plan_hash`（SHA-256 覆盖规范化任务正文、材料文件列表与内容哈希、项目 `HEAD`、各节点模型与备选、计费类型、写权限及验证命令）。
    - 传入 `--confirm-plan <hash>` 执行时，引擎实时重算当前 `plan_hash`；若材料、模型、备选、计费或权限任一项发生变化导致哈希不匹配，立即退出 1 拒发。
  - 文档（`docs/CONSOLE-CHANNEL.md`、`skills/ai-cross/references/channels.md`、`SKILL.md`）诚实说明该机制定性为「参数防漂移与防误触预检」，真实用户授权仍依赖宿主对话确认与 P0-2 硬上限兜底。

### 5. 同步与文档更新

- 同步 `skills/ai-cross` 版本号并运行 `python scripts/sync-skill.py` 更新 `skill-bundle/ai-cross`。
- 更新 `docs/CONSOLE-CHANNEL.md`、`docs/MANUAL.md` 中新增命令参数与术语，确保文案符合 `AGENTS.md` 规范。

## 不做

- **本期不做 Worktree 合并/丢弃、`.worktreeinclude` 物化或共享软链**（留待 M2 生命周期加固后的 M3）。
- **本期不做执行意图两阶段恢复、子进程 `pid/pgid` 追踪与跨进程图文件锁**（归 M2）。
- **本期不做桌面端 Diff 审阅 UI 改动、全通道流帧看门狗或新增 4 个宿主探测**（归 M4 / P2）。
- **不做美元计费/定价核算，绝不修改用户宿主全局配置，绝不调用 `cc-switch` 全局切换或本地代理**。

## 验证

1. **后端构建与全量单测**：`cargo check && cargo test`
   - 必须覆盖以下可判定失败条件：
     - 单节点与**两路并行盲审同时撞额度**时，违规/同厂商/未知厂商候选的实际启动次数为 **0**，无合规候选时 fail-closed；
     - 瞬时并发 429 仅短冷却当前模型、不连坐 `billing_source`、不触发按次付费备选；本地错/用户取消 0 计入冷却；
     - 未授权按次付费备选即使额度耗尽也不启动；超 `max_model_calls` / `max_paid_calls` 硬拒绝；
     - 篡改材料文件内容、模型、备选或计费后，旧 `--confirm-plan <hash>` 被拒发。
2. **Skill Python 单测与哨兵凭据泄漏检查**：`python -m unittest discover -s skills/ai-cross/tests`
   - `test_cc_switch.py` 覆盖：跨 `app_type` 同名、同 `app_type` 重名拒绝、`meta` 缺失向后兼容、显式非 `anthropic` / `managed_account` 拒绝、`ANTHROPIC_API_KEY` 与 `ANTHROPIC_AUTH_TOKEN` 双向清理、以及**哨兵凭据零泄漏校验**（stdout / stderr / 日志 / 错误输出均不含哨兵值）。
   - `test_dispatch.py` 覆盖 `dispatch.py` 与引擎等价的盲审同厂商/未知厂商拒绝规则。
3. **Skill 同步与文案审计**：`python scripts/sync-skill.py`、`python scripts/copy-audit.py`
4. **前端回归检查**（确认契约未破坏）：`cd src-ui && npx tsc --noEmit && npx vitest run`
