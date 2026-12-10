# TASK-95 引擎与面板接入 ACP 登记表里的 agent

## 背景

TASK-93 给 skill 加了通用 ACP 通道和登记表 `acp-agents.json`。内置 7 个工具：Qwen Code、Grok Build、DeepSeek Harness、MiniMax Code、OpenCode、Hermes Agent、CodeBuddy；用户还可以在 `$AICROSS_HOME/skill/acp-agents.json` 里自己加。引擎和面板没有同步：面板的「资源」页看不到这些工具，「模式」页不能选它们当人选。用户 2026-12-10 同意补齐。

现状（读代码确认）：

- 引擎认识的 agent 是写死的 `agent_catalog::SUPPORTED_AGENTS`，共 9 个。探测（`resources::ensure_agents` / 按 `ModelSource` 读模型）、选人校验（`seat_violation_for`）、派发（`channels::acp::supports` / `start_agent`）都按 id 查这张表。
- 引擎已有 ACP 客户端（`src/channels/acp.rs`），目前只给 kimi、agy 用，claude、codex 只在交互会话里用；`answer_permission` 放行读请求，写请求只在单写者位置放行。
- 面板前端是通用的：显示的是 `resources` 输出里的 agent，代码里没有写死工具名。

## 要做

1. **登记表**
   - 引擎启动时读两份登记表，格式与 skill 相同，同 id 时用户的覆盖内置的：
     - 内置：skill-bundle 里的 `references/acp-agents.json`，随可执行文件编入；
     - 用户：`$AICROSS_HOME/skill/acp-agents.json`。
   - 登记项的 id 与内置 agent 重名时跳过；CodeBuddy 已有内置的命令行通道，以内置为准，登记表里的这一项不进引擎。
   - 读到的项并入 agent 清单（`find` 能查到），标「未实测」。位置规则与 agy 1.5 相同：接盲、只读、单写者位置，不接需要跑命令的 worktree 位置。
2. **探测（资源页）**
   - 新增模型来源「ACP 会话」：找到可执行文件后，开一个空会话（工作目录在 `$AICROSS_HOME/scratch/acp-probe/<id>`），从 `session/new` 的配置项读模型清单与当前模型，不发提示词。
   - 厂商：登记表写了 `vendor` 就用它，否则按模型 ID 认定。
   - 读不到时照列，原因写在界面上：未登录给出登记表里的登录命令，其他情况给出 ACP 的报错原文。
3. **派发**
   - 登记表里的 agent 一律走 ACP，不看 `acp_enabled`，因为它们没有命令行通道。
   - 启动命令取登记表里的命令和参数；模型和思考档用现有的配置项逻辑设置。
   - 权限：读请求放行；单写者位置放行改文件，其余位置拒绝；跑命令与其余请求一律拒绝；`fs/*`、`terminal/*` 不提供。规则与 agy 的单写者相同。
   - 隔离一律记为部分。真身核对只认对方会话报告的当前模型，与 skill 同一口径。
4. **面板**
   - 资源页：登记表里的 agent 和其他内置 agent 一样显示。来源标「ACP 登记」，以便和内置的区分；没装的折叠。
   - 模式页：能选它们当人选。选进 worktree 位置时显示原因。
   - 只按引擎输出改显示文案，不新增页面。
5. **文档**：`docs/MANUAL.md` 的资源说明和术语表、`docs/CONSOLE-CHANNEL.md` 的通道说明，以及 skill `channels.md`「ACP 通道」里「引擎尚未接入」那句。

## 不做

- 不让登记表里的 agent 进 worktree 位置：那类位置要在副本里跑命令和测试，等某个工具真机实测过再按工具放开。
- 不在面板里编辑登记表：用户改 JSON 文件后点「刷新」。
- 不给登记表里的 agent 做 ACP 之外的调用方式。
- 不改 skill 侧的行为。

## 验证

- `cargo test`：新增用例用 `fixtures/acp/fake_server.py` 当登记表里的 agent，覆盖：
  - 登记表合并与重名跳过；
  - 探测读到模型清单；
  - 未登录照列并写明原因；
  - 选进 worktree 位置被拒；
  - 派发跑通；只读位置写请求被拒；单写者位置改文件放行、跑命令被拒；
  - 会话报告的模型与请求不符时判为真身不符。
- `cd src-ui && npm run test && npm run build`。
- 真机：本机只有 `kimi acp` 能用。经用户登记表临时登记为 `kimi-acp`，确认：
  - 资源页显示它和它的 6 个模型；
  - 在盲审模式里选它当审查者，跑通一次派发；
  - 在单写者位置派一次小改动，改文件成功、跑命令被拒。
  - 测完删掉这条临时登记。
- 登记表里另外 6 个工具本机都没装，在资源页应显示为未检测到。

## 风险与上限

- 只读依赖对方先申请权限，不申请就动手的工具拦不住。只读位置靠派发前后的文件变化核对发现；单写者位置的改动可用 `aicross recover --rollback` 恢复。
- 探测会给每个找到的工具开一个空会话，部分工具会把它记进自己的历史。
- 内置登记表和 skill 共用一份文件，改一处要跑 `sync-skill.py`，两边才一致。
