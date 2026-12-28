# REPORT-105 Antigravity 全功能对齐与已定事项外发范围治理

## 改了什么

1. **审查整合本地提交 `1578ac0` 与 `.aicross/decided.md` 按席位透明外发**：
   - 保留 `1578ac0` 中跨宿主内部子代理判断、取消非派发场景的「本机直接处理」套话与每次交付后的例行盲审追问、科研分析按风险复算而非默认双跑、修正后按受影响范围重验，以及撞额度改派仅限已授权备选的通用精简规则。
   - 调整 `1578ac0` 中「所有模式一刀切不附 `.aicross/decided.md`」的做法：
     - `src/engine/mod.rs`、`src/console_cli.rs`、`src/project_dir.rs`、`src/engine/tests.rs`：恢复按字符边界 8 KB 截断的 `decided_section`，默认仅向非盲位置（出方案、执行、拆分等）与带上游执行产物的「验收」位置附加，独立盲审（盲审模式、评审模式、独立「验证」位）默认不附；新增互斥命令行开关 `--with-decided` / `--no-decided`；实际附加时在 `dispatch` 响应 `notes` 与 stderr 中明示字节数及 `--no-decided` 跳过提示。
     - `skills/ai-cross/references/dispatch.py`：`review` 与 `run --kind plan` 默认不附，`run`（`kind=task`）默认附上并把 `.aicross/decided.md` 列入预览材料清单与提示说明；同样支持 `--with-decided` / `--no-decided`。
     - `skills/ai-cross/SKILL.md`：恢复 `TASK-103` 中关于 `agy` Gemini Carbon 常需 10–25 分钟、后台等待期间勿提前中止或重派的运行提示。

2. **`agy` 宿主能力对齐**：
   - `src/hosts.rs`、`skills/ai-cross/references/inventory.py`：读取 `~/.gemini/antigravity-cli/settings.json` 的 `model` 保守推断宿主厂商；未设默认模型、`Orchestrator`（可混用多厂商模型）或命中 `customModelsConfig`（不读取密钥字段）均返回「未知」，仅显式内置单一厂商模型返回 `Google` 或 `Anthropic`；同时 `detected_host_ids` 兼容 `agents["agy"].detected == true` 的资源库快照。
   - `src/skill_install.rs`、`src-ui/src/config/skill-view.ts`、`src-ui/src/config/__tests__/skill-view.test.ts`：`agy` 全局写入位置迁至 `~/.gemini/config/skills/ai-cross`（兼容扫描 `~/.agents/skills` 与旧版 `~/.gemini/antigravity/skills`，重新安装全局时若旧目录带 `.aicross-installed` 标记则自动清理），并开放 `<项目>/.agents/skills/ai-cross` 项目级安装（兼容扫描 `.agent/skills`）。
   - `src/slash.rs`：将 `agy` 纳入 `SLASH_HOST_IDS`，支持读写与移除 `~/.gemini/config/skills/<命令名>/SKILL.md`（含 `name`、`disable-model-invocation: true`、`aicross-managed: true`、正文显式触发门禁，以及 `~/.agents/skills` 与旧版目录占用检查）。
   - `src/run_view.rs`、`src/engine/mod.rs`：抽出 `spawn_via_wmi_with_show`，在 `host_reaps_descendants()` 为真时让 `aicross open` 携带完整环境块与 `ShowWindow=1` 经 WMI 分离启动查看器窗口。

3. **`agy` 被派发通道能力对齐**：
   - `src/channels/acp.rs`、`src/channels/mod.rs`、`src/dispatch.rs`、`skills/ai-cross/references/acp_client.py`、`skills/ai-cross/references/dispatch.py`：盲位置走 `agy acp --stdio --gemini-dir <AICROSS_HOME>/agy-blind-gemini/<slot> --cli_dir_name aicross-readonly --include-default-customizations=false`，按槽位一对一隔离会话库并清理历史目录，仅从用户 `settings.json` 同步 `gcp` 对象（不复制 `trustedWorkspaces` 与 `customModelsConfig`）；ACP 成功完成时 `isolation` 记「完整」，回退一次性 CLI 时降级记「部分」。
   - ACP `session/request_permission` 增加 `tool_call_paths_within_cwd`（提取 `locations`、`args`、`rawInput` 及 `edits[*].path`，逐级解析已存在前缀以拦截 `..`、软链接、悬空链接与 Windows junction 越界）：`agy` 盲审仅放行盲目录内只读请求，`agy` 可写位置仅放行工作目录内文件修改请求。
   - `src/agent_catalog.rs`、`src/channels/cli_agents.rs`、`src/recommend.rs`、`src/console_cli.rs`：为 `agy >= 1.5.0` 放开只改文件、不跑命令的 `worktree` 并行写席位；补齐 ACP `max` / `xhigh` 思考档位映射与 `agy` 会话 `reported_model` 真身核验。

4. **版本、内置技能包与文档同步**：
   - 执行 `python scripts/sync-skill.py` 同步 `skill-bundle/ai-cross`；更新 `docs/MANUAL.md`、`docs/PRODUCT.md`、`docs/CONSOLE-CHANNEL.md`；应用与内置 skill 版本号统一对齐为 `2.1.9`（`Cargo.toml`、`Cargo.lock`、`tauri.conf.json`、`src-ui/package.json`、`src-ui/package-lock.json`、`skills/ai-cross/SKILL.md`、`skill-bundle/ai-cross/SKILL.md`）。

## 验证

- `python scripts/sync-skill.py`：`已同步 23 个文件：D:\work\aicross\skills\ai-cross -> D:\work\aicross\skill-bundle\ai-cross`。
- `python -m unittest discover -s skills/ai-cross/tests`：`Ran 157 tests in 19.861s`、`OK (skipped=1)`。
- `cd src-ui && npx tsc --noEmit`：0 错误通过。
- `cd src-ui && npx vitest run`：`Test Files 26 passed (26) | Tests 292 passed (292)`。
- `cd src-ui && npm run build`：`✓ built in 803ms`。
- `cargo build`：0 警告通过。
- `cargo test`：全量套件除本机既有 Windows `.cmd` Kimi 启动脚本限制用例 `dispatch::tests::reset_acp_fallback_builds_full_context_invocation_without_resume_flags` 外全部通过（更新 3 项旧 `worktree` 拒发单测后复跑 `cargo test -- task74_agy_1_5_6 task75_non_blind_session_tag_rules` 与 `cargo test engine::tests::decided` 全部通过）。
- Windows 11 + `agy 1.6.4` 真机端到端实测（独立临时 `AICROSS_HOME` 与临时 git 仓库，测完已清理临时目录）：
  1. **ACP 完整隔离盲审**（`run_id = ff725476-39de-4766-b449-4c42610eeff8`，目标 `agy::gemini-4-hydrogen-low`）：`status = "done"`，节点 `independence = "独立"`，留痕 `runner: acp`、`isolation: 完整`、`identity: gemini-4-hydrogen`，按槽位生成 `agy-blind-gemini/agy-1/antigravity-cli/aicross-readonly/settings.json`，且项目 `.aicross/decided.md` 中的金丝雀标记 `DECIDED_CANARY_7788` 未外发（`BLIND_HAS_DECIDED_CANARY = False`）。
  2. **ACP `worktree` 并行写执行席位**（`run_id = 856d07bf-0e79-4964-b103-3246f464d651`，目标 `agy::gemini-4-hydrogen-low`）：`dispatch` 返回 `notes = ["已附项目已定事项 .aicross/decided.md（81 字节，可用 --no-decided 跳过）"]`，`status = "done"`，留痕 `runner: acp`、`identity: gemini-4-hydrogen`，模型按 `decided.md` 在 `wt/` 内修改 `sample.py` 并生成产物目录，主仓库工作区文件保持未改动（`MAIN_REPO_UNTOUCHED = True`）。

## 没做 / 不确定

- 未执行 `git push`、未打包发布安装包，也未覆盖本机运行中的 `C:\Users\keros68\AppData\Local\aicross\aicross.exe`（PID `3228`）。
- 未修改仓库外的用户全局 `AGENTS.md` 或个人规则。
- macOS / Linux 下的 `agy 1.6.4` ACP `--gemini-dir` 与 `worktree` 未做真机联调（代码层路径与平台分支已兼容）。
