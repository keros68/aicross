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

## Windows 验证

在 Windows 11 开发机拉取 `0fdced5` 验证并修复 3 处由本期改动引入的 Windows 兼容问题：

1. `src/skill_install.rs`（提交 `6522fd5`）：`agy` 外部 skill 路径改为逐段 `.join(...)`，避免 Windows 路径混用正反斜杠（修复 `skill_install::tests::task57_r1_forward_slash_project_roots_are_normalized`）。
2. `src/cli_link.rs`（提交 `1cf3df9`）：`dirs_home()` 改用 `dirs::home_dir()`（原实现仅读 `HOME` 环境变量，在 Windows 未设 `HOME` 时 `cli_link::status()` 返回 `"读不到 HOME"` 导致开始页报错），补充非 macOS 单元测试 `cli_link::non_macos_tests::status_is_not_needed_outside_macos`。
3. `skills/ai-cross/tests/test_dispatch.py`（提交 `d3c87a0`）：`test_engine_search_order_and_executable_requirement` 同步 mock `USERPROFILE` 与 `os.access(..., os.X_OK)`，适配 Windows `Path.expanduser()` 与无 POSIX 可执行位语义。

### 修复前失败原文

```text
cargo test
failures:
    dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags
    skill_install::tests::task57_r1_forward_slash_project_roots_are_normalized
test result: FAILED. 831 passed; 2 failed; 10 ignored; 0 measured; 0 filtered out; finished in 67.28s

python -m unittest discover -s skills/ai-cross/tests -q
FAIL: test_engine_search_order_and_executable_requirement (test_dispatch.TestMacAndModelCompatibility.test_engine_search_order_and_executable_requirement)
AssertionError: None != 'C:\\Users\\keros68\\AppData\\Local\\Temp[62 chars]ross'
Ran 121 tests in 9.385s
FAILED (failures=1, skipped=1)
```

### 修复后验证原文

```text
cargo check
    Checking aicross v0.3.15 (D:\work\aicross)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.70s
（src/cli_link.rs 无编译错误或 unused 警告；test 构建仅有 src\resources.rs:528/532 既有的 2 条 dead_code 警告）

cargo test
failures:
    dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags
test result: FAILED. 833 passed; 1 failed; 10 ignored; 0 measured; 0 filtered out; finished in 70.18s
（唯一剩余失败为提交 a6fa531 的既有测试：本机 PATH 上 kimi 为 C:\Users\keros68\.kimi-code\bin\kimi.cmd 且无 ~/.kimi-code/bin/kimi.exe，触发 "Kimi 需要原生 kimi.exe，不能通过 .cmd/.bat 启动"，与本期改动无关）

cd src-ui && npm install && npx vitest run && npm run build
 Test Files  25 passed (25)
      Tests  281 passed (281)
✓ built in 412ms

python -m unittest discover -s skills/ai-cross/tests -q
Ran 121 tests in 9.298s
OK (skipped=1)

pwsh -File scripts/build-release.ps1 -Notes <notes>
    Finished `release` profile [optimized] target(s) in 4m 35s
    Finished 2 bundles at:
        D:\work\aicross\target\release\bundle\msi\aicross_0.3.15_x64_zh-CN.msi (3.56 MiB)
        D:\work\aicross\target\release\bundle\nsis\aicross_0.3.15_x64-setup.exe (2.70 MiB)
    Finished 2 updater signatures at:
        D:\work\aicross\target\release\bundle\msi\aicross_0.3.15_x64_zh-CN.msi.sig
        D:\work\aicross\target\release\bundle\nsis\aicross_0.3.15_x64-setup.exe.sig
已生成：D:\work\aicross\target\release\bundle\latest.json
```

### 开发窗口检查（Windows `tauri dev` + WebView2 CDP 实机截图）

- 顶栏显示「开始 / 协作记录 / 配置」（本机当时 0 进行中派发，故未显示进行中数字）；`Ctrl+1/2/3` 切换三页、`Ctrl+,` 打开派发设置均正常。
- 开始页：顶部就绪卡无「命令行」项且无报错；1180px 宽屏下「审 / 干活」双卡并排，840px 窄屏下上下排；模型名（如 `kimi/kimi-code/k3-256k`）完整未截断，角色列左对齐；下方显示 3 条「最近记录」。
- 「配置」下分段切换「本机模型 / skill / 模式」，切到 `skill` 后经 `Ctrl+1` 返回开始页再点「配置」回到 `skill`；模式页在 `盲审模式` 卡片上显示「审时使用」（默认模式为 `经济模式`）。
- 设置弹窗：「常用」在上，「上限与超时」默认收起，点开可展开；修改「连续无输出超时」后按钮旁显示「已改 1 项」（展开与重新收起后均可见），随后点「取消」关闭未保存。
- 未改动本机真实配置（未点击「一键配好」、未改模式/人选、未保存设置），未上传 Release，未 `git push`。
