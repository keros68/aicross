# REPORT-102 打开 ACP 时不再安装适配器

## 改了什么

- `src/console_cli.rs`：去掉 `AcpOps` 与 `acp_install_note`；`config set` 不再因 `acpEnabled` 安装，stdout 只有派发设置；`config show`、`config_snapshot_at` 不再输出 `acp`。相关测试改为验证「只写设置、输出里没有 acp」，原有的合并写入与拒绝非法键测试保留。
- `src/server.rs`：`dispatch_settings` 不再查适配器状态；`dispatch_save` 只写设置；去掉后台安装线程与事件。
- `src/channels/acp_setup.rs`：只留 `resolve_adapter`、`private_binary_in`、`unavailable_reason` 及其测试。
- 前端：`tauri.ts` 去掉适配器类型与安装事件；`SettingsDialog.tsx` 去掉状态行与事件监听；`settings-view.ts` 去掉 `acpStatusText`，「ACP 续聊」说明改为「开启后 kimi、agy 的派发走 ACP；claude、codex 仍走各自的命令行」；删掉无用的 `.settings-acp` 样式。
- 文档：`docs/MANUAL.md`、`docs/CONSOLE-CHANNEL.md`、`docs/PRODUCT.md`。

## 验证

- `cargo test`：846 通过，1 失败（`reset_acp_fallback_builds_full_context_invocation_without_resume_flags`，本机 kimi 是 `.cmd`，未改动的 main 上同样失败），12 忽略。
- 前端：`npx tsc --noEmit` 无错误；`npx vitest run` 25 个文件 287 项通过；`npm run build` 通过。

## 没做 / 不确定

- 旧版本装进 `D:\aicross-data\acp` 的适配器未删除。
- 没有在窗口里手动打开设置对话框看效果。
