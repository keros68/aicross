# TASK-99 Windows 控制台入口：PowerShell 里调 aicross 能等待、拿到输出

## 背景

2026-12-10，Gemini 在 Antigravity 里实测，本会话也复现过：发布版 `aicross.exe` 是窗口程序（`windows_subsystem = "windows"`），命令行模式靠 `AttachConsole` 挂回控制台。在 PowerShell 里不接管道调用时：
- PowerShell 不等它结束，不设 `$LASTEXITCODE`，也拿不到输出；
- 在 Antigravity 里，命令结束时 aicross 还没建好后台引擎就被一并结束，连 run 记录都没有；
- 宿主看不到结果，以为没发出去再发一次，就多派了一路。

Codex、Antigravity，以及 Claude Code 的 PowerShell 工具都会走到这条路径。skill 的 `dispatch.py`（Python 子进程）与 Git Bash 不受影响。

## 要做

1. 新增控制台入口 `windows/console-shim`（只用标准库），装成安装目录里的 `aicross.com`。查找命令时 `.com` 先于 `.exe`，PowerShell、cmd 敲 `aicross` 会先找到它。它运行同目录的 `aicross.exe`，继承输入输出，等待结束并带回退出码。
   - 不带参数时只打开窗口，不等。
   - `open` 最多等 3 秒。这两种情况不把标准输出交给窗口进程，以免占着调用方的管道。
2. 打包：`tauri.windows.conf.json` 的 `beforeBuildCommand` 先编入口，放到 `windows/bin/aicross.com`。NSIS 钩子安装时复制、卸载时删除；WiX 片段 `console.wxs` 装进 MSI。PATH 不变，升级不产生新的 PATH 项。
3. skill `channels.md`：PowerShell 示例统一接 `2>&1 | Out-String`，`open` 不接，并写明原因；这样对旧版本也成立。

## 验证

- 入口的单元测试。
- 临时目录实测：不接管道时 `aicross.exe` 拿不到输出与退出码，`aicross.com` 都能拿到；接管道的 `open` 立即返回。
- 本机打 2.1.4 安装包，从已装的 2.1.3 升级；确认 `aicross.com` 装上、PATH 无重复项、PowerShell 不接管道能拿到输出；卸载后 `aicross.com` 被删除。
