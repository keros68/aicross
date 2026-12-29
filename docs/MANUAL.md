# aicross 用户手册

aicross 是多厂商 agent 的派发引擎与结果查看器。说话的地方是宿主（Claude Code、
Codex、Kimi 等装了 ai-cross skill 的对话窗）：模型提议派发、用户同意，aicross
拉起各家 CLI、隔离盲审、核对真身、留痕，并把各路结果并排交给用户裁决。窗口
顶栏三项：开始、协作记录、配置；配置下分本机模型、skill、模式三页，协作记录里点一条进查看页。
快捷键 Ctrl+1–3（macOS 为 ⌘1–3）切换这三项，Ctrl+R 刷新，Ctrl+, 打开派发设置。装了
aicross 时，ai-cross skill（1.23.0 起）按窗口里设的默认模式与人选派发。

## 安装

Windows 用 `aicross_0.2.0_x64-setup.exe` 或 `aicross_0.2.0_x64_zh-CN.msi`，
两个装的是同一个程序，装一个就行。运行需要 WebView2，缺失时安装器会补装。
安装包把安装目录加入当前用户 PATH，卸载时只删除这一项。程序数据都在
`~/.aicross/`（资源库、预设、图、run 摘要、配置），卸载不删。设了环境变量
`AICROSS_HOME` 时数据目录改为它指向的位置，下文的 `~/.aicross/` 都按它读。
`runs/` 下超过 30 天未改动的运行记录在下次派发时删除。

macOS（Apple Silicon）目前没有公开发布的安装包，需在本机运行 `scripts/build-macos.sh`
自行打包，得到 `.dmg`。安装包没有 Apple 开发者签名，也没有公证：把 aicross 拖进
「应用程序」后，第一次打开会被系统拦下，到「系统设置 › 隐私与安全性」，在页面下方
点「仍要打开」，之后可正常打开。macOS 的安装不改 PATH；开始页「一键配好」或命令行一项的
「接入」会把 `~/.local/bin/aicross` 链接到程序，宿主里的 ai-cross skill 也会查这个位置。
`~/.local/bin` 不在 PATH 上时，终端里用完整路径，或自行链接到 PATH 上的目录：

```bash
ln -s /Applications/aicross.app/Contents/MacOS/aicross /usr/local/bin/aicross
```

移到别处或改名后，链接要重建。Release 的更新清单没有 macOS 一项时，窗口不显示更新提示；换新版时重新打包，
覆盖「应用程序」里的 aicross。Intel Mac 与 Linux 目前只保证能编译，没有安装包。

## 命令行

`aicross --help` 列子命令一览，`aicross --version` 看版本；两者打印后即退出，不起窗口。不带参数运行 aicross 是打开窗口。

| 命令 | 用途 |
|---|---|
| `aicross dispatch --project <目录> --preset <模式> --text-file <文件> [--accept-file <文件>] [--seat <阶段>.<位置>=<目标>] [--kind <任务类型>]` | 派发一次；多行任务文本走文件，不进 argv；`--seat` 只对这一次换人；`--kind` 记任务类型 |
| `aicross status <run_id> [--wait] [--timeout 秒]` | 看一次 run 的状态；`--wait` 等到结束 |
| `aicross adopt <run_id> <node_id>` | 采纳某一路的结果 |
| `aicross adopt <run_id> --verdict-file <文件>` | 记下用户对这次派发的裁决 |
| `aicross decided add\|show --project <目录>` | 项目的已定事项 |
| `aicross cancel <run_id>` | 叫停一次派发 |
| `aicross recover <run_id> [--rollback]` | 崩溃后核对；`--rollback` 恢复单写者改动的项目文件 |
| `aicross open <run_id>` | 打开该 run 的查看页 |
| `aicross resources [detect \| smoke <agent> \| find <名字> \| set-path <agent> [<路径>] \| note <模型> [--tags …] [--note …]]` | 看资源库 / 重新探测 / 冒烟验证 / 按名字找模型 / 指定可执行文件路径 / 标注用途 |
| `aicross stats [--kind <任务类型>]` | 各模型按任务类型的使用记录 |
| `aicross leftovers` | 列出各家 CLI 历史里指向 aicross 数据目录的遗留条目 |
| `aicross config show \| set-role \| set` | 看与改角色、派发设置 |

`--preset` 认 `shared` / `economy` / `blind`（共享 / 经济 / 盲审），也可以直接
写预设 id；缺省经济模式。`--text-file` 要 UTF-8。`--accept-file` 可选，给
验收条件文件：内容随派发存进 run 文件，盲验收与盲审的隔离目录写成
`ACCEPT.md`，执行节点不收；超过 64 KB 截断。命令把 JSON 写到 stdout、
一行说明写到 stderr；退出码：0 成功，1 业务失败或等待超时，2 参数错误，
3 引擎不可用（skill 只在 3 时回退到直接调各家 CLI）。契约全文见
`docs/CONSOLE-CHANNEL.md`。

派发由后台引擎进程执行。Windows 上引擎退出或被杀时，它启动的各家 CLI 进程随之
结束；其它平台不保证。引擎意外退出后用 `aicross recover` 核对，见下文
「崩溃后核对」。

派发设置存放在 `~/.aicross/dispatch-settings.json`（超时、并发、修正轮上限、
验证命令、脱敏、派发记录位置等），用 `aicross config show` 看全量，`config set`
逐项改；窗口顶栏「设置」的对话框改的是同一份：并发与各类上限、三个超时（按分钟
填写）、脱敏、派发记录位置、验证命令与 ACP，保存走同一条夹取规则，对话框底部
写着文件路径。角色（出方案 / 执行 / 验收）在 `~/.aicross/roles.json`，用
`config set-role` 改；三个角色一次定好，之后每次派发复用。
`timeoutSecs` 默认 600 秒，用于只读与盲位置；`execTimeoutSecs` 默认 1800 秒，用于可写位置；
`idleTimeoutSecs` 默认 300 秒，限制连续无输出时间，目前只用于 pi 的只读与盲位置。总时长超限提示「执行超过 N 秒」，
连续无输出超限提示「连续 N 秒无输出」。

派发代理：aicross 拉起的各家命令行（含探测与冒烟）联网用的代理，在设置对话框「派发代理」或 `aicross config set dispatchProxy <值>` 设置。「跟随环境变量」（默认，值为空）沿用用户自己的环境变量；「跟随系统代理」（`system`）每次启动时读 Windows 系统代理，开着就用它，关着就直连，其他系统不支持；「指定地址」填 `http://主机:端口`（只写 `主机:端口` 时补 `http://`，也认 https、socks5）。只改 aicross 进程自己的环境，不改系统设置，也不影响直接使用的各家工具；窗口里保存后当场生效。默认模式下，claude 盲审会把 `~/.claude/settings.json` 的 `env` 里的代理与证书变量（`HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY`、`NODE_EXTRA_CA_CERTS`、`SSL_CERT_FILE`）带给这一个子进程，其余内容不读。skill 的 `dispatch.py` 读同一项设置。

ACP 默认关闭，派发走各家 CLI 自带的续聊。要用 ACP 时执行
`aicross config set acpEnabled true`，或在窗口设置对话框打开 ACP：kimi 与 Antigravity（`agy`）
走各自原生内置的 ACP 接口，不需要另装东西。claude、codex 的派发仍走各自的命令行。ACP 登记的
工具不看这个开关，总是走 ACP。

## 崩溃后核对

后台引擎意外退出后，图上可能留下停在半路的节点，单写者节点可能把项目文件改了
一半。`aicross recover <run_id>` 只读核对：列出这些节点、各自的写权限与状态
（执行中断 / 执行已结束，结果未写回 / 未发出），单写者节点给出有变化的文件与
对应快照目录，worktree 节点给 worktree 路径（原样保留，没有产物时按创建规则
推算）。单写者执行期间，该次派发目录的 `.snapshots/` 下会有 `<node>.inflight/`
执行中快照，执行结束即删除；看到它残留说明引擎在执行中途退出。

`aicross recover <run_id> --rollback` 把单写者节点的项目改动恢复到对应快照：
执行中断的按执行中快照恢复，执行已结束的恢复到派发前快照，并把这些停在半路
的节点标为失败；没存内容的大文件无法自动恢复，报告与节点正文里列明；没有
快照的节点不回滚，报告里单列，需要自行核对。run 仍在运行时命令退出 1，等它
结束或先 `aicross cancel`；run 已是 `done` 时无需核对。

## 资源接入

接入是申报制：aicross 不扫描本机，资源清单在 `~/.aicross/resources.json`。

- **原生**（claude / codex / kimi 的自家模型，且没走第三方端点）：清单里有的
  就可用，不验证，冒烟也跳过。
- **第三方**（pi 的各 provider、cc-switch 端点、挂了 `ANTHROPIC_BASE_URL` 的
  claude）：记「未验证」。第一次派发前引擎发一个短请求、比对响应体里的模型
  真身，通过记「已验证」，不通过记「验证失败」并把这次派发按失败返回，不自动
  重试。也可以 `aicross resources smoke <agent>` 提前验证某一家。
  冒烟最长等 180 秒，超时记「冒烟超时」，不算验证失败，不拦派发，可重试。

claude 的 `fable` / `opus` / `sonnet` / `haiku` 是别名，真身记在
`resolved_id`。额度用尽的模型标「额度用尽」并写恢复时间；有备选时按备选顺序
改派，结果注明「主 X 额度用尽，已切备 Y」。盲审位置自动跳过同厂商与未知厂商备选，并行多路降级不会落到同一厂商，无可用异厂商备选时停止而不静默降级；按次计费备选须同时满足已授权且周期额度耗尽才会启用。单模型短冷却与连续失败冷却记在 `channel-health.json`，可用 `aicross resources health` 查看、`aicross resources health --clear` 清除。派发前可用 `aicross dispatch --dry-run` 预检人选、风险标记与 `plan_hash`，再带 `--confirm-plan <hash>` 确认参数未变后发起。

按名字找模型：`aicross resources find claude 5.5` 在所有 agent 下找，不只看名字相同的 agent；同一个模型可能经 pi、Antigravity 等几个 agent 都能用。结果列出每个模型经哪个 agent 用、当前状态，以及可直接交给 `aicross dispatch --seat` 的目标；对上多个时由用户挑。skill 在用户点名模型时先跑它，再说有没有。

支持 ACP 的工具也能接入：skill 的 `references/acp-agents.json` 登记了 Qwen Code、Grok Build、DeepSeek Harness、MiniMax Code、OpenCode、Hermes Agent，用户可以在 `~/.aicross/skill/acp-agents.json` 里按同样格式追加或覆盖（每项写 `id`、`find`、`args`，可选 `vendor`、`login`）。改完在本机模型页点「刷新」即生效。这些工具在本机模型页标「ACP 登记」与「未实测」；探测时各开一个空会话读模型清单，不发提示词，部分工具会把这个空会话记进自己的历史。派发一律走 ACP：读文件放行，单写者位置放行改文件，跑命令与其余请求一律拒绝；可以放进盲、只读、单写者位置，不能放进 worktree 位置。真身只认对方会话报告的当前模型，对方不报告时不核对。

agent 装在 PATH 以外的目录时探测不到，本机模型页写明「没找到 <命令>」。在该 agent 的卡片或「未安装」行点「指定路径」，填可执行文件的完整路径，保存后重新探测；探测、测试、派发都先用这个路径。命令行：`aicross resources set-path <agent> [<路径>]`，不给路径即清除。以前探测到过、这次没找到的 agent 不折叠进「未安装」，留在主列表里显示原因。

## 使用记录与用途标注

派发时 `--kind` 给任务类型：前端 `frontend`、后端 `backend`、文案 `writing`、数据分析 `data`、文档 `docs`、其他 `other`，中文名与英文 id 都认。skill 每次派发按任务内容带上。

每次派发结束，引擎给执行位置记一条结果：一次通过、修正后通过、未通过（验收到顶仍要求修正，或验证命令到顶仍未通过）、失败（出错、超时、真身不符、额度用尽）、无验收、结论不明。叫停的、切了备选的不记；出方案、验收、验证位置不记。`aicross adopt` 另记一次采纳，同一路只算一次。记录在 `~/.aicross/track/outcomes.jsonl`，不随 30 天的派发记录清理删除。

`aicross stats [--kind <类型>]` 汇总：每个模型按类型的次数、各结果数与采纳数；有验收结论的次数满 5 次才给通过率。`ranked` 是这一类上样本够的模型按通过率排序，`tagged` 是标了擅长这一类的模型。skill 派发前读它：人选的通过率比另一个可用模型低 20 个百分点以上，或人选没标这一类而有可用模型标了，在对话里提一句，用户同意才只对这一次换人。配置不会因记录自动改动。

用途标注：本机模型页模型行的「标注用途」，或 `aicross resources note <agent>:<provider>:<model> --tags 前端,文案 --note 审美好`；不给选项时显示当前值，`--tags ""`、`--note ""` 清空。标注存在 `~/.aicross/model-notes.json`，重新探测不影响它。

## 模式

模式 = 给某个引擎换一套预设，一律叫「X模式」：

| 模式 | 适合 | 怎么分工 | 改文件 |
|---|---|---|---|
| 共享模式 | 问答、读代码、出主意 | 一个模型看完整对话后作答 | 只读 |
| 经济模式 | 要改代码的日常任务 | 高档模型出方案，低档模型改，另一家验收，验收旁并一路盲验证 | 改项目文件 |
| 盲审模式 | 核对方案、改动、结论等关键产出 | 三家各自审查，互相看不到 | 只读 |
| 擂台模式 | 想要几个版本挑一个 | 几家各做一份，选定一份采纳 | 只读 |
| 评审模式 | 分头查问题 | 几家分别从安全、性能、需求覆盖角度审查 | 只读 |
| 蜂群模式 | 能拆成互不重叠几块的大任务 | 拆成至多 4 件，各家在自己的 worktree 里做，再依次合并（命令行合并待另起一期） | 改项目文件 |
「适合……」与「只读 / 改项目文件」；自定义模式显示自己的介绍，改不改文件按各位置的写权限推出。

执行者带上下文是效率，验证者带上下文是污染：验收与盲审默认是盲的。验证角色
未指定目标时，除盲审模式外沿用验收角色的默认目标。修正轮上限默认 1；到上限
未闭合的问题生成「遗留」清单，不再派模型。

## 每次派发一张图

每次 `aicross dispatch` 新建一张图，派发之间不共享上下文。追问同一件事时，
把前情写进这次的任务文本（skill 会做）。run 摘要的遗留、查看页的标题与遗留
只属于本次派发。

## 开始

第一次打开窗口进这一页。上面一张卡看配好没有，下面审与干活两张卡并排，再下面是最近三条协作记录。

- **上面的卡**：「探测」一次同时找出主 agent 与副 agent；有多个主 agent 时在顶栏的「主 agent」
  下拉里选在哪个软件里用。下面一行是 ai-cross skill 的状态（装没装、要不要升级）、副 agent 与可用模型数
  （点开进本机模型页），macOS 安装版还有命令行是否已接入。「一键配好」依次：把 ai-cross
  skill 装到全局、写入各模式的短命令（如 `/ax-blind`，名字被占用的跳过）、macOS 上把
  `~/.local/bin/aicross` 链接到程序（安装包不改 PATH，宿主里的 skill 靠它找到引擎）、按推荐
  填好各模式空着的位置（手选的不动）。做了哪些逐条列在卡里；还有位置没选到人时说明原因，
  模型没验证时给「去验证」。
- **审卡、干活卡**：卡头下拉换这次用的模式，审可选盲审、评审与自定义模式，干活可选共享、
  经济、擂台、蜂群与自定义模式；能调人数的模式在卡头加减。每个位置一行，直接换模型、调
  思考强度，选完即保存；备选与写入方式在模式页设。Claude 的别名旁写出当前实际模型；
  agy 同一型号的各思考档位合并成一项，档位在「思考」里选。底部是回到主 agent 里输入的示例，该模式
  写入了短命令就用短命令，可复制。
- **审用的模式与默认模式分开存**：干活卡改的是默认模式（`aicross dispatch` 不带
  `--preset` 时用它）；审卡改的是审用的模式，命令行 `aicross config set-review-mode <模式>
  [--host <主 agent>]`。没单独设过时，默认模式是盲审或评审就用它，否则用盲审模式。模式页在
  审用的模式卡上标「审时使用」。

### 主 agent

Claude Code、Codex、Kimi Code、pi agent 与 Antigravity 支持全局与项目级 skill 安装及自定义斜杠命令（Antigravity 全局写在 `~/.gemini/config/skills`，项目级写在 `<项目>/.agents/skills`，调用写法 `/ai-cross`，斜杠命令写在 `~/.gemini/config/skills/<命令名>/SKILL.md`；厂商按 `~/.gemini/antigravity-cli/settings.json` 里的单一厂商内置模型保守推断，未设定、Orchestrator 或自定义模型按「未知」处理，可在模式页设定）。此外，OpenCode、Gemini CLI、
Hermes Agent、ZCode、CodeBuddy、WorkBuddy、Qoder、Qoder CN 也可当主 agent：「探测」时
按配置目录或命令是否存在发现，记在资源库的 `extraHosts`。它们只装全局 skill，没有短命令，示例输入用「用 ai-cross …」
（Hermes、Qoder 用 `/ai-cross`）。除 Gemini CLI（Google）外，这些软件能换用不同厂商的
模型，厂商在模式页设定后推荐才能避开同厂商。

| 主 agent | skill 位置 |
|---|---|
| OpenCode | `~/.config/opencode/skills` |
| Gemini CLI | `~/.gemini/skills` |
| Antigravity | 全局 `~/.gemini/config/skills`（兼容扫描 `~/.agents/skills` 与旧版 `~/.gemini/antigravity/skills`）；项目 `.agents/skills` |
| Hermes Agent | `~/.hermes/skills` |
| ZCode | `~/.agents/skills` |
| CodeBuddy | `~/.codebuddy/skills` |
| WorkBuddy | `~/.workbuddy/skills` |
| Qoder / Qoder CN | `~/.qoder/skills` / `~/.qoder-cn/skills` |

### skill 升级

- aicross 自己装的 skill 随软件更新：启动时发现版本与内置不同，自动换成内置版本。
- 其他软件装的旧版（读不到 aicross 的设置）标「需要升级到 <版本>」，点「升级」确认后
  换成内置版本，原文件移到同一配置目录下的 `.aicross-skill-backup/`，之后由 aicross
  管理。命令行：`aicross skill upgrade --host <主 agent> --path <位置>`。
- skills-manager 管理的不在这里替换（它同步时会改回去），到 skills-manager 里更新。

## 软件更新

顶栏右侧常驻显示当前版本号（如 `v0.3.11`）。窗口启动时自动查一次 GitHub 最新一版的
`latest.json`：有新版时顶栏按钮变为「更新到 X」，点开确认后下载安装包、校验签名并安装，装完
自动重新打开，数据目录不动；启动时若离线或查不到，顶栏保持显示版本号、不弹报错打扰。随时点击顶栏
版本号或更新按钮可展开浮层，查看当前版本、检查结果或失败原因，并手动点「检查更新」。0.3.0 起有
自动更新，更早的版本需手动安装一次新版。发布时 Windows 用 `scripts/build-release.ps1`、
macOS 用 `scripts/build-macos.sh` 打包签名并生成 `latest.json`，与安装包一起上传。

## 协作记录

最近 50 条派发，按更新时间倒序，每条给
模式名、任务名、进度、状态和开始时间。进度是一串小圆点，每一路一个：灰色未开始、蓝色运行中
（轻微明暗变化）、绿色完成、红色失败或已中断，悬停看角色、agent 与状态；派发结束后没跑过的
一路标「未运行」。上方数字条的「已完成」「失败」两格可点，只看这一类，再点
一次恢复全部。点一条进入查看页；没有任何派发时提示从宿主派发或运行 `aicross dispatch`。窗口可见时列表每 5 秒刷新一次，不可见时暂停；顶栏
「协作记录」上显示进行中的条数。

## 查看页

派发结束后看结果的地方：一次 run 一页，只做「看 + 采纳」；重派与放弃仍在宿主
对话里说，由 skill 调命令行。

打开方式：`aicross open <run_id>`（run id 在派发响应与 `status` 的输出里，也
可以从协作记录点进去）。窗口没开时另起窗口进程并直接进入该页，命令随即返回；窗口
已开时切到该页。打开动作只读，不派发、不改文件。run 运行中时页面每 2 秒自动
刷新，结束后停止；首次读取不到 run 文件时页面显示「找不到这次派发」。Esc 或
「关闭」退出查看页；Esc 只关最上层。

页面上每一块：

- **页头**：模式名、run 状态、任务名（原始需求第一行，最多 40 字）、开始时间、总耗时；失败或拒绝的原因、遗留条目
  （若有）也在这里。
- **流程图**：页头下一条，按阶段从左到右排出各路，箭头表示先后。节点颜色表示状态：虚线灰框
  未开始、蓝框运行中（边框轻微明暗变化）、绿点完成、黄色需修正（审查给出了「会出错」）、红色
  失败；整次派发已结束而某一路还停在运行中的，标「已中断」。有修正轮时每一轮另起一行，行首标
  「第 N 轮」，审查返修与验证命令失败后的重试都算新一轮。点节点滚到下方对应的结果卡。
- **中部**按阶段分组，同一阶段各路并排（最多 3 列，超出换行）。每张卡的标题
  是角色（蜂群模式加子任务名），副标题是 agent 与模型，右侧是状态（额度用尽附恢复
  时间）。验收与验证那路在标题下用徽标显示结论（通过 / 需修正 / 结论不明）与独立性。
  再往下是实际回答的模型（引擎判定不符时标「真身不符」，拿不到真身标「未报告」）、
  token 与耗时、备选切换与跳过原因；正文、产物 diff 与 worktree 提示在卡内展开看。
- **采纳**：每张有结果的卡在标题右侧有「采纳」；已采纳的卡只显示「已采纳」。
  采纳只改图上的标记；worktree 那路的改动要先按卡上给的路径手动合并。

## 项目里的 `.aicross/`

aicross 在项目里只建一个目录 `.aicross/`：

- `runs/<派发>/`：一次派发一个目录，名为「开始时间-run_id 前 8 位」。一路一个
  Markdown 记录，头部 YAML 记着模型真身、用量、耗时、可见性；`STATE.md` 记未
  跑完的那一轮；`裁决.md` 记用户的裁决；`.snapshots/` 是派发前快照。
- `decided.md`：已定事项，分「已定」「不做」两节。由 skill 在你同意后写入，
  也可以直接编辑。独立盲审（盲审模式、评审模式与独立验证位置）默认不附已定事项；
  出方案、执行位置与核对上游执行产物的验收位置默认附上（上限 8 KB，派发响应的说明会写明字节数，可用 `--no-decided` 跳过，或用 `--with-decided` 显式附上）。

`.aicross/.gitignore` 只忽略 `runs/`，`decided.md` 照常进版本库。不想把派发记录
写进项目，用 `aicross config set writeProjectDispatch false` 改写到
`~/.aicross/runs/`。旧版本的 `.dispatch/` 在下一次派发时自动迁入 `runs/`。

## 清理 CLI 历史遗留条目

盲审位置复用固定槽位目录（`blind/kimi-1..8`、`blind/agy-1..8`）或不保存会话；
非盲位置首次外发的文本首行是 `[aicross 派发]`，在项目自己的历史列表里据此
识别派发对话。各家 CLI 历史里指向 aicross 数据目录的其他条目用
`aicross leftovers` 查看，命令只列清单，不删除。要清理时按各家 CLI 的保存方式
手动处理：

- **Claude Code**：确认对应派发已结束后，直接删除列出的 `~/.claude/projects/<目录>`。
- **Kimi Code**：先退出全部 `kimi` 进程，备份后编辑 `~/.kimi-code/workspaces.json` 与 `~/.kimi-code/projects.json`，从 `workspaces`、`projects` 中删掉对应条目（或把对应键名加入 `deleted_workspace_ids`、`deleted_project_ids`）。
- **Antigravity**：先退出全部 `agy` 进程，备份后编辑 `~/.gemini/antigravity-cli/cache/last_conversations.json`，删掉对应的工作区路径键。

## 审查结论与独立性

审查者按两节作答：「会出错」每条必须写出出错场景（什么输入或状态下得到什么错误
结果），写不出的算「建议」。只有「会出错」决定结论和修正轮：有一条就要求修正，
建议不触发返工。查看页把「会出错」直接列出，建议折叠。

每条审查结果标「独立」或「非独立：原因」。独立要同时满足：位置是盲的、通道隔离
完整、与被审方不同厂商。缺哪条写哪条，照常派发；skill 只把「独立」的结论说成
另一家把关过。

## 密钥与脱敏

密钥只在本机读、只按子进程环境变量传给 CLI、不回显、不落盘到 aicross 自己的
文件、不进模型上下文。发出去的任务全文默认过一遍脱敏：认 PEM 私钥块、
`Authorization: Bearer`、password / token / api_key 等赋值、AWS `AKIA…` 访问
密钥和三种数据库连接串；别的形态（裸写的 `sk-…`、`https://用户:令牌@主机`）
认不出来，会原样发出去。规则以 `src/dispatch.rs` 的 `redaction_patterns()`
为准。

## 术语表

| 概念 | 唯一用词 | 出现位置 |
|---|---|---|
| 内置预设 | 共享模式 / 经济模式 / 盲审模式 / 擂台模式 / 评审模式 / 蜂群模式 | `src/orchestration.rs` 内置预设名、`--preset` 别名、本手册 |
| 用户自建预设 | 自定义模式（多个时「自定义模式 · 名称」） | 查看页模式名 |
| 角色 | 出方案 / 执行 / 验收 / 验证 / 拆分 / 顾问 / 仲裁 | 角色配置、`src/orchestration.rs` |
| 引擎派发行为的设置 | 派发设置（顶栏「设置」） | 设置对话框、`aicross config` |
| 内置 agent 显示名 | Claude Code / Codex / Kimi Code / pi agent | 资源输出、查看页副标题 |
| agent 来源 | 内置 / ACP 登记 | 本机模型页、资源输出的 `kind` |
| 子进程联网用的代理 | 派发代理（跟随环境变量 / 跟随系统代理 / 指定地址） | 设置对话框、`dispatchProxy` |
| 用户对话、装 ai-cross skill 的软件 | 主 agent | 开始页、顶栏、`--host` |
| 被派去干活、审查的 agent | 副 agent | 开始页 |
| 可见性 | 共享 / 盲 | 图文件、查看页卡片 |
| 写权限 | 只读 / 单写者 / worktree | 图文件 |
| thinking 档 | 关 / 低 / 中 / 高 / 超高 | 角色配置 |
| 把任务发给模型 | 派发 | 命令行、本手册 |
| 认可一路结果 | 采纳（状态：已采纳） | 查看页卡片 |
| 审查意见的两类 | 会出错（必须写出出错场景）/ 建议 | 审查模板、查看页卡片 |
| 审查是否独立 | 独立 / 非独立：原因 | 查看页卡片「独立性」、`aicross status` |
| 用户定过的事与不做的事 | 已定事项（「已定」「不做」两节） | `.aicross/decided.md`、`aicross decided` |
| 用户对一次派发逐件的选择 | 裁决（改 / 不改 / 以后不再报） | `裁决.md`、`aicross adopt --verdict-file` |
| 派发时给的任务分类 | 任务类型（前端 / 后端 / 文案 / 数据分析 / 文档 / 其他） | `--kind`、`aicross stats` |
| 执行位置的派发结果 | 一次通过 / 修正后通过 / 未通过 / 失败 / 无验收 / 结论不明 | `aicross stats`、本手册 |
| 汇总的派发结果 | 使用记录（本机模型页写作「记录：」） | 本机模型页、`aicross stats` |
| 用户给模型标的擅长类型与备注 | 用途标注（本机模型页写作「擅长：」，按钮「标注用途」） | 本机模型页、`aicross resources note` |
| 派发结果查看页 | 查看页（命令 `aicross open`） | 本手册、`docs/CONSOLE-CHANNEL.md` |
| 再派一次 | 重派 | 宿主对话 |
| 中途停止 | 叫停（命令 `aicross cancel`） | 宿主对话、本手册 |
| 崩溃后核对与恢复 | 核对 / 回滚（命令 `aicross recover [--rollback]`） | 本手册、`docs/CONSOLE-CHANNEL.md` |
| 把资源纳入清单 | 接入（动作成对：接入 ↔ 移除） | `aicross resources` |
| 用户给 agent 填的可执行文件位置 | 指定路径（动作成对：指定路径 ↔ 清除） | 本机模型页、`aicross resources set-path` |
| 核对模型真身 | 验证（状态：未验证 / 已验证 / 验证失败 / 冒烟超时 / 原生） | 资源输出、首次派发 |
| 执行后跑验证命令不通过 | 验证命令未通过（与真身「验证失败」分开） | 查看页状态 |
| 修正轮自动回退并恢复改动后核对测试 | 红绿核对（结果：测试已钉住 / 测试未钉住） | 查看页卡片 |
| 修正轮到顶后未闭合的条目 | 遗留 | 查看页页头 |
| 派盲审前附上的验证命令输出 | VALIDATION.txt | 盲目录、派发记录 |
| `--accept-file` 给出的验收条件 | ACCEPT.md | 盲目录、run 摘要 |
| 供验收核对的项目只读副本 | project/（多路上游时 project-2/ 起递增） | 盲目录 |
| 上游结果未进入验收的节点 | 已跳过 | 查看页卡片 |
| 模型限额已触发 | 额度用尽 | 资源输出、查看页卡片 |
| 模型额度重新可用的时间 | 恢复时间 | 资源输出、查看页卡片 |
| pi provider 登录状态 | 已登录 / 未登录 / 未检查 | 资源输出 |
| 派发总时长超限 | 执行超过 N 秒 | 派发记录、查看页卡片 |
| 连续无输出超限 | 连续 N 秒无输出 | 派发记录、查看页卡片 |
| pi 思考档位调整 | 已调整为：<档位> | 派发记录、`aicross status`、`aicross config show` |
| 可写执行无任何文件改动 | 执行没有产物 | 查看页卡片与页头原因、`aicross status` |
| 验收回复读不出结论 | 结论不明 | 查看页卡片与页头原因、`aicross status` |

不在界面上出现的词：留痕、对账、口径、判定、闸门、门禁、落库、wire、G1–G4、修正轮编号与任务编号。
