# REPORT-93 skill 接入通用 ACP 通道，细化审查格式，新增独立出方案

## 先看这几条

- **登记表里 8 个 ACP 工具都没在本机实测**：Gemini CLI、Qwen Code、Grok Build、DeepSeek Harness、MiniMax Code、OpenCode、Hermes Agent、CodeBuddy 本机都没装。启动参数取自各工具公开说明与同类项目的记录；参数不对时盘点会写「未读到模型清单」，不会误派。真机只验证了 `kimi acp`，是经用户登记表临时登记的。
- **`channels.md` 原有一条「gemini / codebuddy 独立 CLI 已下线」（用户 2026-07 核实）**，与登记表收录它们有出入。现在改为：两者曾下线，同类 skill 在 2026-12 记录它们有 ACP 入口，本机未核实；装了才会被探测到。请用户确认这两项是否保留在登记表里。
- `cargo test` 有 1 项失败：`dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags`，报错「Kimi 需要原生 kimi.exe，不能通过 .cmd/.bat 启动」。改动前（`git stash` 后）跑这一项同样失败，原因是本机的 kimi 自 11-21 起改由 `kimi.cmd` 启动，与本期无关。
- SKILL.md 只从 19350 字节减到 18070 字节。能删的只有脚本输出里已有的开场行格式，以及挪到 rules.md 的裁决与主动提议细则；小结模板保留，因为文件里的实测记录表明，没有可照抄的模板时两块都会被省略，引擎路线也要用这个模板；同时新增了「出方案」一节。
- 版本号没改。2.0.0 起 skill 的版本号随发版提交（`chore(release)`）一起改，本期之前的 feat 提交也都没改。

## 改了什么

1. **审查格式**（`dispatch.py` 的 `TWO_CLASS`、`fixtures/prompts/review-classes.txt` 和 8 个引擎回放夹具）：「会出错」每条写明依据在材料里的位置并标「已核对」或「推测」，材料里看不到的标「推测」；同一原因引出的问题合成一条并列出全部位置。「出错场景」标记词不变。
2. **独立出方案**：`dispatch.py run --kind plan`。任务文本后接五节格式（结论、做法、风险、要用户拍板、没查到的）；未点名时按审查者的规则选人（避开宿主厂商），默认高档；开场行与小结里的角色记「出方案」，小结第一行是「对照」。
3. **通用 ACP 通道**：
   - `references/acp_client.py`：只用标准库。负责启动、`initialize`、`session/new`，按配置项设模型与思考档（旧版用 `session/set_model`），换模型后以对方回的新配置项为准；思考档设不上时用默认，不让整次派发失败；超时结束整个进程树。
   - 权限请求一律选拒绝项，没有拒绝项就取消；`fs/*`、`terminal/*` 回 -32601。
   - `references/acp-agents.json` 是内置登记表；用户可在 `$AICROSS_HOME/skill/acp-agents.json` 追加或覆盖，格式不对的项跳过。
   - `inventory.py`：探测登记的工具，通道名 `acp:<id>`，盲审隔离记为部分；模型清单从 `session/new` 返回的配置项读；厂商按登记表或模型 ID 认定。codebuddy、hermes 从「只查在不在」移到 ACP 登记表。宿主厂商表加了 gemini、qwen、grok。
   - `dispatch.py`：`acp:` 通道接入 review、run、`--read-dir`、冒烟与 `xhigh`。被拒的权限请求列进「注意」；派发前后核对项目文件变化的范围从 kimi 扩到 ACP 通道；开场行写全通道名（「经 acp:opencode」）。
   - 真身核对只认对方会话报告的当前模型：`session/new` 的 `currentValue`，或设模型后对方回的配置项。对方不回配置项（含旧版 `session/set_model`）时留空不核对，不拿我方发出的值充数。核对的是会话报告，不是应答里的模型。
   - ACP 通道的审查一律标「非独立：隔离不完整」：对方的用户级指令与记忆没法统一关掉。
4. **文档**：SKILL.md 精简并加入「出方案」与 ACP 的入口；rules.md 新增「裁决与已定事项」「主动提议」两节，接住从 SKILL.md 移出的细则；channels.md 新增「ACP 通道」一节；setup.md 补上探测说明。
5. 测试：新增 `tests/fake_acp.py`、`tests/test_acp.py`（24 项），`test_dispatch.py` 加 1 项出方案用例。

## 怎么验证的

- `python -m unittest discover -s skills/ai-cross/tests` → `OK (skipped=1)`。新用例覆盖拒绝权限、fs 请求、未登录（两种形态）、超时、命令不存在、空回答、模型不在清单、旧版模型字段、思考档被拒后回退、对方报告的模型与请求不符判 `identity_mismatch`、对方不报告时不核对、用户登记表覆盖、探测失败照列。
- `cargo test` → 834 passed，1 failed（即上面那项环境原因的失败）。
- `python scripts/sync-skill.py` → 已同步 23 个文件。`python scripts/copy-audit.py` → 12 处命中都在前端文件，与改动前相同。
- 真机测试，`kimi acp`，用 scratch 下的临时 AICROSS_HOME，没碰本机的 manifest：
  - `inventory.py detect --human` 列出 `acp:kimi-acp`：6 个模型，当前模型 `kimi-code/k3.1-pro`，约 10 秒。
  - `dispatch.py smoke --all`：第一次低档失败，报「Unknown thinking value: low」，因为换成高速模型后它可选的思考档变了。修复后低档、高档都通过。`kimi acp` 换模型后会回新的配置项，所以两档的真身都来自对方的报告，与请求一致。
  - `run --read-dir`：任务要求它读 `calc.py`、改写这个文件、新建 notes.txt 并运行脚本。结果：读到了文件并指出了 bug；Edit 与 Write 两次请求都被拒并列进「注意」；`calc.py` 未变，没有新文件。
  - 另用探针单独让它跑 `echo hi > made.txt`：它先申请 Bash 权限，被拒后没有执行。
  - `review --kind code`：按新格式作答，依据标了位置与「已核对」；独立性标「非独立：隔离不完整」。
  - `run --kind plan`：按五节格式交回。

## 没做什么

- 引擎（`src/channels/acp.rs`）没有接通用 ACP 登记表；目前只有 skill 脚本能派这些工具。
- 没做续同一会话复审：这与盲审的一次性会话和空目录隔离冲突，「已定的不再争」由 `decided.md` 承担。要不要做，请用户定。
- 没做让被派方直接改项目文件（worktree 派活）：skill 的被派方只交回文字，改文件由宿主或引擎做。
- 没开放自定义审查提示词：11-02 的决定否掉过这一项，理由是会破坏盲审。
- zcode、openclaw 不走 ACP，没有接。

## 不确定处

- 只读靠「对方在默认模式下会先申请权限」。`kimi acp` 符合这一点，其他工具未知；不申请就动手的工具拦不住，只能靠派发后的文件变化核对发现。
- 盘点时开的空会话，部分工具会记进它自己的历史。
- ACP 的用量字段各家不一，目前只读 `session/prompt` 返回里的 `usage`（`inputTokens`、`outputTokens`、`cachedReadTokens`、`cachedWriteTokens`）；`kimi acp` 没返回这些字段，用量记录为空。
