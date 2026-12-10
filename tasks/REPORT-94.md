# REPORT-94 在 Antigravity 里发起派发时，后台引擎不被结束、不走临时代理

## 先看这几条

- 只在 Windows 11、agy 1.5.27 上验证过。macOS、Linux 上的 agy 会不会注入代理、会不会结束后代进程都没测：引擎那边的代码在非 Windows 系统上只做环境变量清理，并且拿不到用户原值，所以只删不恢复。
- skill 的同步派发（`dispatch.py` 在 agy 里直接跑）没有做真机测试，环境清理只有单元测试覆盖。
- `cargo test`：837 项通过，1 项失败。失败的是 `reset_acp_fallback_builds_full_context_invocation_without_resume_flags`，原因是本机 kimi 改由 `.cmd` 启动，与本期无关（见 REPORT-93）。
- 识别依据是证书文件名 `proxy_cert_*.pem`。agy 以后改了文件名就认不出来，需要跟着改。

## 查到的原因

在 agy 里用 run_command 跑探针（2026-12-10，agy 1.5.27，`--dangerously-skip-permissions`）：

- 命令进程不在作业对象里（`IsProcessInJob` 为假），环境里 `HTTP_PROXY`/`HTTPS_PROXY` 是 `http://127.0.0.1:56648`，`NODE_EXTRA_CA_CERTS`、`SSL_CERT_FILE`、`npm_config_cafile` 指向 `proxy_cert_2498921820.pem`。`ALL_PROXY` 保持用户原值 7890。
- 三种后台进程在 agy 退出后几秒内都被结束了：直接以 `DETACHED_PROCESS` 拉起、加 `CREATE_BREAKAWAY_FROM_JOB`、经中间进程转一手（中间进程先退出）。由此判断，agy 会结束命令期间出现过的所有后代进程。
- 经 WMI `Win32_Process.Create` 创建的进程存活（父进程是 WMI 服务）。
- Windows 环境变量不分大小写，注入的 `http_proxy` 覆盖的就是用户注册表里的 `HTTP_PROXY=http://127.0.0.1:7890`。

## 改了什么

1. `src/startup_env.rs`：`prepare()` 里新增注入识别与清理，判据和恢复规则见 TASK-94。代理变量只改回环地址上、与原值不同的那个，用户自己的 127.0.0.1:7890 不动。识别出注入时打标记，由 `host_reaps_descendants()` 读取。
2. `src/engine/mod.rs`：`spawn_detached` 在识别出注入时改经 WMI 创建后台引擎。做法是调 Windows PowerShell 的 `Invoke-CimMethod Win32_Process Create`，把本进程完整环境（已清理）传过去，因为 WMI 的环境变量是整体替换；没有注入时启动方式不变。
3. skill：`inventory.child_env()` 做同样的清理（Windows 读 `winreg`），`dispatch.py` 的子进程、ACP 派发与探测都改用它。
4. `channels.md` 补了一句在 Antigravity 里发起时的行为。

## 怎么验证的

- `cargo test startup_env`：5 项通过。新增 3 项：注入时恢复用户代理并删掉临时证书；没有临时证书时一律不动；恢复用户原有证书值、保留非回环代理。
- `python -m unittest discover -s skills/ai-cross/tests`：`OK (skipped=1)`，新增 2 项 `child_env` 用例，覆盖 Windows 上小写变量名 `npm_config_cafile`。
- `cargo test`：结果见上。
- 真机：在 agy 里用 `target/debug/aicross.exe dispatch --host agy --preset shared --read-only-task` 发起一次派发（run 78c25fc9）。agy 退出后，引擎继续运行并跑完，状态 `done`，codex gpt-5.6-luna 的回答是「1 加 1 等于 2」。codex 走 wss，原先会被临时代理打断。改动前同样从 agy 发起的两次派发，引擎都在 14–15 秒内被结束。

## 没做什么

- 没有从系统代理设置（Internet Settings）合成代理变量：不在 agy 里时，各家 CLI 本来也不读它，补上反而会改变行为。
- 经 WMI 创建要额外起一次 powershell.exe，派发受理慢一两秒；只在识别出注入时才走这条路。
