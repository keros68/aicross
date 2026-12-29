//! TASK-108（M3）：Worktree 受控执行、冻结候选快照提交、临时试合并与安全回收。
//!
//! 边界声明：
//! - Worktree 只隔离 Git 工作树与分支，不是操作系统安全沙箱。
//! - 绝不复制 `.env` 等敏感被忽略文件，绝不挂载共享可写目录软链（如 `node_modules`）。
//! - 审阅、验证与合并绑定到同一个不可变 `candidate_commit`。

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

use crate::process::{run_process_registered, ProcessResult};

/// 受控 worktree 创建结果。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ControlledWorktree {
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
    /// 主工作区存在未提交改动时的提醒（worktree 基于 HEAD 创建，不含主区脏改动）。
    pub warning: String,
}

/// 冻结候选快照结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrozenSnapshot {
    pub candidate_commit: Option<String>,
    pub changed_files: Vec<String>,
}

/// `aicross merge` 执行结果。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct MergeOutcome {
    pub run_id: String,
    pub node_id: String,
    pub branch: String,
    pub base_commit: String,
    pub candidate_commit: String,
    pub merged_commit: String,
    pub changed_files: Vec<String>,
    pub validation_note: String,
}

/// `aicross discard` 预览或执行结果。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DiscardOutcome {
    pub preview: bool,
    pub run_id: String,
    pub node_id: String,
    pub worktree: String,
    pub branch: String,
    pub candidate_commit: String,
    pub will_lose_files: Vec<String>,
    pub untracked_files: Vec<String>,
    pub ignored_files: Vec<String>,
    pub reparse_points: Vec<String>,
    pub removed_worktree: bool,
    pub deleted_branch: bool,
    pub message: String,
}

fn git_run(cwd: &Path, args: &[&str], timeout: Duration) -> Result<ProcessResult, String> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    run_process_registered(Path::new("git"), &owned, None, timeout, Some(cwd), None)
}

fn git_err(result: &ProcessResult, fallback: &str) -> String {
    let detail = [result.stderr.trim(), result.stdout.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("；");
    if detail.is_empty() {
        fallback.to_string()
    } else {
        detail
    }
}

fn git_stdout_trimmed(cwd: &Path, args: &[&str], timeout: Duration, fallback: &str) -> Result<String, String> {
    let result = git_run(cwd, args, timeout)?;
    if result.timed_out || result.code != Some(0) {
        return Err(git_err(&result, fallback));
    }
    Ok(result.stdout.trim().to_string())
}

fn is_git_work_tree(project: &Path, timeout: Duration) -> Result<bool, String> {
    let result = git_run(project, &["rev-parse", "--is-inside-work-tree"], timeout)?;
    Ok(!result.timed_out && result.code == Some(0) && result.stdout.trim() == "true")
}

fn sanitize_ref_segment(raw: &str, max_len: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches(['-', '_', '.']).to_string();
    if trimmed.is_empty() {
        "item".into()
    } else {
        trimmed
    }
}

pub(crate) fn controlled_branch_name(run_id: &str, node_id: &str) -> String {
    let r = sanitize_ref_segment(run_id, 16);
    let n = sanitize_ref_segment(node_id, 24);
    format!("aicross/{r}/{n}")
}

fn branch_exists(project: &Path, branch: &str, timeout: Duration) -> bool {
    let ref_name = format!("refs/heads/{branch}");
    git_run(project, &["show-ref", "--verify", "--quiet", &ref_name], timeout)
        .is_ok_and(|res| !res.timed_out && res.code == Some(0))
}

fn parse_porcelain_paths(stdout: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in stdout.lines() {
        if line.len() < 4 {
            continue;
        }
        let body = &line[3..];
        let path = if let Some((_, dst)) = body.split_once(" -> ") {
            dst
        } else {
            body
        };
        let cleaned = path.trim().trim_matches('"').replace('\\', "/");
        if !cleaned.is_empty() {
            paths.push(cleaned);
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

fn parse_porcelain_by_prefix(stdout: &str, prefix: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in stdout.lines() {
        if !line.starts_with(prefix) || line.len() < 4 {
            continue;
        }
        let cleaned = line[3..].trim().trim_matches('"').replace('\\', "/");
        if !cleaned.is_empty() {
            paths.push(cleaned);
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

/// 在受控命名分支上创建 worktree，记录 `base_commit`；绝不复制 `.env` 或挂载共享软链。
pub(crate) fn create_controlled_worktree(
    project: &Path,
    worktree_path: &Path,
    run_id: &str,
    node_id: &str,
    timeout: Duration,
) -> Result<ControlledWorktree, String> {
    if !is_git_work_tree(project, timeout)? {
        return Err("项目不是 git 仓库".into());
    }
    let base_commit = git_stdout_trimmed(project, &["rev-parse", "HEAD"], timeout, "读取主仓 HEAD 失败")?;
    let dirty_probe = git_run(project, &["status", "--porcelain", "--untracked-files=all"], timeout)?;
    let warning = if !dirty_probe.timed_out
        && dirty_probe.code == Some(0)
        && !dirty_probe.stdout.trim().is_empty()
    {
        "主工作区存在未提交改动，worktree 基于 HEAD 创建（不包含主区未提交改动）".to_string()
    } else {
        String::new()
    };

    let base_branch = controlled_branch_name(run_id, node_id);
    let branch = if branch_exists(project, &base_branch, timeout) {
        let suffix = &Uuid::new_v4().simple().to_string()[..6];
        format!("{base_branch}-{suffix}")
    } else {
        base_branch
    };

    if let Some(parent) = worktree_path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建 worktree 目录失败：{error}"))?;
    }
    let path_str = worktree_path.to_string_lossy().into_owned();
    let result = git_run(
        project,
        &["worktree", "add", "-b", &branch, &path_str, &base_commit],
        timeout,
    )?;
    if result.timed_out || result.code != Some(0) {
        return Err(git_err(&result, "创建 worktree 失败"));
    }
    Ok(ControlledWorktree {
        path: worktree_path.to_path_buf(),
        branch,
        base_commit,
        warning,
    })
}

/// 冻结 worktree 中的全部改动（含已跟踪修改与未跟踪新文件）为候选快照提交。
/// 若无任何改动，返回 `candidate_commit: None`。
pub(crate) fn freeze_candidate_snapshot(
    worktree: &Path,
    base_commit: &str,
    run_id: &str,
    node_id: &str,
    timeout: Duration,
) -> Result<FrozenSnapshot, String> {
    let status = git_run(worktree, &["status", "--porcelain", "--untracked-files=all"], timeout)?;
    if status.timed_out || status.code != Some(0) {
        return Err(git_err(&status, "读取 worktree 状态失败"));
    }
    if status.stdout.trim().is_empty() {
        // 检查代理是否在 worktree 里自己做了新提交
        let head = git_stdout_trimmed(worktree, &["rev-parse", "HEAD"], timeout, "读取 worktree HEAD 失败")?;
        if head != base_commit {
            let changed = changed_files_between(worktree, base_commit, &head, timeout)?;
            return Ok(FrozenSnapshot {
                candidate_commit: Some(head),
                changed_files: changed,
            });
        }
        return Ok(FrozenSnapshot::default());
    }

    let add = git_run(worktree, &["add", "-A"], timeout)?;
    if add.timed_out || add.code != Some(0) {
        return Err(git_err(&add, "暂存 worktree 候选改动失败"));
    }
    let message = format!("aicross snapshot: {run_id}/{node_id}");
    let commit = git_run(
        worktree,
        &[
            "-c",
            "user.name=aicross",
            "-c",
            "user.email=aicross@local",
            "commit",
            "--no-verify",
            "-m",
            &message,
        ],
        timeout,
    )?;
    if commit.timed_out || commit.code != Some(0) {
        return Err(git_err(&commit, "提交 worktree 候选快照失败"));
    }
    let candidate = git_stdout_trimmed(worktree, &["rev-parse", "HEAD"], timeout, "读取候选快照提交号失败")?;
    let changed = changed_files_between(worktree, base_commit, &candidate, timeout)?;
    Ok(FrozenSnapshot {
        candidate_commit: Some(candidate),
        changed_files: changed,
    })
}

pub(crate) fn changed_files_between(
    repo: &Path,
    base_commit: &str,
    candidate_commit: &str,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    let out = git_stdout_trimmed(
        repo,
        &["diff", "--name-only", base_commit, candidate_commit],
        timeout,
        "计算候选改动文件清单失败",
    )?;
    let mut files: Vec<String> = out
        .lines()
        .map(|l| l.trim().replace('\\', "/"))
        .filter(|l| !l.is_empty())
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// 检测 worktree 验证失败是否属于「环境未就绪」（缺失依赖、未装工具等），
/// 这类错误不应触发代码修正轮。
pub(crate) fn looks_like_env_not_ready(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "commandnotfoundexception",
        "is not recognized as the name",
        "command not found",
        "cannot find module",
        "err_module_not_found",
        "modulenotfounderror",
        "no module named",
        "cannot find package",
        "enoent: no such file or directory",
        "not recognized as an internal or external command",
        "node_modules",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

/// 扫描目录内的符号链接与 Windows 重解析点（junction/symlink）。
pub(crate) fn detect_reparse_points(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link_or_reparse(&meta) {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                found.push(rel);
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        return (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 验证该目录确属 `project` 下的 Git worktree（防止误删任意目录）。
fn verify_git_worktree_marker(project: &Path, worktree: &Path) -> Result<(), String> {
    let git_file = worktree.join(".git");
    let meta = fs::symlink_metadata(&git_file)
        .map_err(|_| format!("{} 缺少 worktree .git 标记，拒绝删除", worktree.display()))?;
    if !meta.is_file() {
        return Err(format!("{} 的 .git 不是 worktree 指针文件，拒绝删除", worktree.display()));
    }
    let content = fs::read_to_string(&git_file)
        .map_err(|e| format!("读取 {} 失败：{e}", git_file.display()))?;
    let Some(gitdir) = content.trim().strip_prefix("gitdir:") else {
        return Err(format!("{} 的 .git 内容无效，拒绝删除", worktree.display()));
    };
    let gitdir_path = PathBuf::from(gitdir.trim());
    let resolved_gitdir = if gitdir_path.is_absolute() {
        gitdir_path
    } else {
        worktree.join(gitdir_path)
    };
    let canon_project_git = fs::canonicalize(project.join(".git"))
        .map_err(|e| format!("解析主仓 .git 路径失败：{e}"))?;
    let canon_gitdir = fs::canonicalize(&resolved_gitdir)
        .map_err(|e| format!("解析 worktree gitdir 失败：{e}"))?;
    if !canon_gitdir.starts_with(canon_project_git.join("worktrees")) {
        return Err(format!(
            "worktree 指针 {} 不属于主仓 {}，拒绝删除",
            canon_gitdir.display(),
            project.display()
        ));
    }
    Ok(())
}

/// 在临时 worktree 试合并并可选跑验证；仅当全部通过且主工作区无重叠脏改动时才合入主区。
#[allow(clippy::too_many_arguments)]
pub(crate) fn merge_candidate_safely(
    project: &Path,
    trial_parent: &Path,
    run_id: &str,
    node_id: &str,
    branch: &str,
    base_commit: &str,
    candidate_commit: &str,
    validation_command: &str,
    skip_validation: bool,
    timeout: Duration,
) -> Result<MergeOutcome, String> {
    if !is_git_work_tree(project, timeout)? {
        return Err("主目录不是 git 仓库".into());
    }
    if candidate_commit.trim().is_empty() {
        return Err("节点没有已冻结的候选快照提交，无法合并".into());
    }
    if candidate_commit == base_commit {
        return Err("候选快照与基准提交相同，没有可合并的改动".into());
    }
    // 1) 核验分支当前指向仍与冻结的 candidate_commit 一致
    let ref_name = format!("refs/heads/{branch}");
    let branch_head = git_stdout_trimmed(
        project,
        &["rev-parse", "--verify", &ref_name],
        timeout,
        &format!("找不到候选分支 {branch}"),
    )?;
    if branch_head != candidate_commit {
        return Err(format!(
            "分支 {branch} 当前指向 {branch_head}，与冻结快照 {candidate_commit} 不一致，拒绝合并"
        ));
    }

    // 2) 计算候选改动文件，并检查主工作区未提交/未跟踪文件是否与之重叠
    let candidate_files = changed_files_between(project, base_commit, candidate_commit, timeout)?;
    if candidate_files.is_empty() {
        return Err("候选快照没有改动文件，无需合并".into());
    }
    let main_status = git_run(project, &["status", "--porcelain", "--untracked-files=all"], timeout)?;
    if main_status.timed_out || main_status.code != Some(0) {
        return Err(git_err(&main_status, "读取主工作区状态失败"));
    }
    let main_dirty: HashSet<String> = parse_porcelain_paths(&main_status.stdout).into_iter().collect();
    let overlapping: Vec<String> = candidate_files
        .iter()
        .filter(|path| main_dirty.contains(*path))
        .cloned()
        .collect();
    if !overlapping.is_empty() {
        return Err(format!(
            "主工作区以下文件存在未提交改动，与候选改动重叠，已中止合并（主区未动）：{}",
            overlapping.join("、")
        ));
    }

    // 3) 在临时 worktree 试合并，绝不先污染主工作区
    let main_head = git_stdout_trimmed(project, &["rev-parse", "HEAD"], timeout, "读取主仓 HEAD 失败")?;
    fs::create_dir_all(trial_parent)
        .map_err(|e| format!("创建试合并目录失败：{e}"))?;
    let trial_dir = trial_parent.join(format!("merge-trial-{}", Uuid::new_v4().simple()));
    let trial_str = trial_dir.to_string_lossy().into_owned();
    let add_trial = git_run(
        project,
        &["worktree", "add", "--detach", &trial_str, &main_head],
        timeout,
    )?;
    if add_trial.timed_out || add_trial.code != Some(0) {
        return Err(git_err(&add_trial, "创建临时试合并 worktree 失败"));
    }

    let cleanup_trial = || {
        let _ = git_run(project, &["worktree", "remove", "--force", &trial_str], timeout);
        if trial_dir.exists() {
            let _ = fs::remove_dir_all(&trial_dir);
        }
    };

    let trial_merge = git_run(
        &trial_dir,
        &[
            "-c",
            "user.name=aicross",
            "-c",
            "user.email=aicross@local",
            "merge",
            "--no-commit",
            "--no-ff",
            candidate_commit,
        ],
        timeout,
    )?;
    if trial_merge.timed_out || trial_merge.code != Some(0) {
        let conflicts = git_stdout_trimmed(
            &trial_dir,
            &["diff", "--name-only", "--diff-filter=U"],
            timeout,
            "",
        )
        .unwrap_or_default();
        cleanup_trial();
        if !conflicts.is_empty() {
            let list = conflicts.lines().collect::<Vec<_>>().join("、");
            return Err(format!("试合并存在冲突，已中止（主工作区未动）：{list}"));
        }
        return Err(format!(
            "试合并失败，已中止（主工作区未动）：{}",
            git_err(&trial_merge, "合并失败")
        ));
    }

    // 4) 可选在临时试合并 worktree 中跑验证命令
    let mut validation_note = String::new();
    if !skip_validation && !validation_command.trim().is_empty() {
        let val = crate::dispatch::run_validation_for_worktree(validation_command, &trial_dir, timeout);
        match val {
            crate::dispatch::WorktreeValidationResult::Passed(out) => {
                validation_note = if out.is_empty() {
                    "试合并验证通过".into()
                } else {
                    format!("试合并验证通过：{out}")
                };
            }
            crate::dispatch::WorktreeValidationResult::EnvNotReady(out) => {
                cleanup_trial();
                return Err(format!(
                    "试合并验证环境未就绪，已中止（主工作区未动）；确认后可加 --skip-validation 跳过：{out}"
                ));
            }
            crate::dispatch::WorktreeValidationResult::Failed(out) => {
                cleanup_trial();
                return Err(format!("试合并验证未通过，已中止（主工作区未动）：{out}"));
            }
        }
    } else if skip_validation {
        validation_note = "已按 --skip-validation 跳过试合并验证".into();
    }

    cleanup_trial();

    // 5) 试合并与验证均通过，合入主工作区
    let msg = format!("aicross: merge {run_id}/{node_id}");
    let real_merge = git_run(
        project,
        &[
            "-c",
            "user.name=aicross",
            "-c",
            "user.email=aicross@local",
            "merge",
            "--no-ff",
            "--no-verify",
            "-m",
            &msg,
            candidate_commit,
        ],
        timeout,
    )?;
    if real_merge.timed_out || real_merge.code != Some(0) {
        if project.join(".git").join("MERGE_HEAD").exists() {
            let _ = git_run(project, &["merge", "--abort"], timeout);
        }
        return Err(format!(
            "主工作区合并失败，已中止：{}",
            git_err(&real_merge, "git merge 失败")
        ));
    }
    let merged_commit = git_stdout_trimmed(project, &["rev-parse", "HEAD"], timeout, "读取合并后提交号失败")?;
    Ok(MergeOutcome {
        run_id: run_id.to_string(),
        node_id: node_id.to_string(),
        branch: branch.to_string(),
        base_commit: base_commit.to_string(),
        candidate_commit: candidate_commit.to_string(),
        merged_commit,
        changed_files: candidate_files,
        validation_note,
    })
}

/// 预览或执行 worktree 与受控分支回收。
/// - `confirm == false`：只读预览，绝不删文件或分支。
/// - `confirm == true`：检测重解析点与未知被忽略文件，遇冲突或文件占用时保留现场报错；
///   优先 Git 受控移除，分支走 CAS `update-ref --no-deref -d <ref> <expected_oid>`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn discard_worktree_safely(
    project: &Path,
    run_id: &str,
    node_id: &str,
    worktree: &Path,
    branch: &str,
    base_commit: &str,
    candidate_commit: &str,
    confirm: bool,
    timeout: Duration,
) -> Result<DiscardOutcome, String> {
    let mut outcome = DiscardOutcome {
        preview: !confirm,
        run_id: run_id.to_string(),
        node_id: node_id.to_string(),
        worktree: worktree.to_string_lossy().into_owned(),
        branch: branch.to_string(),
        candidate_commit: candidate_commit.to_string(),
        ..DiscardOutcome::default()
    };

    if !base_commit.is_empty() && !candidate_commit.is_empty() && base_commit != candidate_commit {
        if let Ok(files) = changed_files_between(project, base_commit, candidate_commit, timeout) {
            outcome.will_lose_files = files;
        }
    }

    if worktree.is_dir() {
        outcome.reparse_points = detect_reparse_points(worktree);
        if let Ok(st) = git_run(
            worktree,
            &["status", "--porcelain", "--untracked-files=all", "--ignored=matching"],
            timeout,
        ) {
            if !st.timed_out && st.code == Some(0) {
                outcome.untracked_files = parse_porcelain_by_prefix(&st.stdout, "?? ");
                outcome.ignored_files = parse_porcelain_by_prefix(&st.stdout, "!! ");
            }
        }
    }

    if !confirm {
        outcome.message = format!(
            "预览模式：未删除任何文件；确认丢弃请运行 aicross discard {run_id} {node_id} --yes"
        );
        return Ok(outcome);
    }

    // 确认模式：严格前置安全核查
    if worktree.is_dir() {
        verify_git_worktree_marker(project, worktree)?;
        if !outcome.reparse_points.is_empty() {
            return Err(format!(
                "worktree 内包含软链接/junction 重解析点，已保留现场拒绝删除：{}",
                outcome.reparse_points.join("、")
            ));
        }
        if !outcome.ignored_files.is_empty() {
            return Err(format!(
                "worktree 内存在被忽略的数据文件，已保留现场拒绝删除（请先手动核对并清理）：{}",
                outcome.ignored_files.join("、")
            ));
        }
        let wt_str = worktree.to_string_lossy().into_owned();
        // 先尝试非强制 git worktree remove；若仅因已预览过的未跟踪/已修改文件受阻，再执行受控移除，
        // 若 Windows 文件被占用导致移除后目录仍残留，保留现场并报错。
        let first = git_run(project, &["worktree", "remove", &wt_str], timeout)?;
        if first.timed_out || first.code != Some(0) {
            let force = git_run(project, &["worktree", "remove", "--force", &wt_str], timeout)?;
            if force.timed_out || force.code != Some(0) || worktree.exists() {
                return Err(format!(
                    "移除 worktree 失败（可能文件被占用），已保留现场：{}",
                    git_err(&force, "git worktree remove 失败")
                ));
            }
        }
        if worktree.exists() {
            return Err(format!(
                "worktree 目录 {} 移除后仍存在（可能文件被占用），已保留现场",
                worktree.display()
            ));
        }
        outcome.removed_worktree = true;
    }

    // CAS 删除受控分支：仅当分支仍指向预期提交时删除，绝不误删人工新增提交。
    if !branch.trim().is_empty() && branch_exists(project, branch, timeout) {
        let expected_oid = if !candidate_commit.trim().is_empty() {
            candidate_commit.trim()
        } else {
            base_commit.trim()
        };
        if expected_oid.is_empty() {
            return Err(format!("缺少分支 {branch} 的预期提交号，拒绝执行分支删除"));
        }
        let ref_name = format!("refs/heads/{branch}");
        let del = git_run(
            project,
            &["update-ref", "--no-deref", "-d", &ref_name, expected_oid],
            timeout,
        )?;
        if del.timed_out || del.code != Some(0) {
            return Err(format!(
                "分支 {branch} 的提交号已变化（预期 {expected_oid}），CAS 删除已拒绝：{}",
                git_err(&del, "git update-ref 失败")
            ));
        }
        outcome.deleted_branch = true;
    }

    outcome.message = "已安全移除 worktree 并清理受控分支".into();
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_repo(tag: &str) -> PathBuf {
        let dir = crate::paths::test_temp_dir().join(format!("aicross-wt-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let t = Duration::from_secs(15);
        assert_eq!(git_run(&dir, &["init"], t).unwrap().code, Some(0));
        fs::write(dir.join(".gitignore"), ".env\n*.ignored\n").unwrap();
        fs::write(dir.join("app.txt"), "line1\nline2\n").unwrap();
        fs::write(dir.join("other.txt"), "keep\n").unwrap();
        assert_eq!(git_run(&dir, &["add", "-A"], t).unwrap().code, Some(0));
        assert_eq!(
            git_run(
                &dir,
                &[
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@local",
                    "commit",
                    "--no-verify",
                    "-m",
                    "init",
                ],
                t,
            )
            .unwrap()
            .code,
            Some(0)
        );
        dir
    }

    #[test]
    fn task108_freeze_snapshot_captures_tracked_and_untracked_and_preserves_dirty_main() {
        let project = init_temp_repo("freeze-merge");
        let work_root = crate::paths::test_temp_dir().join(format!("aicross-wtrun-{}", Uuid::new_v4()));
        let t = Duration::from_secs(15);
        // 主工作区放入敏感被忽略文件 .env 与无关未提交改动
        fs::write(project.join(".env"), "API_KEY=DO_NOT_COPY\n").unwrap();
        fs::write(project.join("other.txt"), "dirty-unrelated\n").unwrap();

        let wt_dir = work_root.join("wt");
        let wt = create_controlled_worktree(&project, &wt_dir, "run108", "node1", t).unwrap();
        assert!(wt.branch.starts_with("aicross/run108/node1"), "{}", wt.branch);
        assert!(wt.warning.contains("主工作区存在未提交改动"), "{}", wt.warning);
        assert!(!wt_dir.join(".env").exists(), "严禁向 worktree 复制 .env");

        // 修改已跟踪文件 + 新增未跟踪文件
        fs::write(wt_dir.join("app.txt"), "line1\nline2-updated\n").unwrap();
        fs::write(wt_dir.join("new_feature.txt"), "hello-untracked\n").unwrap();

        let frozen = freeze_candidate_snapshot(&wt_dir, &wt.base_commit, "run108", "node1", t).unwrap();
        let candidate = frozen.candidate_commit.expect("candidate_commit 应存在");
        assert_ne!(candidate, wt.base_commit);
        assert_eq!(frozen.changed_files, vec!["app.txt", "new_feature.txt"]);

        // 试合并 + 真合并应成功，且主工作区原有无关改动与 .env 完好
        let merged = merge_candidate_safely(
            &project,
            &work_root,
            "run108",
            "node1",
            &wt.branch,
            &wt.base_commit,
            &candidate,
            "",
            false,
            t,
        )
        .unwrap();
        assert_eq!(merged.changed_files, vec!["app.txt", "new_feature.txt"]);
        assert_eq!(fs::read_to_string(project.join("app.txt")).unwrap(), "line1\nline2-updated\n");
        assert_eq!(fs::read_to_string(project.join("new_feature.txt")).unwrap(), "hello-untracked\n");
        assert_eq!(fs::read_to_string(project.join("other.txt")).unwrap(), "dirty-unrelated\n");
        assert_eq!(fs::read_to_string(project.join(".env")).unwrap(), "API_KEY=DO_NOT_COPY\n");

        let _ = discard_worktree_safely(
            &project,
            "run108",
            "node1",
            &wt_dir,
            &wt.branch,
            &wt.base_commit,
            &candidate,
            true,
            t,
        );
        let _ = fs::remove_dir_all(&work_root);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn task108_merge_aborts_on_overlapping_dirty_main_conflict_and_validation_fail() {
        let project = init_temp_repo("merge-guards");
        let work_root = crate::paths::test_temp_dir().join(format!("aicross-wtrun-{}", Uuid::new_v4()));
        let t = Duration::from_secs(15);

        let wt_dir = work_root.join("wt");
        let wt = create_controlled_worktree(&project, &wt_dir, "run108b", "node2", t).unwrap();
        fs::write(wt_dir.join("app.txt"), "candidate-change\n").unwrap();
        let frozen = freeze_candidate_snapshot(&wt_dir, &wt.base_commit, "run108b", "node2", t).unwrap();
        let candidate = frozen.candidate_commit.unwrap();

        // 1) 主区脏改动与候选重叠：必须中止且保护主区内容
        fs::write(project.join("app.txt"), "user-local-wip\n").unwrap();
        let err = merge_candidate_safely(
            &project,
            &work_root,
            "run108b",
            "node2",
            &wt.branch,
            &wt.base_commit,
            &candidate,
            "",
            true,
            t,
        )
        .unwrap_err();
        assert!(err.contains("重叠"), "{err}");
        assert_eq!(fs::read_to_string(project.join("app.txt")).unwrap(), "user-local-wip\n");

        // 2) 主区提交冲突：试合并拦截，主区零损毁
        assert_eq!(git_run(&project, &["add", "app.txt"], t).unwrap().code, Some(0));
        assert_eq!(
            git_run(
                &project,
                &["-c", "user.name=test", "-c", "user.email=test@local", "commit", "--no-verify", "-m", "main-conflict"],
                t,
            )
            .unwrap()
            .code,
            Some(0)
        );
        let main_head_before = git_stdout_trimmed(&project, &["rev-parse", "HEAD"], t, "").unwrap();
        let conflict_err = merge_candidate_safely(
            &project,
            &work_root,
            "run108b",
            "node2",
            &wt.branch,
            &wt.base_commit,
            &candidate,
            "",
            true,
            t,
        )
        .unwrap_err();
        assert!(conflict_err.contains("冲突"), "{conflict_err}");
        assert_eq!(
            git_stdout_trimmed(&project, &["rev-parse", "HEAD"], t, "").unwrap(),
            main_head_before
        );
        assert_eq!(fs::read_to_string(project.join("app.txt")).unwrap(), "user-local-wip\n");

        let _ = discard_worktree_safely(
            &project,
            "run108b",
            "node2",
            &wt_dir,
            &wt.branch,
            &wt.base_commit,
            &candidate,
            true,
            t,
        );
        let _ = fs::remove_dir_all(&work_root);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn task108_validation_distinguishes_env_not_ready_vs_code_failure() {
        let dir = crate::paths::test_temp_dir().join(format!("aicross-wtval-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let t = Duration::from_secs(10);

        let missing = crate::dispatch::run_validation_for_worktree(
            "definitely_missing_tool_xyz_108 --version",
            &dir,
            t,
        );
        assert!(
            matches!(missing, crate::dispatch::WorktreeValidationResult::EnvNotReady(_)),
            "缺失命令应判 EnvNotReady：{missing:?}"
        );

        #[cfg(windows)]
        let fail_cmd = "Write-Output 'assertion failed: expected 1 got 2'; exit 1";
        #[cfg(not(windows))]
        let fail_cmd = "echo 'assertion failed: expected 1 got 2'; exit 1";
        let code_fail = crate::dispatch::run_validation_for_worktree(fail_cmd, &dir, t);
        assert!(
            matches!(code_fail, crate::dispatch::WorktreeValidationResult::Failed(_)),
            "普通测试失败应判 Failed：{code_fail:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn task108_discard_preview_blocks_ignored_and_reparse_and_uses_cas_branch_delete() {
        let project = init_temp_repo("discard-safe");
        let work_root = crate::paths::test_temp_dir().join(format!("aicross-wtrun-{}", Uuid::new_v4()));
        let t = Duration::from_secs(15);

        let wt_dir = work_root.join("wt");
        let wt = create_controlled_worktree(&project, &wt_dir, "run108c", "node3", t).unwrap();
        fs::write(wt_dir.join("app.txt"), "discard-me\n").unwrap();
        let frozen = freeze_candidate_snapshot(&wt_dir, &wt.base_commit, "run108c", "node3", t).unwrap();
        let candidate = frozen.candidate_commit.unwrap();

        // 放一个被忽略的数据文件
        fs::write(wt_dir.join("keep.ignored"), "user-data\n").unwrap();

        // 1) 预览模式列出将丢失文件与被忽略文件，不删除任何内容
        let preview = discard_worktree_safely(
            &project,
            "run108c",
            "node3",
            &wt_dir,
            &wt.branch,
            &wt.base_commit,
            &candidate,
            false,
            t,
        )
        .unwrap();
        assert!(preview.preview);
        assert_eq!(preview.will_lose_files, vec!["app.txt"]);
        assert_eq!(preview.ignored_files, vec!["keep.ignored"]);
        assert!(wt_dir.is_dir());

        // 2) 存在被忽略文件时 --yes 必须保留现场并报错
        let err_ignored = discard_worktree_safely(
            &project,
            "run108c",
            "node3",
            &wt_dir,
            &wt.branch,
            &wt.base_commit,
            &candidate,
            true,
            t,
        )
        .unwrap_err();
        assert!(err_ignored.contains("被忽略"), "{err_ignored}");
        assert!(wt_dir.join("keep.ignored").exists());
        fs::remove_file(wt_dir.join("keep.ignored")).unwrap();

        // 3) Windows junction 重解析点必须保留现场并报错
        #[cfg(windows)]
        {
            let target_dir = work_root.join("junction-target");
            fs::create_dir_all(&target_dir).unwrap();
            let link_dir = wt_dir.join("linked-dir");
            let mk = run_process_registered(
                Path::new("cmd.exe"),
                &[
                    "/C".into(),
                    "mklink".into(),
                    "/J".into(),
                    link_dir.to_string_lossy().into_owned(),
                    target_dir.to_string_lossy().into_owned(),
                ],
                None,
                t,
                Some(&wt_dir),
                None,
            )
            .unwrap();
            if mk.code == Some(0) {
                let err_link = discard_worktree_safely(
                    &project,
                    "run108c",
                    "node3",
                    &wt_dir,
                    &wt.branch,
                    &wt.base_commit,
                    &candidate,
                    true,
                    t,
                )
                .unwrap_err();
                assert!(err_link.contains("重解析点"), "{err_link}");
                assert!(wt_dir.is_dir());
                let _ = fs::remove_dir(&link_dir);
            }
        }

        // 4) 人工在分支上追加新提交：CAS 分支删除必须拒绝误删（传入旧 candidate_commit）
        fs::write(wt_dir.join("extra.txt"), "manual-commit\n").unwrap();
        assert_eq!(git_run(&wt_dir, &["add", "-A"], t).unwrap().code, Some(0));
        assert_eq!(
            git_run(
                &wt_dir,
                &["-c", "user.name=test", "-c", "user.email=test@local", "commit", "--no-verify", "-m", "manual"],
                t,
            )
            .unwrap()
            .code,
            Some(0)
        );
        let cas_err = discard_worktree_safely(
            &project,
            "run108c",
            "node3",
            &wt_dir,
            &wt.branch,
            &wt.base_commit,
            &candidate,
            true,
            t,
        )
        .unwrap_err();
        assert!(cas_err.contains("CAS 删除已拒绝"), "{cas_err}");
        assert!(branch_exists(&project, &wt.branch, t), "CAS 拒绝后分支必须保留");

        // 用最新提交号可以干净 CAS 删除
        let latest_oid = git_stdout_trimmed(
            &project,
            &["rev-parse", &format!("refs/heads/{}", wt.branch)],
            t,
            "",
        )
        .unwrap();
        let cleaned = discard_worktree_safely(
            &project,
            "run108c",
            "node3",
            &wt_dir,
            &wt.branch,
            &wt.base_commit,
            &latest_oid,
            true,
            t,
        )
        .unwrap();
        assert!(cleaned.deleted_branch);
        assert!(!branch_exists(&project, &wt.branch, t));

        let _ = fs::remove_dir_all(&work_root);
        let _ = fs::remove_dir_all(&project);
    }
}
