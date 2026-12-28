# REPORT-104 Antigravity 未注入临时证书时后台引擎仍经 WMI 脱离

## 改了什么

- `src/startup_env.rs`：
  - 将「后代进程会被宿主清退」（`REAPING_HOST` / `host_reaps_descendants()`）与「临时代理证书注入清理」（`sandbox_proxy_fixes`）解耦。除 `CA_VARS` 命中 `proxy_cert_*.pem` 外，检测到 `ANTIGRAVITY_AGENT`、`ANTIGRAVITY_CONVERSATION_ID`、`ANTIGRAVITY_TRAJECTORY_ID`、`ANTIGRAVITY_LS_VERSION` 任一变量非空且不为 `0`/`false` 时，同样将 `REAPING_HOST` 置真；无 `proxy_cert_*.pem` 时不改动任何代理与证书变量。
  - 当 `CA_VARS` 命中 `proxy_cert_*.pem` 且 `GIT_CONFIG_PARAMETERS` 含 `proxy_cert_`（`agy 1.6.1+` Windows Schannel 沙箱/凭据代理新增注入项）时，一并恢复注册表原值或移除。
  - 新增单测 `reaping_host_detected_from_antigravity_env_without_temp_cert` 与 `agy_git_config_parameters_with_temp_cert_is_cleaned`。
- `src/engine/mod.rs`、`src/engine/tests.rs`：
  - 新增 `host_name_reaps_descendants(host)`，`start_dispatch` 在显式传入 `--host agy` / `--host antigravity` 时同样走 `spawn_via_wmi` 创建后台引擎；新增单测 `host_name_reaps_descendants_matches_agy_aliases`。
- `skills/ai-cross` 与 `skill-bundle/ai-cross`：
  - `inventory.child_env()` 在命中 `proxy_cert_*.pem` 时同步清理含 `proxy_cert_` 的 `GIT_CONFIG_PARAMETERS`，并在 `skills/ai-cross/tests/test_acp.py` 的 `TestChildEnv` 覆盖断言。
  - 更新 `skills/ai-cross/references/channels.md` 中 Antigravity 发起派发的行为说明，执行 `python scripts/sync-skill.py` 同步 `skill-bundle/ai-cross`。

## 验证

- `python scripts/sync-skill.py`：`已同步 23 个文件：D:\work\aicross\skills\ai-cross -> D:\work\aicross\skill-bundle\ai-cross`。
- `python -m unittest discover -s skills/ai-cross/tests`：`Ran 153 tests in 20.160s`、`OK (skipped=1)`。
- `cargo build`：0 警告通过。
- `cargo test`：`850 passed; 1 failed; 12 ignored; finished in 57.05s`（唯一失败项为 `dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags`，原因与 REPORT-94 / REPORT-102 相同：本机 kimi 为 `.cmd` 启动脚本，未改动基线同样失败）。
- 真机双命令脱离实测（Windows 11，`agy 1.6.4`，`--dangerously-skip-permissions`，9 个 `CA_VARS` 均未注入）：
  1. 第 1 条 `run_command` 在独立临时 `AICROSS_HOME` 下执行 `.\target\debug\aicross.exe dispatch --host agy --project <temp_proj> --preset shared --seat 1.1=pi:zai-coding-cn:glm-5.3-flash --read-only-task --text-file <prompt.txt>`，受理 `run_id = 242f9dc7-2c8d-441a-a312-056e1ba92f1e` 后命令立即退出返回；
  2. 第 2 条独立 `run_command` 执行 `.\target\debug\aicross.exe status 242f9dc7-2c8d-441a-a312-056e1ba92f1e --wait --timeout 90`，后台引擎进程 `PID 42856` 未被宿主结束，跑完返回 `"status": "done"`，节点输出 `"2"`。

## 没做 / 不确定

- 未覆盖更新本机正在运行的安装版 `C:\Users\keros68\AppData\Local\aicross\aicross.exe`（PID `3228`）；`PATH` 上的 `aicross` 需重新打包安装或替换编译产物后生效。
- `agy 1.6.1+` 开启 `--sandbox` 时注入的 `CURL_HOME` 因未观测到确切值格式，未纳入盲删范围；macOS / Linux 下的 `agy` 未验证。
