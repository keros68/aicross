# TASK-104 Antigravity 未注入临时证书时后台引擎仍经 WMI 脱离

## 背景

`agy 1.5.31` 修复了非沙箱命令无条件启动本地插件凭据代理并注入随机端口 `HTTP_PROXY`/`HTTPS_PROXY` 与 `proxy_cert_*.pem` 的问题；在 `agy 1.6.4` 非沙箱会话中实测，9 个证书变量均不再注入，用户代理保持原值。但 `agy` 的 `run_command` 在命令返回时仍会结束命令期间出现的所有后代进程。原先 `TASK-94` 仅以 `proxy_cert_*.pem` 作为识别依据，导致在 `agy 1.6.4` 里单独跑 `aicross dispatch --host agy` 返回后，后台引擎被宿主清退，报「引擎进程已退出」。此外 `agy 1.6.1` 在实际启用沙箱或凭据代理的 Windows 命令上新增经 `GIT_CONFIG_PARAMETERS` 传递临时代理 CA 设置。

## 要做

1. `src/startup_env.rs`：将「识别后代进程会被宿主清退」与「清理临时代理证书注入」拆开。除检测到 `proxy_cert_*.pem` 外，检测到 Antigravity 宿主环境变量（`ANTIGRAVITY_AGENT`、`ANTIGRAVITY_CONVERSATION_ID`、`ANTIGRAVITY_TRAJECTORY_ID`、`ANTIGRAVITY_LS_VERSION` 非空且非 `0`/`false`）时同样标记 `host_reaps_descendants() = true`；无 `proxy_cert_*.pem` 时不动代理与证书环境变量。检测到 `proxy_cert_*.pem` 且 `GIT_CONFIG_PARAMETERS` 含 `proxy_cert_` 时一并恢复注册表原值或移除。
2. `src/engine/mod.rs`：`start_dispatch` 在显式传入 `--host agy` / `--host antigravity` 时同样走 WMI 创建后台引擎，不依赖宿主环境变量名。
3. `skills/ai-cross`：`inventory.child_env()` 检测到 `proxy_cert_*.pem` 时同步清理含 `proxy_cert_` 的 `GIT_CONFIG_PARAMETERS`；更新 `channels.md` 说明并同步 `skill-bundle/ai-cross`。

## 不做

- 不改动非 Antigravity 宿主下的直接子进程启动路径。
- 未检测到 `proxy_cert_*.pem` 时不改动任何代理或证书环境变量。

## 验证

- `cargo test`、`python -m unittest discover -s skills/ai-cross/tests`
- 真机：在 `agy 1.6.4` 中分两条独立 `run_command` 先发起 `aicross dispatch --host agy` 并立即返回，再在下一条命令查 `status` 确认后台引擎未被结束并正常跑完。
