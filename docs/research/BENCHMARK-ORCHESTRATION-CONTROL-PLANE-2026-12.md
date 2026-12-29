# 多模型编排控制面、安全隔离执行与稳健路由降级：四项目源码级对标调研（修订版）

> **调研日期**：2026-12-29（经跨厂商盲审修订，run_id `d22adba8-39d3-43f3-8075-04d30d8f7993`：`claude-opus-5-6` 独立审查 + `codex/gpt-6.3-astra` 部分隔离复核）
> **调研范围**：聚焦 `aicross` 派发引擎（`src/`）、桌面面板（`src-ui/`）与 `skills/ai-cross`（不向纯用量监测报表方向扩展）。
> **验证口径**：所有外部项目结论均基于浅克隆源码（已核查具体文件路径与行号）静态精读，未在本地运行外部仓库测试套件；否定性判断仅代表所检索模块与调用路径中未发现对应实现，不作全局无例外的绝对断言；调研完成后已清理临时目录 `D:\Dev\cache\study-aicross-refs\`。`aicross` 本地现状结论均已核查仓库源码并附本机实测运行统计。

| 对标项目 | 核查版本 / Commit | 技术栈 | 核心对标维度 |
| :--- | :--- | :--- | :--- |
| [`stablyai/orca`](https://github.com/stablyai/orca) | `v1.4.214` / `721502d3` | Electron 45 + React 19 + Monaco + node-pty + Claude SDK / Codex app-server / ACP | Worktree 隔离与回收、多 CLI 生命周期、Diff 审阅与行级批注回传 |
| [`paperclipai/paperclip`](https://github.com/paperclipai/paperclip) | `v0.3.1` / `afa6c59b` | Node 24 + Express 5 + Drizzle + PostgreSQL（含 embedded-postgres） | 控制面状态机与租约、异步长任务心跳/活性、审批门与计数型硬熔断 |
| [`cheaper-inference/OmniRoute`](https://github.com/cheaper-inference/OmniRoute) | `v3.8.57` / `375b075` | Node 22 + Next.js + `open-sse` 独立路由引擎 + SQLite | Model Combos 降级链、`fill-first`/配额感知、四态熔断器与流式空返门控 |
| [`farion1231/cc-switch`](https://github.com/farion1231/cc-switch) | `v4.0.65` / `c4c6674` | Tauri 2 + Rust + Axum 本地代理 + SQLite（`SCHEMA_VERSION = 32`） | 20 宿主 CLI 原生配置路径/字段映射、跨协议代理适配与集成边界 |

---

## 一、`aicross` 现状基线与本机运行频次证据

### 1.1 四层当前职责划分

| 架构层 | 核心源码位置 | 当前已固化能力 | 边界与设计红线 |
| :--- | :--- | :--- | :--- |
| **Rust 派发引擎** | `src/engine/mod.rs`、`src/dispatch.rs`、`src/orchestration.rs`、`src/process.rs`、`src/blind_slot.rs`、`src/track.rs`、`src/console_cli.rs` | 无窗口后台流水线（`start_dispatch` / `run_background`）；盲目录加固（`claude --restricted`、`codex` 符号链接 `CODEX_HOME`、`kimi --agent-file`、`agy` 固定槽位与 ACP `toolPermission: strict`）；单写者派发前快照与 `recover --rollback`；修正轮与红绿核对；`AI_CROSS_PEER=1` 防套娃与 Windows Job Object 杀树（`src/process.rs:L503`、`src/console_cli.rs:L42`）；独立性标注（`independence_label`）；结果写入 `.aicross/runs/` 与 `track/outcomes.jsonl` | 单用户本地轻量（Windows release `aicross.exe` 约 4.7 MB）；不提供对话窗与终端；不做美元成本核算；盲审隔离与模型真身核对为第一优先 |
| **桌面配置与查看面板** | `src/server.rs`、`src-ui/src/viewer/RunViewer.tsx`、`RunFlow.tsx`、`src-ui/src/config/*` | 顶栏三页（开始 / 协作记录与查看页 / 配置：本机模型、skill、模式）；`RunFlow` 阶段流程图；查看页并排结果卡、「会出错 / 建议」折叠展示、单按钮「采纳」；配置页资源探测/一键冒烟/按主 agent 分组配置预设与单备选 | **只看与采纳，不在窗口内发起派发**（`docs/PRODUCT.md:L33`）；不做编辑器、不做 PTY/xterm 终端 |
| **资源发现与通道层** | `src/resources.rs`、`src/agent_catalog.rs`、`src/channels/{mod,cli_agents,acp}.rs`、`src/recommend.rs`、`src/hosts.rs`、`src/data/model-tiers.json` | 9 个内置支持 agent（`claude`/`codex`/`kimi`/`pi`/`agy` 已实测 + 4 个 `untested`）+ ACP 登记表；本地事实源读取（`models_cache.json`、`config.toml`、`models-store.json`、`agy models`）；第三方端点自动冒烟与响应 `model` 比对（`responseModel` / `KNOWN_MODEL_ROUTES`）；`cc-switch` 降级为只读发现提示（`CcSwitchHint`）；按档位/计费/跨厂商规则一键推荐 | 不读 `~/.pi/auth.json`、`~/.cc-switch/*.db` 明文入上下文；不修改用户宿主全局配置；不复用第三方 OAuth 封装 |
| **`skills/ai-cross`** | `skills/ai-cross/SKILL.md`、`references/{dispatch.py,inventory.py,cc_switch.py,verify_model.py,acp_client.py,channels.md,rules.md,security.md}` | 宿主对话内判断触发、路由公示与征得用户同意；已装引擎时走 `aicross dispatch/status/adopt/cancel`，未装时回退 `dispatch.py`（支持 `--go` 预览、空目录隔离、六类脱敏、`last_failure` 1 天排后与按 `billing_source` 同源排后、`cc_switch.py` 只读进程注入与 `verify_model.py` 响应比对） | 没装桌面端时独立可用；改 `skills/ai-cross` 须跑 `python scripts/sync-skill.py` 同步至 `skill-bundle/` |

### 1.2 本机历史运行频次统计（实测校准优先级）

统计当前开发机 `D:\aicross-data`（`AICROSS_HOME`）的真实历史数据（截至 2026-12-29）：
- **`runs/*.json`（190 次派发）**：`done` 143 次、`failed` 46 次（24.2%）、`rejected` 1 次；失败主因依次为 **`引擎进程已退出`（7 次）**、`派发已取消`（5 次）、`执行没有产物`（4 次）、`结论不明`（1 次）。
- **审查节点独立性（167 个带标签节点）**：`独立` 71（42.5%）、**`非独立：隔离不完整` 84（50.3%）**、`非独立：被审方厂商未知` 6、`非独立：隔离不完整、被审方厂商未知` 6。
- **`graphs/*.json`（356 张图）**：`error` 56 次、`timeout` 27 次、`no_changes` 5 次、`validation_failed` 4 次、`unclear` 2 次；`fallback_used` 0 次、**`worktree_nodes` 仅 2 个**。
- **`track/outcomes.jsonl`（189 条执行链）**：`failed` 22（`error` 9、`timeout` 8、`no_changes` 5）、`not_passed` 19、`first_pass` 6、`fixed_pass` 4、`no_acceptance` 136、`unjudged` 2。

**频次校准结论**：高频痛点集中在**通道错误/超时（83 次）、盲审隔离与厂商身份完整度（96/167 非独立）、以及后台进程意外退出（7 次）**；而 `worktree` 节点在 356 张图中仅出现 2 次。这与盲审建议高度一致：**执行前路由/安全红线、硬上限与执行生命周期恢复应明显优先于 Worktree 扩建与桌面交互增强**。

### 1.3 「本应下沉引擎/脚本但目前仍靠提示词或存在缺口」清单

> 注：下文区分「明确缺陷/红线漏洞」（#1、#2、#3、#7）与「现行轻量定位下尚未补齐的进阶能力」（#4、#5、#6）。

| # | 性质 | 机制 / 规则 | 当前现状与源码依据 | 核心缺口与风险 |
| :---: | :--- | :--- | :--- | :--- |
| **1** | **红线缺陷** | **盲审降级禁止同厂商与并发撞厂** | 独立性只在事后标注：`src/engine/mod.rs:L2102-L2131`；降级遍历 `candidates` 时（`src/dispatch.rs:L2499-L2575`）未按盲审排斥厂商过滤，且无跨并行节点的原子厂商预留；独立脚本 `dispatch.py` 选人规则与引擎降级规则未共享一致的拒绝测试集 | ① 备选含同厂商/未知厂商时撞额度会静默切入同厂商；② 两路并行盲审同时撞额度可能一起落到同一个备选厂商 Z；③ Rust 与 Python 双执行路径易产生策略旁路 |
| **2** | **稳健性缺陷** | **错误分流、短冷却、任务硬上限与付费交集门** | 「同通道连败 2 次本会话拉黑」仅在 `SKILL.md:L97` / `rules.md:L260`；引擎 `record_quota_hit`（`src/dispatch.rs:L2827-L2836`）仅在 `resets_at.is_some()` 才落盘冷却；缺单次任务最大调用次数 / 最大修正轮 / 最大累计时长 / 付费调用上限约束 | 无明确重置时间的 429 与连续基础设施错误会反复撞墙；且须严格区分「瞬时并发 429（只短冷却单模型）」与「周期额度耗尽」，避免误连坐整个聚合订阅或未经授权打开按次付费备选 |
| **3** | **边界缺陷** | **派发前风险预检与参数防漂移** | 授权条件全在 `SKILL.md:L72-L76` / `rules.md:L196`；`dispatch.py` 有不带 `--go` 预览（`L1372-L1386`），但 `aicross dispatch`（`src/console_cli.rs:L346-L389`）无 `--dry-run` 与参数哈希校验 | 无法在引擎入口做结构化风险预检（改文件、按次付费、非独立审查、超范围材料、验证命令）；需诚实界定：CLI `plan_hash` 可防参数漂移与误调用，**不能单独防恶意/违规宿主自跑预览再确认**，真授权仍依赖宿主对话与任务硬上限兜底 |
| **4** | **进阶能力** | **Worktree 受控执行与合并/回收闭环** | `src/dispatch.rs:L1937-L1968` 仅 detached HEAD 创建、`L2025-L2028` 跳过 worktree 内验证、`src/engine/mod.rs:L3451-L3459` 脏主区直接拒绝；快照已覆盖未跟踪文件（`L7294`），但无冻结候选提交、合并与回收命令；`RunViewer.tsx:L355-L360` 仅展示 `<pre>{diff}</pre>` + `待手动合并` | 当前 worktree 节点极少（2/356），暂不属于最高优；后续补齐时必须先冻结含未跟踪文件的候选快照提交、审批验证命令并区分环境未就绪错、且**绝不复制 `.env` 或挂载可写共享目录软链** |
| **5** | **进阶能力** | **长任务活性监测与空返/截断识别** | `src/process.rs:L547-L561` 有 `idle_timeout_secs`（300s），但 `src/channels/mod.rs:L39-L45` 仅对 `pi` 盲/只读启用；尚无统一的空返、撞顶截断、非阻塞取消与退出后 `2s` stdout 排空 | 不可直接把静默看门狗或执行型 `plan_only` 套到所有通道（否则会误杀 10–25 分钟慢思考的 `agy` 或合法回复「无」的审查节点）；应优先做确定性的空返/截断/取消/排空，流帧看门狗需按通道实测后分通道开启 |
| **6** | **稳定性缺陷** | **执行意图先落盘、子进程身份与跨进程图锁** | `src/engine/mod.rs:L346-L435` 有引擎 PID/启动时间检查与 `recover`（`L4935-L5150`），Windows 下另有 Job Object 杀树；但未在拉起子进程前落盘 `dispatching` 意图、未持久化子进程 `pid/pgid`（非 Windows 无 Job Object 保护），`graphs/<id>.json` 读写未全程加 `FileLock` + `revision` | 引擎意外退出（本机 7 次，列失败主因首位）后，若子 CLI 仍存活或在发送付费请求后/落盘前崩溃，存在重派双跑风险；此能力必须**先于**任何 worktree 自动合并/回收落地 |
| **7** | **兼容缺陷** | **`cc-switch` 桥查询错配与 `meta` 兼容** | `skills/ai-cross/references/cc_switch.py:L93` 查 `WHERE name=?` 未限定 `app_type='claude'`（`L38` 端点未按 `(provider_id, app_type)` 归组）；`L125-L127` 硬写 `ANTHROPIC_AUTH_TOKEN` 仅清 `ANTHROPIC_API_KEY`；未读 `providers.meta`（`apiFormat` / `authBinding` / `apiKeyField`）；`src/resources.rs:L2038-L2055` 漏读 `ANTHROPIC_MODEL` / `FABLE` | 在 `cc-switch` v4.0.65（20 个 `AppType`）下易出现同名跨应用/同应用错配、把需本地代理转换或 OAuth 托管卡误当直连、或因残留另一鉴权环境变量导致鉴权失败；兼容修复时必须保障旧库缺失 `meta`/`apiFormat` 仍按默认直连放行 |

---

## 二、四项目机制拆解对照表

### 2.1 总览对照表

| 对标维度 | `stablyai/orca`（`721502d3`） | `paperclipai/paperclip`（`afa6c59b`） | `cheaper-inference/OmniRoute`（`375b075`） | `farion1231/cc-switch`（`c4c6674`） | `aicross` 现行能力 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **工作区隔离与写盘** | `git worktree add --no-track -b` + CoW 预热池 + `.worktreeinclude` + 共享目录软链 + Windows 原生删目录与 CAS `update-ref -d` | `execution_workspace_runtime_leases` 独占租约表 | 无（纯 HTTP/SSE 推理网关） | 无（写宿主全局配置文件） | `git worktree add --detach` + 单写者目录快照回滚 |
| **Diff 审阅与人工干预** | 双侧 Blob Diff + `CombinedDiffViewer` + 行/多行批注 + 84 行 `remapDiffCommentDraft` + 一键直发 Agent | `approvals` 人工审批单 + `tool-approval-execution` 参数哈希绑定 | 无 | 无 | `RunViewer` 裸 `<pre>{diff}</pre>` + 「会出错/建议」折叠 + 采纳按钮 + `裁决.md` / `decided.md` |
| **状态机、长任务与恢复** | Codex `app-server` 120s 无帧挂死退休 + 2s stdout drain + Windows Job Object + 非阻塞 `session/cancel` + Hook/OSC7501 双仲裁 | `preparing/dispatching` 两阶段 + 60s 控制器租约 + 子进程物理身份防双跑 + `classifyRunLiveness` + 会话恢复防毒化 | `awaitFirstOutput` 流式首字门控 + `validateQuality` 有界偷看拦截空返/截断/HTTP 200 错误信封 | 本地代理流首包异常检查（`forwarder/response_check.rs`） | `pid` + Windows `pid_started_at` + Windows Job Object + `recover --rollback` + 仅 `pi` 启用 `idle_timeout_secs` |
| **路由、降级与熔断** | 单会话内依赖各 CLI，无跨厂商自动路由 | `attempted_runs` 滑动窗计数硬顶 + `automatic_run_brakes` 三态自动刹车 + 事中强杀 | 22 策略 Trait 注册表、`fill-first`、`fallbackOnlyOnQuotaExhaustion` 保护阀、四态 `CircuitBreaker`（代际围栏 + 本地错不连坐） | `providers.in_failover_queue` + 三态 `CircuitBreaker`（带 `HalfOpenPermitGuard` RAII） | 显式单跳 `fallback` + `fallback_order`（仅额度触发）；`inventory.py` 1 天排后与 `billing_source` 联动 |
| **模型身份与盲审独立性** | 所核查路径未见跨厂商盲审与响应 `model` 比对 | 所核查路径未见跨厂商盲审与响应 `model` 比对 | 在 `open-sse/services/combo/` 与 `validateQuality.ts` 未见响应 `model` 比对；`providerDiversity` 仅软权重，且 `getNextComboFamilyFallback` 存在同族降级路径 | **Claude 代理路径主动改写响应 `model` 回请求值**（`proxy/model_mapper.rs:L222-L260`）；`StreamCheckService` 仅查 HTTP 可达性（不代表直连路径） | **核心差异点**：强制空目录/配置加固、独立性三条件标注、`verify_model.py` + `responseModel` 比对（仍需区分「配置声明 / 响应一致 / 可信直连」三级证据） |
| **多宿主 CLI 适配** | Claude SDK、Codex `app-server`、20+ CLI 的 ACP Dialect 适配 | 8 类本地/远程 CLI Adapter | HTTP/SSE 协议翻译 | **20 个 `AppType`**（6 切换式含本地代理 + 14 累加式直写原生配置，含 Claude/Codex/Gemini/OpenCode/DSH/Hermes） | 5 已实测 CLI + 4 未实测 + 7 ACP 登记项；纯子进程隔离，零入侵全局配置 |

### 2.2 分项目核心源码依据摘要

1. **`stablyai/orca`（`721502d3`）**
   - Worktree 创建与命名：`src/main/workspaces/creation/local/local-create-name.ts:L45-L227`、`src/main/git/worktrees/creation/worktree-add.ts:L56, L85-L115`；忽略文件拷贝与软链：`worktree-include-file.ts:L17-L193`、`worktree-shared-directories.ts:L164-L213`（注：经盲审评估，`.env` 拷贝与可写软链不适合 `aicross`）。
   - 合并与清理：`src/main/git/worktrees/checkout/commit-actions.ts:L73-L307`、`worktree-removal-preflight.ts:L102-L234`、`worktree-removal.ts:L80-L326`、`windows-worktree-removal.ts:L27-L115, L175-L305`、`worktree-branch-removal.ts:L219-L280`。
   - CLI 防卡死与退出：`codex-shared-server-hang-watch.ts:L9-L101`、`claude-stream-json-connection.ts:L32, L274-L295`、`acp-structured-stop.ts:L36-L77`、`acp-structured-permission-handler.ts:L82-L160`。
   - Diff 审阅与批注重映射：`diff-comment-line-range.ts:L8-L73`、`diff-comment-draft-remap.ts:L1-L84`（借鉴公共前后缀 + 改动区唯一文本匹配思路，**独立实现，不直接复制外部源码**）。

2. **`paperclipai/paperclip`（`afa6c59b`）**
   - 控制面租约与两阶段态：`packages/db/src/schema/issues.ts:L48, L55-L73`、`heartbeat_runs.ts:L27-L133`、`headless-task-queue.ts:L715-L910`、`legacy-controller-lease.ts:L16-L155`。
   - 崩溃恢复与防双跑：`server/src/services/heartbeat/recovery.ts:L2770-L3220`（`proveRunProcessGone`、存活子进程标 `detached` 禁止重派）；`run-liveness.ts:L191-L203, L301-L379`（仅作执行型任务参考，不套用于盲审）；会话防毒化 `claude-local/execute.ts:L819-L915, L1248-L1288`、`codex-local/execute.ts:L1742-L1764`。
   - 参数哈希绑定与计数硬限：`server/src/services/tool-approval-execution.ts:L15-L105`、`budgets.ts:L3074-L3155`（`attempted_runs` 滑动窗计数硬顶）、`automatic-run-brake.ts:L8-L204`。

3. **`cheaper-inference/OmniRoute`（`375b075`）**
   - 策略与保护阀：`open-sse/services/combo/strategyRegistry.ts:L42-L240`、`executeTargetGates.ts:L135-L136`、`comboAttemptLoop.ts:L389-L390`（`fallbackOnlyOnQuotaExhaustion`）。
   - 错误矩阵与四态熔断：`accountFallback.ts:L2171-L3185`（明确区分并发 429 与周期额度耗尽）、`errorConfig.ts:L61-L235`、`executeTargetClassify.ts:L330-L384`、`src/shared/utils/circuitBreaker.ts:L135-L934`（本地执行错/取消严禁计入熔断、`halfOpenProbeGeneration` 代际围栏）。
   - 流式与语义空返门控：`firstOutputStream.ts:L29-L396`、`validateQuality.ts:L714-L1400`；同族降级反例 `executeTargetAttempt.ts:L590-L607`。

4. **`farion1231/cc-switch`（`c4c6674`）**
   - 20 宿主路径与映射：`src-tauri/src/app_config.rs:L328-L569`、`provider.rs:L162-L385, L627-L770`、`database/schema.rs:L55-L88`（复合主键 `(id, app_type)`）、`codex_config.rs:L1136-L1190`、`opencode_config.rs:L53-L260`、`dsh_config.rs:L18-L129, L725-L793`、`hermes_config.rs:L55-L112, L613-L756`。
   - 集成边界证据：`proxy/model_mapper.rs:L181-L260`（Claude 代理路径改写响应 `model`、Codex 故障转移静默换模）、`services/stream_check.rs:L1-L180`（纯 HTTP 可达性检查）、`live/engine.rs:L1-L140` & `mode/controller.rs:L1-L25`（切换/代理/Stack 模式会写宿主全局配置，仅独立终端启动 `commands/terminal_launch.rs:L227-L384` 走子进程环境变量）。

---

## 三、三分类演进决策清单（盲审修订版）

### 3.1 直接可迁入（P0）——红线、安全边界、任务硬上限与恢复前置

| 编号 | 能力项 | 落点层 | 修订后的最小稳健形态 | 对盲审独立性与密钥安全的影响 |
| :--- | :--- | :--- | :--- | :--- |
| **P0-1** | **盲审跨厂商原子排斥与双路径对齐** | 引擎（`src/dispatch.rs`、`src/engine/mod.rs`）+ Skill（`dispatch.py`） | ① 在同轮并发阶段维护原子厂商预留集合（含被审作者/宿主厂商及同轮已占用盲审厂商），按规范化的模型来源身份判断；② 严格盲审位置遇同厂商或未知厂商候选一律跳过、无合规候选时 **fail-closed 终止**（零违规启动）；用户显式接受同厂商时必须走复核模式并改标签，不冒充独立盲审；③ **保留事后真身核对，并区分「配置声明 / 响应一致 / 可信直连」证据等级**；④ `dispatch.py` 与引擎对齐等价拒绝规则与测试用例 | 直接堵住并发降级撞厂与双路径旁路；不改变密钥流向 |
| **P0-2** | **错误四分流、保守短冷却、付费授权交集与任务硬上限** | 引擎（`src/dispatch.rs`、`src/engine/mod.rs`、`src/resources.rs`）+ Skill（`inventory.py`） | ① 拆分瞬时并发 429（短冷却单模型如 60–120s，**不连坐 `billing_source`、不开付费阀**）、明确周期额度/402（优先上游 `resets_at`，有共享额度证据才按 `billing_source` 联动）、模型/真身失效（24h 锁并提示重冒烟）、本地错/用户取消（**严禁计入冷却**）；② 按次付费备选启用条件取交集：**必须同时满足「用户已显式授权按次备选」且「订阅通道确属额度耗尽」**；③ 新增单次任务硬上限（无需美元账本）：`max_model_calls`、`max_fix_rounds`、`max_total_secs`、`max_paid_calls`；④ 跨会话冷却提供 `aicross resources health` 查看与手动清除命令（完整三态半开熔断器降为 P1 按需评估） | 防止瞬时限流误停整组聚合订阅或静默扣费；仅持久化状态与时间戳，**不存凭据** |
| **P0-3** | **`cc-switch` 桥身份与鉴权错配修复** | Skill（`cc_switch.py`）+ 资源发现（`src/resources.rs`） | ① 支持按稳定 `provider_id`（兼容 `--provider` 按名查找且限定 `AND app_type='claude'`，同应用重名直接报错拒绝猜测）；端点按 `(provider_id, app_type)` 归组；② 向后兼容缺失 `meta` 或 `apiFormat`（缺失按默认原生 Anthropic 放行；**仅拦截显式非 `anthropic` 协议或 `authBinding.source == "managed_account"`**）；③ 按 `meta.apiKeyField` 注入对应变量并**双向清除**冲突鉴权环境变量（注 `ANTHROPIC_API_KEY` 时清 `ANTHROPIC_AUTH_TOKEN`，反之亦然），同时屏蔽非预期继承的 `ANTHROPIC_BASE_URL`；④ `resources.rs` 补充只读提取 `ANTHROPIC_MODEL` / `FABLE` | 全程 `?mode=ro` 只读，绝不写全局配置、不走本地代理；用哨兵凭据单测保证日志与报错零泄漏 |
| **P0-4** | **派发前风险预检 `--dry-run`（参数防漂移）** | 引擎（`src/console_cli.rs`、`src/engine/mod.rs`） | `aicross dispatch --dry-run` 输出结构化风险清单（`writes_files` / `has_per_call` / `non_independent` / `extra_materials` / `validation_command` / `decided_bytes`）与 `plan_hash`（覆盖材料内容哈希、HEAD、实际模型、全部备选、计费类型与验证命令）；传 `--confirm-plan <hash>` 时校验任何一项变动即拒发。**文档与代码诚实定性为「参数防漂移与防误触」**，不宣称单靠它能阻止恶意宿主自跑自签 | 明确威胁模型，配合 P0-2 硬上限与宿主对话确认共同防误操作 |
| **P0-5** | **执行意图先落盘、子进程身份与图级并发锁**（原 P1-3 提前至 P0） | 引擎（`src/engine/mod.rs`、`src/dispatch.rs`、`src/process.rs`、`src/file_lock.rs`） | ① **先落盘 `stage = dispatching` 意图再拉起外部 CLI**（越过该边界崩溃进入待核，禁止自动重派防双扣费；仅 `preparing` 允许安全重试）；② 持久化子进程物理身份 `(child_pid, child_pgid, child_started_at)`，`recover` 核查到存活子进程标 `detached` 拒绝重派并提供显式终止出口；③ `graphs/<id>.json` 全程 `FileLock` + 单调 `revision`；④ 非阻塞 `session/cancel` 与进程退出后 `2s` stdout drain 排空 | 解决本机占比最高的「引擎进程已退出」恢复痛点，是后续 Worktree 回收的前置依赖 |

### 3.2 裁剪后借鉴（P1）——分步验证，严控复杂度

| 编号 | 能力项 | 明确砍掉的重型/高风险特性 | 最小可行形态（MVP）与落点 |
| :--- | :--- | :--- | :--- |
| **P1-1** | **Worktree 受控执行与合并/回收闭环**（原 P0-3 降级拆分） | **砍掉**：复制 `.env` 等敏感被忽略文件、共享可写目录软链（如 `node_modules`）、CoW 预热池、无范围 `worktree prune`、直接裸删未校验目录 | **引擎**：① 仅在受控命名分支上创建 worktree，首版不做敏感物化与软链（确需依赖由用户配置非敏感白名单或独立缓存）；② 先冻结含已跟踪+未跟踪文件的**候选快照提交**并记录基准 commit/内容摘要，审阅、验证与合并绑定同一版本；③ `run_validation` 须纳入执行前确认，且区分「环境未就绪」与「代码验证失败」（前者不触发修正轮）；④ `merge` 先在临时 worktree 试合并并验证，通过才更新主区，绝不破坏主区原有未提交改动；⑤ `discard` 先展示将丢失的文件并需确认，优先用 Git 受控移除，Windows 遇占用/重解析点/未知忽略文件保留现场并报错 |
| **P1-2** | **确定性输出质量门控与分通道看门狗** | **砍掉**：一刀切全通道 300s 静默强杀、把执行型 `plan_only` 直接套用到盲审/方案模式、1 MiB 代理重放流 | **引擎**：① 先落确定性失败判定（空正文、输出撞顶截断、HTTP 200 内嵌已知错误信封）；② 静默看门狗**仅在对各 CLI 实测确认持续吐帧规律后按通道白名单开启**，不误杀 `agy` 等慢思考任务；③ 启发式「疑似空转/`plan_only`」先在状态行做**只提示不改态**，不误判合法回「无」的审查结果 |
| **P1-3** | **持久化三态熔断器与非盲审会话防毒化** | **砍掉**：跨任务共享会话、复杂 16 维打分自愈面板 | 在 P0-2 跑稳后按本机 `outcomes.jsonl` 数据决定是否补 `HalfOpen` 单探针限流；非盲审续聊路径校验 `(session_id, cwd, agent, model)` 并在异常时清零防毒化 |

### 3.3 延后按需（P2）与明确不采纳

- **延后至 P2（按需独立验收，不阻塞核心里程碑）**：
  - **P2-1：桌面端轻量只读 Diff 审阅与批注导出**：用零 Monaco 的轻量多文件 Diff Hunk 渲染替代 `<pre>`，**独立实现**行号漂移重映射（漂移失效时拒绝错误重定位，不直接复制外部源码）；**严守桌面端「只看不派发」边界**，批注只生成结构化修正指令交回宿主对话发起，绝不在窗口内直接调模型。
  - **P2-2：多宿主只读发现扩展（OpenCode / DSH / Hermes / Gemini）**：待现有 4 个 `untested` 通道消化及有明确使用需求后再按实机验证接入，防止持续膨胀兼容面。
- **明确不采纳（边界红线不变）**：
  - 虚拟公司 / CEO 组织架构 / 定时自治接单（`paperclip`）；
  - 美元账本、定价表、按美分预留与用量大盘（三家）；
  - 本地 HTTP/SSE 代理接管、协议互转、全局宿主配置写入（`cc-switch` / `OmniRoute`）；
  - 同厂商同族自动降级与 22 策略高并发网关算法（`OmniRoute`）；
  - Monaco 编辑器、`node-pty`/xterm、常驻守护进程 `orcad`、CoW 预热池、远程云 VM / SSH / WSL Guest、全局侵入式 CLI Hook 安装器（`orca`）。

---

## 四、修订后的分阶段实施路线图（M1–M4）

按「红线/安全/硬上限 → 生命周期/恢复前置 → Worktree 受控闭环 → 桌面只读审阅与按需通道（解耦）」重排，**消除 M2/M3 依赖倒置**：

| 里程碑 | 聚焦目标 | 对应任务书 / 模块 | 必须通过的关键验收（含失败条件判定） |
| :--- | :--- | :--- | :--- |
| **M1（本轮已起草 `TASK-106`）** | **路由红线、错误分流与硬上限、`cc-switch` 兼容与 `--dry-run` 预检**（P0-1, P0-2, P0-3, P0-4） | `tasks/TASK-106-*.md`：`src/dispatch.rs`、`src/engine/mod.rs`、`src/resources.rs`、`src/console_cli.rs`、`skills/ai-cross/references/{dispatch.py,inventory.py,cc_switch.py}`、`skill-bundle/` | ① **盲审违规启动数为 0**：单路与并行两路同时撞额度均不撞同厂商，无合规异厂商时 fail-closed，Rust 与 `dispatch.py` 均验证；② 瞬时 429 仅短冷却单模型、不连坐 `billing_source`、不触发未授权付费；任务超 `max_model_calls`/`max_paid_calls` 硬拒绝；③ 哨兵凭据单测确认 `cc_switch.py` 跨 `app_type`/同应用重名/`meta` 缺失/双向清 env 且日志零泄漏；④ 修改材料/模型/备选/计费后旧 `plan_hash` 失效；⑤ `cargo test` + `unittest` + `sync-skill.py` + `copy-audit.py` 全绿 |
| **M2** | **执行生命周期、先落盘意图与崩溃防双跑**（P0-5 + P1-2 确定性部分） | `src/engine/mod.rs`、`src/dispatch.rs`、`src/process.rs`、`src/channels/{mod,acp}.rs`、`src/file_lock.rs` | ① 模拟在启动前（`preparing`）、发请求前落盘后（`dispatching`）、结果写回前中断，确认仅 `preparing` 可重试、越界态进待核绝不双跑；② 进程身份无法确认时绝不误杀或重派；③ 并发写图不丢更新；④ 非阻塞取消 + `2s` drain + 空返/截断确定性识别单测全绿 |
| **M3** | **Worktree 受控执行、冻结快照验证与安全合并/回收**（P1-1） | `src/dispatch.rs`、`src/engine/mod.rs`、`src/console_cli.rs` | ① 冻结含未跟踪文件的候选快照提交，绑定审阅/验证/合并同一版本；② 验证命令区分环境未就绪与代码失败；③ Windows 实机覆盖未跟踪文件、被忽略数据、junction、文件占用、主区脏改动、合并冲突与验证失败，确认主区原有内容零损毁 |
| **M4（两项解耦独立验收）** | **A：桌面端轻量只读 Diff 审阅与批注导出**（P2-1）；**B：按需实测新 CLI 通道**（P2-2） | `src-ui/src/viewer/*`、`src/server.rs`；`src/resources.rs`、`src/agent_catalog.rs` | A：① 零 Monaco，记录同平台同构建模式包体/启动耗时对比；② 独立重写行号重映射算法（失效时拒错位）；③ 批注只生成修正指令交回宿主，绝不从窗口直接派发；B：逐通道实机验证身份与隔离边界 |
