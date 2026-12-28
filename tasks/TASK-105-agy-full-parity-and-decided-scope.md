# TASK-105 Antigravity 全功能对齐与已定事项外发范围治理

## 背景

1. **已定事项（`.aicross/decided.md`）外发范围与透明性**：
   - 原有引擎与 `dispatch.py` 会将 `.aicross/decided.md` 无差别附加到全部外部节点（含独立盲审与独立出方案），且预览与派发响应未单独披露该文件。
   - Codex 本地提交 `1578ac0` 将其改为所有模式均不自动附加，但导致普通执行与带上游执行产物的验收位置失去项目长期约束（如「以后不再报」），也与 `docs/CONSOLE-CHANNEL.md` 及审查提示词契约脱节；同时 `1578ac0` 误删了 `TASK-103` 关于 `agy` Gemini Carbon 耗时 10–25 分钟不可提前中止的运行提示。
2. **Antigravity（`agy`）宿主与被派发通道能力对齐**：
   - 作为宿主：`agy` 的全局 skill 之前写入旧版 `~/.gemini/antigravity/skills`，不支持项目级 `.agents/skills` 安装、不支持 `/ax-*` 自定义斜杠命令、厂商推断未读取 `~/.gemini/antigravity-cli/settings.json`，且 `aicross open` 查看器窗口在 `agy` 的 `run_command` 下未走 WMI 脱离而会在命令返回时被宿主清退。
   - 作为被派发通道：`agy 1.6.4` 的 `acp` 子命令已支持 `--gemini-dir` 与 `--include-default-customizations=false`，可同时屏蔽 `~/.gemini/config/` 与 `~/.agents/skills/` 并保持官方登录态；此前 `agy` 盲审仍记 `isolation: 部分`、未在 ACP 协议层校验读写路径边界、未放开只改文件的 `worktree` 并行写席位，也未映射 `max` 思考档位与会话 `reported_model` 真身核验。

## 要做

1. **审查整合 `1578ac0` 并治理 `.aicross/decided.md` 外发范围**：
   - 保留 `1578ac0` 中跨宿主内部子代理判断、减少固定套话与例行追问、科研分析按风险复算、按受影响范围重验及额度改派限于已授权备选的通用精简规则；恢复 `SKILL.md` 中 `agy` Gemini Carbon 10–25 分钟后台等待提示。
   - 引擎（`src/engine/mod.rs`、`src/console_cli.rs`）与 `dispatch.py` 统一按席位性质决定是否默认附加 `.aicross/decided.md`（上限 8 KB）：独立盲审（`review`、盲审模式、评审模式、独立验证位）与独立出方案（`run --kind plan`）默认不附；普通执行（`run`、引擎非盲位置）与有上游执行产物的验收位默认附上，并在 `dispatch` 响应 `notes` 或 `dispatch.py` 预览材料清单中显式披露字节数；两端均新增互斥参数 `--with-decided` / `--no-decided`。
2. **`agy` 宿主能力对齐**：
   - `src/hosts.rs`、`inventory.py`：从 `~/.gemini/antigravity-cli/settings.json` 保守推断 `agy` 宿主厂商；未设默认模型、`Orchestrator`（可混用多厂商模型）或 `customModelsConfig` 自定义模型一律判「未知」（不读取密钥字段），仅显式内置单一厂商模型判 `Google` 或 `Anthropic`。
   - `src/skill_install.rs`、`src-ui/src/config/skill-view.ts`：`agy` 全局写入 `~/.gemini/config/skills/ai-cross`（兼容扫描 `~/.agents/skills` 与旧版 `~/.gemini/antigravity/skills`，重装全局时自动清理旧版带标记目录），开放项目级写入 `<项目>/.agents/skills/ai-cross`（兼容扫描 `.agent/skills`）。
   - `src/slash.rs`：为 `agy` 开放自定义斜杠命令（写入 `~/.gemini/config/skills/<命令名>/SKILL.md`，带 `disable-model-invocation: true`、`aicross-managed: true` 及占用检查，支持 `preset remove` 级联清理）。
   - `src/run_view.rs`、`src/engine/mod.rs`：在清退后代进程的宿主（`host_reaps_descendants()`）下，`aicross open` 复用 WMI 传递完整环境块与 `ShowWindow=1` 分离拉起查看器窗口。
3. **`agy` 被派发通道能力对齐**：
   - `src/channels/acp.rs`、`src/channels/mod.rs`、`src/dispatch.rs`、`acp_client.py`、`dispatch.py`：盲审走 `agy acp --stdio --gemini-dir <按槽位隔离目录> --cli_dir_name aicross-readonly --include-default-customizations=false`（仅同步用户 `settings.json` 的 `gcp` 对象，不复制 `trustedWorkspaces` 或 `customModelsConfig`），ACP 成功时 `isolation` 记「完整」，回退一次性 CLI 时记「部分」。
   - ACP `session/request_permission` 协议层校验目标路径（`locations`、`args`、`rawInput` 含 `edits[*].path`）解析并规范化已存在祖先（防 `..`、软链接与 Windows junction 越界）：盲位置仅放行当前盲目录内只读请求，可写位置仅放行当前工作目录内文件修改请求。
   - `src/agent_catalog.rs`、`src/channels/cli_agents.rs`、`src/recommend.rs`：为 `agy >= 1.5.0` 放开只改文件、不跑命令的 `worktree` 并行写位置；完善 ACP `max` / `xhigh` 思考强度映射与 `agy` 会话 `reported_model` 真身核验。
4. 同步 `skill-bundle/ai-cross` 与 `docs/MANUAL.md`、`docs/PRODUCT.md`、`docs/CONSOLE-CHANNEL.md`。

## 不做

- 不修改仓库外的用户全局 `AGENTS.md` 或其他个人规则。
- 不推送远端、不发布新安装包、不覆盖本机运行中的安装版 `aicross.exe`。
- 不在任何路径给 `agy` 传 `--dangerously-skip-permissions`，不读取或复制 `customModelsConfig` 中的密钥字段。

## 验证

- `cargo build`、`cargo test`
- `cd src-ui && npx tsc --noEmit && npx vitest run && npm run build`
- `python -m unittest discover -s skills/ai-cross/tests`、`python scripts/sync-skill.py`、`python scripts/copy-audit.py`
- Windows 11 + `agy 1.6.4` 真机端到端验证：独立临时 `AICROSS_HOME` 与临时 git 仓库下实测 `agy` ACP 完整隔离盲审（`isolation: 完整`、不泄漏 `decided.md`、记录真身）与 `worktree` 并行写席位（仅改 `wt/` 内文件、主工作区干净、披露并附上 `decided.md`）。
