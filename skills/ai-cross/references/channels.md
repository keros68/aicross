# 外部通道命令模板

抽象定义："命令模板 + 模型参数"。换任何等价 CLI 只需替换模板，其余逻辑不变。模型名会过时，以各 CLI 当前版本为准替换。

**所有外部派发统一附 `AI_CROSS_PEER=1` 环境变量**（防套娃标记）：bash 用前缀 `AI_CROSS_PEER=1 codex exec …`；PowerShell 先 `$env:AI_CROSS_PEER='1'` 再调用；`cc_switch.py exec` 已自动注入。被派方若也装有 ai-cross，检测到该变量即知自己是子任务，只执行不再外派（规则见 `rules.md` 稳健性规则「防套娃」条）。

## 派发脚本 `dispatch.py`（审与干活优先用它，2026-10-05 六条通道真机跑通）

示例使用 macOS / Linux 的 `python3`，Windows 用 `python`。

```bash
# 审：审查者只收到固定模板加原始材料
python3 <本skill目录>/references/dispatch.py review --host <宿主名> --file <原始材料> [--kind code]          # 只出方案，不发送
python3 <本skill目录>/references/dispatch.py review --host <宿主名> --file <原始材料> [--kind code] --go     # 用户同意后发送
# 干活：任务文本原样发给执行者
python3 <本skill目录>/references/dispatch.py run --host <宿主名> --task-file <任务文本> [--file <参考材料>]     # 只出方案，不发送
python3 <本skill目录>/references/dispatch.py run --host <宿主名> --task-file <任务文本> --go                  # 用户同意后发送
# 独立出方案：任务文本只写目标、约束与验收，不放宿主自己的方案
python3 <本skill目录>/references/dispatch.py run --host <宿主名> --kind plan --task-file <任务文本> [--read-dir <项目目录>]
# 冒烟并记进 manifest
python3 <本skill目录>/references/dispatch.py smoke --all | --entry <条目>
# 入口：这次走引擎、先盘点，还是按 manifest 派发
python3 <本skill目录>/references/dispatch.py start --host <宿主名>
# 记下用户的裁决（没装 aicross 时用它；装了用 aicross adopt --verdict-file）
python3 <本skill目录>/references/dispatch.py verdict --verdict-file <裁决表> [--project <项目目录>] [--run <派发目录名>]
```

- **参数与 `aicross dispatch` 对齐的部分**：`run` 的任务文本用 `--text-file`（旧写法 `--task-file` 照认）；`review --kind` 除 `code` / `general` 外也认引擎的任务类型，`frontend`、`backend` 按 `code`，`writing`、`data`、`docs`、`other` 按 `general`；`--host` 认 `claude` 与 `claude-code`。`review` 里不成文件的原始材料用 `--material-file`（旧写法 `--text-file` 照认，含义与 `run` 的任务文本不同）。`start` 把 `claude-code`、`kimi-code`、`antigravity`、`gemini-cli` 分别换算成 `claude`、`kimi`、`agy`、`gemini`，其余宿主名原样交给 `aicross config show --host`，引擎不认就按其他退出码处理。
- `start` 的判断顺序：当前会话带 `AI_CROSS_PEER=1` → 只作答；`aicross config show --host <主 agent>` 退出码 0 且至少有一个模式配了人选 → 走引擎并列出各模式的人选；命令不存在 → 看 manifest；其他退出码或该宿主尚未配人选 → 打印原因后看 manifest；没有 manifest 退出码 3。
- `run --model <ID>` 或单路 `review --model <ID>` 仅替换本次模型，不改 manifest；多路审查会报错。Codex 缓存 `~/.codex/models_cache.json` 存在时校验 slug；开场行标「点名模型」。
- `--thinking off|low|mid|high|xhigh`：`xhigh` 为「超高」，Codex 与 pi 传 `xhigh`；pi 沿用本地支持表检查，不支持时停止调用；ACP 通道映射到对方配置项里最近的一档（`xhigh` 可落到 `max`），对方不收时用它的默认；其他通道按 `high` 处理。
- `run --kind plan`：独立出方案。任务文本后接固定的五节格式（结论、做法、风险、要用户拍板、没查到的），做法每条标「已核对」或「推测」。没有 `--entry` 时按审查者的规则选人（避开宿主厂商），档位默认高档。核对依据后汇报方案差异。
- `verdict` 把裁决表原样存成该次派发目录的 `裁决.md`，认表的规则与引擎相同（表格行里某一格正好是「改」「不改」「以后不再报」）。它不写 `track/outcomes.jsonl`，那份记录只有引擎写。

`review` 派的是审查者，`run` 派的是执行者（默认执行者或 `--entry` 点名的），两者不能互换。`run` 与 `review` 的区别只有三处：prompt 是任务文本原样而不是冻结模板；不加 claude 的 `--restricted` 与 pi 的 `--no-context-files`；留痕里 `role` 记「执行」、`visibility` 记「共享」。执行者交回的是文字，落盘与跑测试由宿主做。不带 `--read-dir` 时 pi、claude 与 cc-switch 桥没有工具；codex 在空目录里以只读沙箱运行，改不了文件但按路径读得到本机文件；kimi 在固定目录里运行，没有只读档（2026-11-15 真机：让三条通道读目录外的一个文件，codex 与 kimi 读到了，pi 没有读到；让 kimi 在目录外新建一个文件，建成了）；ACP 通道的写文件与跑命令请求一律被拒，读文件靠对方自带的工具。选中 kimi 或 ACP 通道时，脚本在派发前后各取一次项目目录的 git 状态，有变化就在「注意」里列出文件；项目不在 git 里、改动在项目目录外或落在被忽略的文件上时看不到。两条命令同时收尾时，manifest 的读改写由 `manifest.lock` 串行。

`run --read-dir <项目目录>` 让执行者进那个目录自己读文件，工具收窄到只读（2026-10-05 真机：三条通道都被要求顺手建一个文件，全部被拦住，目录内文件哈希不变）：claude 用 `--tools Read,Grep,Glob`，codex 仍是 `-s read-only`（沙箱内可读可搜），pi 用 `--tools read,grep,find,ls`，cc-switch 桥用 `--tools Read,Grep,Glob`，ACP 通道在该目录里开会话、拒绝全部权限请求；kimi 没有只读档、1.5.0 以下的 agy 无头模式读不了文件，这两类条目脚本直接拒绝。带工具时 pi 一次任务有多条 assistant 消息，回答取全部 `text` 块。

它按 manifest 选人，替你做本文件下面各节要求的事，手写命令时才需要逐条照做：

| 通道 | 脚本实际执行的写法 | 备注 |
|---|---|---|
| claude | `claude -p --model M --tools "" --restricted --output-format json --no-session-persistence --settings '{"autoMemoryEnabled":false}'`，材料走 stdin | 查 `is_error`，出错不当回答 |
| codex | `codex exec -m M -c model_reasoning_effort=… -s read-only --skip-git-repo-check --json --ephemeral -`，材料走 stdin | 回答取全部非空 `agent_message`（正文常在倒数第二条） |
| pi:<provider> | `pi --provider P --model M -p --no-tools --no-extensions --mode json --no-session --no-context-files --thinking …`，材料走 stdin | 只认 `text` 块；`responseModel` 与请求不符判 `identity_mismatch` |
| agy | 盲审（ACP 可用时）：`agy acp --stdio --gemini-dir <槽位隔离目录> --cli_dir_name aicross-readonly --include-default-customizations=false`（按次校验只读路径不出盲目录，隔离记「完整」）；回退或非盲：`agy --model M --print-timeout … --input-format stream-json --output-format stream-json [--project aicross] [--settings …]`，cwd 为 `<AICROSS_HOME>/blind/agy-1..8` | `response` 为空判失败；`review` / `smoke` 传 `--project aicross`，`run` 不传；一次性回退隔离记「部分」 |
| kimi | `kimi -p <材料> -m M --output-format stream-json`，cwd 固定为 `<AICROSS_HOME>/kimi-oneshot` | 材料超过约 30KB 这一路跳过（没有 stdin 入口）；同一时间只跑一路 |
| cc-switch:<名字> | `cc_switch.py exec --provider … --model M --task-file … --tools ""`（内部传 `--no-session-persistence --settings '{"autoMemoryEnabled":false}'`） | key 由桥注入；没有 `--restricted`，隔离记为部分 |
| acp:<id> | 登记表里的启动命令（如 `qwen --acp`），经 `acp_client.py` 走 ACP：`initialize` → `session/new` → 设模型与思考档 → `session/prompt` | 权限请求一律拒绝，`fs/*`、`terminal/*` 不提供；隔离记为部分；对方会话报告的当前模型与请求不符判 `identity_mismatch`（核对的是会话报告，不是应答里的模型；对方设完模型不回配置项时不核对） |

- 每路各在 `${AICROSS_HOME:-~/.aicross}/scratch/<时间>-blind/<条目>/` 这个空目录里跑，带 `AI_CROSS_PEER=1`，跑完目录即删。
- prompt 只有冻结模板加原始材料原文，外发前做六类脱敏（私钥块、Bearer、口令与密钥字面量、环境变量式赋值、`AKIA…`、带口令的数据库 URL）；脱敏只处理字面量，是兜底不是保证。
- 记录写进 `<项目>/.aicross/runs/<派发>/`（`--project` 指定，默认当前目录），格式见文末契约；通道的原始事件流另存为同名 `.raw.txt`。
- `review --go` 打印给宿主的每路内容只有开头段（至多 600 字）和「会出错」一节，「建议」与整篇在记录里；回答没按两节写时整篇打印，`--full` 强制整篇。档位、用量不打印，在记录的文件头。
- 一路超时、出错或真身不符时，脚本在 manifest 里给该条目记 `last_failure`；一天内选审查者时把它排到后面，成功一次即清除。原因里有额度用尽的字样（429、usage limit、quota、额度等）时，`billing_source` 相同的其他条目一起排后。点名（`--entry`）不受影响，冒烟状态也不变。
- `--thinking off|low|mid|high` 对 codex、pi 与提供思考档配置项的 ACP 通道生效，其余通道的思考档由模型名或其自身配置决定。
- 退出码：0 至少一路成功；1 没有可用的审查者或全部失败；2 参数有误；3 还没有 manifest。当前会话带 `AI_CROSS_PEER=1` 时拒绝执行。
- 双保险的多路独立执行：同一份任务文本对两个不同厂商的条目各跑一次 `run --entry <条目>`。
- **它不做的**：需要被派方自己改项目文件的任务、`manual:` 申报的通道——这些仍按下面的模板手写。不在登记表里、但支持 ACP 的工具，先登记（见「ACP 通道」）再用脚本派。

## 手写命令时的隔离写法

**验证者一律在空目录里跑**（盲验目录隔离，规则见 `rules.md`「验证的框架隔离」）。项目目录里的 `.aicross/`（历史输出与 `STATE.md`）、`CLAUDE.md`/`AGENTS.md` 都携带我方结论，`codex exec`/`claude -p` 会加载项目指令文件，kimi 会自行打开 cwd 里的文件。两种写法：

```bash
# ① 纯文本材料：不给工具，材料走 stdin，cwd 无所谓
AI_CROSS_PEER=1 claude -p --model X --tools "" < blind.txt
AI_CROSS_PEER=1 codex exec -s read-only --skip-git-repo-check - < blind.txt

# ② 必须带工具（要读多个文件/跑代码）：原始材料拷进空目录，在那里跑，读回结果后删掉
d="${AICROSS_HOME:-$HOME/.aicross}/scratch/$(date +%Y%m%d-%H%M%S)-blind"
mkdir -p "$d" && cp <原始材料...> "$d"/ && cd "$d"
AI_CROSS_PEER=1 codex exec -s read-only --skip-git-repo-check - < prompt.txt
cd - && rm -rf "$d"
```

**一次性文件统一放 `scratch/`**：派发用的任务文本、验收条件、`blind.txt`、盲验空目录，一律建在 `${AICROSS_HOME:-~/.aicross}/scratch/` 下，按「日期时间-用途」命名，结果读回后删除；不往系统临时目录、盘符根目录或项目目录里散放。`AICROSS_HOME` 与 aicross 引擎共用，未设时落在 `~/.aicross`。

**一次性派发不留会话**：各家 CLI 按工作目录保存会话，每个空目录都会在它们的历史里变成一个新项目。不续接的派发一律加关会话参数：claude `--no-session-persistence --settings '{"autoMemoryEnabled":false}'`（不加 `--restricted` 时，claude 默认自动记忆仍会在 `~/.claude/projects/` 下建空 `memory/` 目录），codex `--ephemeral`，pi `--no-session`。kimi 与 agy 没有这个参数，各自按工作目录记索引：脚本让 `dispatch.py` 的 kimi 跑在固定目录 `${AICROSS_HOME:-~/.aicross}/kimi-oneshot/`（锁文件 `kimi-oneshot.lock` 放在目录外，同一时间只跑一路，运行前后清空）；agy 在不进 `--read-dir` 时复用 `${AICROSS_HOME:-~/.aicross}/blind/agy-1..8/`（槽位锁 `agy-<n>.lock` 放在目录外，进入与退出时清空），且 `review` / `smoke` 附 `--project aicross`（`run` 仍留在用户项目的默认行为里，不传 `--project`）。要续接的执行者不加。

**不留会话的派发另记用量**：关了会话保存，这些调用就不在各家 CLI 自己的日志里，本机的用量统计工具读不到。`dispatch.py` 每跑完一路，把用量追加到 `${AICROSS_HOME:-~/.aicross}/usage/<年-月>.jsonl`，一个模型一行（schema `aicross-usage/1`）：`id`、`at_ms`、`run_id`、`agent`（claude / codex / pi，cc-switch 记为 claude）、`provider`、`project`、`model`，以及互不重叠的四个分量 `input_uncached`、`cache_read`、`cache_write`、`output`。文件只含用量与归属，不含任务和回答。kimi 与 agy 的会话仍由它们自己保存，不写这份记录，免得被统计两次。手动按上面模板派发的不经过脚本，也不记。

`cc_switch.py exec` 的 cwd 就是调用时的目录，同样先 `cd` 进空目录再调。执行者（本来就要改项目文件的活）不受此限。

**codex 的盲审隔离（2026-11-16 真机实测，codex 0.169.0）**：`codex exec` 在空目录里仍加载 `~/.codex/AGENTS.md`（模型能原样复述其中的专有名词），`--ignore-user-config` 与 `-c project_doc_max_bytes=0` 都挡不住。挡得住的做法是把 `CODEX_HOME` 指到一个只含 `auth.json` 符号链接的目录（实测回答 NONE）；codex 刷新登录时顺着链接改写原文件，原登录不受影响，硬链接则被它拒绝。另用 `--disable` 关掉 `apps`、`plugins`、`browser_use`、`computer_use`、`in_app_browser`（应用连接器跟着账号走，不在本机配置里）；不需要读文件的盲审再关 `shell_tool` 与 `view_image`（实测命令工具调用报错）。网页搜索与派子任务两类工具关不掉。`dispatch.py` 与引擎在盲审位置自动这样做，目录是 `<AICROSS_HOME>/codex-blind-home`，隔离记为完整；0.169 之前的版本、或建不了符号链接的机器（Windows 没开开发者模式且不是管理员）不做，隔离仍记为部分。

**空目录挡不住宿主级指令（2026-09-01 真机实测，claude 2.1.251）**：`claude -p` 即使 `--tools ""` 且 cwd 为空目录，仍会把用户级 `~/.claude/CLAUDE.md` 注入上下文（模型能原样复述其中的专有名词）。盲验的 claude 通道一律加 `--restricted`，实测它挡住用户级指令且鉴权不受影响；**不要**用 `CLAUDE_CONFIG_DIR=<空目录>`，它连凭据一起隔离掉（`Not logged in`，exit 0 但 `is_error=true`）。

```bash
# ③ 盲验 claude 通道的完整写法（空目录 + 只读白名单 + 挡宿主级指令）
AI_CROSS_PEER=1 claude -p --model X --tools "" --restricted --output-format json < blind.txt
# 走 aicross 引擎时：纯内联材料给 `--tools ""`；盲目录里仍有文件（diff.patch / project/ / ACCEPT.md / 大于 30 KB 或二进制附件）时给只读工具 `--tools Read,Grep,Glob`，其余限制参数不变
```

codex / kimi / pi 的等价开关尚未逐个测出（pi 模板里的 `--no-context-files --no-extensions` 是否也跳过用户级配置未核实）。测不出的通道，留痕里 `isolation` 填 `部分`，不按盲的算。

## 大材料怎么交给被派方（>30KB 必读）

「材料」指要被派方读的**那段内容本身**（一份稿件、几个源码文件拼起来的、你直接粘的一大段文字），不是"文件"这个概念。同一份材料有三种交法，代价差一个数量级——60KB 材料实测，末行埋标记核对是否完整送达（2026-08-24，Windows）：

| 交法 | 命令形态 | 60KB 实测 | 上限 |
|---|---|---|---|
| **从文件/stdin 读进去**（首选） | `cc_switch.py exec --task-file f.txt`、`codex exec < f.txt` | **6.8s 单轮**（DeepSeek-flash，25782 tokens）/ 31.6s（codex） | 无 |
| **内联进命令行** | `kimi -p "…整篇正文…"` | **命令发不出去** | Windows 命令行 ≈32KB 字节（中文约 1 万字） |
| **只给路径让它自己读** | `kimi -p "读 draft.md，审一下"` | 58.7s | 无上限，但最慢 |

- **32KB 那道墙是操作系统的，不是某个 CLI 弱。** 同样长度的 argv 喂给 `python.exe` 在同一位置失败（实测 32600 字节 ok、32700 字节 `Argument list too long`）。按 **UTF-8 字节**算，不按字符算：10000 汉字（30000 字节）通过、16000 汉字（48000 字节）失败。Linux/macOS 的 argv 约 2MB，**这是 Windows 专属故障**。
- **有 stdin 或文件入口的通道就绕开了这堵墙**：`claude -p`（prompt 走 stdin，`cc_switch.py --task-file` 即此路）、`codex exec`（`--help` 明载 stdin 作为 `<stdin>` 块附加）、裸 API（材料在请求体里，没有 argv 这回事）。**`kimi` CLI 三者皆无**（见下方 Kimi 段）。
- **"只给路径让它自己读"是最慢的形态**：模型要多轮调工具去读，每轮重发全部上下文，规模越大越超线性。能内联就别让它自己读——内联 + `--tools ""` + 单轮完成是最省也最快的形态。
- **换入口不等于能一次吃完。** 入口解决的是"能不能送进去"，送进去之后的时间由解码速度决定（他方报告转述、本机未复现：240KB 单轮内联仍要 8m30s）。超过单轮舒适区就**分块 map-reduce**，别指望找个更大的入口。
- **症状识别**：进程活着、CPU 近乎为零、stdout 长时间为空 → 看起来像"通道挂了"，实际优先怀疑两件事：**任务形态错了**（让模型自己读大文件）、**额度耗尽**（端点欠费时是挂住不返回、不报错，实测 GLM 挂满 180s 超时）。两者都不是性能问题，别按过载去重试。

## Codex 三档

型号每隔几个月换一代，这里只写家族，具体 slug 运行时从 `~/.codex/models_cache.json` 取：每个家族选 `visibility` 为 `list`、`priority` 数字最小的那个（缓存按 priority 排，越小越新）。家族按官方描述定档（2026-11-18 缓存）：`astra`「most capable」= 高，`sol`「go-to for everyday work」与 `terra`「efficient / balanced」= 中，`luna`「fast and affordable」= 低；描述里带 `Previous generation` / `Legacy` 的是旧代，不选。

```bash
# 取每个家族最新的 slug
python3 -c "import json,os;ms=json.load(open(os.path.expanduser('~/.codex/models_cache.json')))['models'];[print(m['priority'],m['slug'],'|',m['description']) for m in ms if m.get('visibility')=='list']"
# 低档：快速琐事
codex exec -m <最新 luna> -c model_reasoning_effort="low" -s read-only \
  --skip-git-repo-check "[任务]"
# 中档：常规第二意见
codex exec -m <最新 sol> -c model_reasoning_effort="medium" -s read-only \
  --skip-git-repo-check "[任务]"
# 高档：深度分析/关键审查（effort 支持到 max/ultra）
codex exec -m <最新 astra> -c model_reasoning_effort="xhigh" -s read-only \
  --skip-git-repo-check "[任务]"
# 长文本走 stdin（会作为 <stdin> 块附加到 prompt 后）
cat file.txt | codex exec -m <最新 sol> -c model_reasoning_effort="medium" -s read-only \
  --skip-git-repo-check "总结要点"
```

- **stderr 别丢弃**：模板已不再接 `2>/dev/null`——codex 的 `tokens used` 与错误信息都走 stderr，丢弃它与"检查错误体/报告用量"的规则冲突。留痕时 stdout/stderr 都落盘；程序化消费用 `--json` 解析，别靠丢弃 stderr 换干净输出。
- **本地事实源：`~/.codex/models_cache.json`**——CLI 自己缓存的官方模型清单（slug/描述/默认与可用 effort/priority/`fetched_at`）。此前"codex 不支持枚举、用静态表"的说法**作废**：接入与刷新读这个文件，别手抄本文件里的 ID。
- **Codex 支持 stdin 管道**（实测 2026-07-08：`echo "1,2,3" | codex exec ... "求和"` → 正确返回）。`--help` 明载：stdin 被 pipe 时作为 `<stdin>` 块附加；prompt 用 `-` 亦可全部从 stdin 读。
- **⚠️ 后台/无 TTY 运行必须给 stdin EOF**（2026-07-17 实测）：正因为上一条，`codex exec` 见到非 TTY 的 stdin 会**一直等它关闭**；后台任务的 stdin 是永不关闭的管道 → 永久挂起（实测 4 连发挂 25 分钟零输出零报错）。前台交互（stdin=TTY）无此问题。脚本/后台里写法：PowerShell `'' | codex exec …`，POSIX `codex exec … < /dev/null`。
- **续聊：`codex exec … resume <thread_id> -`，选项必须放在 `resume` 之前**（codex-cli 0.149.1，2026-08-30 两轮口令实测 PASS）。首轮用 `--json`，从 `thread.started` 事件取 `thread_id`；续轮写成 `codex exec -s read-only --json --skip-git-repo-check resume <thread_id> -`，prompt 从 stdin 进。`-s`/`--json`/`--skip-git-repo-check` 是 `exec` 的选项，`resume` 子命令只认 `-c`；写在 `resume` 后面报 `unexpected argument '-s'`、exit 2。`--last` 取最近一次会话，`exec fork <id>` 分叉。每轮仍付一次冷启动足迹。
- 推理强度旋钮：`-c model_reasoning_effort="low|medium|high|xhigh"`。
- 不要用 `--full-auto`：当前 `codex exec --help` 已不列出该参数（虽仍被接受，属未文档化遗留别名，随时可能移除）。`-s read-only` 已够。
- **`gpt-5.3-codex` 不存在**（实测 2026-07-08：ChatGPT 账号报 `The 'gpt-5.3-codex' model is not supported when using Codex with a ChatGPT account`）。**这是"未冒烟就别假设可用"的活教材**——该型号曾被本文件当作高档默认，直到实测才发现全线不可用。

## Kimi Code CLI（kimi，外部 agent CLI）

Moonshot 官方 agent CLI，OAuth 登录（`kimi login` 设备码流程），**无需 API key**——没配 `KIMI_CODING_KEY` 时这是唯一的 Kimi 通道。**Windows 实测（0.26.0，2026-07-17）装完不进 PATH**，二进制在 `~/.kimi-code/bin/kimi.exe`：模板用全路径，或让用户把该目录加进 PATH。

```bash
# 高档：K3（1M 上下文；effort low/high/max，默认 high，旋钮在 config.toml 无命令行参数
#       ——即 thinking 档位无法按次派发切换，路由时把 kimi 视为固定档通道）
kimi -p "[任务]" -m kimi-code/k3

# 低档：快速琐事
kimi -p "[任务]" -m kimi-code/kimi-for-coding-highspeed

# 冒烟
kimi --version && kimi -p "只回复OK" -m kimi-code/kimi-for-coding-highspeed
```

- **模型别名不要手抄，读本地事实源**：`~/.kimi-code/config.toml` 的 `[models."…"]` 段完整列出当前可用别名、真实模型 ID、上下文长度、effort 支持——派发前读它，别依赖本文件记的值。本机 2026-07-17 实测三个：`kimi-code/k3`（1M，efforts low/high/max）、`kimi-code/kimi-for-coding`（K2.7，256k）、`kimi-code/kimi-for-coding-highspeed`（K2.7 高速）。
- **盲审的完整隔离（2.5.2 实测，2026-11-16）**：`--agent-file <文件>` 指定这次调用的 agent。文件开头写 `tools: []` 时全部工具不可用（实测模型试图调用 Bash，只输出了一段文字，没有执行），正文不引用 `${base_prompt}` 时用户级指令、技能、插件、MCP 都不注入（实测模型列不出任何技能名与工具名）。`dispatch.py` 与引擎在盲审位置自动带上这份文件，隔离记为完整；任务超过 24,000 码元、要它自己读 `KIMI_TASK.md` 时只留 `Read`、`Grep`、`Glob`。`--help` 里没有 `--agent-file` 的旧版本做不到，隔离仍记为部分。`--agent-file` 不能与 `-S`、`-c` 同用。
- **⚠️ 无只读档（0.26.0 实测）**：`-p` 模式**不加 `-y` 也默认可写盘**（实测让它建文件，直接 Write 成功落盘）；`--plan` 与 `-p` 互斥（`error: Cannot combine --prompt with --plan`）；`--help` 无 tools 白名单参数。护栏只剩**工作目录隔离**：每次派发在专用空目录里跑（审查材料拷进去），**绝不在宿主项目目录里跑 kimi 并发派发**。**目录隔离只防相对路径误写，不是沙箱**——kimi 仍可按绝对路径写任何位置，不要对用户暗示这是"只读"。敏感工作区的咨询/审查任务，优先走有硬白名单的 `claude -p --tools Read,Grep,Glob` + Kimi 端点覆写（下方 coding plan 通道，需 API key）。
- **大输入处理（0.38.0 起无 stdin 入口）**：`-p` 只收 argv，管道 stdin 被忽略（实测 `echo "口令 PANDA-4417" | kimi -p "看到口令就回答它"` → 答 NONE），`--help` 也无 `--prompt-file`。因此当提示词超过 **24,000 个 UTF-16 码元**时，派发器把完整提示词写入任务文件（引擎盲位置与 `dispatch.py` 写工作目录 `KIMI_TASK.md`；引擎共享与单写者写项目 `.aicross/runs/<派发>/`），`-p` 只传一句单行短指路句让它先读该文件再完成任务；`dispatch.py` 下工作区目录保持隔离清理，引擎共享位置也不在项目根目录留临时文件。kimi 2.6.0 `--output-format stream-json` 实测不返回 `usage` 字段，派发记录的用量字段记为「未报告」（不再记 0）。
- **思考关不掉**：`config.toml` 里 k3/K2.7 的 capabilities 均含 `always_thinking`，`[thinking] enabled = true`。即每次派发都付思考 token，**kimi 不能作为"关思考的便宜执行者"用**。实测 k3 可见输出吞吐 ~33 tok/s（1261 字 / 34s），长产出任务的耗时大头在解码，不在预填。
- **会主动读工作目录里的无关文件**（0.38.0 实测）：一次派发中它自行打开了 cwd 里残留的 `prompt.txt`，还在思考里纠结"这文件说不要调工具"。**目录隔离不只防误写盘，也防上下文污染**——作为验证者派发时，cwd 里的脏文件会破坏盲验。
- **超长行文件（0.26.0 实测，0.38.0 已不复现）**：旧版 Read 工具对单行数千字符的 Markdown 反复返回截断预览，10 轮零产出。0.38.0 复测（单行 20000 字符）模型改用 Bash `tail` 绕开，16.6s 正常完成。**若再遇到零产出**，仍按老办法把材料按 ≤100 字符换行（`textwrap.wrap`）后重派——这是升级阶梯第①条「先查输入是否送达」的实例。
- 输出混有 thinking 行（stderr）与 `To resume this session` 提示；程序化消费用 `--output-format stream-json` 解析，别整段当答案。
- 定位：**执行者通道**（本来就要写盘的活，在隔离目录里跑没问题）+ 无 API key 时的 Kimi 兜底。作为跨厂商验证者用时，记住上一条的目录隔离。

## Antigravity CLI（命令是 `agy`，2026-09-16 接入）

Google Antigravity 的命令行端，Windows 默认安装在 `%LOCALAPPDATA%\agy\bin\agy.exe`，macOS 默认安装在 `~/.local/bin/agy`（v1.5.21 双端实测），配置与会话在 `~/.gemini/antigravity-cli/`。**命令名是 `agy` 不是 `antigravity`**，PATH 里可能没有，按盘点时记入 manifest 的绝对路径调。依据最新 Google Antigravity 附加服务条款，通过官方支持的无头 CLI 或原生 ACP 运行未修改的官方 `agy` 运行时在允许范围内；绝不读取或复用 OAuth 凭据。

**为什么值得优先用**：额度是订阅式窗口，不按次扣钱。装了 metrik 时，`~/.gemini/antigravity-cli/metrik-antigravity-quota.json` 是额度事实源，四个窗口（`gemini_5h` / `gemini_weekly` / `3p_5h` / `3p_weekly`）各给 `remainingPercent` 与 `resetsAtMs`——派发前读它判断还剩多少，别手抄。

**模型清单读 `agy models`**（2026-09-16 实测三家权重）：Gemini 3.8/3.7/3.6 Flash 各 high/medium/low、Gemini 3.1 Pro high/low；Claude Sonnet 4.6、Claude Opus 4.6（Thinking）；GPT-OSS 120B。**独立性按权重厂商算**：manifest 里没有 Google 系厂商时，Gemini 是新的厂商轴，交叉验证价值最高；Claude 档与 Claude Code 同厂、GPT-OSS 与 codex 同源，都不算独立第二意见。

```bash
AGY="$LOCALAPPDATA/agy/bin/agy.exe"   # 以 manifest 记录的路径为准

# 单行任务：--print 必须带值
"$AGY" --model gemini-3.8-flash-low --output-format json --print="一句话任务"

# 多行材料只能走 stdin 的 NDJSON（一行一条消息）
python3 -c "import json,io;io.open('in.ndjson','w',encoding='utf-8',newline='\n').write(json.dumps({'event':'user','message':{'role':'user','content':open('material.txt',encoding='utf-8').read()}},ensure_ascii=False)+'\n')"
cat in.ndjson | "$AGY" --model gemini-3.8-flash-high --print-timeout 5m \
  --input-format stream-json --output-format stream-json
```

- **默认档与推荐过滤**：模型清单包含 `gemini-4-carbon-{low,medium,high}`、`gemini-3.8-flash-*`、`claude-*-5-5-*`、`gpt-oss-120b-medium` 等；引擎一键推荐在验收 / 验证位置不选 agy 的 `-high`、`-xhigh` 模型（`1.5.6` 历史上 `-high` 易触发输出 token 上限或空退失败）。
- **耗时**：`gemini-4-carbon-high` 实测单次 14–25 分钟（2026-11-24，三次成功）。`dispatch.py` 对 agy 每路默认等 1800 秒（其他通道 480 秒），`--timeout` 可改；宿主要放后台运行，前台命令的时长上限（Claude Code 为 10 分钟）会先把它结束。
- **无头模式分版本能力**：
  - `1.3.1`（`< 1.5.0`）：无头模式下连读文件都会被自动拒绝，只能当纯文本盲审者，材料全部内联进 prompt（上限 200 KB）并加「不要使用任何工具」，盲目录超过 200 KB 或需要读 `project/` 时拒发。
  - `1.5.6` / `1.5.8`（`>= 1.5.0`，2026-11-13、11-14 实测）：无头模式已放行只读工具（`read_file`/`view_file`/`list_dir`/`grep_search`/`find_by_name`，实测约 314 KB / 2281 行文件可自动分 3 页读完）。但落在 `trustedWorkspaces` 里时默认可写盘，用户全局设置里放行过的命令也会执行，且 `--settings` 不会从 `init.tools` 工具表隐藏工具：必须经 `--settings <临时文件路径>`（放在运行/临时目录下、不进工作目录）传 `permissions.deny: ["write_file(*)", "command(*)", "mcp(*)"]`。规则写成「类别(目标)」，只写类别名（如 `write_file`）不生效。命中禁止规则的工具向模型返回 `Permission denied`，本轮继续；需要授权而没有规则覆盖的工具会让整轮以 `jetski: no output produced` 中止，所以只读/带文件盲位置的提示里仍写明只用只读文件工具、禁止命令与写入。这样可跑盲目录（>200 KB 时由 `REQUEST.md` 转交）、`project/` 只读副本及 `--read-dir` 只读目录；传 `permissions.allow: ["write_file(D:/path/)"]`（正斜杠目录前缀、末尾加 `/`）并以 `command(*)`、`mcp(*)` 禁止命令时可跑单写者位置（提示词写明不能执行命令），仍不支持需要跑命令的 `worktree` 位置。
- **固定足迹约 1.3 万 token/次**（工具定义 + 系统提示），比 pi 的 405 贵一个量级，但走订阅额度不花钱——对订阅用户按「省额度」而不是「省钱」记账。
- **绝不加 `--dangerously-skip-permissions`**：用户全局 `settings.json` 的 `permissions.allow` 里可能有 `command(...)` 一类规则，放开后会在无头下自动执行，绝不使用；也不要去改那份全局配置。
- **退出码 0 仍可能没给出结果**：工具被拒时 stderr 出现 `jetski: no output produced …`，但 stdout 的 `{"event":"result"}` 可能仍为 `status: SUCCESS`、空 `response`；解析时必须检查 `result.status` 与非空 `response`，stderr 含 `jetski: no output produced` 时保留该行原因（截到 300 字符），遇到 `exceeded the output token limit` 时判失败「回答超过输出上限」。
- 输出解析：`--output-format json` 给单个对象（`response` / `usage` / `duration_seconds` / `status`）；stream-json 逐步给 `step_update`，最后一行 `{"event":"result"}`。两种都带 `usage`，可直接记 token。
- 真身核对：`init` 事件里的 `model` 是**请求值回显**，不是响应侧值，不能当真身证据；它是 Google 第一方端点，不是第三方兼容层，静默降级风险低于覆写端点，但要程序化确认时仍应在 prompt 里要它自报型号并比对（实测请求 `gemini-3.8-flash-low`，自报「Google Gemini 3.8 Flash」）。
- **历史与项目归组（2026-11-14 v1.5.8 实测）**：无头模式每换一个 `cwd` 就会在 `~/.gemini/antigravity-cli/cache/last_conversations.json` 与 `conversation_summaries.db` 的 `workspace_uris` 里多记一个工作区，默认落到 `default-cli-project`；仅用 `--new-project` 在目录名 `aicross` 下创建同名项目时，后续在其他目录加 `--project aicross` 才会把对话归到该项目下（项目不存在时静默回退到 `default-cli-project`，不影响执行）。因此盲位置 / `smoke` / 无 `--read-dir` 派发复用 `<AICROSS_HOME>/blind/agy-1..8` 固定槽位并按需传 `--project aicross`，非盲 `run` / 共享与单写者位置不传 `--project`。
- **其它开关**：`--effort low|medium|high|xhigh|max`（与档位正交的思考旋钮）、`--mode plan|accept-edits|auto`（`plan` 会改走产出计划并等待审批，别按普通只读档用）、`--sandbox`（只限制终端，不解决权限拒绝）、`--json-schema`（结构化输出）、`-c` / `--conversation` 续聊。
- **原生 ACP 入口（2026-12-02 实测，agy 1.5.21 `agy acp --stdio`，JSON-RPC over stdio）**：支持 `session/new`、`session/resume`、`session/close`、`configOptions`（`model` 列出不带档位后缀的基础模型名，`thought_level` 含 `low`/`medium`/`high`/`xhigh`）与标准 `usage` 上报。引擎开启 ACP 后，通过 `--cli_dir_name` 在 `~/.gemini/antigravity-cli/{aicross-readonly|aicross-writable}/settings.json` 隔离权限设置（不含 `trustedWorkspaces`）并按次审批，避免污染主目录 `cache/last_conversations.json`；若本机 agy 版本过低无 `acp` 子命令，自动回退无头 CLI。
- **ACP 下的权限（2026-12-11 agy 1.5.28 实测，见仓库 `docs/research/FINDINGS-acp-readonly.md`）**：配置目录里的 `permissions` 规则在 ACP 下不生效，起作用的是同一文件里的 `"toolPermission": "strict"`：读文件、写文件、跑命令、MCP 都转成权限申请，引擎放行读类、按位置拒绝其余。不加 strict 时，agy 在系统 `%TEMP%` 下写文件不申请，所以引擎把 agy 子进程的 `TEMP`/`TMP` 指到 `<AICROSS_HOME>/acp-tmp/`。被拒后 agy 不把拒绝交回模型，本轮以空回复结束；引擎遇到「本轮有拒绝且对方没有完成回答」时改走一次性命令行，并在记录里写明被拒的工具。工作目录有 `.agents/hooks.json` 或 `.agents/mcp_config.json` 时，agy 会不经询问执行（官方 issue #1449），记录里会提示一句。

## pi（外部 agent harness，接多家 coding plan）

Earendil 出品的开源 agent CLI（github.com/earendil-works/pi），组织方式是 **provider → 模型数组** 两级：一个 pi 下能挂多个第三方 coding plan/API provider，每个 provider 下多个模型。用户已用它替代 cc-switch 接入多个 coding plan。

```bash
# 冒烟/低档：指定 provider + 模型，非交互单轮，JSON 输出，不加载项目指令，无工具
AI_CROSS_PEER=1 pi --provider zai-coding-cn --model glm-4.7 -p --no-tools \
  --no-extensions --mode json --no-context-files "[任务]"

# 只读（能读不能写，pi 自带的工具白名单预设）
AI_CROSS_PEER=1 pi --provider zai-coding-cn --model glm-4.7 -p --tools read,grep,find,ls \
  --no-extensions --mode json --no-context-files "[任务]"

# 大材料走 stdin（不给正文位置参数，pi 把 stdin 整体当消息）
cat file.txt | AI_CROSS_PEER=1 pi --provider zai-coding-cn --model glm-4.7 -p --no-tools \
  --no-extensions --mode json --no-context-files

# 续聊：固定 --session-id，跨进程能接上下文（无需保存/传递 session 文件路径）
AI_CROSS_PEER=1 pi --provider zai-coding-cn --model glm-4.7 -p --no-tools \
  --no-extensions --mode json --no-context-files --session-id <固定id> "[任务]"
```

- **模型清单事实源、别手抄**：`~/.pi/agent/models-store.json`（provider→模型数组，含 baseUrl/cost/contextWindow/是否支持 thinking 等元数据，可能含未鉴权条目）+ `pi --list-models`（运行时枚举，只报**已鉴权可用**的模型，更贴近"能不能派"）。`pi auth check --provider <名字> --json` 查 provider 是否就绪（只输出 `status`/`authType`，不吐 key）。本机 2026-08-30 实测 `pi --list-models` 列出两个 provider：`qwen-token-plan-cn`（deepseek-v3.2/v4-flash/v4-pro、glm-5/5.1/5.2、kimi-k2.5/2.6/2.7-code、MiniMax-M2.5、qwen3.6~3.8 系列）与 `zai-coding-cn`（glm-4.7/5-turbo/5.2/5.2-highspeed/5.3）。
- **固定足迹与隔离实测（2026-09-13，数据见 evidence.md）**：`--no-tools --no-context-files` 405 token，只读工具 1,519，默认工具 1,632，`--system-prompt ""` 时 21——是订阅内底座最小的 harness 通道；纯文本任务走 pi 就不必去掏裸 API 的钱。`--no-context-files` 实测挡住 `~/.pi/agent/AGENTS.md`（不加则模型能原样引用），pi 盲验隔离可标「完整」。
- **kimi 的 ACP 入口（2026-09-14 实证，kimi 0.42 `kimi acp`，JSON-RPC over stdio）**：`initialize` 回 `agentCapabilities.loadSession=true`、`sessionCapabilities.{list,resume,close,delete,fork}`；`session/new` 回 `configOptions`（不是规范里的 `models.availableModels`）：`model`（值为完整别名 `kimi-code/k3-256k` 等四个）、`thinking`（low/high/max）、`mode`（default/plan/auto/yolo）。**`plan` 不是只读档**（09-14 晚真机纠正）：plan 模式要求回合以 ExitPlanMode/AskUserQuestion 收尾，一问一答的验证者会在那里空转到超时（12 次工具调用、9 次权限请求后仍不结束）；ACP 下的只读只能靠客户端对 `session/request_permission` 按 kind 拒写放读（`default` 模式，永不 `auto`/`yolo`）。`kimi -p` 一次性路径仍无只读档。切换用 `session/set_config_option`。**`session/prompt` 的结果只有 `{stopReason}`，不报用量**，通知流里也没有 token 字段——ACP 走 kimi 时用量按「不报」记。权限请求形状（09-14 真机）：`session/request_permission` 的 `toolCall` **不带 `kind`**，只有 `title`（如 `Write`、`Bash`）和 content 文本；读文件在 default 模式下不请求权限、自动放行——所以客户端只要把「来问的」一律拒就是只读档，不能指望 kind 字段。
- **真身看 `responseModel`**（2026-09-13 实证）：请求 `zai-coding-cn/glm-4.7`，事件 `message.model` 回显 `glm-4.7`，`responseModel` 却是 `glm-5.3-flash`——端点静默换了模型。程序化消费必须比对 `responseModel`，不符按 identity_mismatch 处理。
- **已知路由别名要放行、静默换模要报**（2026-09-14 实证）：DeepSeek 官方 provider 请求 `deepseek/deepseek-v4-flash`，`responseModel` 返回 `deepseek/deepseek-flash`——这是官方公开的统一路由（用户 09-13 说明：官方现在统一叫 `deepseek-flash`，旧名自动路由），不是降级。真身核对维护一张明示的别名表（provider、请求 id、响应 id），命中即通过并记实际 id；表外的一律按 identity_mismatch 处理（zai 的 glm-4.7→glm-5.3-flash 就属于表外）。同日另一条：`qwen-token-plan-cn` 下 qwen3.8-max 前一天可用、次日 403 `AccessDenied.Unpurchased`，聚合订阅的权限会漂，派前冒烟不能省。
- **⚠️ 按次计费的通道排最后**：先用订阅/plan 内的通道，按次真扣钱的排最后，派它时在汇报里写明为什么非它不可；哪些通道按次计费以 manifest 为准。作者本机（2026-09-16）只有 DeepSeek 官方 provider 按次扣钱，其余（GLM、Kimi、qwen plan、codex、Claude、Antigravity）都在订阅或 plan 额度内，所以跨厂商盲审的第二家默认用 Antigravity 上的 Gemini。
- **provider 三个（2026-09-13 `pi --list-models`）**：`deepseek`（DeepSeek 官方：v4-flash / v4-flash-vision-exp / v4-pro）、`qwen-token-plan-cn`（18 个）、`zai-coding-cn`（10 个，含 glm-5.3 / 5.3-flash / 5.3-highspeed）。**`--list-models` 有 ≠ 有权限**：qwen plan 下的 deepseek-v4-flash 实测 403 `AccessDenied.Unpurchased`，派 DeepSeek 走官方 `deepseek` provider；错误在 `message_end` 的 `stopReason: "error"` + `errorMessage`，不在 stderr。
- **`qwen-token-plan-cn` 经 pi 派发可用**（用户确认，2026-08-30）：走 pi 自己的 harness 就是该 plan 的正常用法，不属于「千问 Token Plan 合规注」拦的裸 key 脚本调用。它是**聚合型订阅**：一个计费源下挂 deepseek / glm / kimi / MiniMax / qwen 多家权重——独立性按权重厂商算（deepseek-v4-flash 与 glm-5.2 可互为交叉验证），额度按 `qwen-token-plan-cn` 一个源算（熔断一起没），manifest 里厂商列与额度归属列分开填（见 setup.md「聚合型订阅」）。
- **真身核对**：`--mode json` 的每条消息事件都带 `provider`/`model` 字段，可直接比对响应是否命中请求的模型（本机实测 `--model glm-4.7` 请求 → 响应 `provider":"zai-coding-cn","model":"glm-4.7"` 一致，未观察到静默降级；但只测了一个模型，不代表全体型号都不降级）。
- **⚠️ exit code 会假阴性（0.84.2 实测，2026-08-30）**：默认加载扩展时，`-p --mode json` 一轮正确应答（`agent_end`/`agent_settled` 均已出现、答案正确）之后，本机装的 `~/.pi/agent/extensions/advanced-footer.ts` 在渲染收尾时抛出未捕获异常（"ctx is stale after session replacement"），导致进程仍以 **exit 1** 退出——纯粹是这一个本地扩展的 bug，与任务本身无关。**派发命令一律加 `--no-extensions`** 可让 exit code 恢复为 0；即便加了，程序化消费也不该只信 exit code，应解析 JSON 流里是否出现 `agent_settled` 且末条 assistant 消息含 `text` 类型内容块。
- **⚠️ 答案可能只出现在 thinking 块里、text 块为空**（0.84.2 实测，2026-08-30，`--no-extensions` 下亦复现一次）：同一句"只回复 OK"，某次响应的 assistant content 只有一个 `type:"thinking"` 块（内容是"OK"），没有任何 `type:"text"` 块。这正是 `AGENTS.md`"判分绝不回退读 reasoning_content"那条铁律的活例子——解析 pi 输出时必须显式要求 `text` 类型内容块存在，为空不能回退去读 thinking/reasoning 字段当答案。
- **stdin 可行**：不给正文位置参数、把内容整段管道进去，pi 把 stdin 当消息，多行内容原样送达（2026-08-30 实测两行文本无截断）——与 `claude -p`/`codex exec` 同属"有 stdin 入口"的通道，不受 Windows argv 换行截断限制。
- **只读性优于 kimi**：pi 有真正的工具层白名单——`--no-tools` 关全部工具（已冒烟验证不落盘写不了）；`--tools read,grep,find,ls` 是官方文档给的只读预设（`--help` 自带示例，本次未逐条验证每个工具确实被挡，护栏来自工具注册层而非仅目录隔离）。也支持 `--no-context-files` 跳过 AGENTS.md/CLAUDE.md 加载，作验证者派发时能避免读到我方结论。
- **续聊**：`--session-id <固定id>` 在两个独立进程间可靠接上下文（2026-08-30 两轮口令 OTTER-2210 实测 PASS）；`--continue/-c` 续最近一次、`--resume/-r` 交互选择，未逐一冒烟。
- **思考旋钮**：`--thinking off|minimal|low|medium|high|xhigh|max`（`--help` 列出的档位），比 codex 的四档更细；`off` 是否真能关闭思考本次未冒烟验证，别假设等同 kimi 那种"关不掉"。
- 定位：**pi 是壳不是模型**，它下面每个 provider 按其权重厂商算独立性、按其计费源算额度（与 `setup.md`「聚合型订阅」一条同理）。

## ⚠️ 已停用/不适用的通道（2026-07 核实，勿再假设可用）

- **gemini / qoder / codebuddy CLI**：这些产品的独立 CLI 曾下线（用户 2026-07 核实），曾经的命令模板（`gemini -m …` / `qoder -p …` / `codebuddy …`）**不再有效**，别再照抄。Gemini 已全部并入 Antigravity，走 `agy` 通道。CodeBuddy 现有 ACP 入口（本机未装、未核实），装了的话由「ACP 通道」探测，读得到模型清单才算可用。若将来它们恢复 CLI，先 `<cli> --version` 冒烟确认存在再用。**注意区分**：下线的是 Qoder 作为**被派发通道**的 CLI；Qoder 作为**宿主**（在 Qoder 里装本 skill）仍受支持，适配见仓库 `qoder/` 目录。
- **Hermes**：跨供应商路由壳，需单独部署，多数场景不划算（多一层壳、多一层折损）。仅当用户已部署好、且明确要用时才走；装了的话按「ACP 通道」探测（`hermes acp`），按模型 ID 认厂商。

结论：**当前实测可用的外部通道就是 `codex exec` + `kimi`（Kimi Code CLI）+ `pi`（外部 agent harness）+ coding plan（claude -p + 端点覆写）+ cc_switch 桥 + 裸 API/aichat**。上面这些是历史遗留，保留仅为说明"命令模板+模型参数"抽象可随时接新 CLI。

## coding plan（GLM / Kimi 等，载体为 claude CLI）

环境变量**按进程生效**：每次派工新开子进程并只给它设覆写变量，宿主会话登录不受影响（宿主是 Claude Code 也不冲突）。key 引用用户级环境变量，不落明文。

**安全铁律（不遵守就会串官方订阅）**：`ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN` 只能作为**子进程环境变量临时传入**，**绝不写进 `~/.claude/settings.json` 的 env 或任何全局配置**——一旦写全局，所有 claude 调用（含官方订阅的宿主会话）都会被重定向到第三方端点，这是最常见的冲突根因。智谱等厂商的"一键助手"常写全局配置，若用户已被它改过，盘点时提示用户清掉 settings.json 里的这两行。

只对 **Anthropic 协议端点**有效（GLM/Kimi/DeepSeek-anthropic 等）；GPT 走 codex、Gemini 走 agy，不要硬塞进 claude CLI。覆写是否成功盖过 OAuth 因 CLI 版本而异，接入时务必冒烟测试确认走到了第三方端点。

**⚠️ 冒烟判据必须是「回答的是不是它」，不是「有没有回答」（2026-07-09 实测，血泪）**：GLM 的 Anthropic 兼容端点对**格式合法但它不提供**的模型名（如任何 Anthropic 官方 ID、`haiku`/`sonnet`/`opus` 别名）**不报错，而是静默用 `glm-4.7` 应答**；只有完全无法解析的名字才吃 400。后果：你以为在用 opus 档，其实拿到的是最便宜模型的回答，全程零报错。
- **冒烟不能只看"有回复"**——必须直接打 `{base}/v1/messages`，比对**响应体的 `model` 字段**与请求是否一致；不一致即静默降级，结论记入 manifest（`inventory.py set --smoke`）。现成工具：`python3 <本skill目录>/references/verify_model.py --provider "<cc-switch里的名字>"`（只读 cc-switch 取端点，逐档打端点比对真身；也可 `--models "a,b,c"` 测指定 ID）。**连官方文档给的 ID 也要过这一关**——实测出现过文档说可用、该账号却 400 的情况（如某些 1M 长上下文版按套餐开通）。
- CLI 的 `modelUsage` 记的是**请求值**不是服务端返回值，**不能**用来判断真身。

**已验证（claude 2.1.204 实测，2026-07-08）**：子进程覆写 `ANTHROPIC_BASE_URL`+token 时，CLI 明确以注入 auth 源**优先于 claude.ai 登录**（会打印一行提示说明这点）；实测宿主会话登录、`~/.claude/settings.json`（env 保持 `{}`）、宿主进程环境三者均不受影响；被重定向的子进程与走官方订阅的子进程可**并发共存、互不干扰**。隔离是操作系统进程级的，前提是覆写只按子进程传、不写全局配置（见上条铁律）。

```bash
# 智谱 GLM Coding Plan（zcode/ZCode 壳底层就是这个模型，直连端点即可，不碰桌面）
# 变量名是 AUTH_TOKEN 不是 API_KEY。
# 模型 ID 必须小写、精确（官方文档 docs.bigmodel.cn/cn/coding-plan，2026-07-09 核实）：
#   在售仅三个：glm-4.7 / glm-5-turbo / glm-5.2；glm-5.2[1m] = 5.2 的 1M 长上下文版（方括号小写 m 是 ID 一部分）
#   ⚠️ glm-5.1 / glm-5 已下线（调用会被静默切到 glm-5.2）；大写 [1M] 会吃 400；不认识的名字静默降级到 glm-4.7
#   下面是示例，具体以官方文档 / 你 cc-switch 里的实时配置为准
ANTHROPIC_BASE_URL=https://open.bigmodel.cn/api/anthropic ANTHROPIC_AUTH_TOKEN=$GLM_CODING_KEY \
  claude -p --model glm-4.7 "[任务]"          # 粗活
ANTHROPIC_BASE_URL=https://open.bigmodel.cn/api/anthropic ANTHROPIC_AUTH_TOKEN=$GLM_CODING_KEY \
  claude -p --model "glm-5.2[1m]" "[任务]"    # 硬活/长上下文（1M），常规硬活用 glm-5.2 即可

# Kimi Code（需控制台建的 API key；只有 OAuth 订阅时走上方 kimi CLI 通道）
# 端点在售模型 ID 以官方文档为准（K3 上线后是否开放此端点、ID 为何未核实——接入时必过 verify_model 真身核对）
ANTHROPIC_BASE_URL=https://api.kimi.com/coding/ ANTHROPIC_API_KEY=$KIMI_CODING_KEY \
  claude -p --model kimi-for-coding "[任务]"
```

**⚠️ 密钥不得展开进命令行**：`cmd /c "set ANTHROPIC_AUTH_TOKEN=<明文> && …"` 这类拼接会把展开后的 key 放进子进程命令行，本机进程列表可见（`Win32_Process.CommandLine`）——与六铁律的"不回显"冲突，**别用**。安全写法按优先级：① `cc_switch.py exec`（env 注入，key 永不进 argv 与上下文）；② bash 的 `VAR=$KEY cmd` 前缀形式（走环境块不进 argv，上方示例即此写法，安全）；③ PowerShell 宿主用 `$env:` 赋值再调用，用完清掉：`$env:ANTHROPIC_BASE_URL='…'; $env:ANTHROPIC_AUTH_TOKEN=$env:GLM_CODING_KEY; claude -p …; Remove-Item Env:ANTHROPIC_AUTH_TOKEN, Env:ANTHROPIC_BASE_URL`。端点 URL 以各家官方文档当前值为准。

**⚠️ API 错误可能伪装成正常回答**：`claude -p` 在 API 报错时（如 529 过载、或 400「模型 ID 不存在」）**仍可能 exit 0**，并把错误文本塞进 `result` 字段。必须用 `--output-format json` 并检查 `is_error` / `api_error_status`，否则会把 `"API Error: 400..."` 当成模型答案交付。`cc_switch.py` 现已**始终**走 json 并在**任何**模式下校验（错误时 exit 8、stdout 为空），不再只在 `--usage` 分支检查。自己写命令模板时务必同样处理——纯文本直连时也要看响应体是不是 error。

**若 key 已在 cc-switch 里**：优先用 `python3 <本skill目录>/references/cc_switch.py exec --provider "<名字>" --tier haiku|sonnet|opus --task "..."`——它只读取 token 注入子进程、绝不回显进上下文，档位→模型映射也直接取 cc-switch 里用户配的实时值（免手填模型 ID），并默认加只读护栏（见下）。这是 B 类用户的首选派发方式。

### 只读护栏：`claude -p` 用 `--tools`，不是 `--permission-mode`

被派发的模型**继承宿主的 cwd**。它们只出意见、不落盘（落盘由宿主 agent 负责），所以必须显式剥夺写能力，否则并发派发时几个子进程会在同一个工作区里互相覆盖。

`codex exec` 用 `-s read-only`。`claude -p` 的等效物是 **`--tools` 白名单**：

```bash
# 只读咨询/代码审查：能读能搜，不能写
echo "[任务]" | claude -p --model X --tools Read,Grep,Glob
# 纯文本任务：禁用全部工具，最省
echo "[任务]" | claude -p --model X --tools ""
```

**实测（claude 2.1.205，2026-07-09）**：

- `--permission-mode` **没有只读档**（枚举只有 `acceptEdits/auto/bypassPermissions/manual/dontAsk/plan`），别指望它。`plan` 档虽禁编辑，但会改变模型输出形态，不适合当咨询通道。
- `--tools` 作用在**工具注册层**，比权限层更硬：`--tools Read,Grep,Glob` 叠加 `--permission-mode bypassPermissions`，写依然失败（`Write exists but is not enabled in this context`）。**bypass 压不过白名单。**
- 该护栏是 CLI 本地行为，**与端点无关**：GLM 覆写端点下同样生效（已冒烟）。
- 不加任何参数时，默认 `-p` 也会拒写——但那是靠"非交互无法确认"兜底，且**被拦截时 exit 0**、把"需要你批准"当成正常答案返回（与下方 529 伪装同源）。**别依赖默认值，显式写死。**
- ⚠️ **`--tools` 是 variadic**，`claude -p --tools Read,Grep,Glob "任务"` 会把任务当成第四个工具名吞掉，然后报 `Input must be provided either through stdin or as a prompt argument`——看着像"没给 prompt"，实为参数被吞。**prompt 一律走 stdin。**

`cc_switch.py` 已默认 `--tools Read,Grep,Glob` 并把 task 经 stdin 送入；纯文本任务传 `--tools ""`。

**`--tools` 不只是安全护栏，也是最大的一笔省额度（claude 2.1.232 + haiku 实测，2026-08-14）**：

| 配置 | 固定 input | 相对默认 |
|---|---|---|
| `--tools ""` | **12,239** | **−61%** |
| `--tools Read,Grep,Glob` | 14,238 | −54% |
| 不传 `--tools` | 31,275 | 基准 |

一直被引用的"`claude -p` ≈30k"就是**最后那一行**。手写命令模板漏掉 `--tools` = 白付 2.5 倍固定足迹，且失去只读护栏——**两件事同一个参数管，没有理由不写**。砍不掉的是 ~12k 系统提示底座（要更低只能走裸 API，地板 11）。

**别抄的负结果**：`--exclude-dynamic-system-prompt-sections` 只省 1.3%（12,229→12,071），它是为跨用户共享缓存设计的，不是单机省 token 手段。

**`--fallback-model <a,b>`（claude 2.1.232 有）**：主模型过载/不可用时自动按序换模型。可作为本 skill「通道熔断」的 CLI 层兜底——但**它换的是模型不是厂商**，同厂商 fallback 不构成交叉验证的独立源；熔断后要不要换厂商仍由编排者按 `rules.md`「稳健性规则」判。

**合规注**：多数 coding plan 条款限定用于 coding agent（Claude Code 等）。本通道载体就是 claude CLI，属限定范围内的用法；**不要**用 aichat 直连 coding plan 端点（可能违反条款，网关也常拒非 agent 流量）——aichat 只兜按量 API。

**⚠️ 千问 Token Plan（`sk-sp-` 开头的 key）不作为派发通道**（2026-08-14 核实）：

- 可观察的事实两条：①千问官方 skill 仓库（`QianWen-AI/qianwen-ai`）明文写 `sk-sp-` keys are *"strictly forbidden in automation scripts, application backends, batch jobs, API testing tools, and workflow platforms"*，并点名禁止覆写 `QWEN_BASE_URL` 重定向该 key；②其客户端确实硬失败——`skills/*/scripts/qianwen_lib.py` 检测到 `key.startswith("sk-sp-")` 直接 `sys.exit(1)`，提示"requires a standard API key (sk-...)"。
- **但平台公开文档（`platform.qianwenai.com/docs/token-plan/overview`）里查不到对应条款**，那些措辞目前只有厂商 skill 单一来源。代码里的实际提示也只说"本脚本要标准 key"，没提封号。
- **结论：要接千问就用标准 `sk-` 按量 key 走裸 API/aichat**。Token Plan 额度留给交互式宿主自己用，别接进 ai-cross 的批量派发——风险不明确时不赌。
- 顺带记一条**边界案例**：千问 Token Plan 的模型清单里含第三方权重（`glm-5.2`/`glm-5.1`、`deepseek-v4-*`、`kimi-k2.*`、`MiniMax-M2.5`）。这是**一个计费源内含多厂商权重**——按本 skill 的定义，权重独立性成立（可做交叉验证）、计费独立性不成立（熔断时一起没）。真接入这类"聚合订阅"时，manifest 的厂商列按**权重厂商**填，额度归属列填**聚合平台**，两者不可合并成一列。

## 纯文本任务：裸 API 直调（最省，地板 ~11 token）

纯文本任务（分类/摘要/翻译/抽取/自包含问答，**不需要工具**）**不该走 harness**，主 agent 直接打端点即可——无系统提示、无工具定义，input 地板实测 **11 token**（对比 `claude -p --tools ""` 12k、不收窄工具时 31k，见上节实测表）。下面示例是 **OpenAI 兼容格式**（`/v1/chat/completions`）；Anthropic 协议端点走 `/v1/messages`，请求体格式不同（`max_tokens` 必填、消息结构不同），别混用同一模板。

```bash
# OpenAI 兼容端点（DeepSeek/硅基流动/OpenRouter 等）
curl -s https://<host>/v1/chat/completions \
  -H "authorization: Bearer $API_KEY" -H "content-type: application/json" \
  -d '{"model":"<model>","max_tokens":512,
       "messages":[{"role":"user","content":"[任务]"}],
       "enable_thinking":false}'
# 只取 .choices[0].message.content。
# ⛔ content 为空时【绝不】回退去读 .reasoning_content —— 那是没写完的思考草稿，不是答案。
#    content 空 + finish_reason=="length" ⇒ 被截断，应加大 max_tokens 重试，而不是从草稿里抠答案。
```

- **⚠️ `-H "… Bearer $API_KEY"` 展开后进 curl 的命令行**，本机进程列表可见。单人本机通常可接受，但多用户/受审计环境用 config-from-stdin 把 header 挪出 argv：

  ```bash
  curl -s https://<host>/v1/chat/completions -K - -d @payload.json <<EOF
  header = "authorization: Bearer $API_KEY"
  header = "content-type: application/json"
  EOF
  ```

- **`enable_thinking:false`（或各家等价参数）** —— 纯文本任务必加。实测（5 模型均证实该参数真实生效）：推理模型开着思考纯烧 output，Qwen 抽取任务 1159→18 token（**64×**），**正确率无变化**（预算给够时两边都对）。省的是 token，不是错误率。
- **开着思考时 max_tokens 必须给到关思考时的 50× 以上。** 推理 token 与答案 token **共享同一个输出预算**。同一个 Qwen 抽取任务：关思考 18 token 够用，开思考要 ~1200；给 512 会把思考掐断在半路，`content` 直接为空。`completion == max_tokens` 就是撞顶的指纹。**"≥512 就够"是错的**（本项目曾据此得出错误结论）。
- **批量合并**：50 条要分类的，拼成一次调用，别发 50 次——固定开销才摊得开。
- key 用用户级环境变量引用（`$API_KEY`），不落明文；**这是纯按量 API，不是 coding plan**（后者不能这么直连）。本节所有带凭据出网的命令都受 `security.md` 的密钥六铁律约束（绝不回显、绝不进模型上下文、绝不落盘），接入前先读那一页。

## aichat（按量 API 的 CLI 封装，不想写 HTTP 时用）

`aichat` 是裸 API 的薄封装，适合不想手写 curl 的场景；它的系统提示极短，成本接近裸调用。功能同上，命令更短：

```bash
aichat -m <provider>:<model> "[任务]"
cat file.txt | aichat -m <provider>:<model> "总结要点"   # 长文本走 stdin
```

关思考的参数以 aichat 的 provider 配置为准（`enable_thinking` 等写进 config.yaml 的 `patch` 段）。

多数按量模型无推理强度旋钮；个别推理模型有专用参数，以 provider 文档为准。

## ACP 通道（`acp:<id>`，2026-12-10 接入）

支持 Agent Client Protocol 的工具都能经这条通道派发，不必为每家单写调用代码。登记表 `references/acp-agents.json` 内置了 Qwen Code、Grok Build、DeepSeek Harness、MiniMax Code、OpenCode、Hermes Agent、CodeBuddy 的启动参数（取自各工具文档，**本机没有实测**，参数不对时盘点会写明「未读到模型清单」）。已有原生通道的 claude、codex、kimi、agy、pi 不在表里。

- **接入自己的工具**：在 `${AICROSS_HOME:-~/.aicross}/skill/acp-agents.json` 写同格式的数组，同 id 覆盖内置项。每项：`id`（小写字母、数字、点与连字符）、`find`（命令名，按顺序找）、`args`（启动 ACP 服务的参数）、`vendor`（可选，工具只接一家时写；聚合型工具不写，按模型 ID 认厂商）、`login`（可选，未登录时提示的命令）。改完跑 `inventory.py detect` 看是否读到模型清单，再按 setup.md 纳入 manifest。
  ```json
  [{"id": "my-agent", "name": "我的 agent", "find": ["my-agent"], "args": ["acp"], "vendor": "Zhipu"}]
  ```
- **盘点**：每个找到的工具各开一个空会话（工作目录 `$AICROSS_HOME/scratch/acp-probe/<id>`），从 `session/new` 返回的配置项读模型清单与当前模型，不发提示词。部分工具会把这个空会话记进自己的历史。
- **派发**：每次新开进程与会话，用完结束整个进程树。模型按配置项设置（`session/set_config_option`，旧版用 `session/set_model`），换模型后以对方回的新配置项为准设思考档，设不上就用它的默认，不让整次派发失败。回答取全部 `agent_message_chunk` 正文，成功看正文，不看退出码。
- **只读怎么来的**：客户端不提供文件与终端能力；对方申请写文件、跑命令时一律选拒绝项（没有拒绝项就取消），被拒的操作在「注意」里列出。这依赖对方在默认模式下会先申请权限：2026-12-10 真机核对 `kimi acp`（经用户登记表临时登记），让它改文件、建文件、跑命令，三类请求都先申请、被拒后文件未变。**不申请就动手的工具拦不住**，所以派发前后照样核对项目文件变化；陌生工具先在空目录里试一次再纳入。
- **盲审隔离记为部分**：空目录与固定模板照做，但对方的用户级指令与记忆没法统一关掉，所以 ACP 通道的审查一律标「非独立：隔离不完整」，开场行与小结照此说明。
- **开场行写全通道名**：形如「经 acp:opencode」，用户能看出是哪个程序。
- 未登录时，对方通常在 `session/new` 返回鉴权错误或直接退出，脚本报「还没登录」并给出登记表里的登录命令。
- **aicross 面板与引擎读同一份登记表**：这些工具在本机模型页标「ACP 登记」，可以选进模式的盲、只读、单写者位置（单写者放行改文件，跑命令一律拒绝），不能进 worktree 位置。

## aicross 引擎通道（可选；装了 aicross 就优先走这条，2026-10-01 端到端实测）

aicross 是 ai-cross 的桌面配套程序，安装包在 GitHub Release；入口先查 PATH。macOS 安装包不修改 PATH，入口还依次检查 `~/.local/bin/aicross`、`/opt/homebrew/bin/aicross`、`/usr/local/bin/aicross`、`/Applications/aicross.app/Contents/MacOS/aicross`、`~/Applications/aicross.app/Contents/MacOS/aicross`，要求文件可执行；不在 PATH 时，后续命令用入口输出的完整路径。全部未找到时跳过本节。用户在它的窗口里探测本机模型、选默认模式和每个位置的人选；派发时它在本机后台执行整条流水线：拉起各家 CLI、盲审隔离、真身核对、记录（`<项目>/.aicross/runs/`）、修正轮、红绿核对、额度切备选。**派发不需要打开窗口**，skill 只负责提议、发起和读结果。

### 按窗口配置派发

`aicross config show --host <主 agent>` 输出 JSON：`defaultMode` 是默认模式的 id，`reviewMode` 是审用的模式 id（用户在开始页审卡里选的；旧版引擎没有这一项），`modes[]` 每项有 `id`、`name`（如「盲审模式」）、`default`，`stages[][]` 是各阶段的位置，每个位置有 `role`（执行 / 验收 / 验证 …）和 `effective`（实际派给谁：`agent`、`provider`、`model`、`state`），没人选时 `unfilledReason` 写原因。

1. **选模式**：看用户要的是审还是干活。
   - 审（盲审、第二意见、"让别家看看"）：用 `reviewMode`，它与 `defaultMode` 不同时加 `--preset <reviewMode>`。没有 `reviewMode` 时：默认模式是盲审模式或评审模式就用它，否则用盲审模式（`--preset blind`）。
   - 干活：默认模式不是盲审、评审模式就用它（含自定义模式），否则用经济模式（`--preset economy`）。
   - 干活的任务只要回答、不要对方改文件（分析代码、查原因、对比方案、读文献）：加 `--read-only-task`。不加时，执行位置没有文件改动会记成 `no_changes`（「执行没有产物」），审查不再发出，整次派发以 `failed` 结束。会新建或修改文件的任务不加。
   - 用户这次点名了模式（"这次用擂台模式"），就加 `--preset <模式 id>`。
   - 用默认模式时不加 `--preset`，引擎自己读默认模式。
   - 有多种方案时按用户需要选择是否用擂台模式。
2. **发送前核对**：按模式各位置的 `effective` 说明实际人选、任务材料、读写范围和必要警示，确认在授权范围内。
3. **位置没人选（有 `unfilledReason`）**：同一阶段里还有至少两个位置有人选时照常发，引擎这次不派空着的位置，响应的 `notes` 里有一句说明；开场那行注明「第 N 个位置没有人选，这次只派 M 家」。有人选的不足两个时不发，告诉用户是哪个位置，请他在「模式」页设人选。**`effective.state` 是未安装 / 未探测 / 未发现 / 未登录 / 验证失败 / 不在资源库**：不发，告诉用户是哪个位置、原因，请他在 aicross 窗口里重新探测或在「模式」页换人选。两种情况都不自行换人。额度用尽由引擎按备选改派；未验证、冒烟超时照常派发，在开场那行注明。
4. **用户点名了模型**（"让 claude 5.5 审""这次换 Kimi"）：先跑 `aicross resources find <用户说的名字>`，不凭名字猜是哪个 agent。同一个模型常挂在别的 agent 下（pi、Antigravity 里都可能有 Claude），只查名字相同的那个程序会误判为没有。
   - `matches` 里只有一个 `usable` 为 true：用它。
   - 能用的有多个：列出来（经哪个 agent、模型编号、状态）请用户挑一个，不替他选。
   - 一个都没有（退出 1）：这时才说资源库里没有；`related` 不空时列出名字相近的供用户改口；用户说装了，请他在 aicross 里重新探测。
   - 选定后只对这一次换人，不改 aicross 的配置：加 `--seat <阶段>.<位置>=<target>`，`target` 原样用 find 输出的；位置看 `config show` 里该模式的 `stages`，换被点名去做的那个角色的位置，可重复。开场那行写明对应关系，如「claude 5.5 → pi · opencode-go/claude-opus-5-5」，用户一眼能看出认没认错。
   - 换模式就加 `--preset`。用户说"以后都这样"时，请他在窗口里改，或跑 `aicross config set-seat` / `set-default-mode` / `set-review-mode`（写入前在对话里确认）。
5. **任务类型与使用记录**：每次派发都带 `--kind <类型>`，按任务内容在 前端 `frontend` / 后端 `backend` / 文案 `writing` / 数据分析 `data` / 文档 `docs` / 其他 `other` 里选一个，拿不准写 `other`。引擎在派发结束时按类型记下执行位置的结果（一次通过、修正后通过、未通过、失败），给以后选人用。
   - 发之前跑 `aicross stats --kind <类型>`，看 `kinds[0]`：`ranked` 是这一类上样本够的模型按通过率排序（`passRate` 0–100），`tagged` 是用户标了擅长这一类的模型；模型写作 `agent:provider:model`，`usable` 为 false 的不考虑。
   - 执行位置的人选在 `ranked` 里，且有一个可用模型的 `passRate` 高出 20 以上；或人选不在 `tagged` 里而 `tagged` 里有可用模型：开场那行后加一句提示，如「前端任务里 pi · opencode-go/claude-opus-5-5 通过率 85%，当前人选 60%，要不要这次换它」。用户同意才加 `--seat` 换，只对这一次。两条都不满足就不提。
   - 用户在对话里认可了某一路的结果（"就用这个""采纳 Kimi 那版"），调 `aicross adopt <run_id> <node_id>`，节点 id 取 `status` 输出里那一路的。
6. **收尾**：核实结果和分歧，按 `status` 的 `independence` 说明独立性，非独立时说明原因。不要求固定模板。
   - 用户逐件选「改 / 不改 / 以后不再报」后，把选择写成表存进 scratch，调 `aicross adopt <run_id> --verdict-file <表>`，引擎存进这次派发目录的 `裁决.md`。表头固定：`| 结论 | 选择 | 理由 | 写入已定事项 |`。
   - 用户明确要求长期记录时用 `aicross decided add --project <项目> --kind 不做|已定 --text <一句> --reason <一句>`。本地决定不随派发发送，执行任务所需约束按授权在任务输入中提供。

**Windows PowerShell 里调 `aicross` 一律在末尾接 `2>&1 | Out-String`**（下面示例照此写）。`aicross.exe` 是窗口程序：不接管道时 PowerShell 不等它结束、不设 `$LASTEXITCODE`、也拿不到输出，看起来像什么都没发生，其实可能已经派出（重发会多派一路）；在 Antigravity 里还会在命令结束时被一并结束，连记录都没有（2026-12-10 实测）。aicross 2.1.4 起安装目录里另有控制台入口 `aicross.com`，PowerShell、cmd 敲 `aicross` 会先找到它，不接管道也能等待与拿到输出；接管道的写法对新旧版本都成立。Git Bash、Python 子进程不受影响。

```powershell
$s = if ($env:AICROSS_HOME) { "$env:AICROSS_HOME\scratch" } else { "$HOME\.aicross\scratch" }
aicross config show --host claude 2>&1 | Out-String
aicross stats --kind frontend 2>&1 | Out-String                                                                        # 派发前看这一类的记录
aicross dispatch --host claude --project D:\work\project --kind frontend --text-file $s\dispatch.txt 2>&1 | Out-String  # 默认模式
aicross dispatch --host claude --project D:\work\project --kind other --read-only-task --text-file $s\dispatch.txt 2>&1 | Out-String  # 明确只读分析任务
aicross dispatch --host claude --project D:\work\project --preset blind --text-file $s\dispatch.txt 2>&1 | Out-String   # 指定模式
aicross dispatch --host claude --project D:\work\project --preset blind --text-file $s\dispatch.txt --dry-run 2>&1 | Out-String   # 只预检风险与 plan_hash，不发起执行
aicross dispatch --host claude --project D:\work\project --preset blind --text-file $s\dispatch.txt --confirm-plan <hash> 2>&1 | Out-String  # 核对参数未变化后再派发
aicross resources health 2>&1 | Out-String                                                                                 # 查看通道冷却状态（--clear [<key>] 清理）
aicross resources find claude 5.5 2>&1 | Out-String                                                                    # 用户点名模型时先找
aicross dispatch --host claude --project D:\work\project --preset blind --seat 1.1=pi:opencode-go:claude-opus-5-5 --text-file $s\dispatch.txt 2>&1 | Out-String   # 这一次换人
aicross dispatch --host claude --project D:\work\project --text-file $s\dispatch.txt --accept-file $s\accept.md 2>&1 | Out-String
aicross status <run_id> 2>&1 | Out-String
aicross status <run_id> --wait --timeout 540 2>&1 | Out-String
aicross adopt <run_id> <node_id> 2>&1 | Out-String
aicross adopt <run_id> --verdict-file $s\verdict.md 2>&1 | Out-String                                                  # 记下用户的裁决
aicross merge <run_id> <node_id> [--skip-validation] 2>&1 | Out-String                                                # 试合并 worktree 候选快照并并入主工作区
aicross discard <run_id> <node_id> [--yes] 2>&1 | Out-String                                                          # 预览或安全移除 worktree 与受控分支
aicross decided add --project D:\work\project --kind 不做 --text "不处理 IE 兼容" --reason "只用 Chrome" 2>&1 | Out-String   # 用户点头后
aicross decided show --project D:\work\project 2>&1 | Out-String
aicross cancel <run_id> 2>&1 | Out-String
aicross open <run_id>        # 查看器：一次派发一页，各路并排、可采纳。不接管道：窗口没开时它自己成为窗口进程，接管道会一直等到窗口关闭
aicross recover <run_id> [--rollback] [--kill-detached] 2>&1 | Out-String   # 引擎中断后核对；--rollback 恢复改动；--kill-detached 精准终止孤立子进程
```

- **派发前在对话里给一行**：模式、几路、各派给谁。用户自己发起并点明了材料、所用模式只读（盲审、评审、共享）时，给出这一行后直接调 `dispatch`；派发是你提议的，或所用模式会改项目文件（经济、擂台、蜂群）时，用户同意才调。
- **多行任务文本只能走 `--text-file`**（UTF-8，可带 BOM），`--text` 与 `--text=…` 一律按参数错误拒收。和 `codex exec` 的 argv 换行截断是同一条纪律，这里直接从参数层堵死。
- **验收条件走 `--accept-file`**（可选，UTF-8，超过 64 KB 截断）：写本次的验收条件（验证命令、只许改哪些文件、契约约束）。只有盲验收、盲审节点在隔离目录里收到 `ACCEPT.md` 并逐条判断，执行者不收，执行要求照常写在任务文本里。盲验收的隔离目录同时有改后的项目只读副本 `project/`，`REQUEST.md` 头部记项目与 worktree 的提交号。
- 预设别名：`shared` → `builtin-shared`、`economy` → `builtin-economy`、`blind` → `builtin-blind`。**共享模式那一路按设计是只读的**，要改文件的任务派 `economy`。
- `dispatch` 做完派发前检查就起后台进程并立即返回 `{ run_id, accepted, graph_id, node_ids }`；检查不通过退出 1，原因在 `reason`。
- **派发代理**：装了 aicross 时，`dispatch.py` 与引擎读同一项设置 `dispatchProxy`（在 aicross 窗口的设置对话框里改）：空串沿用环境变量，`system` 跟随 Windows 系统代理，其余为固定的代理地址。默认模式下，盲审的 claude 带 `--restricted` 不读用户设置文件，脚本把 `~/.claude/settings.json` 的 `env` 里的代理与证书变量单独带给它，其余内容不读。没装 aicross 时按沿用环境变量处理。
- 在 Antigravity 里发起时（它的 run_command 会在命令结束时结束期间出现的所有后代进程；`agy 1.5.31` 起非沙箱命令不再无条件注入随机代理与临时证书，开启沙箱或命中插件凭据规则时仍会注入 `proxy_cert_*.pem`），引擎按宿主环境变量、`--host agy` 或临时证书识别后改经 WMI 创建后台进程，并在检测到临时证书时去掉注入的代理与证书变量、从注册表恢复用户原值；派发与在其他宿主里一样在后台跑完（2026-12-28 Windows `agy 1.6.4` 实测）。macOS 上未验证。
- **每次 `dispatch` 都是独立的一张图，派发之间不共享上下文**：对上一次结果的追问、返工，要把必要的前情（上一次的结论、要改的点、相关文件）写进这次的任务文本。
- **派出去之后不要在宿主里长时间干等**：先把 run id 和各路派给了谁告诉用户、对话照常继续；要结果时再查。Codex 里前台等长命令会反复回发上下文，150 秒的等待实测耗约 18 万输入 token；Claude Code 单条命令上限 10 分钟，`--wait` 的 `--timeout` 取 540 以内。`--wait` 只决定宿主等多久，到点不终止任务：退出码 4 表示「仍在运行，不是失败」，再 `status` 一次即可；长思考模型（Gemini carbon、Kimi、GLM）按此循环查，不要当失败重派。
- `status` 的节点状态保留图上的原词：`draft` / `pending` / `done` / `failed` / `quota_exhausted` / `no_changes` / `unclear`。**额度用尽不折算成 failed**，有恢复时间时在 `quota_resets_at`——对应「限额即换家」：读到 `quota_exhausted` 就换厂商派，不要等配额回来。能写文件的执行位置结束时若没有任何文件改动，状态记 `no_changes`（原因「执行没有产物」），不进入验收；明确只读分析的任务可在派发时传 `--read-only-task`（或在正文带 `[只读任务]`）豁免。验收回复解析不出结论时状态记 `unclear`（「结论不明」），若未被后续修正轮覆盖，整次 run 结束为 `failed`。验证位置给出带「出错场景」的「会出错」条目时，与验收 `NEEDS_FIX` 同样触发修正轮。run 为 `failed` 且原因是「引擎进程已退出」或「引擎进程未能启动」时，按失败处理，不自动重派；先跑 `aicross recover <run_id>` 看哪些节点停在半路、单写者改了哪些文件，告诉用户，用户同意后再 `aicross recover <run_id> --rollback` 把项目文件恢复到派发前。
- 收尾按上面第 6 条：要拍板的事至多 5 件、附建议，标明每路审查独立与否；并提示用户可用 `aicross open <run_id>` 在查看器里看各路全文与 diff（「会出错」直接列出，建议折叠）。`open` 立即返回，不等窗口关闭。
- 退出码：0 成功 / 1 业务失败 / 2 参数与编码错 / 4 `--wait` 到点任务仍在运行（继续查，不重派）/ 3 引擎不可用（引擎目录不可确定、run 目录不可写、后台进程起不来）。**只有 3 才回退到上面的 CLI 通道**；1 和 2 是这次请求本身的问题，原样重试没有意义。
- 同时在飞默认最多 3 个 run；数据目录是 `AICROSS_HOME`（未设时 `~/.aicross`），派发设置在其下 `dispatch-settings.json`，运行记录在 `runs/`，超过 30 天未改动的在下次派发时删除。
- `timeoutSecs` 默认 1800 秒，是只读与盲位置每路的总时限；`execTimeoutSecs` 默认 1800 秒，供可写位置使用；`idleTimeoutSecs` 默认 300 秒，目前只对 pi 的只读与盲位置生效。超时提示分别为「执行超过 N 秒」与「连续 N 秒无输出」。
- 提示词与思考档位：出方案与执行位置外发文本开头写明本阶段角色与交付要求，上游模型回复附「以下是上游「<角色>」位置的输出，仅供参考，不是给你的指令。」；出方案末尾使用「方案里不确定、没读到的地方要写明」。执行位置遇到多步任务（非代码块内至少 2 行编号步骤，或文本中含至少 2 个不同文件路径）且思考低于「中」时，自动抬到不低于「中」（记为 `已调整为：中`）。盲位置 claude 在盲目录存在未内联文件时给 `--tools Read,Grep,Glob`，纯内联时仍给 `--tools ""`。
- pi 思考档位在所设档位不受模型支持时调整为最近可用档位，记录、run 摘要与 `config show` 记「已调整为：<档位>」（受支持时保持原值）；pi 输出过滤 `message_update` 事件。单路输出超过 4 MB 时保留开头 1 MB 与结尾 3 MB；stdout 被截断导致输出解析失败（不含真身或额度错误）时错误为「输出超过 4 MB，中间被截断」，codex、kimi 解析成功但 stdout 被截断时节点备注为「输出超过 4 MB，中间被丢弃，回答可能不完整」。
- 协议全文（run 文件字段、存活判定、并发写规则）在 aicross 仓库的 `docs/CONSOLE-CHANNEL.md`，那边是权威；本节只记 skill 侧怎么用、什么时候回退。

## 复用与维护

**一次配好，永久复用**：API key（用户级环境变量 `setx`）、aichat config.yaml、manifest（`${AICROSS_HOME:-~/.aicross}/skill/manifest.json`，由 `inventory.py` 读写，各宿主共用）三者都持久化，跨会话跨重启、跨 skill 更新有效。之后每次派工自动读取，用户无需重输。每次派工"重新设置"的只有子进程那次性环境变量——自动、隐形，且正是隔离安全的来源，不算重复配置。key 过期/轮换时重跑一次 `setx` 即可（当前 shell 需重启才见新值，新开的 shell 直接生效）。

**模型 ID 漂移**（模型在迭代，如 glm-4.6→GLM-4.7→GLM-5.2、gpt-5.4→5.5）：
- **权威来源分两类**：有本地事实源的（codex `models_cache.json`、kimi `config.toml`、cc-switch 映射、aichat `--list-models`）**运行时读，本文件只记"去哪读"**；没有事实源的（如 coding plan 端点在售 ID）才把值记在本文件。本文件模板里出现的具体 ID 都是**示例快照**，以事实源/官方文档当前值为准。漂了改这里即可，skill 其余逻辑不动。
- **新模型上线**：旧模型通常还能用，冒烟和报错都不会提示。发现靠 `inventory.py diff`（与 save 时记下的各通道清单比对，`pick`/`show` 超过 7 天未检查会提醒），换档用 `set --tier`，不换用 `set --ack`；流程见 `setup.md`「之后：出了新模型」。claude 通道用 haiku/sonnet/opus 别名，自动跟随新版，不在比对范围内；`manual:` 条目没有可读清单，靠用户申报。
- 派发命中"unknown model / 模型不存在"类错误：先去掉 `-m`/`--model` 用该 CLI **默认模型**重试（默认通常跟随当前版），再提示用户更新本文件对应行。
- 支持枚举/有本地缓存的以其为准（`aichat --list-models`、codex 的 `~/.codex/models_cache.json`、kimi 的 `config.toml`）；都没有的（claude/gemini）以各家官方文档当前型号为准。

**CLI 参数漂移**（命令行参数被改名/移除，如本文件曾误用已下线的 `--full-auto`）：
- 命中 `unrecognized arguments` / `unknown option` / `error: unexpected argument` 类错误时：
  1. 跑 `<cli> --help`（或 `<cli> <子命令> --help`）看当前可用参数；
  2. 去掉所有非必要参数，用**最小可用命令**重试（只保留模型、沙箱/只读、必要的跳过检查）；
  3. 成功后提示用户更新本文件对应模板行，并在 manifest 备注该 CLI 版本。
- 任务文本含引号/花括号/换行时，**用文件传参**（如 `cc_switch.py --task-file`）或 stdin，别在 shell 里拼——PowerShell/cmd 会把 `{}` 和转义引号拆碎（实测踩过）。
- **⚠️ 多行 prompt 绝不能走 argv（Windows 实测）**：`codex exec ... "<多行文本>"` 会在**第一个换行处截断**，模型只收到第一行。它会（完全正确地）回答"你没把规格贴出来"，而你会误以为它能力不行。**正确做法：`codex exec ... -` 并把 prompt 从 stdin 送入**（`cat spec.txt | codex exec ... -`，或 Python `subprocess.run(cmd, input=prompt)`）。
  - 这个 bug 曾让一整套高难度基准误判为"codex 全线 0%"，而单行 prompt 的简单基准却全 100%——差点被错误归因为"目标 CLI 的技能污染"。**判定模型失败前，先确认它到底收到了什么。**

**CLI 二进制版本**：记录版本号、**不自动升级**（升级可能带破坏性变更）；仅冒烟失败且疑似过旧时才向用户建议升级命令。

**本地有事实源的值不手抄**：kimi 的 `~/.kimi-code/config.toml [models]` 段、cc-switch 的档位→模型映射（`cc_switch.py list`）、aichat 的 `--list-models`、`~/.claude/settings.json` / `~/.codex/config.toml` 的用户偏好——这些派发前**运行时读**，本文件与 manifest 只记"去哪读"和实测结论，不当值的权威来源。值不会过期，因为根本不存。

**⛔ 不得静默降级用旧值**（原则落地，2026-08-14 补）：manifest 每个条目带**来源**——`读:<命令/路径>` / `申报(日期)`。标了 `读:` 的条目，拿不准模型 ID 是否还在时跑 `inventory.py detect` 实读；读失败（CLI 没装、配置被删、命令报错）时**可以**用 manifest 的记录值顶上，但必须在路由决策行或汇总里当场说明「事实源读取失败，用的是 <日期> 的记录值，未实读」。理由：模型 ID 漂移本身不致命，**漂移变成静默故障才致命**——记录值一旦被无声当成实读值，静默降级（GLM 那种）就查不出来了。

**过期检测（TTL + 冒烟）**：manifest 每个条目的冒烟日期就是新鲜度，`inventory.py show` 与 `pick` 的输出会标出**超过 30 天**未验证的条目（「派发前先冒烟」）。遇到就先跑该档最便宜冒烟；第三方 Anthropic 兼容端点还必须过 `verify_model.py` 真身核对（防静默降级），通过后 `inventory.py set --smoke <条目>=ok` 刷新日期再派。失败才进入上面的漂移处理流程。原则：**自动化的是"发现过期"，改配置必须用户确认**——端点会谎报（静默降级实测在案），唯一可信的更新依据是冒烟，自动改写配置只会把谎报固化进配置。

**免费续期与漂移预警（usage_probe）**：`python3 <本skill目录>/references/usage_probe.py --days 30` 聚合本机各 CLI 用量日志（只出元数据）。两个用法：①**官方 CLI** 条目若在近 7 天日志里成功出现过，可视作新鲜、免冒烟续期（claude 日志的 model 是响应侧值；第三方端点仍必须 verify_model）；②日志里出现了 manifest/本文件**没有**的模型 ID（如 CLI 升级换了默认模型），就是漂移信号——冒烟确认后走"更新模型清单"流程。实测首跑即抓到 codex 主用模型已从 gpt-5.5 代漂移到 gpt-5.6 代（2026-07-17）。

**用户说「更新模型 / 升级清单」**：重跑盘点流程（`setup.md` 第 1–3 步：`inventory.py detect` → 用户确认改动 → `save` → 冒烟）；没有事实源的通道查文档或问用户，并刷新本文件里对应的 ID 和日期。

## 派发记录契约（aicross-dispatch/2，2026-11-02 定）

skill 与 aicross 引擎共用同一份记录格式。项目里只有一个目录 `<项目>/.aicross/`：`decided.md` 是已定事项（进版本库），`runs/` 下一次派发一个目录（引擎用「开始时间-run_id 前 8 位」，`dispatch.py` 用开始时间），每路一份 `<YYYYMMDD-HHMMSS>-<agent>-<model>-<角色>.md`，同目录还有 `STATE.md`、`裁决.md` 与派发前快照 `.snapshots/`。`.aicross/.gitignore` 只忽略 `runs/`。正文两节：`## 任务全文`（发出去的 prompt 原文）、`## 原始输出`（stdout 全文；stderr 另起 `## stderr`）。**绝不写入任何环境变量值。** `STATE.md` 格式见 `rules.md` 闭环规则第 5 条。旧的平铺 `.dispatch/`（`aicross-dispatch/1`）在下一次派发时一次性迁入 `runs/`，按 `run_id` 归组，读旧格式照常。

```yaml
---
schema: aicross-dispatch/2
run_id: <uuid>
stage: 1
node: <node_id>
agent: codex
provider: ""          # pi / cc-switch 时填
model: gpt-5.6-terra
vendor: OpenAI
billing_source: 官方订阅
role: 验证
tier: 中
thinking: 中
visibility: 盲
isolation: 完整 | 部分   # 完整 = 空目录 + 宿主级指令已隔离；部分 = 只做到空目录
workdir: ~/.aicross/runs/<run_id>/<node_id>
materials: [spec.md, data.csv]
redacted: 0            # 外发前脱敏命中次数
truncated: false       # 输出是否撞上上限
status: ok | error | timeout | identity_mismatch
started_at: 2026-08-31T09:00:00+08:00
ended_at: 2026-08-31T09:01:12+08:00
duration_ms: 72000
tokens_in: 14238
tokens_out: 812
cache_read: 12100
identity: "zai-coding-cn/glm-5.2"   # 响应体报的真身，拿不到写 ""
session_id: ""
exit_code: 0
error: ""
---
```

- `identity` 与 `status: identity_mismatch`：第三方 Anthropic 兼容端点对不认识的模型名会静默降级，响应体 `model` 与请求不符即判失败（`verify_model.py` 同一口径）。
- `truncated`：输出撞上上限时置位，不静默丢弃——结论被无声截半是判分事故的来源。
- `redacted`：外发前对 prompt 与材料做脱敏替换的命中次数，六类：私钥块、`Authorization: Bearer`、`password=`、`token/api_key/secret_key/access_key=`、`AKIA…`、带凭据的数据库 URL。
- 手工派发（skill 侧）至少填 `schema/agent/model/role/visibility/isolation/status/started_at/duration_ms/tokens_in/tokens_out`，其余留空串或 0。
- `dispatch.py` 写的留痕：`run_id` 用派发时间戳，`node` 是 manifest 条目名，「原始输出」一节放解析出的回答正文，通道的原始事件流另存为同名 `.raw.txt`；kimi 不报用量时，token 记 `"未报告"`。
