//! agent 支持清单（TASK-61 / TASK-74 / TASK-91）：资源库探测、派发通道与推荐共用的一张表。
//!
//! 每项写明命令名、版本参数、模型清单从哪读、官网，以及两条派发约束：
//! `blind_only`（只接盲位置）与 `untested`（命令模板只照官方文档写、没在
//! 真机跑通；一键推荐不选）。表随软件版本发布，新增 agent 在这里加一行，
//! 再在 `resources` 的模型清单读法与 `channels` 的命令模板里各补一处。
//!
//! Antigravity（`agy`）已于 TASK-91 下线自动派发通道：官方消费套餐不支持外部应用
//! 无头调用，仅保留宿主身份（`hosts.rs` / `skill_install.rs`）。

use std::path::PathBuf;

/// 模型清单从哪读。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelSource {
    /// `claude --help` 里的别名举例 + 静态别名表。
    ClaudeHelp,
    /// `~/.codex/models_cache.json`。
    CodexCache,
    /// `~/.kimi-code/config.toml` 的 `[models."别名"]`。
    KimiConfig,
    /// `pi --list-models`（provider 登录另查）。
    PiListModels,
    /// `cursor-agent models`：「id - 显示名」行。
    CursorModels,
    /// 没有可靠的列模型命令：读随版本发布的 `data/agent-models.json`。
    StaticTable,
    /// Qoder 只能选档位：固定五档。
    QoderTiers,
}

/// 绝对路径兜底的基准目录（Windows 上 PATH 里常常没有）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FallbackBase {
    Home,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SupportedAgent {
    pub id: &'static str,
    pub name: &'static str,
    /// 可执行文件名（不带扩展名）。
    pub command: &'static str,
    /// 命令不在 PATH 里时依次试的绝对路径：(基准目录, 相对路径)。
    pub fallback: Option<(FallbackBase, &'static str)>,
    pub version_arg: &'static str,
    pub models: ModelSource,
    pub homepage: &'static str,
    /// 命令模板只照官方文档写、没在真机跑通。
    pub untested: bool,
    /// 自家模型清单说有就是有、走官方端点：验证状态记 native，不冒烟。
    pub native: bool,
    /// 只接盲（只读、看不到项目）位置时的原因；None 表示不限。
    pub blind_only: Option<&'static str>,
    /// 固定四家：没装时探测报一条错误。清单里其余的 agent 没装是常态，
    /// 只记 `detected: false`，界面折叠，不报错。
    pub core: bool,
}

pub(crate) const UNTESTED_BLIND_ONLY: &str = "未实测通道只接盲（只读、看不到项目）位置";
pub(crate) const AGY_RETIRED_REASON: &str =
    "Antigravity 个人消费套餐不支持外部应用无头调用，已下线自动派发通道；请改选其他模型，或在 Antigravity 内作主宿主使用";

/// 是否为已下线的 Antigravity 派发通道。
pub(crate) fn is_retired_agy(id: &str) -> bool {
    matches!(id.trim().to_ascii_lowercase().as_str(), "agy" | "antigravity")
}

pub(crate) const SUPPORTED_AGENTS: &[SupportedAgent] = &[
    SupportedAgent {
        id: "claude",
        name: "Claude Code",
        command: "claude",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::ClaudeHelp,
        homepage: "https://claude.com/product/claude-code",
        untested: false,
        native: true,
        blind_only: None,
        core: true,
    },
    SupportedAgent {
        id: "codex",
        name: "Codex",
        command: "codex",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::CodexCache,
        homepage: "https://github.com/openai/codex",
        untested: false,
        native: true,
        blind_only: None,
        core: true,
    },
    SupportedAgent {
        id: "kimi",
        name: "Kimi Code",
        command: "kimi",
        #[cfg(windows)]
        fallback: Some((FallbackBase::Home, ".kimi-code/bin/kimi.exe")),
        // macOS 上同样装在 ~/.kimi-code/bin（本机实测）。
        #[cfg(not(windows))]
        fallback: Some((FallbackBase::Home, ".kimi-code/bin/kimi")),
        version_arg: "--version",
        models: ModelSource::KimiConfig,
        homepage: "https://github.com/MoonshotAI/kimi-cli",
        untested: false,
        native: true,
        blind_only: None,
        core: true,
    },
    SupportedAgent {
        id: "pi",
        name: "pi agent",
        command: "pi",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::PiListModels,
        homepage: "https://github.com/earendil-works/pi",
        untested: false,
        native: false,
        blind_only: None,
        core: true,
    },
    SupportedAgent {
        id: "cursor",
        name: "Cursor",
        command: "cursor-agent",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::CursorModels,
        homepage: "https://cursor.com/cli",
        untested: true,
        native: false,
        blind_only: Some(UNTESTED_BLIND_ONLY),
        core: false,
    },
    SupportedAgent {
        id: "codebuddy",
        name: "WorkBuddy / CodeBuddy",
        command: "codebuddy",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::StaticTable,
        homepage: "https://www.workbuddy.ai",
        untested: true,
        native: false,
        blind_only: Some(UNTESTED_BLIND_ONLY),
        core: false,
    },
    SupportedAgent {
        id: "copilot",
        name: "GitHub Copilot CLI",
        command: "copilot",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::StaticTable,
        homepage: "https://github.com/features/copilot/cli",
        untested: true,
        native: false,
        blind_only: Some(UNTESTED_BLIND_ONLY),
        core: false,
    },
    SupportedAgent {
        id: "qoder",
        name: "Qoder",
        command: "qodercli",
        fallback: None,
        version_arg: "--version",
        models: ModelSource::QoderTiers,
        homepage: "https://qoder.com/cli",
        untested: true,
        native: false,
        blind_only: Some(UNTESTED_BLIND_ONLY),
        core: false,
    },
];

/// 按 id 查表，大小写不敏感（手写的 `Codex` 与 `codex` 判成同一家）。
pub(crate) fn find(id: &str) -> Option<&'static SupportedAgent> {
    let id = id.trim();
    SUPPORTED_AGENTS
        .iter()
        .find(|agent| agent.id.eq_ignore_ascii_case(id))
}

/// 该 agent 只接盲位置时的原因。
pub(crate) fn blind_only_reason(id: &str) -> Option<&'static str> {
    find(id).and_then(|agent| agent.blind_only)
}

pub(crate) fn is_untested(id: &str) -> bool {
    find(id).is_some_and(|agent| agent.untested)
}

/// 解析 agy 版本号是否达到 `1.5.0`（支持读文件与 `--settings` 权限控制）。
/// 版本号的主、次两段不低于 `min`；读不出版本时为否。
pub(crate) fn version_at_least(version: Option<&str>, min: (u32, u32)) -> bool {
    let Some(raw) = version else {
        return false;
    };
    // 探测记下的版本可能带名字（如「codex-cli 0.169.0」）：取第一个以数字开头的词。
    let Some(trimmed) = raw
        .split_whitespace()
        .map(|word| word.trim_start_matches(['v', 'V']))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
    else {
        return false;
    };
    let mut parts = trimmed.split('.');
    let Some(major) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    let minor = parts
        .next()
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u32>().ok()
        })
        .unwrap_or(Some(0));
    let Some(minor) = minor else {
        return false;
    };
    (major, minor) >= min
}

/// 只能看到 stdin 文字、读不了任何文件的 agent（当前支持清单已无纯文本通道）。
pub(crate) fn is_text_only(_id: &str) -> bool {
    false
}

/// 位置硬规则（TASK-61 / TASK-91）：
/// - 已下线的 Antigravity：一律拒绝，给出停用原因；
/// - 未实测四家：只接盲位置。
pub(crate) fn seat_violation_for(
    agent: &str,
    visibility: &str,
    _write: &str,
    _agy_version: Option<&str>,
) -> Option<&'static str> {
    if is_retired_agy(agent) {
        return Some(AGY_RETIRED_REASON);
    }
    let entry = find(agent)?;
    (visibility != "盲").then_some(entry.blind_only).flatten()
}

/// 兼容只传可见性的既有调用方。
#[cfg(test)]
pub(crate) fn seat_violation(agent: &str, visibility: &str) -> Option<&'static str> {
    seat_violation_for(agent, visibility, "", None)
}

/// 与资源库无关的位置硬规则。
pub(crate) fn position_violation_for(
    agent: &str,
    _role: &str,
    visibility: &str,
    write: &str,
    agy_version: Option<&str>,
) -> Option<String> {
    seat_violation_for(agent, visibility, write, agy_version).map(str::to_string)
}

/// 找 agent 的可执行文件：用户指定的路径（TASK-66）优先，其次支持清单登记的
/// 兜底路径，再走 PATH。探测、冒烟、派发都经这一处，结果一致（fix-61-r1 4）。
pub(crate) fn resolve_program(id: &str) -> Option<PathBuf> {
    let entry = find(id)?;
    if let Some(custom) = crate::resources::custom_program(entry.id) {
        return Some(custom);
    }
    if let Some(fallback) = fallback_path(entry.id).filter(|path| path.is_file()) {
        return Some(fallback);
    }
    crate::channels::resolve_binary(entry.command, desktop_bundled(entry.id)).ok()
}

/// 桌面端自带的命令行程序：只装了 Codex 或 Claude 桌面端、没装 CLI 时用它。
/// PATH 里的 CLI 优先，这里只作最后的兜底。路径里带版本号，每次现查目录，
/// 取版本最高且文件存在的一份。
pub(crate) fn desktop_bundled(id: &str) -> Option<PathBuf> {
    let candidates = match id {
        "codex" => codex_desktop_candidates(),
        "claude" => claude_desktop_candidates(),
        _ => Vec::new(),
    };
    candidates
        .into_iter()
        .filter(|path| path.is_file())
        .max_by(|a, b| version_key(a).cmp(&version_key(b)))
}

/// Codex 桌面端（Windows 商店包 OpenAI.Codex）把 codex.exe 放在
/// `<包目录>\app\resources\` 下。包目录先查注册表里登记的位置，再试直接
/// 列 WindowsApps（普通用户常常没有列目录权限）。macOS 见下方分支。
fn codex_desktop_candidates() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut roots = win_packages::package_roots("OpenAI.Codex_");
        if let Some(apps) = std::env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("WindowsApps")) {
            roots.extend(child_dirs_with_prefix(&apps, "OpenAI.Codex_"));
        }
        roots.into_iter().map(|root| root.join("app").join("resources").join("codex.exe")).collect()
    }
    // macOS 的 ChatGPT 桌面端自带 Codex 命令行：`ChatGPT.app/Contents/Resources/codex-cli/bin/codex`
    // （本机 ChatGPT.app 实测，`--version` 输出 codex-cli 版本）。
    #[cfg(target_os = "macos")]
    {
        let relative = "ChatGPT.app/Contents/Resources/codex-cli/bin/codex";
        let mut roots = vec![PathBuf::from("/Applications")];
        roots.extend(dirs::home_dir().map(|home| home.join("Applications")));
        roots.into_iter().map(|root| root.join(relative)).collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Vec::new()
    }
}

/// Claude 桌面端把 Claude Code 下载到 `<配置目录>\Claude\claude-code\<版本>\`；
/// 商店版的写入被重定向到 `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude`。
/// 位置按公开资料写，未在装了 Claude 桌面端的机器上实测。
fn claude_desktop_candidates() -> Vec<PathBuf> {
    let exe = if cfg!(windows) { "claude.exe" } else { "claude" };
    let mut bases: Vec<PathBuf> = dirs::config_dir().into_iter().map(|dir| dir.join("Claude")).collect();
    if cfg!(windows) {
        if let Some(packages) = dirs::data_local_dir().map(|dir| dir.join("Packages")) {
            bases.extend(
                child_dirs_with_prefix(&packages, "Claude_")
                    .into_iter()
                    .map(|dir| dir.join("LocalCache").join("Roaming").join("Claude")),
            );
        }
    }
    bases
        .iter()
        .flat_map(|base| child_dirs_with_prefix(&base.join("claude-code"), ""))
        .map(|dir| dir.join(exe))
        .collect()
}

fn child_dirs_with_prefix(dir: &std::path::Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

/// 路径里的数字段（`OpenAI.Codex_26.1023.6123.0_x64__…`、`claude-code\2.1.3\`）
/// 按顺序取出，用来比新旧。
fn version_key(path: &std::path::Path) -> Vec<u64> {
    path.to_string_lossy()
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect()
}

#[cfg(windows)]
mod win_packages {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use ::windows::core::{w, PCWSTR, PWSTR};
    use ::windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ,
    };

    /// 当前用户已装的商店包里，包全名以 `prefix` 开头的安装目录
    /// （注册表 AppModel\Repository\Packages 下各包的 PackageRootFolder）。
    pub(super) fn package_roots(prefix: &str) -> Vec<PathBuf> {
        let mut key = HKEY::default();
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages"),
                0,
                KEY_READ,
                &mut key,
            )
        };
        if opened.is_err() {
            return Vec::new();
        }
        let mut roots = Vec::new();
        for index in 0.. {
            let mut name = vec![0u16; 512];
            let mut len = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(key, index, PWSTR(name.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None)
            };
            if status.is_err() {
                break;
            }
            let package = OsString::from_wide(&name[..len as usize]).to_string_lossy().into_owned();
            if !package.starts_with(prefix) {
                continue;
            }
            name.truncate(len as usize);
            name.push(0);
            if let Some(root) = read_string(key, PCWSTR(name.as_ptr())) {
                roots.push(PathBuf::from(root));
            }
        }
        unsafe {
            let _ = RegCloseKey(key);
        }
        roots
    }

    fn read_string(key: HKEY, subkey: PCWSTR) -> Option<String> {
        let mut buffer = vec![0u16; 1024];
        let mut bytes = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                key,
                subkey,
                w!("PackageRootFolder"),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status.is_err() {
            return None;
        }
        let text = &buffer[..(bytes as usize / 2).min(buffer.len())];
        let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
        Some(OsString::from_wide(&text[..end]).to_string_lossy().into_owned())
    }
}

/// 表里登记的绝对路径兜底（不检查文件是否存在）。
pub(crate) fn fallback_path(id: &str) -> Option<PathBuf> {
    let (base, relative) = find(id)?.fallback?;
    let root = match base {
        FallbackBase::Home => dirs::home_dir(),
    }?;
    Some(root.join(relative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_bundled_prefers_newest_version_dir() {
        let older = std::path::Path::new(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.923.100.0_x64__2p2nqsd0c76g0\app\resources\codex.exe");
        let newer = std::path::Path::new(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1023.6123.0_x64__2p2nqsd0c76g0\app\resources\codex.exe");
        assert!(version_key(newer) > version_key(older));
        assert!(version_key(std::path::Path::new("claude-code/2.10.0/claude")) > version_key(std::path::Path::new("claude-code/2.9.9/claude")));
        assert_eq!(desktop_bundled("kimi"), None);
    }

    #[test]
    fn task61_catalog_lists_core_four_then_new_agents() {
        let ids: Vec<&str> = SUPPORTED_AGENTS.iter().map(|agent| agent.id).collect();
        assert_eq!(
            ids,
            vec!["claude", "codex", "kimi", "pi", "cursor", "codebuddy", "copilot", "qoder"]
        );
        for agent in SUPPORTED_AGENTS {
            assert!(agent.homepage.starts_with("https://"), "{}", agent.id);
            assert_eq!(agent.core, matches!(agent.id, "claude" | "codex" | "kimi" | "pi"));
            // 未实测的四家只接盲位置且标 untested
            assert_eq!(agent.blind_only.is_some(), !agent.core, "{}", agent.id);
            assert_eq!(
                agent.untested,
                matches!(agent.id, "cursor" | "codebuddy" | "copilot" | "qoder"),
                "{}",
                agent.id
            );
        }
        assert!(find("agy").is_none());
        assert_eq!(find("cursor").map(|agent| agent.command), Some("cursor-agent"));
        assert_eq!(find("qoder").map(|agent| agent.command), Some("qodercli"));
        assert_eq!(find("codebuddy").map(|agent| agent.name), Some("WorkBuddy / CodeBuddy"));
        assert_eq!(find("codebuddy").map(|agent| agent.homepage), Some("https://www.workbuddy.ai"));
        assert!(!is_text_only("agy") && !is_text_only("claude") && !is_text_only("cursor"));
        assert_eq!(seat_violation("agy", "共享"), Some(AGY_RETIRED_REASON));
        assert_eq!(seat_violation("agy", "盲"), Some(AGY_RETIRED_REASON));
        assert!(seat_violation("claude", "共享").is_none());
        assert!(blind_only_reason("claude").is_none());
        assert_eq!(fallback_path("agy"), None);
        #[cfg(not(windows))]
        assert!(fallback_path("kimi").is_some_and(|path| path.ends_with(".kimi-code/bin/kimi")));
    }

    #[test]
    fn task91_retired_agy_is_rejected_for_all_seats() {
        assert!(is_retired_agy("agy"));
        assert!(is_retired_agy("AGY"));
        assert!(is_retired_agy("Antigravity"));
        assert!(!is_retired_agy("claude"));

        for (visibility, write) in [("盲", "只读"), ("共享", "只读"), ("共享", "单写者"), ("共享", "worktree")] {
            assert_eq!(
                seat_violation_for("agy", visibility, write, Some("1.5.20")),
                Some(AGY_RETIRED_REASON)
            );
            assert_eq!(
                position_violation_for("agy", "验收", visibility, write, Some("1.5.20")),
                Some(AGY_RETIRED_REASON.to_string())
            );
        }
    }
}
