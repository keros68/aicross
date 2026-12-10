# TASK-93 skill 接入通用 ACP 通道，细化审查格式，新增独立出方案

## 背景

对照同类 skill 后，用户决定（2026-12-10）把对方做得好的地方并进 ai-cross skill，并扩大可接入的工具范围。本期只改 skill 侧（`skills/ai-cross`）与引擎共用的审查模板文本；引擎的 ACP 通道不动。

## 要做

1. **审查格式**：`dispatch.py` 的 `TWO_CLASS` 与 `fixtures/prompts/review-classes.txt` 同步加三条约束：每条注明依据所在位置并标「已核对」或「推测」；同一原因引出的问题合成一条并列出全部位置；「出错场景」标记词不变（引擎与 `split_answer` 依赖它）。
2. **独立出方案**：`dispatch.py run --kind plan`。任务文本后接固定的方案格式（结论、做法、风险、要用户拍板、没查到的）；未点名时按审查者的规则选人（避开宿主厂商），默认高档。SKILL.md 写明：任务文本里不放宿主自己的方案，宿主同时写一份，回来对照。
3. **通用 ACP 通道**：
   - 新增 `references/acp_client.py`（仅标准库）：启动、`initialize`、`session/new`、按配置项设模型与思考深度、`session/prompt`、收集回答与用量、超时整树结束进程。
   - 权限请求一律拒绝；客户端不提供文件与终端能力，`fs/*`、`terminal/*` 请求回错误。读文件靠对方自带的只读工具。
   - 新增登记表 `references/acp-agents.json`，用户可在 `$AICROSS_HOME/skill/acp-agents.json` 追加或覆盖。已有原生通道的工具（claude、codex、kimi、agy、pi）不进登记表。
   - `inventory.py`：探测登记表里的工具，通道 id 为 `acp:<id>`，盲审隔离记为部分；模型清单从 `session/new` 返回的配置项读取；厂商按登记表或模型 ID 认定。
   - `dispatch.py`：`acp:` 通道接入 `review`、`run`、`--read-dir`、冒烟；派发期间项目文件变化的核对从 kimi 扩展到 ACP 通道。
4. **SKILL.md 精简**：删掉脚本输出里已有的格式样板（开场行格式、小结骨架），其余细节移到 `rules.md`；第 0 步、审与干活的分流表、铁律与触发词保留。
5. 文档：`channels.md` 加 ACP 一节，`setup.md` 加探测说明。

## 不做

- 引擎（`src/channels/acp.rs`）不接通用 ACP，记为后续。
- 不做续同一会话复审：与盲审的一次性会话和空目录隔离冲突；已定事项由 `decided.md` 承担。
- 不让被派方直接改项目文件（不做 worktree 派活）：skill 的被派方只交回文字，改文件由宿主或引擎做。
- 不开放自定义审查提示词（11-02 已否决：会破坏盲审）。
- 不改版本号（随发版一起改），不动 `tasks/REPORT-84-windows.md`，不 push。

## 验证

- `python -m unittest discover -s skills/ai-cross/tests`（新增假 ACP 服务的用例：拒绝权限、超时、未登录、空回答、模型设置与真身核对）
- `cargo test`（审查模板文本变了）
- 真机：本机只有 `kimi acp`，经用户登记表临时登记，跑一次 `--read-dir` 派发与一次写文件诱导，确认权限被拒、文件未创建
- `python scripts/sync-skill.py`、`python scripts/copy-audit.py`
