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
    pub modified_files: Vec<String>,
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

/// 通过 `git rev-parse --git-path <name>` 解析仓库元数据路径（兼容子目录与 linked worktree）。
fn git_path(repo: &Path, name: &str, timeout: Duration) -> Result<PathBuf, String> {
    let raw = git_stdout_trimmed(repo, &["rev-parse", "--git-path", name], timeout, "解析 git 元数据路径失败")?;
    let p = PathBuf::from(&raw);
    Ok(if p.is_absolute() { p } else { repo.join(p) })
}

fn git_common_dir(repo: &Path, timeout: Duration) -> Result<PathBuf, String> {
    let raw = git_stdout_trimmed(repo, &["rev-parse", "--git-common-dir"], timeout, "解析 git 公共目录失败")?;
    let p = PathBuf::from(&raw);
    Ok(if p.is_absolute() { p } else { repo.join(p) })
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

fn is_controlled_branch(branch: &str) -> bool {
    let b = branch.trim();
    b.starts_with("aicross/") && b.len() > "aicross/".len() && !b.contains("..")
}

/// 区分分支存在 / 不存在 / Git 查询失败（绝不把超时或报错静默当成「分支不存在」）。
fn check_branch_exists(project: &Path, branch: &str, timeout: Duration) -> Result<bool, String> {
    let ref_name = format!("refs/heads/{branch}");
    let res = git_run(project, &["show-ref", "--verify", "--quiet", &ref_name], timeout)?;
    if res.timed_out {
        return Err(format!("查询分支 {branch} 超时"));
    }
    match res.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(git_err(&res, &format!("查询分支 {branch} 失败"))),
    }
}

#[derive(Debug, Default)]
struct PorcelainZStatus {
    modified: Vec<String>,
    untracked: Vec<String>,
    ignored: Vec<String>,
    all_non_ignored: Vec<String>,
}

/// 解析 `git status --porcelain=v1 -z`（NUL 分隔，完整支持中文 UTF-8、空格、引号、` -> ` 与重命名源/目标双路径）。
fn parse_porcelain_z(stdout: &str) -> PorcelainZStatus {
    let mut out = PorcelainZStatus::default();
    let mut iter = stdout.split('\0');
    while let Some(entry) = iter.next() {
        if entry.len() < 4 {
            continue;
        }
        let code = &entry[..2];
        let path1 = entry[3..].replace('\\', "/");
        if path1.is_empty() {
            continue;
        }
        if code == "??" {
            out.untracked.push(path1.clone());
            out.all_non_ignored.push(path1);
        } else if code == "!!" {
            out.ignored.push(path1);
        } else {
            out.modified.push(path1.clone());
            out.all_non_ignored.push(path1);
            // -z 格式下，重命名/复制（R/C）后紧跟一个 NUL 分隔的原始路径
            let bytes = code.as_bytes();
            if matches!(bytes[0], b'R' | b'C') || matches!(bytes[1], b'R' | b'C') {
                if let Some(orig) = iter.next() {
                    let orig_clean = orig.replace('\\', "/");
                    if !orig_clean.is_empty() {
                        out.modified.push(orig_clean.clone());
                        out.all_non_ignored.push(orig_clean);
                    }
                }
            }
        }
    }
    for list in [&mut out.modified, &mut out.untracked, &mut out.ignored, &mut out.all_non_ignored] {
        list.sort();
        list.dedup();
    }
    out
}

fn git_status_z(repo: &Path, include_ignored: bool, timeout: Duration) -> Result<PorcelainZStatus, String> {
    let args: Vec<&str> = if include_ignored {
        vec!["status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignored=matching"]
    } else {
        vec!["status", "--porcelain=v1", "-z", "--untracked-files=all"]
    };
    let res = git_run(repo, &args, timeout)?;
    if res.timed_out || res.code != Some(0) {
        return Err(git_err(&res, "读取 Git 工作区状态失败"));
    }
    if res.truncated || res.drain_timed_out {
        return Err("Git 状态输出被截断，为防止遗漏文件已中止操作".into());
    }
    Ok(parse_porcelain_z(&res.stdout))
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
    let dirty_status = git_status_z(project, false, timeout)?;
    let warning = if !dirty_status.all_non_ignored.is_empty() {
        "主工作区存在未提交改动，worktree 基于 HEAD 创建（不包含主区未提交改动）".to_string()
    } else {
        String::new()
    };

    let base_branch = controlled_branch_name(run_id, node_id);
    let branch = if check_branch_exists(project, &base_branch, timeout)? {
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
    let status = git_status_z(worktree, false, timeout)?;
    if status.all_non_ignored.is_empty() {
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
            "-c",
            "commit.gpgsign=false",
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

/// 使用 `git diff --name-status -z` 获取精确变动路径清单（含重命名源/目标双路径，零转义失真）。
pub(crate) fn changed_files_between(
    repo: &Path,
    base_commit: &str,
    candidate_commit: &str,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    let res = git_run(
        repo,
        &["diff", "--name-status", "-z", base_commit, candidate_commit],
        timeout,
    )?;
    if res.timed_out || res.code != Some(0) {
        return Err(git_err(&res, "计算候选改动文件清单失败"));
    }
    if res.truncated || res.drain_timed_out {
        return Err("Git 差异清单输出被截断，已中止操作".into());
    }
    let mut files = Vec::new();
    let mut iter = res.stdout.split('\0');
    while let Some(status) = iter.next() {
        if status.is_empty() {
            continue;
        }
        let Some(p1) = iter.next() else { break };
        if !p1.is_empty() {
            files.push(p1.replace('\\', "/"));
        }
        if status.starts_with('R') || status.starts_with('C') {
            if let Some(p2) = iter.next() {
                if !p2.is_empty() {
                    files.push(p2.replace('\\', "/"));
                }
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// 严格检测 worktree 验证失败是否属于「命令/测试运行器本身缺失」的环境未就绪。
/// 绝不匹配 `node_modules`、`Cannot find module './foo'`、`ENOENT` 等业务代码或断言堆栈常见词。
pub(crate) fn looks_like_env_not_ready(output: &str) -> bool {
    use regex::Regex;
    use std::sync::OnceLock;
    static RE_POSIX_NOT_FOUND: OnceLock<Regex> = OnceLock::new();

    let lower = output.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "commandnotfoundexception",
        "is not recognized as the name of a cmdlet",
        "is not recognized as a name of a cmdlet",
        "not recognized as an internal or external command",
        "command not found",
        "no module named pytest",
        "no module named 'pytest'",
    ];
    let posix_shell_not_found = RE_POSIX_NOT_FOUND
        .get_or_init(|| {
            Regex::new(
                r"(?m)^\s*(?:[a-z0-9_./-]*?(?:sh|dash|ash|bash|zsh)): (?:\d+: )?[^\r\n:]+: not found\s*$",
            )
            .unwrap()
        })
        .is_match(&lower);
    PATTERNS.iter().any(|p| lower.contains(p))
        || posix_shell_not_found
        || output.contains("不是内部或外部命令")
}

/// 严格扫描目录自身及全部子目录中的符号链接与 Windows 重解析点（junction/symlink）。
/// 遇到读目录或读取元数据失败时立刻返回 Err（绝不静默跳过后放行删除）。
pub(crate) fn detect_reparse_points(root: &Path) -> Result<Vec<String>, String> {
    let root_meta = fs::symlink_metadata(root)
        .map_err(|e| format!("检查目录 {} 元数据失败：{e}", root.display()))?;
    if is_link_or_reparse(&root_meta) {
        return Ok(vec![".".to_string()]);
    }
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|e| format!("扫描目录 {} 失败，已中止删除：{e}", dir.display()))?;
        for entry_res in entries {
            let entry = entry_res
                .map_err(|e| format!("枚举目录 {} 条目失败，已中止删除：{e}", dir.display()))?;
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("读取 {} 元数据失败，已中止删除：{e}", path.display()))?;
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
    Ok(found)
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

/// 双向验证该目录确属 `project` 注册下的 Git worktree 且（若给了受控分支）当前检出该分支。
fn verify_git_worktree_ownership(
    project: &Path,
    worktree: &Path,
    expected_branch: &str,
    timeout: Duration,
) -> Result<(), String> {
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
    let common_git = git_common_dir(project, timeout)?;
    let canon_common_git = fs::canonicalize(&common_git)
        .map_err(|e| format!("解析主仓 git 公共目录失败：{e}"))?;
    let canon_gitdir = fs::canonicalize(&resolved_gitdir)
        .map_err(|e| format!("解析 worktree gitdir 失败：{e}"))?;
    if !canon_gitdir.starts_with(canon_common_git.join("worktrees")) {
        return Err(format!(
            "worktree 指针 {} 不属于主仓 {}，拒绝删除",
            canon_gitdir.display(),
            project.display()
        ));
    }
    // 反向校验：gitdir/gitdir 文件必须存在且指回本 worktree/.git（不可读或不一致一律拒绝）
    let back_ptr = resolved_gitdir.join("gitdir");
    let back_text = fs::read_to_string(&back_ptr)
        .map_err(|e| format!("读取 worktree 反向指针 {} 失败，拒绝删除：{e}", back_ptr.display()))?;
    let raw_back = PathBuf::from(back_text.trim());
    let back_path = if raw_back.is_absolute() {
        raw_back
    } else {
        resolved_gitdir.join(raw_back)
    };
    let canon_back = fs::canonicalize(&back_path)
        .map_err(|e| format!("解析 worktree 反向指针 {} 失败，拒绝删除：{e}", back_path.display()))?;
    let canon_git_file = fs::canonicalize(&git_file)
        .map_err(|e| format!("解析 {} 失败，拒绝删除：{e}", git_file.display()))?;
    if canon_back != canon_git_file {
        return Err(format!(
            "worktree 双向指针不一致（{} != {}），拒绝删除",
            canon_back.display(),
            canon_git_file.display()
        ));
    }
    // 核对 worktree 当前检出的受控分支与预期完全一致（detached HEAD 或读取失败一律拒绝）
    if !expected_branch.trim().is_empty() {
        let checked_out = git_stdout_trimmed(
            worktree,
            &["symbolic-ref", "--short", "-q", "HEAD"],
            timeout,
            "读取 worktree 当前分支失败（可能处于 detached HEAD）",
        )?;
        if checked_out != expected_branch.trim() {
            return Err(format!(
                "目录 {} 当前检出分支为 {}，与节点受控分支 {} 不一致，拒绝删除",
                worktree.display(),
                checked_out,
                expected_branch
            ));
        }
    }
    Ok(())
}

fn normalize_worktree_path_str(p: &Path) -> String {
    let s = p
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let s = s.strip_prefix("//?/").unwrap_or(&s).to_string();
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

/// 查询仓库所有注册 worktree，检查目标受控分支是否仍被其他工作树检出（如 `git worktree move` 移走后）。
fn branch_checked_out_elsewhere(
    project: &Path,
    branch: &str,
    expected_worktree: &Path,
    timeout: Duration,
) -> Result<Option<String>, String> {
    let res = git_run(project, &["worktree", "list", "--porcelain", "-z"], timeout)?;
    if res.timed_out || res.code != Some(0) {
        return Err(git_err(&res, "读取已注册 worktree 列表失败"));
    }
    if res.truncated || res.drain_timed_out {
        return Err("git worktree list 输出被截断，已中止清理".into());
    }
    let target_ref = format!("refs/heads/{}", branch.trim());
    let expected_canon = fs::canonicalize(expected_worktree).ok();
    let expected_norm = normalize_worktree_path_str(expected_worktree);

    let check_stanza = |path: Option<String>, branch_ref: Option<String>, _prunable: bool| -> Option<String> {
        let p = path?;
        if branch_ref.as_deref() != Some(target_ref.as_str()) {
            return None;
        }
        let same_canon = expected_canon
            .as_ref()
            .zip(fs::canonicalize(&p).ok().as_ref())
            .is_some_and(|(a, b)| a == b);
        let same_norm = normalize_worktree_path_str(Path::new(&p)) == expected_norm;
        if same_canon || same_norm {
            None
        } else {
            Some(p)
        }
    };

    let mut cur_path: Option<String> = None;
    let mut cur_branch: Option<String> = None;
    let mut cur_prunable = false;
    for entry in res.stdout.split('\0') {
        if entry.is_empty() {
            if let Some(other) = check_stanza(cur_path.take(), cur_branch.take(), cur_prunable) {
                return Ok(Some(other));
            }
            cur_prunable = false;
            continue;
        }
        if let Some(p) = entry.strip_prefix("worktree ") {
            cur_path = Some(p.to_string());
        } else if let Some(b) = entry.strip_prefix("branch ") {
            cur_branch = Some(b.to_string());
        } else if entry == "prunable" || entry.starts_with("prunable ") {
            cur_prunable = true;
        }
    }
    if let Some(other) = check_stanza(cur_path, cur_branch, cur_prunable) {
        return Ok(Some(other));
    }
    Ok(None)
}

/// 核查主仓是否已有未结束的 Git 操作（merge / cherry-pick / rebase）。
fn ensure_no_in_progress_git_op(project: &Path, timeout: Duration) -> Result<(), String> {
    for (marker, label) in [
        ("MERGE_HEAD", "合并（merge）"),
        ("CHERRY_PICK_HEAD", "拣选（cherry-pick）"),
        ("REBASE_HEAD", "变基（rebase）"),
        ("rebase-merge", "变基（rebase）"),
        ("rebase-apply", "补丁/变基（rebase）"),
    ] {
        let path = git_path(project, marker, timeout)?;
        if path.exists() {
            return Err(format!(
                "主工作区存在未完成的 Git {label} 操作，已中止合并（不会触碰您当前的进度）"
            ));
        }
    }
    Ok(())
}

/// RAII 临时试合并工作树守护：任何 `?` 提前返回都会自动尝试清理临时目录。
struct TrialWorktreeGuard<'a> {
    project: &'a Path,
    trial_dir: PathBuf,
    timeout: Duration,
    cleaned: bool,
}

impl<'a> TrialWorktreeGuard<'a> {
    fn cleanup(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        let trial_str = self.trial_dir.to_string_lossy().into_owned();
        let _ = git_run(self.project, &["worktree", "remove", "--force", &trial_str], self.timeout);
        if self.trial_dir.exists() {
            let _ = fs::remove_dir_all(&self.trial_dir);
        }
    }
}

impl Drop for TrialWorktreeGuard<'_> {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn check_main_overlap(
    project: &Path,
    candidate_files: &[String],
    timeout: Duration,
) -> Result<(), String> {
    let main_status = git_status_z(project, true, timeout)?;
    let main_exact: HashSet<String> = main_status
        .all_non_ignored
        .iter()
        .chain(main_status.ignored.iter())
        .cloned()
        .collect();
    // 目录级忽略项（如 `dist/`）按前缀匹配候选路径（如 `dist/app.js`）
    let ignored_dirs: Vec<String> = main_status
        .ignored
        .iter()
        .filter(|p| p.ends_with('/'))
        .cloned()
        .collect();
    let mut overlapping: Vec<String> = Vec::new();
    for path in candidate_files {
        if main_exact.contains(path) || ignored_dirs.iter().any(|dir| path.starts_with(dir)) {
            overlapping.push(path.clone());
            continue;
        }
        // 兜底：若该路径在主区磁盘上已存在但未被 Git 跟踪（例如位于忽略目录内的本地文件），同样拦截防止被合并静默覆盖
        let disk_path = project.join(path);
        if disk_path.exists() {
            let tracked = git_run(project, &["ls-files", "--error-unmatch", "--", path], timeout)
                .is_ok_and(|r| !r.timed_out && r.code == Some(0));
            if !tracked {
                overlapping.push(path.clone());
            }
        }
    }
    if !overlapping.is_empty() {
        return Err(format!(
            "主工作区以下文件存在未提交改动或本地忽略文件，与候选改动重叠，已中止合并（主区未动）：{}",
            overlapping.join("、")
        ));
    }
    Ok(())
}

/// 在临时 worktree 试合并并可选跑验证；仅当全部通过、主仓分支/HEAD 未漂移且主区无重叠时才合入主区。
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
    if !is_controlled_branch(branch) {
        return Err(format!("分支 {branch} 不在受控命名空间 aicross/ 内，拒绝合并"));
    }
    if candidate_commit.trim().is_empty() {
        return Err("节点没有已冻结的候选快照提交，无法合并".into());
    }
    if candidate_commit == base_commit {
        return Err("候选快照与基准提交相同，没有可合并的改动".into());
    }

    // 0) 绝不侵入用户主区已在进行中的 merge/rebase/cherry-pick
    ensure_no_in_progress_git_op(project, timeout)?;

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

    // 2) 核验 base_commit 是主仓当前 HEAD 的祖先，防止跨分支误带入未经审阅的祖先提交
    let ancestor = git_run(project, &["merge-base", "--is-ancestor", base_commit, "HEAD"], timeout)?;
    if ancestor.timed_out || ancestor.code != Some(0) {
        return Err(format!(
            "候选基准提交 {base_commit} 不是主工作区当前 HEAD 的祖先（可能已切换分支或变基），为防带入未经审阅的提交已中止合并"
        ));
    }

    // 3) 计算候选改动文件（-z 零转义失真），并核查主工作区脏改动与本地忽略文件重叠
    let candidate_files = changed_files_between(project, base_commit, candidate_commit, timeout)?;
    if candidate_files.is_empty() {
        return Err("候选快照没有改动文件，无需合并".into());
    }
    check_main_overlap(project, &candidate_files, timeout)?;

    // 4) 记录主仓当前分支与 HEAD，在临时 worktree 试合并，绝不先污染主工作区
    let main_branch_before = git_stdout_trimmed(project, &["symbolic-ref", "--short", "-q", "HEAD"], timeout, "")
        .unwrap_or_default();
    let main_head_before = git_stdout_trimmed(project, &["rev-parse", "HEAD"], timeout, "读取主仓 HEAD 失败")?;
    fs::create_dir_all(trial_parent)
        .map_err(|e| format!("创建试合并目录失败：{e}"))?;
    let trial_dir = trial_parent.join(format!("merge-trial-{}", Uuid::new_v4().simple()));
    let trial_str = trial_dir.to_string_lossy().into_owned();
    let add_trial = git_run(
        project,
        &["worktree", "add", "--detach", &trial_str, &main_head_before],
        timeout,
    )?;
    if add_trial.timed_out || add_trial.code != Some(0) {
        return Err(git_err(&add_trial, "创建临时试合并 worktree 失败"));
    }
    let mut trial_guard = TrialWorktreeGuard {
        project,
        trial_dir: trial_dir.clone(),
        timeout,
        cleaned: false,
    };

    let trial_merge = git_run(
        &trial_dir,
        &[
            "-c",
            "user.name=aicross",
            "-c",
            "user.email=aicross@local",
            "-c",
            "commit.gpgsign=false",
            "merge",
            "--no-commit",
            "--no-ff",
            "--no-overwrite-ignore",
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
        trial_guard.cleanup();
        if !conflicts.is_empty() {
            let list = conflicts.lines().collect::<Vec<_>>().join("、");
            return Err(format!("试合并存在冲突，已中止（主工作区未动）：{list}"));
        }
        return Err(format!(
            "试合并失败，已中止（主工作区未动）：{}",
            git_err(&trial_merge, "合并失败")
        ));
    }

    // 5) 可选在临时试合并 worktree 中跑验证命令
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
                trial_guard.cleanup();
                return Err(format!(
                    "试合并验证环境未就绪，已中止（主工作区未动）；确认后可加 --skip-validation 跳过：{out}"
                ));
            }
            crate::dispatch::WorktreeValidationResult::Failed(out) => {
                trial_guard.cleanup();
                return Err(format!("试合并验证未通过，已中止（主工作区未动）：{out}"));
            }
        }
    } else if skip_validation {
        validation_note = "已按 --skip-validation 跳过试合并验证".into();
    }

    trial_guard.cleanup();

    // 6) 真合并前二次核验：主仓分支、HEAD、进行中操作与脏文件重叠均未在验证期间漂移
    ensure_no_in_progress_git_op(project, timeout)?;
    let main_branch_now = git_stdout_trimmed(project, &["symbolic-ref", "--short", "-q", "HEAD"], timeout, "")
        .unwrap_or_default();
    let main_head_now = git_stdout_trimmed(project, &["rev-parse", "HEAD"], timeout, "复核主仓 HEAD 失败")?;
    if main_branch_now != main_branch_before || main_head_now != main_head_before {
        return Err(format!(
            "试合并验证期间主工作区分支或 HEAD 已变化（{main_branch_before}@{main_head_before} -> {main_branch_now}@{main_head_now}），为确保合并与已验证版本一致已中止"
        ));
    }
    check_main_overlap(project, &candidate_files, timeout)?;

    // 7) 试合并与复核均通过，合入主工作区（--no-overwrite-ignore 保护本地被忽略文件）
    let msg = format!("aicross: merge {run_id}/{node_id}");
    let real_merge = git_run(
        project,
        &[
            "-c",
            "user.name=aicross",
            "-c",
            "user.email=aicross@local",
            "-c",
            "commit.gpgsign=false",
            "merge",
            "--no-ff",
            "--no-verify",
            "--no-overwrite-ignore",
            "-m",
            &msg,
            candidate_commit,
        ],
        timeout,
    )?;
    if real_merge.timed_out || real_merge.code != Some(0) {
        let merge_head = git_path(project, "MERGE_HEAD", timeout).ok();
        let owned_merge = merge_head.as_ref().is_some_and(|p| {
            fs::read_to_string(p)
                .ok()
                .is_some_and(|content| content.lines().any(|l| l.trim() == candidate_commit))
        });
        let abort_note = if owned_merge {
            match git_run(project, &["merge", "--abort"], timeout) {
                Ok(ab) if !ab.timed_out && ab.code == Some(0) => "已自动执行 git merge --abort 回滚本次合并",
                _ => "注意：git merge --abort 未成功，请先检查主工作区状态",
            }
        } else {
            "未确认属于本次操作的合并态，已保留主工作区现场未执行 abort"
        };
        return Err(format!(
            "主工作区合并失败（{abort_note}）：{}",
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
/// - `confirm == true`：前置核验受控分支归属与预期 OID、严格扫描重解析点/被忽略文件/未提交人工改动，
///   任一安全检查失败即中止；绝不无差别升级 `--force`，分支走 CAS 删除。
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
        outcome.will_lose_files = changed_files_between(project, base_commit, candidate_commit, timeout)?;
    }

    let wt_exists = worktree
        .try_exists()
        .map_err(|e| format!("检查 worktree 路径 {} 失败：{e}", worktree.display()))?;
    if wt_exists {
        outcome.reparse_points = detect_reparse_points(worktree)?;
        let st = git_status_z(worktree, true, timeout)?;
        outcome.modified_files = st.modified;
        outcome.untracked_files = st.untracked;
        outcome.ignored_files = st.ignored;
    }

    if !confirm {
        outcome.message = format!(
            "预览模式：未删除任何文件；确认丢弃请运行 aicross discard {run_id} {node_id} --yes"
        );
        return Ok(outcome);
    }

    // 确认模式：在执行任何破坏性删除前，先完成全部只读前置核验（避免删完目录才发现分支已变化或被其他工作树使用）。
    let has_branch_to_delete = if !branch.trim().is_empty() {
        if !is_controlled_branch(branch) {
            return Err(format!("分支 {branch} 不在受控命名空间 aicross/ 内，拒绝删除"));
        }
        check_branch_exists(project, branch, timeout)?
    } else {
        false
    };
    let expected_oid = if !candidate_commit.trim().is_empty() {
        candidate_commit.trim()
    } else {
        base_commit.trim()
    };
    if has_branch_to_delete {
        if expected_oid.is_empty() {
            return Err(format!("缺少分支 {branch} 的预期提交号，拒绝执行清理"));
        }
        if let Some(other_wt) = branch_checked_out_elsewhere(project, branch, worktree, timeout)? {
            return Err(format!(
                "分支 {branch} 当前正被其他工作树 {other_wt} 检出，拒绝删除"
            ));
        }
        let ref_name = format!("refs/heads/{branch}");
        let actual_oid = git_stdout_trimmed(
            project,
            &["rev-parse", "--verify", &ref_name],
            timeout,
            &format!("读取分支 {branch} 提交号失败"),
        )?;
        if actual_oid != expected_oid {
            return Err(format!(
                "分支 {branch} 的提交号已变化（预期 {expected_oid}，当前 {actual_oid}），CAS 删除已拒绝且未触碰 worktree"
            ));
        }
    }

    if wt_exists {
        verify_git_worktree_ownership(project, worktree, branch, timeout)?;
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
        if !outcome.modified_files.is_empty() || !outcome.untracked_files.is_empty() {
            let mut dirty = outcome.modified_files.clone();
            dirty.extend(outcome.untracked_files.clone());
            dirty.sort();
            dirty.dedup();
            return Err(format!(
                "worktree 内存在冻结后的未提交改动或未跟踪文件，已保留现场拒绝强制删除：{}",
                dirty.join("、")
            ));
        }
        let wt_str = worktree.to_string_lossy().into_owned();
        // 仅执行非强制 git worktree remove；遇到文件占用等失败时绝不盲目升级 --force。
        let removed = git_run(project, &["worktree", "remove", &wt_str], timeout)?;
        if removed.timed_out || removed.code != Some(0) || worktree.exists() {
            let state = if worktree.exists() {
                "目录仍存在（可能部分文件被占用，请人工核对剩余文件）"
            } else {
                "Git 返回错误"
            };
            return Err(format!(
                "移除 worktree 失败（{state}）：{}",
                git_err(&removed, "git worktree remove 失败")
            ));
        }
        outcome.removed_worktree = true;
    }

    // CAS 删除受控分支：仅当分支仍指向预期提交时删除，绝不误删并发新增提交。
    if has_branch_to_delete {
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

    outcome.message = match (outcome.removed_worktree, outcome.deleted_branch) {
        (true, true) => "已安全移除 worktree 并清理受控分支".into(),
        (true, false) => "已安全移除 worktree（分支已不存在）".into(),
        (false, true) => "worktree 目录已不存在，已清理受控分支".into(),
        (false, false) => "worktree 目录与受控分支均已不存在，无需清理".into(),
    };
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
        assert!(check_branch_exists(&project, &wt.branch, t).unwrap(), "CAS 拒绝后分支必须保留");
        assert!(wt_dir.is_dir(), "前置 CAS 拒绝时 worktree 目录也应完整保留");

        // 非受控分支名（如 main）必须直接拒绝删除
        let main_err = discard_worktree_safely(
            &project,
            "run108c",
            "node3",
            &wt_dir,
            "main",
            &wt.base_commit,
            &wt.base_commit,
            true,
            t,
        )
        .unwrap_err();
        assert!(main_err.contains("受控命名空间"), "{main_err}");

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
        assert!(!check_branch_exists(&project, &wt.branch, t).unwrap());

        let _ = fs::remove_dir_all(&work_root);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn task108_review_fixes_env_not_ready_and_merge_head_guard() {
        // node_modules 堆栈、相对导入与测试断言 404: Not Found 绝不误判为环境未就绪
        assert!(!looks_like_env_not_ready("FAIL src/a.test.ts\n  at node_modules/vitest/dist/chunk.js:12"));
        assert!(!looks_like_env_not_ready("Error: Cannot find module './missing-local-file'"));
        assert!(!looks_like_env_not_ready("AssertionError: 404: Not Found"));
        assert!(looks_like_env_not_ready("foo : The term 'foo' is not recognized as the name of a cmdlet"));
        assert!(looks_like_env_not_ready("/bin/sh: 1: pytest: not found"));

        // 主仓存在未完成 MERGE_HEAD 时绝不中止用户原有合并
        let project = init_temp_repo("merge-head-guard");
        let work_root = crate::paths::test_temp_dir().join(format!("aicross-wtrun-{}", Uuid::new_v4()));
        let t = Duration::from_secs(15);
        let wt_dir = work_root.join("wt");
        let wt = create_controlled_worktree(&project, &wt_dir, "run108d", "node4", t).unwrap();
        fs::write(wt_dir.join("app.txt"), "candidate\n").unwrap();
        let frozen = freeze_candidate_snapshot(&wt_dir, &wt.base_commit, "run108d", "node4", t).unwrap();
        let candidate = frozen.candidate_commit.unwrap();

        let fake_merge_head = git_path(&project, "MERGE_HEAD", t).unwrap();
        fs::write(&fake_merge_head, format!("{}\n", wt.base_commit)).unwrap();
        let err = merge_candidate_safely(
            &project,
            &work_root,
            "run108d",
            "node4",
            &wt.branch,
            &wt.base_commit,
            &candidate,
            "",
            true,
            t,
        )
        .unwrap_err();
        assert!(err.contains("未完成的 Git"), "{err}");
        assert!(fake_merge_head.exists(), "不得删除用户原有的 MERGE_HEAD");

        let _ = fs::remove_file(&fake_merge_head);
        let _ = discard_worktree_safely(
            &project,
            "run108d",
            "node4",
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
}
