# TASK-96 派发代理：子进程的网络设置有保底

## 背景

aicross 拉起的各家命令行工具，联网全靠继承到的环境变量。这在以下几种情况下会连不上（2026-12-10 用户要求做一套保底，适用于所有用户）：

- 只开了 Clash 等工具的系统代理模式、没有设环境变量：命令行工具大多不读 Windows 系统代理，结果直连。
- 代理只写在 `~/.claude/settings.json` 的 `env` 里：盲审的 claude 带 `--restricted`，会忽略用户设置文件，拿不到代理（`claude --help` 原文：ignores user, project and local settings files）。
- 在 Antigravity 里发起：注入的临时代理由 TASK-94 去掉后，只能从注册表恢复；注册表里也没有时直连。

## 要做

1. 派发设置新增 `dispatchProxy`，三种取值：
   - 空串，「跟随环境变量」，默认：行为与现在相同。
   - `system`，「跟随系统代理」：每次 aicross 启动时读 Windows 系统代理（`HKCU\...\Internet Settings` 的 `ProxyEnable`、`ProxyServer`）。开着就把 `HTTP_PROXY`、`HTTPS_PROXY` 设成它，关着就去掉代理变量走直连。macOS、Linux 不支持，保持环境变量不变。
   - 代理地址（如 `http://127.0.0.1:7891`，只写 `主机:端口` 时补 `http://`），「指定地址」：`HTTP_PROXY`、`HTTPS_PROXY` 固定用它。
2. 生效范围：只改 aicross 进程自己的环境，它拉起的所有子进程（各家命令行、ACP 工具、探测、冒烟）都继承；不改系统设置，也不影响用户平时直接用的各家工具。这一步在 TASK-94 的注入清理之后执行。窗口里保存设置后当场生效，后台引擎每次派发都按最新设置启动。
3. 「跟随环境变量」下的保底：盲审的 claude 带 `--restricted` 时，从 `~/.claude/settings.json` 的 `env` 里只取网络相关的几项（`HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY` 及其小写写法、`NODE_EXTRA_CA_CERTS`、`SSL_CERT_FILE`），作为这个子进程的环境变量传入，其余内容不读、不传。选了另外两项时以 aicross 的设置为准，不取 claude 设置里的代理。
4. skill 的 `dispatch.py` 读同一份 `dispatch-settings.json`，规则相同。
5. 窗口设置对话框加「派发代理」：三个选项，选「指定地址」时出现输入框；命令行用 `aicross config set dispatchProxy <值>`。
6. 文档：`docs/MANUAL.md`、`docs/CONSOLE-CHANNEL.md`、skill `channels.md`。

## 不做

- 不改系统代理，不改用户的环境变量。
- macOS 的系统代理读取。
- 系统代理只配了 socks 的情况：读不出 http 代理时按没开处理，并在说明里写明。

## 验证

- 单元测试：系统代理字符串解析（`主机:端口`、`http=…;https=…`、只有 socks）；三种取值得到的变量改动；claude 设置里网络变量的提取；设置值的校验与规范化。
- 真机：本机系统代理就是 7890，选「跟随系统代理」后，派发的子进程拿到 `HTTPS_PROXY=http://127.0.0.1:7890`；选「指定地址」填一个别的端口，子进程拿到这个端口；改回默认，与改动前一致。
