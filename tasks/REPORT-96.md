# REPORT-96 派发代理：子进程的网络设置有保底

## 先看这几条

- 「跟随系统代理」只在 Windows 上做了；macOS、Linux 上选它不改环境变量。
- 真机测试中，「跟随系统代理」只测了开着的情况（本机系统代理就是 7890）。系统代理关着时，子进程会去掉代理变量走直连；这一条只有单元测试，没有改本机系统设置去实测。
- 「claude 盲审带上 settings.json 里的代理」只有单元测试。本机 `~/.claude/settings.json` 里没有代理项，真机上没有可带的东西。
- `cargo test`：846 项通过，1 项失败（`reset_acp_fallback_builds_full_context_invocation_without_resume_flags`）。失败原因是本机 kimi 由 `.cmd` 启动，改动前就存在。
- 只在 Windows 上编译和测试。

## 改了什么

1. `src/startup_env.rs`
   - 新增 `dispatchProxy` 的规范化与校验：空串、`system`，或代理地址；只写「主机:端口」时补 `http://`，认 http、https、socks5。
   - 读取 Windows 系统代理（`ProxyEnable`、`ProxyServer`；`ProxyServer` 有分协议写法时，优先 https、其次 http；只有 socks 或用了自动配置脚本时判断不了，环境变量不动）。
   - 按三种取值改本进程的代理变量。启动时在 TASK-94 的注入清理之后先记下原值；以后每次切换都先还原原值再改。
   - `claude_settings_network_env` 只从 claude 设置里取 6 个网络变量（大小写都认），跳过 agy 生成的临时证书，并且只在「跟随环境变量」时取。
2. `src/engine/mod.rs`：`EngineSettings` 加 `dispatch_proxy`，供界面读写。
3. `src/console_cli.rs`：`config set dispatchProxy` 会校验并规范化取值；保存后在当前进程里立即生效（窗口进程同样适用）。
4. `src/channels/mod.rs`：claude 带 `--restricted` 时，子进程额外带上 claude 设置里的网络变量。`src/resources.rs` 的冒烟也带上这些变量。
5. skill：`inventory.py` 新增 `dispatch_proxy_setting` / `apply_dispatch_proxy` / `claude_settings_network_env`，规则与引擎相同。`child_env` 会应用派发代理；`dispatch.py` 的 claude 盲审会带上网络变量。
6. 面板：设置对话框的「常用」组加「派发代理」，提供三个选项，选「指定地址」时出现输入框；地址不合法时不能保存（`settings-view.ts`、`SettingsDialog.tsx`、`tauri.ts`）。
7. 文档：`docs/MANUAL.md` 的设置说明与术语表；`docs/CONSOLE-CHANNEL.md` 的命令示例；skill `channels.md`。

## 怎么验证的

- `cargo test`：结果见上。新增的 `task96_*` 4 项全部通过：取值校验、系统代理字符串解析、三种取值的变量改动、只取 claude 设置里的网络变量。
- `python -m unittest discover -s skills/ai-cross/tests`：`OK (skipped=1)`，新增 3 项。
- `cd src-ui && npm run test`：285 项通过（新增 2 项）；`npm run build` 成功。
- 真机：在临时 `AICROSS_HOME` 里登记一个最小的 ACP 工具。它把收到的 `HTTPS_PROXY` 当作模型名报回来，再用 `aicross resources detect` 看引擎拉起的子进程实际拿到的值：
  - 空串得到 `http://127.0.0.1:7890`（来自注册表）；
  - `system` 得到 `http://127.0.0.1:7890`（来自系统代理）；
  - `127.0.0.1:7899` 得到 `http://127.0.0.1:7899`；
  - `aicross config set dispatchProxy 7899` 被拒，并提示正确格式。

## 没做什么

- 不改系统代理，也不改用户的环境变量。
- macOS 的系统代理读取。

## 交叉审查后的修正

codex（gpt-6.2-sol）静态审查 `b85152d`、`7b46630` 两个提交，报了 8 条「会出错」。逐条对照代码核实后，修了 7 条：

1. **ACP 登记 agent 的权限与真身核对改为启动时定下**（`AcpClient.registry`），会话进行中刷新登记表不再放宽权限。
2. **真身核对**：两边都带 provider 前缀时比较完整 ID。
3. **分组的模型选项**：展开到组内，探测与设模型都改用 `option_entries`。
4. **登记 id**：首字符必须是字母或数字，`.`、`..` 不再能让探测目录跑出 `acp-probe/`。
5. **代理地址校验**：引擎、面板、skill 三处一致；主机带冒号时只认方括号写法的 IPv6。
6. **`ALL_PROXY` 处理统一**：「指定地址」与系统代理开着时，两边都去掉 `ALL_PROXY`。
7. **「跟随系统代理」识别自动配置脚本（PAC）**：手动代理关着但有 PAC，或者手动代理只配了 socks 时，判断不了，环境变量不动，不再清掉代理走直连。

第二轮复审（同一模型）报 6 条，修了 3 条：配了 PAC 时不论手动代理开没开都按判断不了处理；引擎的 IPv6 方括号内容按与面板、skill 相同的字符范围校验；登记表身份改在启动进程前定下。未改 3 条：注册表值读不到按「从没配过、直连」处理（读失败在当前用户的配置项上基本不会发生）；首字符规则会丢弃旧的 `-local` 这类 id（功能未发布过，没有旧数据）；新旧代理混合（同下）。

未改的 1 条：窗口里保存设置的同时恰好有子进程启动，可能拿到新旧混合的代理。窗口只有几微秒，只影响那一次，已在 `apply_dispatch_proxy` 旁注明上限与升级条件。

另外删掉了 `tests/test_acp.py` 里重复的一份 `TestDispatchProxy`。

修正后：`cargo test` 846 项通过，仍是那 1 项 kimi 环境失败；Python `OK (skipped=1)`；前端 285 项通过，构建成功。
