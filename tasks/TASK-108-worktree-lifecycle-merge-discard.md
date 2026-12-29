# TASK-108：Worktree 受控执行、冻结快照验证与安全合并/回收（M3）

来源：`docs/research/BENCHMARK-ORCHESTRATION-CONTROL-PLANE-2026-12.md`（M3 = P1-1）。

## 目标

1. **受控命名分支创建 Worktree（零敏感复制、零可写软链）**：
   - 在受控分支 `aicross/<run_short>/<node_short>` 上基于主仓 `HEAD` 创建 worktree，记录 `base_commit` 与 `branch`。
   - 绝不复制 `.env` 等敏感被忽略文件，绝不挂载共享可写目录软链（如 `node_modules`）。
   - 主工作区存在未提交改动时允许基于 `HEAD` 创建，并写明提示（不包含主区未提交改动）。
2. **冻结含未跟踪文件的候选快照提交**：
   - worktree 执行成功后，将已跟踪改动与未跟踪新文件通过 `git add -A && git commit --no-verify`（显式局部 author，不依赖用户全局 git 配置）冻结为不可变的 `candidate_commit`。
   - 审阅、验证与合并全程绑定同一个 `(branch, base_commit, candidate_commit)`。
3. **Worktree 内验证与「环境未就绪」分流**：
   - 配置了 `validation_command` 时在 worktree 内实际执行验证（不再无条件跳过）。
   - 区分 `EnvNotReady`（命令缺失、缺少 `node_modules`/依赖等环境未就绪）与 `Failed`/`TimedOut`（代码验证失败）：前者保持 `ok` 并记说明、**不触发修正轮**；后者标 `validation_failed`。
4. **安全合并 `aicross merge <run_id> <node_id> [--skip-validation]`**：
   - 核验无活跃/孤立子进程、`branch` 仍指向冻结的 `candidate_commit`、候选改动路径不与主工作区已有未提交/未跟踪改动重叠（重叠立即拒合并、保护主区零损毁）。
   - 先在临时 worktree 中执行 `git merge --no-commit --no-ff <candidate_commit>` 试合并并运行验证；冲突或验证失败直接中止并清理临时目录，不碰主工作区。
   - 试合并通过后再在主工作区持项目写锁执行受控合并，并经图级锁回写 `merge_status = "merged"`。
5. **安全回收 `aicross discard <run_id> <node_id> [--yes]`**：
   - 不带 `--yes` 只做只读预览（列出分支、worktree 路径、将丢失的变更/未跟踪/被忽略文件与重解析点）。
   - 带 `--yes` 前先核查无存活/未知孤立子进程，检测重解析点（symlink/junction）或未知被忽略文件时保留现场并报错，优先用 Git 受控移除（验证 `.git` worktree 标记），文件被占用时保留现场并报错；分支采用 `git update-ref --no-deref -d refs/heads/<branch> <expected_oid>` CAS 删除，防止误删用户追加的提交。

## 验收标准

- Windows 真实临时 Git 仓库集成测试覆盖：
  1. 含未跟踪新文件的候选快照冻结、`base_commit` / `candidate_commit` / `branch` 一致性。
  2. worktree 验证区分环境未就绪（不触发 `validation_failed`）与代码测试失败（触发 `validation_failed`）。
  3. 主区存在无关未提交改动时合并成功且主区原改动完好；主区脏改动与候选重叠时拒绝合并且主区零损毁；合并冲突时在临时 worktree 拦截且主区零损毁。
  4. `discard` 预览不破坏目录；存在被忽略数据或 junction 重解析点时 `--yes` 保留现场并报错；干净冻结 worktree 成功受控移除且分支 CAS 删除（分支被人工推进后 CAS 拒绝误删）。
- `cargo check` 0 警告，`cargo test`（含 31 个金标准夹具）通过，`python scripts/sync-skill.py` 与 `python scripts/copy-audit.py` 通过。
