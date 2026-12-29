# REPORT-108：Worktree 受控执行、冻结快照验证与安全合并/回收（M3）

## 改了什么

1. **新增受控 Worktree 模块 `src/worktree.rs`**：
   - `create_controlled_worktree`：基于主仓 `HEAD` 在受控命名分支 `aicross/<run_short>/<node_short>` 上创建 worktree，记录 `base_commit`；主区有未提交改动时带提醒但不阻断；绝不复制 `.env` 等敏感被忽略文件，绝不挂载共享可写软链。
   - `freeze_candidate_snapshot`：worktree 执行成功后将已跟踪改动与未跟踪新文件通过 `git add -A && git commit --no-verify`（显式局部 author）冻结为不可变 `candidate_commit`，审阅、验证与合并绑定同一提交号。
   - `looks_like_env_not_ready`：配合 `run_validation_for_worktree` 区分「环境未就绪」与「代码验证失败」。
   - `merge_candidate_safely`：校验分支指向与 `candidate_commit` 一致、候选改动与主区脏文件零重叠 → 在临时 worktree 试合并并可选跑验证 → 通过后再持项目写锁合并进主区，任何冲突/验证失败/重叠均中止并保护主区原有内容零损毁。
   - `discard_worktree_safely`：无 `--yes` 时只读预览将丢失的文件、未跟踪/被忽略文件与重解析点；有 `--yes` 时先校验 `.git` worktree 指针、遇到被忽略数据或 symlink/junction 重解析点或文件占用时保留现场并报错；分支采用 `git update-ref --no-deref -d refs/heads/<branch> <expected_oid>` CAS 删除，防止误删用户追加提交。
2. **接入引擎、产物契约、视图与命令行**：
   - `src/orchestration.rs` & `src/dispatch.rs` & `src/run_view.rs`：`ReplyArtifacts`、`DispatchArtifacts` 与 `RunViewArtifacts` 新增可选字段 `branch`、`base_commit`、`candidate_commit`、`merge_status`、`merged_commit`（空时省略序列化，保持既有夹具逐字节兼容）。
   - `src/dispatch.rs`：worktree 节点在配置 `validation_command` 时于 worktree 内执行验证，环境未就绪不触发 `validation_failed`/修正轮；未配置验证命令时保留原有提示。
   - `src/engine/mod.rs` & `src/console_cli.rs`：新增 `aicross merge <run_id> <node_id> [--skip-validation]` 与 `aicross discard <run_id> <node_id> [--yes]` 子命令及帮助文档，执行前核查无活跃或身份未知的孤立子进程。
3. **文档与 Skill 同步**：
   - 更新 `docs/CONSOLE-CHANNEL.md`、`skills/ai-cross/references/channels.md`，版本号升至 `2.1.12` 并执行 `python scripts/sync-skill.py` 同步至 `skill-bundle/ai-cross/`。

## 怎么验证的

1. `python scripts/sync-skill.py`：同步完成，退出 0。
2. `cargo check`：exit 0，0 警告。
3. `cargo test task108`：4 passed, 0 failed（Windows 真实临时 Git 仓库集成测试）：
   - `worktree::tests::task108_freeze_snapshot_captures_tracked_and_untracked_and_preserves_dirty_main`
   - `worktree::tests::task108_merge_aborts_on_overlapping_dirty_main_conflict_and_validation_fail`
   - `worktree::tests::task108_validation_distinguishes_env_not_ready_vs_code_failure`
   - `worktree::tests::task108_discard_preview_blocks_ignored_and_reparse_and_uses_cas_branch_delete`（实测 Windows `mklink /J` junction 拦截、被忽略文件拦截、CAS 分支防误删）
4. `cargo test golden`：1 passed（31 个金标准夹具全部通过）。
5. `cargo test r3_1_artifacts` & `cargo test r3_16`：全绿。

## 没做什么 / 不确定处

- Worktree 只隔离 Git 工作目录与分支，不做操作系统级安全沙箱声明；不自动复制 `.env` 或挂载共享可写依赖目录。
- 非 Windows 平台（macOS/Linux）上的符号链接重解析点检测通过 `file_type().is_symlink()` 实现，当前实测环境为 Windows 11。
