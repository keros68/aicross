# TASK-102 打开 ACP 时不再安装 claude、codex 的适配器

## 背景

引擎构造派发请求时 `interactive` 一律为 false，claude、codex 在任何派发里都不走 ACP，适配器用不到。打开 ACP 时却会联网安装两家适配器（约 670 MB），设置对话框还只列这两家的状态，让人误以为 ACP 只有它们。2026-12-11 用户选择不再安装。

## 要做

1. `config set acpEnabled` 与窗口保存设置只写设置，不安装；输出与其他键相同。
2. `config show` 与窗口配置快照去掉 `acp` 段；窗口去掉后台安装线程、`acp-install-finished` 事件与适配器状态行。
3. 设置对话框「ACP 续聊」的说明改为开启后哪几家走 ACP。
4. `acp_setup.rs` 只留查找适配器（旧版本装的私有目录、PATH）与缺席说明；单线会话的启动路径不动。
5. 手册、命令行契约、产品说明同步。

## 不做

- 不删除旧版本已装进 `<AICROSS_HOME>/acp` 的适配器（由用户决定）。
- 不动 `interactive` 路径本身。

## 完成条件

- `cargo test`、前端 `vitest`、`tsc`、`npm run build` 通过（本机 kimi 环境导致的既有失败除外）。
