//! claude / codex 的 ACP 适配器查找。
//!
//! 适配器（claude-agent-acp / codex-acp）不再由 aicross 安装：目前派发不让 claude、codex 走 ACP，
//! 只有对话里的单线会话路径会用到。查找顺序是 aicross 私有目录 `<AICROSS_HOME>/acp`（旧版本装的）、
//! 再 PATH；找不到就回退一次性 CLI，原因写在节点错误里。

use std::path::{Path, PathBuf};

struct Adapter {
    agent: &'static str,
    binary: &'static str,
}

const ADAPTERS: [Adapter; 2] = [
    Adapter { agent: "claude", binary: "claude-agent-acp" },
    Adapter { agent: "codex", binary: "codex-acp" },
];

fn adapter(agent: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().find(|adapter| adapter.agent == agent)
}

fn prefix() -> Result<PathBuf, String> {
    Ok(crate::paths::aicross_root()?.join("acp"))
}

/// npm `--prefix` 安装后可执行入口在 `<prefix>/node_modules/.bin/` 下（Windows 为 `.cmd`）。
pub(crate) fn private_binary_in(prefix: &Path, binary: &str) -> Option<PathBuf> {
    let bin = prefix.join("node_modules").join(".bin");
    let candidates = if cfg!(windows) {
        vec![bin.join(format!("{binary}.cmd")), bin.join(format!("{binary}.exe"))]
    } else {
        vec![bin.join(binary)]
    };
    candidates.into_iter().find(|path| path.is_file())
}

/// 先私有目录（旧版本 aicross 装的），再 PATH（用户自己全局装的）。
pub fn resolve_adapter(agent: &str) -> Result<PathBuf, String> {
    let adapter = adapter(agent).ok_or_else(|| format!("{agent} 没有 ACP 适配器"))?;
    if let Some(found) = prefix().ok().and_then(|prefix| private_binary_in(&prefix, adapter.binary)) {
        return Ok(found);
    }
    super::resolve_binary(adapter.binary, None)
}

/// 适配器缺席时进节点错误的一句话：为什么这一轮回退一次性 CLI。
pub fn unavailable_reason(agent: &str) -> String {
    let name = match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        other => other,
    };
    format!("{name} 的 ACP 适配器尚未就绪；本轮回退一次性 CLI")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_install_is_preferred_and_found_under_node_modules_bin() {
        let root = crate::paths::test_temp_dir().join(format!("aicross-acp-prefix-{}", uuid::Uuid::new_v4()));
        let bin = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert!(private_binary_in(&root, "claude-agent-acp").is_none());
        let name = if cfg!(windows) { "claude-agent-acp.cmd" } else { "claude-agent-acp" };
        std::fs::write(bin.join(name), "").unwrap();
        assert_eq!(private_binary_in(&root, "claude-agent-acp"), Some(bin.join(name)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reasons_are_plain_and_say_the_turn_falls_back() {
        let reason = unavailable_reason("codex");
        assert!(reason.contains("Codex") && reason.contains("回退一次性 CLI"), "{reason}");
        // 不再提旧界面的概念（TASK-40 R1-7），也不再说后台在装。
        assert!(!reason.contains("聊天"));
        assert!(!reason.contains("权限卡片"));
        assert!(!reason.contains("重启"));
        assert!(!reason.contains("后台"));
    }
}
