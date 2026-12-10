# REPORT-95 引擎与面板接入 ACP 登记表里的 agent

## 先看这几条

- 登记表里 6 个工具（Qwen Code、Grok Build、DeepSeek Harness、MiniMax Code、OpenCode、Hermes Agent）本机都没装，探测结果是「未安装」。真机只用临时登记的 `kimi acp`（id `kimi-acp`）跑通；真实工具的启动参数是否正确，要等装了才知道。
- 单写者那次真机派发以 `failed`（执行没有产物）结束：任务要求运行 `python calc.py`，这个请求按规则被拒，验证位置据此要求修正，修正轮没有可改的，引擎按现有规则判失败。改文件这一步实际成功（`calc.py` 的减号改成了加号）。这是现有流水线的行为，与登记表无关；用户给这类 agent 派活时，任务里不要要求它跑命令。
- `cargo test`：842 项通过，1 项失败（`reset_acp_fallback_builds_full_context_invocation_without_resume_flags`），是本机 kimi 由 `.cmd` 启动造成的，改动前已存在。
- 只在 Windows 上编译和测试；macOS 没有跑。
- 登记表的重读不回收旧表，每次「刷新」泄漏几 KB，代码旁已注明。

## 改了什么

1. `src/agent_catalog.rs`
   - 新增 `AcpLaunch`、`ModelSource::AcpSession`，以及 `reload_registry` / `all_agents` / `is_acp_registry`。
   - 登记表来源：内置登记表 `include_str!` 自 `skill-bundle/ai-cross/references/acp-agents.json`，用户的那份是 `$AICROSS_HOME/skill/acp-agents.json`；同 id 时用户覆盖内置，与内置 agent 重名或格式不对的项跳过。
   - `find` 也查登记表。位置规则：接盲、只读、单写者，worktree 位置给出原因 `ACP_NO_WORKTREE_REASON`。
   - `resolve_program` 按登记表 `find` 里的命令名依次找。
2. `src/resources.rs`
   - 资源库里登记表来的 agent 记 `kind = "ACP 登记"`，从登记表删掉的不再列。
   - 探测开始时重读登记表；`detect_acp` 开空会话读模型清单，厂商按登记表的 `vendor`，读不到时照列并写明原因（未登录时附登录命令）。
   - 冒烟（`run_smoke_acp`）也走 ACP，对方不报告模型时在说明里注明。
3. `src/channels/acp.rs`
   - `supports` 认登记表里的 agent，`start_agent` 用登记表里的命令和参数启动。
   - 权限规则与 agy 单写者相同：读放行，单写者放行改文件，其余一律拒绝。
   - 新增错误类别 `Auth`、`IdentityMismatch`：真身只认对方会话报告的当前模型，与请求不符就报 `IdentityMismatch`；可回退的错误改按本轮失败报，因为没有一次性 CLI 可退。
   - 新增 `probe_models`。
4. `src/dispatch.rs`：登记表里的 agent 不看 `acpEnabled`，一律走 ACP；`IdentityMismatch` 记为 `identity_mismatch`。
5. `src/console_cli.rs`：资源输出加 `kind`；`set-path` 的可选清单包括登记表里的 agent。
6. 面板：本机模型页在名称旁标「ACP 登记」，涉及 `ResourcesPage.tsx`、`config-view.ts`、`tauri.ts`。
7. 文档：`docs/MANUAL.md` 的资源接入一节加一段说明，术语表加「agent 来源」；`docs/CONSOLE-CHANNEL.md` 的资源输出说明；skill `channels.md`「ACP 通道」加一句面板与引擎的行为。
8. 测试
   - 新增：登记表合并与重名跳过、内置登记表可解析、位置规则、单写者放行改文件而拒绝跑命令、只读拒绝改文件、真身取对方报告与不符时报错。`fixtures/acp/fake_server.py` 为此加了 `--report-model=`。
   - 修改：原先写死「九家」的 5 项用例改为「内置九家 + 登记表」。

## 怎么验证的

- `cargo test`：结果见上。新增用例 `task95_*` 5 项全部通过。
- `cd src-ui && npm run test`：25 个文件、283 项通过；`npm run build` 成功。
- `python -m unittest discover -s skills/ai-cross/tests`：`OK (skipped=1)`。
- 真机测试，临时 `AICROSS_HOME`，用户登记表里只有 `kimi-acp`：
  - `aicross resources detect` 共探测 16 个 agent。`kimi-acp` 可用，读到 6 个模型，厂商 Moonshot，`kind` 为「ACP 登记」；登记表里另 6 个为未安装。
  - `aicross resources smoke kimi-acp --model kimi-code/k3.1-pro` 通过，另一个模型 `kimi-code/k3.1-pro-highspeed` 也通过。
  - 盲审模式三个位置全换成 `kimi-acp`：run 结束为 `done`，三路都按新审查格式作答。
  - 经济模式四个位置全换成 `kimi-acp`：执行位置改了 `calc.py`，跑 `python calc.py` 的请求被拒；结局见上。

## 没做什么

- 没在面板里提供登记表编辑界面：用户改 JSON 文件后点「刷新」。
- 没让登记表里的 agent 进 worktree 位置。
- CodeBuddy 的登记项不进引擎：引擎已有它的命令行通道，以内置为准。skill 侧仍经 ACP 用它。
