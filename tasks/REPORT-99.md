# REPORT-99 Windows 控制台入口

## 改了什么

- `windows/console-shim`：控制台入口程序（只用标准库，release 约 210 KB），安装为 `aicross.com`。
  - 带子命令时运行同目录的 `aicross.exe`，继承输入输出，等待结束并带回退出码。
  - 不带参数时只打开窗口，不等。
  - `open` 最多等 3 秒，不交出标准输出，只接住错误输出并转述。
- 打包：
  - `tauri.windows.conf.json` 让 Windows 的 `beforeBuildCommand` 先运行 `scripts/build-console-shim.ps1`，产物放到 `windows/bin/aicross.com`（已加进 .gitignore）。
  - NSIS 钩子安装时复制、卸载时删除；WiX 片段 `windows/fragments/console.wxs` 装进 MSI。
  - PATH 不变。
- skill `channels.md`：PowerShell 示例统一接 `2>&1 | Out-String`，`open` 不接，并写明原因。

## 验证

- `cargo test`（console-shim）：2 项通过。
- 临时目录（2.1.3 的 `aicross.exe` 加新入口），在 PowerShell 里不接管道调用：
  - `aicross` 解析到 `aicross.com`。
  - `aicross.exe status not-a-run`：`$LASTEXITCODE` 为空，无输出。
  - `aicross.com status not-a-run`：退出码 1，输出错误提示。
  - `aicross.com open <存在的 run> | Out-String`：0.1 秒返回，窗口已在运行时转给它。
- 本机打包：`tauri build`（关掉更新包签名，只打 msi、nsis）通过；candle 编了 `console.wxs`。
- NSIS 从已装的 2.1.3 静默升级到 2.1.4：
  - 安装目录多出 `aicross.com`，用户 PATH 与升级前完全相同（仍只有一项）。
  - 新开 PowerShell 不接管道：`aicross config show` 写出 8548 字节、退出码 0；`aicross status not-a-run` 退出码 1。
- MSI：管理员解包后，`aicross.com` 与 `aicross.exe` 同在 `PFiles\aicross`。没有实际安装 MSI，以免与本机的 NSIS 安装冲突。
- 卸载：`aicross.com`、`aicross.exe` 与 PATH 项都被删除；重新安装后恢复，PATH 仍是一项。

## 没做 / 不确定

- macOS 不受影响，没改。
- MSI 的实际安装与从旧版 MSI 升级没测。
- 没在 Antigravity 里复测；同样的 PowerShell 调用已在本机验证。
