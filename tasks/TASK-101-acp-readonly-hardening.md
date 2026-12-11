# TASK-101 ACP 只读加固（agy strict、codex-acp 2.x、只读位置核对文件变化）

## 背景

`docs/research/FINDINGS-acp-readonly.md` 实测与 `COMPETITIVE-LANDSCAPE.md` 2026-12-11 节：

- agy 1.5.28 的 ACP 不读配置目录里的 `permissions` 规则；`toolPermission: "strict"` 生效；不加 strict 时系统 `%TEMP%` 下写文件不申请。工作区 `.agents/hooks.json`、`.agents/mcp_config.json` 不经询问执行（官方 issue #1449）。
- codex-acp 1.12.0 的 `read-only` 实际可写；2.x 是真正的只读沙箱，但被拒后以 `cancelled` 结束本轮，正文只剩开场白。
- 只读位置派发前后核对项目文件变化目前只对 kimi。

## 要做

1. agy ACP 配置目录的 settings.json 加 `"toolPermission": "strict"`；agy ACP 子进程的 `TEMP`/`TMP` 指到 `<AICROSS_HOME>/acp-tmp/<配置目录名>`。一次性命令行用的 `--settings` 不变。
2. 工作目录有 agy 钩子或 MCP 配置文件时，记录里提示一句（不阻止派发：一次性命令行同样会执行它们，阻止只会让派发失败）。
3. codex-acp 钉到 2.13.0；私有目录里装的版本与钉住的不同时按未安装报，下一次安装升级。
4. 本轮有拒绝且对方以 `cancelled` 结束时，即使有开场白也按「被拒后结束本轮」处理，允许回退。
5. 只读位置派发前后核对项目文件变化，从 kimi 扩到 agy、codex 与 ACP 登记的 agent。

## 完成条件

- 单元测试覆盖 1、2、3、4、5；`cargo test` 除本机环境导致的既有失败外全部通过。
- 真机：agy 只读经 aicross 的 ACP 通道请求写文件，得到「被拒后结束本轮」错误、文件未写、配置含 strict；agy strict 下读文件正常；codex-acp 2.13 只读下写与跑命令都先申请、被拒后未写。
