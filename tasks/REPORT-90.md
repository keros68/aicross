# REPORT-90 开始页改版、导航收成三项、审用模式单独存

任务书：`tasks/TASK-90-start-page-and-navigation.md`。

## 改了什么

### 引擎（Rust）

- `src/orchestration.rs`：`HostModes.review_mode`（空串不写盘）。
- `src/engine/mod.rs`：`review_preset_id`，规则见任务书第 4 条。
- `src/console_cli.rs`：`config show` 输出 `reviewMode`；`config set-review-mode` 与 `config_set_review_mode_at`（与 set-default-mode 共用参数解析）；set-default-mode 的输出带 `reviewMode`。写死模型的位置：只存思考覆盖（不带档位与备选），档位或备选留空视为不改，给了不同值仍按换人拒绝。
- `src/preset.rs`：删除自定义模式时清空指向它的 `reviewMode`。
- `src/cli_link.rs`（新）：macOS 安装版的命令行接入状态与链接（同目录原子替换旧链接；已有同名普通文件不覆盖；开发构建不算需要）。`src/server.rs` 加 `config_set_review_mode`、`cli_link_status`、`cli_link_install`。
- `src/hosts.rs`、`src/recommend.rs`：提示里的「资源页」「探测资源」改为本机模型。

### 前端（src-ui）

- `page-tabs.ts`：顶栏三项与配置三页，`rememberTab` / `readConfigSection` 记住上次的配置页。
- `App.tsx`：顶栏三项、进行中数量、配置分段切换、快捷键 1–3；`viewer/use-run-list.ts`（新）统一读取并轮询协作记录。
- `StartPage.tsx`：重写为就绪卡 + 审 / 干活卡 + 最近记录；一键配好加写入短命令与命令行接入。`start-view.ts`：`reviewMode` 读引擎给的值，`workMode` 认自定义模式，`reviewChoices` / `workChoices` / `cardExample`。
- `SeatRow.tsx`（新）：从模式页抽出的位置行，开始页用 `compact`（不显示可见性与备选）；写死模型的位置放开思考下拉。
- `ModesPage.tsx`：审用的模式卡标「审时使用」；写入结果合并 `reviewMode`。
- `SettingsDialog.tsx` / `settings-view.ts`：常用一组在上，上限与超时收起，收起时提示已改项数或输入不合法。
- 用词：「尚未探测本机模型」「暂无协作记录」「本机模型超过 7 天未探测」「协作记录写进项目目录」等。

### skill

- `dispatch.py start`：模式行标「默认」「审用」，审用的模式没有人选也列出。
- `channels.md`「按窗口配置派发」：审读 `reviewMode`，干活认自定义模式，`set-review-mode`。版本仍为本期子任务定的 1.31.0。
- 子任务提交 d3c87a0 / 94d1265 / 6522fd5：Python 3.9 写入兼容、macOS 引擎寻址、`--model`、xhigh、思考强度「超高」、写死模型位置的思考覆盖、agy 外部 skill 位置。

### 文档

`docs/MANUAL.md`（窗口结构、开始页、协作记录、macOS 命令行接入、术语表里的页面名）、`docs/CONSOLE-CHANNEL.md`（set-review-mode）、`AGENTS.md`（窗口结构）。

## 怎么验证的

```
cargo test
test result: ok. 830 passed; 0 failed; 9 ignored
cd src-ui && npx vitest run
Test Files  25 passed (25) / Tests  281 passed (281)
npm run build
✓ built in 104ms
python3 -m unittest discover -s skills/ai-cross/tests -q
OK (skipped=1)
/usr/bin/python3 -m unittest discover -s skills/ai-cross/tests -p test_dispatch.py -q   # Python 3.9.6
OK
git diff --check   # 无输出
```

开发窗口（`tauri dev`，macOS）里看过：顶栏三项与「协作记录」上的进行中数字；开始页就绪卡、审 / 干活双卡（模型名完整、角色列对齐）、最近记录；配置页分段切换与模式页「审时使用」。

## 没做 / 不确定

- Windows：`cargo check --target x86_64-pc-windows-msvc` 在本机卡在 `ring` 的 C 构建（没有 Windows 工具链），没能验证 Windows 编译；前端与引擎代码两端共用，`cli_link` 的 unix 部分已用 `cfg` 隔开。需要在 Windows 上跑一次 `cargo test` 与打包。
- 设置对话框的折叠效果没在窗口里看到（自动点击没落在设置按钮上），只有类型检查与单元测试。
- 开始页切换模式、调人数、换人、一键配好写短命令与命令行接入，没在窗口里实际点（会改本机真实配置）；后端由单元测试覆盖，命令行接入只在 .app 内生效，开发构建不显示该项。
- 写死模型位置的思考下拉没有界面验证（本机没有写死模型的自定义模式）。
