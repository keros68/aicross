use crate::process::ProcessResult;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveTime, TimeZone};
use regex::Regex;
use serde_json::Value;

pub(crate) mod acp;
pub(crate) mod acp_setup;
mod cli_agents;

pub(crate) use cli_agents::{
    agy_readonly_settings_json, agy_single_writer_settings_json, apply_execution_thinking_floor,
    effective_thinking, AgyToolMode, AGY_NO_TOOLS, AGY_READONLY_NOTE, AGY_SINGLE_WRITER_NOTE,
};

pub(crate) const KNOWN_MODEL_ROUTES: &[(&str, &str, &str)] = &[
    ("deepseek", "deepseek-v4-flash", "deepseek-flash"),
];

fn known_model_route(provider: &str, requested: &str, actual: &str) -> bool {
    KNOWN_MODEL_ROUTES.iter().any(|(p, req, response)| *p == provider && *req == requested && *response == actual)
}
use std::path::{Path, PathBuf};

pub const BLIND_ARTIFACT_NOTICE: &str = "待验材料已在工作目录：REQUEST.md（用户原话）、diff.patch（统一 diff）、changed/（改后文件全文），请先读取再判定";
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub input: Option<String>,
    pub stdout_skip: Option<fn(&[u8]) -> bool>,
    /// 只给这个子进程加的环境变量。
    pub env: Vec<(String, String)>,
}

/// 连续无输出上限仅对 pi 启用；真机核实该通道作答期间持续有输出后再加入。
pub fn streams_output(agent: &str) -> bool {
    normalize_agent(agent) == "pi"
}

pub fn streams_output_for_seat(agent: &str, visibility: &str, write: &str) -> bool {
    streams_output(agent) && (visibility == "盲" || write == "只读")
}

#[derive(Clone, Debug)]
struct InvocationSpec {
    binary: &'static str,
    fallback: Option<PathBuf>,
    args: Vec<String>,
    input: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ChannelOutput {
    pub text: String,
    pub usage: Usage,
    pub identity: String,
    pub session_id: String,
    pub usage_unreported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaHit {
    pub reason: String,
    pub resets_at: Option<String>,
}

/// 把各通道不一致的限额响应收敛成同一个结果。调用方只把错误输出传进来，
/// 避免正常回复谈到 quota / 限额时被误判。
pub fn classify_quota(
    stderr_or_body: &str,
    exit_code: Option<i32>,
    http_status: Option<u16>,
) -> Option<QuotaHit> {
    // 各 CLI 的退出码不稳定且可能与 HTTP 状态重号，当前只保留参数以维持通道
    // 汇合点的统一签名；额度判定只采信明确的响应状态与错误文本。
    let _ = exit_code;
    let lower = stderr_or_body.to_lowercase();
    let embedded_status = {
        static STATUS: OnceLock<Regex> = OnceLock::new();
        STATUS
            .get_or_init(|| Regex::new(r#"(?ix)(?:\bhttp(?:/\d+(?:\.\d+)?|\s+status)?\s+|[\"']?status[\"']?(?:\s*[:=]\s*|\s+)|\bcode\s*[:=]\s*|\bapi[_ -]?error(?:[_ -]?(?:status|code))?\s*[:=]?\s*)(402|403|429)\b"#).expect("quota status regex"))
            .captures(stderr_or_body)
            .and_then(|capture| capture.get(1))
            .and_then(|value| value.as_str().parse::<u16>().ok())
            .or_else(|| {
                // 部分端点（如智谱 coding plan 经 pi）把状态码直接放在行首：`429: {...}`。
                static LEADING: OnceLock<Regex> = OnceLock::new();
                LEADING
                    .get_or_init(|| Regex::new(r"(?m)^[ \t]*429[ \t]*:").expect("leading quota status regex"))
                    .is_match(stderr_or_body)
                    .then_some(429)
            })
    };
    let status = http_status.or(embedded_status);
    let balance = lower.contains("insufficient balance");
    let forbidden_limit = status == Some(403)
        && ["rate limit", "quota", "usage limit"]
            .iter()
            .any(|marker| lower.contains(marker));
    let reset_limit = {
        static RESET: OnceLock<Regex> = OnceLock::new();
        RESET
            .get_or_init(|| Regex::new(r"(?i)(?:\bresets?\s+(?:at|in)\b|\bretry[-_ ]?after\b)").expect("quota reset marker regex"))
            .is_match(stderr_or_body)
    };
    let chinese_limit = {
        static CHINESE: OnceLock<Regex> = OnceLock::new();
        CHINESE
            .get_or_init(|| Regex::new(r"(?m)(?:[^。！？\r\n]*(?:额度|限额|配额)[^。！？\r\n]*(?:用尽|不足|已达|超出|耗尽)|[^。！？\r\n]*(?:用尽|不足|已达|超出|耗尽)[^。！？\r\n]*(?:额度|限额|配额)|(?:已达|达到)[^。！？\r\n]{0,12}(?:使用|用量|调用)上限|(?:额度|限额|配额)[^。！？\r\n]*将[^。！？\r\n]*重置)").expect("Chinese quota marker regex"))
            .is_match(stderr_or_body)
    };
    let text_limit = ["session limit", "usage limit"]
        .iter()
        .any(|marker| lower.contains(marker))
        || reset_limit
        || chinese_limit;
    if status != Some(429) && !forbidden_limit && !balance && !text_limit {
        return None;
    }
    Some(QuotaHit {
        reason: if balance { "balance" } else if status == Some(429) || forbidden_limit { "rate_limit" } else { "quota" }.into(),
        resets_at: parse_quota_reset(stderr_or_body),
    })
}

fn parse_quota_reset(text: &str) -> Option<String> {
    static EPOCH: OnceLock<Regex> = OnceLock::new();
    if let Some(capture) = EPOCH
        .get_or_init(|| Regex::new(r"(?i)usage\s+limit\s+reached\s*\|\s*(\d{10})\b").expect("quota epoch regex"))
        .captures(text)
    {
        let seconds = capture.get(1)?.as_str().parse::<i64>().ok()?;
        return DateTime::from_timestamp(seconds, 0).map(|value| value.to_rfc3339());
    }
    static RETRY: OnceLock<Regex> = OnceLock::new();
    if let Some(capture) = RETRY
        .get_or_init(|| Regex::new(r"(?i)retry[-_ ]?after\s*[:=]?\s*(\d+)\s*(seconds?|secs?|s|minutes?|mins?|m)?").expect("retry-after regex"))
        .captures(text)
    {
        let value = capture.get(1)?.as_str().parse::<i64>().ok()?;
        let minutes = capture.get(2).map(|unit| unit.as_str().to_ascii_lowercase().starts_with('m')).unwrap_or(false);
        let reset = Local::now() + if minutes { ChronoDuration::minutes(value) } else { ChronoDuration::seconds(value) };
        return Some(reset.to_rfc3339());
    }
    static RETRY_DATE: OnceLock<Regex> = OnceLock::new();
    if let Some(capture) = RETRY_DATE
        .get_or_init(|| Regex::new(r"(?im)retry[-_ ]?after\s*:\s*([^\r\n]+)").expect("retry-after date regex"))
        .captures(text)
    {
        if let Ok(reset) = DateTime::parse_from_rfc2822(capture.get(1)?.as_str().trim()) {
            return Some(reset.to_rfc3339());
        }
    }
    static CLOCK: OnceLock<Regex> = OnceLock::new();
    if let Some(capture) = CLOCK
        .get_or_init(|| Regex::new(r"(?i)resets(?:\s+at)?\s+(\d{1,2}):(\d{2})\s*(am|pm)?").expect("quota clock regex"))
        .captures(text)
    {
        let mut hour = capture.get(1)?.as_str().parse::<u32>().ok()?;
        let minute = capture.get(2)?.as_str().parse::<u32>().ok()?;
        match capture.get(3).map(|value| value.as_str().to_ascii_lowercase()) {
            Some(period) if period == "pm" && hour < 12 => hour += 12,
            Some(period) if period == "am" && hour == 12 => hour = 0,
            _ => {}
        }
        let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
        let now = Local::now();
        let today = chrono::NaiveDate::from_ymd_opt(now.year(), now.month(), now.day())?;
        let mut reset = Local.from_local_datetime(&today.and_time(time)).earliest()?;
        if reset <= now {
            reset = Local.from_local_datetime(&(today + ChronoDuration::days(1)).and_time(time)).earliest()?;
        }
        return Some(reset.to_rfc3339());
    }
    static LOCAL_DATETIME: OnceLock<Regex> = OnceLock::new();
    if let Some(capture) = LOCAL_DATETIME
        .get_or_init(|| Regex::new(r"将(?:在|于)\s*(\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2})\s*重置").expect("quota local datetime regex"))
        .captures(text)
    {
        let naive = chrono::NaiveDateTime::parse_from_str(&capture.get(1)?.as_str().replace('T', " "), "%Y-%m-%d %H:%M:%S").ok()?;
        return Some(Local.from_local_datetime(&naive).earliest()?.to_rfc3339());
    }
    static ISO: OnceLock<Regex> = OnceLock::new();
    if let Some(value) = ISO
        .get_or_init(|| Regex::new(r"(?i)(?:\bresets?\b(?:\s+(?:at|on))?|\bretry[-_ ]?after\b)\s*[:=]?\s*(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2})\b)").expect("quota ISO regex"))
        .captures(text)
        .and_then(|capture| capture.get(1))
    {
        if DateTime::parse_from_rfc3339(value.as_str()).is_ok() {
            return Some(value.as_str().to_string());
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelParseError {
    pub kind: ChannelErrorKind,
    pub message: String,
    pub identity: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelErrorKind {
    Output,
    IdentityMismatch,
}

impl ChannelParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            kind: ChannelErrorKind::Output,
            message: message.into(),
            identity: String::new(),
        }
    }

    fn with_identity(message: impl Into<String>, identity: impl Into<String>) -> Self {
        Self {
            kind: ChannelErrorKind::Output,
            message: message.into(),
            identity: identity.into(),
        }
    }

    fn identity_mismatch(message: impl Into<String>, identity: impl Into<String>) -> Self {
        Self {
            kind: ChannelErrorKind::IdentityMismatch,
            message: message.into(),
            identity: identity.into(),
        }
    }
}

/// `hardened`：这次调用带上了用户级配置与指令隔离（kimi `--agent-file`、
/// codex `CODEX_HOME`、agy ACP `--gemini-dir` + `--include-default-customizations=false`）。
pub fn isolation_for(agent: &str, blind: bool, hardened: bool) -> &'static str {
    let full = match normalize_agent(agent) {
        "claude" | "pi" => true,
        "kimi" | "codex" | "agy" => hardened,
        _ => false,
    };
    if blind && full {
        "完整"
    } else {
        "部分"
    }
}

/// 盲位置上让 kimi、codex 读不到用户级指令、技能与 MCP 的做法。
/// kimi：`--agent-file` 指向一份工具列表为空的 agent 文件（2.5.2 实测）。
/// codex：`CODEX_HOME` 指向只含登录文件链接的目录（0.169.0 实测；codex
/// 刷新登录时顺着链接改写原文件）。版本不够或建不了链接时没有加固，隔离记为部分。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BlindHardening {
    KimiAgentFile,
    CodexHome(PathBuf),
}

const CODEX_BLIND_OFF: [&str; 5] = ["apps", "plugins", "browser_use", "computer_use", "in_app_browser"];

pub(crate) fn blind_hardening(agent: &str) -> Option<BlindHardening> {
    let at_least = |id: &str, min: (u32, u32)| {
        crate::agent_catalog::version_at_least(crate::resources::detected_agent_version(id).as_deref(), min)
    };
    match normalize_agent(agent) {
        "kimi" if at_least("kimi", (2, 5)) => Some(BlindHardening::KimiAgentFile),
        "codex" if at_least("codex", (0, 169)) => {
            let home = crate::paths::aicross_root().ok()?.join("codex-blind-home");
            let real = std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .filter(|path| !path.as_os_str().is_empty())
                .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))?;
            codex_blind_home_at(&home, &real).map(BlindHardening::CodexHome)
        }
        _ => None,
    }
}

/// 建好 codex 的隔离配置目录：只放一个指向 `<real>/auth.json` 的符号链接，
/// 不读也不复制登录文件的内容。原位置已有别的文件时不动它，返回 None。
pub(crate) fn codex_blind_home_at(home: &Path, real: &Path) -> Option<PathBuf> {
    let auth = real.join("auth.json");
    if !auth.is_file() {
        return None;
    }
    std::fs::create_dir_all(home).ok()?;
    let link = home.join("auth.json");
    match std::fs::symlink_metadata(&link) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if std::fs::read_link(&link).ok().as_deref() != Some(auth.as_path()) {
                std::fs::remove_file(&link).ok()?;
                symlink_file(&auth, &link).ok()?;
            }
        }
        Ok(_) => return None,
        Err(_) => symlink_file(&auth, &link).ok()?,
    }
    Some(home.to_path_buf())
}

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    // 没开开发者模式且不是管理员时会失败，调用方按没有加固处理。
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(all(not(unix), not(windows)))]
fn symlink_file(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("unsupported"))
}

/// kimi 盲位置用的 agent 文件。正文不引用默认提示词，指令文件、技能、插件都不注入；
/// `files` 为真时（材料没有全部写进任务正文）只留读文件的三个工具，否则不留工具。
pub(crate) fn kimi_blind_agent_file(files: bool) -> String {
    let (tools, body) = if files {
        (
            "tools:\n  - Read\n  - Grep\n  - Glob",
            "只依据用户消息里的任务与当前工作目录 ${cwd} 里的材料作答，只读这个目录里的文件。",
        )
    } else {
        ("tools: []", "只依据用户消息里的任务与材料作答。")
    };
    format!("---\nname: aicross-blind\ndescription: 只按给定材料作答\n{tools}\n---\n\n{body}\n")
}

/// 把加固加到已生成的调用上。`agent_file` 是已写好的 kimi agent 文件；
/// codex 在没有文件要读时另外关掉命令工具。
pub(crate) fn apply_blind_hardening(
    invocation: &mut Invocation,
    hardening: &BlindHardening,
    files: bool,
    agent_file: Option<&Path>,
) -> bool {
    match hardening {
        BlindHardening::KimiAgentFile => {
            let Some(file) = agent_file else {
                return false;
            };
            invocation
                .args
                .extend(["--agent-file".into(), file.to_string_lossy().into_owned()]);
            true
        }
        BlindHardening::CodexHome(home) => {
            invocation
                .env
                .push(("CODEX_HOME".into(), home.to_string_lossy().into_owned()));
            // 账号带来的应用连接器、插件、浏览器与桌面控制一律关掉；不用读文件时
            // 再关命令与看图两个能读本机文件的工具（0.169.0 实测这些名字都认）。
            let mut features = if files { Vec::new() } else { vec!["shell_tool", "view_image"] };
            features.extend(CODEX_BLIND_OFF);
            if let Some(index) = invocation.args.iter().position(|arg| arg == "exec") {
                let flags = features
                    .into_iter()
                    .flat_map(|feature| ["--disable".to_string(), feature.to_string()]);
                invocation.args.splice(index + 1..index + 1, flags);
            }
            true
        }
    }
}

#[cfg(test)]
pub fn build_invocation(
    agent: &str,
    provider: &str,
    model: &str,
    tier: &str,
    thinking: &str,
    blind: bool,
    session_id: Option<&str>,
    prompt: &str,
    task_file: Option<&Path>,
    session_dir: Option<&Path>,
    cc_switch_path: Option<&Path>,
    writable: bool,
    timeout: std::time::Duration,
) -> Result<Invocation, String> {
    build_invocation_with_blind_files(
        agent,
        provider,
        model,
        tier,
        thinking,
        blind,
        false,
        session_id,
        prompt,
        task_file,
        session_dir,
        cc_switch_path,
        writable,
        timeout,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_invocation_with_blind_files(
    agent: &str,
    provider: &str,
    model: &str,
    tier: &str,
    thinking: &str,
    blind: bool,
    blind_files: bool,
    session_id: Option<&str>,
    prompt: &str,
    task_file: Option<&Path>,
    session_dir: Option<&Path>,
    cc_switch_path: Option<&Path>,
    writable: bool,
    timeout: std::time::Duration,
) -> Result<Invocation, String> {
    build_invocation_full(
        agent,
        provider,
        model,
        tier,
        thinking,
        blind,
        blind_files,
        if writable { "单写者" } else { "只读" },
        session_id,
        prompt,
        task_file,
        session_dir,
        cc_switch_path,
        writable,
        timeout,
        AgyToolMode::NoTools,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_invocation_full(
    agent: &str,
    provider: &str,
    model: &str,
    tier: &str,
    thinking: &str,
    blind: bool,
    blind_files: bool,
    write: &str,
    session_id: Option<&str>,
    prompt: &str,
    task_file: Option<&Path>,
    session_dir: Option<&Path>,
    cc_switch_path: Option<&Path>,
    writable: bool,
    timeout: std::time::Duration,
    agy_mode: AgyToolMode,
    agy_settings: Option<&Path>,
) -> Result<Invocation, String> {
    let normalized = normalize_agent(agent);
    // 支持清单里新增的 agent（TASK-61 / TASK-74）走自己的模板。
    if cli_agents::handles(normalized) {
        let spec = cli_agents::spec_with_agy(
            normalized,
            model,
            thinking,
            blind,
            write,
            prompt,
            timeout,
            agy_mode,
            agy_settings,
        )?;
        #[cfg(test)]
        if let Some((_, oneshot, _)) = test_provider_parts(provider) {
            let program = resolve_binary("python", None)?;
            let mut args = vec![oneshot];
            args.extend(spec.args);
            return Ok(Invocation {
                program,
                args,
                input: spec.input,
                stdout_skip: None,
                env: Vec::new(),
            });
        }
        // 与探测同一个解析函数、同一优先级（兜底路径优先，fix-61-r1 4）。
        let program = crate::agent_catalog::resolve_program(normalized)
            .ok_or_else(|| format!("未找到 {} 可执行文件", spec.binary))?;
        return Ok(Invocation {
            program,
            args: spec.args,
            input: spec.input,
            stdout_skip: None,
            env: Vec::new(),
        });
    }
    #[cfg(test)]
    if matches!(normalize_agent(agent), "claude" | "codex" | "kimi" | "pi") {
        if let Some((_, oneshot, _)) = test_provider_parts(provider) {
            let program = resolve_binary("python", None)?;
            let mut args = vec![oneshot];
            let spec = build_invocation_spec_with_blind_files(
                normalized, if normalized == "pi" { "test" } else { "" }, model, tier, thinking, blind, blind_files, session_id, prompt,
                task_file, session_dir, cc_switch_path, writable,
            )?;
            args.extend(spec.args);
            return Ok(Invocation {
                program,
                args,
                input: spec.input,
                stdout_skip: (normalized == "pi").then_some(crate::process::pi_message_update_line),
                env: Vec::new(),
            });
        }
    }
    let spec = build_invocation_spec_with_blind_files(
        normalized,
        provider,
        model,
        tier,
        thinking,
        blind,
        blind_files,
        session_id,
        prompt,
        task_file,
        session_dir,
        cc_switch_path,
        writable,
    )?;
    let program = resolve_binary(spec.binary, spec.fallback)?;
    if normalized == "kimi" && is_command_script(&program) {
        return Err("Kimi 需要原生 kimi.exe，不能通过 .cmd/.bat 启动".into());
    }
    // `--restricted` 不读用户设置文件：claude 设置里的代理与证书单独带过去（TASK-96）
    let env = if normalized == "claude" && spec.args.iter().any(|arg| arg == "--restricted") {
        crate::startup_env::claude_settings_network_env()
    } else {
        Vec::new()
    };
    Ok(Invocation {
        program,
        args: spec.args,
        input: spec.input,
        stdout_skip: (normalized == "pi").then_some(crate::process::pi_message_update_line),
        env,
    })
}

#[cfg(test)]
pub(crate) fn test_provider_parts(provider: &str) -> Option<(String, String, Vec<String>)> {
    let encoded = provider.strip_prefix("__aicross_test__|")?;
    let mut parts = encoded.split('|');
    Some((parts.next()?.to_string(), parts.next()?.to_string(), parts.map(str::to_string).collect()))
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn build_invocation_spec(
    agent: &str,
    provider: &str,
    model: &str,
    tier: &str,
    thinking: &str,
    blind: bool,
    session_id: Option<&str>,
    prompt: &str,
    task_file: Option<&Path>,
    session_dir: Option<&Path>,
    cc_switch_path: Option<&Path>,
    writable: bool,
) -> Result<InvocationSpec, String> {
    build_invocation_spec_with_blind_files(
        agent,
        provider,
        model,
        tier,
        thinking,
        blind,
        false,
        session_id,
        prompt,
        task_file,
        session_dir,
        cc_switch_path,
        writable,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_invocation_spec_with_blind_files(
    agent: &str,
    provider: &str,
    model: &str,
    tier: &str,
    thinking: &str,
    blind: bool,
    blind_files: bool,
    session_id: Option<&str>,
    prompt: &str,
    task_file: Option<&Path>,
    session_dir: Option<&Path>,
    cc_switch_path: Option<&Path>,
    writable: bool,
) -> Result<InvocationSpec, String> {
    match agent {
        "claude" => {
            let tools = if blind {
                if blind_files || prompt.contains(BLIND_ARTIFACT_NOTICE) {
                    "Read,Grep,Glob"
                } else {
                    ""
                }
            } else if writable {
                "Read,Grep,Glob,Write,Edit,Bash"
            } else {
                "Read,Grep,Glob"
            };
            let mut args = vec![
                "-p".into(),
                "--model".into(),
                model.into(),
                "--tools".into(),
                tools.into(),
                "--output-format".into(),
                "json".into(),
                "--effort".into(),
                claude_effort(thinking, crate::resources::claude_supports_xhigh(model)).into(),
            ];
            if blind {
                // 盲审和冒烟在一次性空目录里跑，不留会话，免得每次在 Claude 的项目列表里多一个目录
                args.extend(["--restricted".into(), "--no-session-persistence".into()]);
            }
            if let Some(id) = session_id.filter(|id| !id.is_empty()) {
                args.extend(["--resume".into(), id.into()]);
            }
            Ok(InvocationSpec {
                binary: "claude",
                fallback: crate::agent_catalog::desktop_bundled("claude"),
                args,
                input: Some(prompt.into()),
            })
        }
        "codex" => {
            let mut args = vec![
                "exec".into(),
                "-m".into(),
                model.into(),
                "-c".into(),
                format!("model_reasoning_effort={}", codex_effort(thinking)),
                "-s".into(),
                if writable {
                    "workspace-write".into()
                } else {
                    "read-only".into()
                },
                "--skip-git-repo-check".into(),
                "--json".into(),
            ];
            if blind {
                args.push("--ephemeral".into());
            }
            if let Some(id) = session_id.filter(|id| !id.is_empty()) {
                args.extend(["resume".into(), id.into(), "-".into()]);
            } else {
                args.push("-".into());
            }
            Ok(InvocationSpec {
                binary: "codex",
                fallback: crate::agent_catalog::desktop_bundled("codex"),
                args,
                input: Some(prompt.into()),
            })
        }
        "kimi" => {
            if !model.contains('/') {
                return Err("Kimi 模型请使用 config.toml 里的别名".into());
            }
            let mut args = vec![
                "-p".into(),
                prompt.into(),
                "-m".into(),
                model.into(),
                "--output-format".into(),
                "stream-json".into(),
            ];
            if !blind {
                if let Some(id) = session_id.filter(|id| !id.is_empty()) {
                    args.extend(["-S".into(), id.into()]);
                }
            }
            Ok(InvocationSpec {
                binary: "kimi",
                fallback: kimi_fallback(),
                args,
                input: None,
            })
        }
        "pi" => {
            if provider.is_empty() {
                return Err("pi 通道缺少 provider".into());
            }
            let mut args = vec![
                "--provider".into(),
                provider.into(),
                "--model".into(),
                model.into(),
                "-p".into(),
            ];
            if blind {
                if prompt.contains(BLIND_ARTIFACT_NOTICE) {
                    args.extend(["--tools".into(), "read,grep,find,ls".into()]);
                } else {
                    args.push("--no-tools".into());
                }
                args.extend([
                    "--no-skills".into(),
                    "--no-prompt-templates".into(),
                    "--no-themes".into(),
                    "--no-approve".into(),
                ]);
            } else {
                let tools = if writable {
                    "read,write,edit,bash,grep,find,ls"
                } else {
                    "read,grep,find,ls"
                };
                args.extend(["--tools".into(), tools.into()]);
            }
            args.extend([
                "--no-extensions".into(),
                "--no-context-files".into(),
                "--mode".into(),
                "json".into(),
                "--thinking".into(),
                pi_thinking(thinking).into(),
            ]);
            if let Some(path) = session_dir {
                args.extend(["--session-dir".into(), path.to_string_lossy().into_owned()]);
            }
            if let Some(id) = session_id.filter(|id| !id.is_empty()) {
                args.extend(["--session-id".into(), id.into()]);
            }
            Ok(InvocationSpec {
                binary: "pi",
                fallback: None,
                args,
                input: Some(prompt.into()),
            })
        }
        "cc-switch" => {
            let script = cc_switch_path
                .filter(|path| !path.as_os_str().is_empty())
                .ok_or_else(|| "未配置 cc_switch.py 路径".to_string())?;
            if !script.is_file() {
                return Err(format!("cc_switch.py 路径不存在：{}", script.display()));
            }
            let task_file = task_file.ok_or_else(|| "cc-switch 缺少 task-file".to_string())?;
            let args = vec![
                script.to_string_lossy().into_owned(),
                "exec".into(),
                "--provider".into(),
                provider.into(),
                "--tier".into(),
                cc_tier(tier).into(),
                "--task-file".into(),
                task_file.to_string_lossy().into_owned(),
                "--usage".into(),
            ];
            Ok(InvocationSpec {
                binary: "python",
                fallback: None,
                args,
                input: None,
            })
        }
        other => Err(format!("不支持的派发 agent：{other}")),
    }
}

pub const KIMI_UTF16_PROMPT_LIMIT: usize = 24_000;

/// 生成超长 Kimi 提示词的短指路句（单行，安全穿过 Windows argv）。
pub fn kimi_pointer_prompt(relative_path: &str) -> String {
    format!("完整任务在 {relative_path}，先读完再按其要求完成。")
}

fn is_command_script(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
}

pub fn parse_output(
    agent: &str,
    provider: &str,
    model: &str,
    result: &ProcessResult,
) -> Result<ChannelOutput, ChannelParseError> {
    if result.timed_out {
        return Err(ChannelParseError::new(crate::process::timeout_message(result)));
    }
    let parsed = if let Some(parsed) = cli_agents::parse(normalize_agent(agent), result) {
        parsed.map_err(ChannelParseError::new)
    } else { match normalize_agent(agent) {
        "claude" => parse_claude(result).map_err(ChannelParseError::new),
        "codex" => parse_codex(result).map_err(ChannelParseError::new),
        "kimi" => parse_kimi(result).map_err(ChannelParseError::new),
        "pi" => parse_pi(result, provider, model),
        "cc-switch" => parse_cc_switch(result).map_err(ChannelParseError::new),
        _ => Err(ChannelParseError::new("无法解析未知通道输出")),
    }};
    parsed
        .and_then(|output| {
            check_deterministic_output_quality(&output.text)
                .map(|()| output)
                .map_err(|msg| ChannelParseError::with_identity(msg, String::new()))
        })
        .map_err(|error| if result.stdout_truncated && error.identity.is_empty() && error.kind == ChannelErrorKind::Output {
            ChannelParseError::new("输出超过 4 MB，中间被截断")
        } else { error })
}

/// TASK-107：确定性输出质量检查。只拦零歧义的无效输出：
/// 1) 去除空白与零宽格式字符后为空正文；
/// 2) 整段正文是单个标准 API 错误信封 JSON（如 HTTP 200 返回 `{"error":{"message":"..."}}`）。
/// 合法短回答（如「无」「通过」）与普通业务 JSON 一律放行。
pub(crate) fn check_deterministic_output_quality(text: &str) -> Result<(), String> {
    let stripped: String = text
        .chars()
        .filter(|ch| {
            !ch.is_whitespace()
                && !matches!(
                    *ch,
                    '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
                )
        })
        .collect();
    if stripped.is_empty() {
        return Err("模型返回空正文".into());
    }
    let trimmed = text.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
            if let Some(err_msg) = detect_http200_error_envelope(&map) {
                return Err(format!("上游返回错误信封：{err_msg}"));
            }
        }
    }
    Ok(())
}

fn detect_http200_error_envelope(map: &serde_json::Map<String, Value>) -> Option<String> {
    const ALLOWED_ENVELOPE_KEYS: &[&str] = &[
        "error",
        "type",
        "code",
        "status",
        "statusCode",
        "status_code",
        "message",
        "msg",
        "detail",
        "details",
        "request_id",
        "requestId",
        "trace_id",
        "traceId",
        "success",
        "ok",
    ];
    if map.is_empty() || map.len() > 8 {
        return None;
    }
    if !map
        .keys()
        .all(|k| ALLOWED_ENVELOPE_KEYS.contains(&k.as_str()))
    {
        return None;
    }
    // 明确标记成功的业务 JSON 绝不误杀。
    if map.get("ok").and_then(Value::as_bool) == Some(true)
        || map.get("success").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    // 只拦截无歧义的上游 API 错误信封（HTTP 状态码严格限定 400..=599，避免误杀业务 code=1001/20000 或 mock {"status":404}）。
    let http_err_code = |obj: &serde_json::Map<String, Value>, include_status: bool| {
        let keys: &[&str] = if include_status {
            &["code", "statusCode", "status_code", "status"]
        } else {
            &["code", "statusCode", "status_code"]
        };
        keys.iter()
            .filter_map(|k| obj.get(*k).and_then(Value::as_i64))
            .any(|c| (400..=599).contains(&c))
    };
    let top_http_err = http_err_code(map, false);
    let is_api_error_type = |s: &str| {
        let lower = s.trim().to_ascii_lowercase();
        lower.ends_with("_error")
            || matches!(
                lower.as_str(),
                "insufficient_quota"
                    | "rate_limit_exceeded"
                    | "model_not_found"
                    | "overloaded"
                    | "service_unavailable"
                    | "bad_gateway"
                    | "gateway_timeout"
                    | "unauthorized"
                    | "forbidden"
            )
    };
    if let Some(Value::Object(inner)) = map.get("error") {
        let msg = ["message", "msg", "detail"]
            .iter()
            .filter_map(|k| inner.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .find(|s| !s.is_empty());
        let inner_http_err = http_err_code(inner, true);
        let inner_api_type = ["type", "code"]
            .iter()
            .filter_map(|k| inner.get(*k).and_then(Value::as_str))
            .find(|s| is_api_error_type(s));
        if top_http_err || inner_http_err || inner_api_type.is_some() {
            if let Some(m) = msg {
                return Some(m.chars().take(240).collect());
            }
            if let Some(t) = inner_api_type {
                return Some(t.to_string());
            }
        }
    }
    let top_api_type = map
        .get("type")
        .and_then(Value::as_str)
        .filter(|s| is_api_error_type(s));
    if top_http_err || top_api_type.is_some() {
        if let Some(msg) = ["message", "msg", "detail", "error"]
            .iter()
            .filter_map(|k| map.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .find(|s| !s.is_empty())
        {
            return Some(msg.chars().take(240).collect());
        }
    }
    None
}

pub(crate) fn normalize_agent(agent: &str) -> &str {
    match agent {
        "kimicode" | "kimi-code" => "kimi",
        "cc_switch" => "cc-switch",
        value => value,
    }
}

/// 模型不支持 xhigh（旧型号、第三方端点或查不到）时「超高」按 high 传。
fn claude_effort(thinking: &str, supports_xhigh: bool) -> &'static str {
    match thinking.strip_prefix("已调整为：").unwrap_or(thinking) {
        "超高" | "xhigh" if supports_xhigh => "xhigh",
        "高" | "超高" | "high" | "xhigh" | "max" => "high",
        "中" | "medium" => "medium",
        _ => "low",
    }
}

fn codex_effort(thinking: &str) -> &'static str {
    match thinking.strip_prefix("已调整为：").unwrap_or(thinking) {
        "超高" | "xhigh" => "xhigh",
        "高" | "high" | "max" => "high",
        "中" | "medium" => "medium",
        _ => "low",
    }
}

pub(crate) fn pi_thinking(thinking: &str) -> &'static str {
    match thinking.strip_prefix("已调整为：").unwrap_or(thinking) {
        "关" | "off" => "off",
        "minimal" => "minimal",
        "低" | "low" => "low",
        "中" | "medium" => "medium",
        "高" | "high" => "high",
        "超高" | "xhigh" => "xhigh",
        "max" => "max",
        _ => "medium",
    }
}

fn cc_tier(tier: &str) -> &'static str {
    match tier {
        "高" => "opus",
        "中" => "sonnet",
        _ => "haiku",
    }
}

#[cfg(windows)]
fn kimi_fallback() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".kimi-code/bin/kimi.exe"))
}

/// 与 `agent_catalog` 里 kimi 的兜底路径一致（macOS 本机实测）。
#[cfg(not(windows))]
fn kimi_fallback() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".kimi-code/bin/kimi"))
}

pub(crate) fn resolve_binary(binary: &str, fallback: Option<PathBuf>) -> Result<PathBuf, String> {
    let path = Path::new(binary);
    if path.components().count() > 1 && path.is_file() {
        return Ok(path.to_path_buf());
    }
    // 用户在资源页给这个 agent 指定的路径优先（TASK-66）。
    if let Some(custom) = crate::resources::custom_program(binary) {
        return Ok(custom);
    }
    let lookup = if cfg!(windows) { "where.exe" } else { "which" };
    #[cfg(windows)]
    let names = [
        format!("{binary}.exe"),
        format!("{binary}.cmd"),
        format!("{binary}.bat"),
    ];
    #[cfg(not(windows))]
    let names: Vec<String> = if binary == "python" {
        vec!["python".to_string(), "python3".to_string()]
    } else {
        vec![binary.to_string()]
    };
    for name in names {
        let mut command = Command::new(lookup);
        command
            .arg(name)
            .env("AI_CROSS_PEER", "1")
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        if let Ok(output) = command.output() {
            if output.status.success() {
                if let Some(found) = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .find(|line| !line.trim().is_empty())
                {
                    return Ok(PathBuf::from(found.trim()));
                }
            }
        }
    }
    if let Some(path) = fallback.filter(|path| path.is_file()) {
        return Ok(path);
    }
    Err(format!("未找到 {binary} 可执行文件"))
}

fn parse_claude(result: &ProcessResult) -> Result<ChannelOutput, String> {
    let value: Value = serde_json::from_str(result.stdout.trim())
        .map_err(|error| format!("Claude 输出不是 JSON：{error}"))?;
    if value.get("is_error").and_then(Value::as_bool) == Some(true)
        || value
            .get("api_error_status")
            .is_some_and(|status| !status.is_null())
    {
        return Err(value
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("Claude 返回错误")
            .to_string());
    }
    if value
        .get("stop_reason")
        .or_else(|| value.get("stopReason"))
        .and_then(Value::as_str)
        .is_some_and(|reason| matches!(reason, "max_tokens" | "length"))
    {
        return Err("Claude 输出因达到 token 上限被截断".into());
    }
    if let Some(subtype) = value.get("subtype").and_then(Value::as_str) {
        if subtype.starts_with("error_") {
            return Err(format!("Claude 执行异常结束：{subtype}"));
        }
    }
    let text = value
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err("Claude 未返回正文".into());
    }
    let usage = value.get("usage").unwrap_or(&Value::Null);
    Ok(ChannelOutput {
        text,
        usage: Usage {
            input: usage
                .get("input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output: usage
                .get("output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            cache_read: usage
                .get("cache_read_input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        },
        identity: claude_identity(&value),
        session_id: value
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        usage_unreported: false,
    })
}

/// `claude -p --output-format json` 的 result 对象没有顶层 `model`；真身在 `modelUsage`
/// 的键里（如 `claude-fable-5-1`）。优先顶层 `model`（老版本），其次 `modelUsage`：
/// 多个键时取 output_tokens 最多的那个，避免子代理模型混进来。
fn claude_identity(value: &Value) -> String {
    if let Some(model) = value.get("model").and_then(Value::as_str) {
        if !model.is_empty() {
            return model.to_string();
        }
    }
    let Some(usage) = value.get("modelUsage").and_then(Value::as_object) else {
        return String::new();
    };
    usage
        .iter()
        .max_by_key(|(_, stats)| stats.get("outputTokens").and_then(Value::as_u64).unwrap_or(0))
        .map(|(model, _)| model.clone())
        .unwrap_or_default()
}

fn parse_codex(result: &ProcessResult) -> Result<ChannelOutput, String> {
    let mut output = ChannelOutput::default();
    let mut hard_turn_error: Option<String> = None;
    let mut soft_stream_error: Option<String> = None;
    let mut turn_completed = false;
    for value in json_lines(&result.stdout) {
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "thread.started" => {
                output.session_id = value
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
            "turn.failed" => {
                let msg = value
                    .pointer("/error/message")
                    .or_else(|| value.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Codex 回合执行失败");
                hard_turn_error = Some(msg.to_string());
            }
            "error" => {
                if let Some(msg) = value.get("message").and_then(Value::as_str) {
                    if !msg.trim().is_empty() {
                        soft_stream_error = Some(msg.to_string());
                    }
                }
            }
            "item.completed" => {
                let item = value.get("item").unwrap_or(&Value::Null);
                if item.get("type").and_then(Value::as_str) == Some("agent_message") {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        if !output.text.is_empty() {
                            output.text.push('\n');
                        }
                        output.text.push_str(text);
                    }
                }
            }
            "turn.completed" => {
                if value
                    .pointer("/incomplete_details/reason")
                    .or_else(|| value.get("stop_reason"))
                    .or_else(|| value.get("finish_reason"))
                    .and_then(Value::as_str)
                    .is_some_and(|r| matches!(r, "max_output_tokens" | "max_tokens" | "length"))
                {
                    return Err("Codex 输出因达到 token 上限被截断".into());
                }
                turn_completed = true;
                // 正常完成回合，清除此前可能出现过的可恢复重连错误；若后续再出现 error 则仍会报错。
                soft_stream_error = None;
                let usage = value.get("usage").unwrap_or(&Value::Null);
                output.usage.input = usage
                    .get("input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                output.usage.output = usage
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                output.usage.cache_read = usage
                    .get("cached_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
            }
            _ => {}
        }
    }
    if let Some(err) = hard_turn_error {
        return Err(err);
    }
    if let Some(err) = soft_stream_error {
        return Err(err);
    }
    output.text = output.text.trim().to_string();
    if output.text.is_empty() {
        return Err(nonempty_error(result, "Codex 未返回正文"));
    }
    let _ = turn_completed;
    Ok(output)
}

fn parse_pi(
    result: &ProcessResult,
    provider: &str,
    model: &str,
) -> Result<ChannelOutput, ChannelParseError> {
    let values: Vec<Value> = json_lines(&result.stdout).collect();
    if !values
        .iter()
        .any(|v| v.get("type").and_then(Value::as_str) == Some("agent_settled"))
    {
        return Err(ChannelParseError::new(pi_error_text(result, "pi 未完成响应")));
    }
    let message = values
        .iter()
        .rev()
        .filter_map(|v| v.get("message"))
        .find(|m| m.get("role").and_then(Value::as_str) == Some("assistant"))
        .ok_or_else(|| ChannelParseError::new("pi 未返回 assistant 消息"))?;
    let actual_provider = message
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("");
    let actual_model = message
        .get("responseModel")
        .and_then(Value::as_str)
        .or_else(|| message.get("model").and_then(Value::as_str))
        .unwrap_or("");
    let identity = format!("{actual_provider}/{actual_model}");
    if message.get("stopReason").and_then(Value::as_str) == Some("error") {
        let error = message
            .get("errorMessage")
            .and_then(Value::as_str)
            .unwrap_or("pi 返回错误");
        return Err(ChannelParseError::with_identity(error, identity));
    }
    if let Some(reason @ ("length" | "aborted")) = message.get("stopReason").and_then(Value::as_str) {
        return Err(ChannelParseError::with_identity(format!("pi 输出未完成：stopReason={reason}"), identity));
    }
    if (actual_provider != provider || actual_model != model)
        && !known_model_route(provider, model, actual_model)
    {
        return Err(ChannelParseError::identity_mismatch(
            format!("真身不符：请求 {provider}/{model}，响应 {identity}"),
            identity,
        ));
    }
    let text = message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(ChannelParseError::with_identity(
            "pi 的 text 块为空",
            identity,
        ));
    }
    let usage = message.get("usage").unwrap_or(&Value::Null);
    Ok(ChannelOutput {
        text,
        usage: Usage {
            input: usage
                .get("input")
                .or_else(|| usage.get("input_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output: usage
                .get("output")
                .or_else(|| usage.get("output_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            cache_read: usage
                .get("cacheRead")
                .or_else(|| usage.get("cache_read"))
                .or_else(|| usage.get("cache_read_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
        },
        identity,
        session_id: values
            .iter()
            .find(|v| v.get("type").and_then(Value::as_str) == Some("session"))
            .and_then(|v| v.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        usage_unreported: false,
    })
}

fn pi_error_text(result: &ProcessResult, fallback: &str) -> String {
    let text = result.stderr.lines().filter(|line| !line.contains("No project session found")).collect::<Vec<_>>().join("\n");
    if text.trim().is_empty() { fallback.into() } else { text }
}

fn parse_kimi(result: &ProcessResult) -> Result<ChannelOutput, String> {
    let mut texts = Vec::new();
    let mut usage = Usage::default();
    let mut saw_usage = false;
    let mut hinted_session = String::new();
    for value in json_lines(&result.stdout) {
        // 0.42.0 实测：最终回答是 {"role":"assistant","content":"<纯字符串>"}，
        // 工具轮是 {"role":"assistant","tool_calls":[...]}，工具结果是 role=tool。
        // 只收 assistant 的正文；tool 结果里的材料原文不能当回答。
        let role = value.get("role").and_then(Value::as_str);
        if role == Some("tool") {
            continue;
        }
        if role == Some("assistant") {
            if value
                .get("finish_reason")
                .or_else(|| value.get("stop_reason"))
                .and_then(Value::as_str)
                .is_some_and(|r| matches!(r, "length" | "max_tokens"))
            {
                return Err("Kimi 输出因达到 token 上限被截断".into());
            }
            if let Some(text) = value.get("content").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    texts.push(text.to_string());
                }
            }
        }
        if value.get("type").and_then(Value::as_str) == Some("session.resume_hint") {
            if let Some(id) = value.get("session_id").and_then(Value::as_str) {
                hinted_session = id.to_string();
            }
        }
        collect_kimi_fields(&value, &mut texts, &mut usage, &mut saw_usage);
    }
    let text = texts
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(nonempty_error(result, "Kimi 未返回正文"));
    }
    let resume = if hinted_session.is_empty() {
        kimi_session_id(&format!("{}\n{}", result.stdout, result.stderr))
    } else {
        hinted_session
    };
    Ok(ChannelOutput {
        text,
        usage,
        session_id: resume,
        usage_unreported: !saw_usage,
        ..ChannelOutput::default()
    })
}

fn collect_kimi_fields(
    value: &Value,
    output: &mut Vec<String>,
    usage: &mut Usage,
    saw_usage: &mut bool,
) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = map.get("text").and_then(Value::as_str) {
                    output.push(text.to_string());
                }
            }
            if let Some(current) = map.get("usage") {
                if current.is_object() {
                    *saw_usage = true;
                }
                merge_usage(usage, current);
            }
            for child in map.values() {
                collect_kimi_fields(child, output, usage, saw_usage);
            }
        }
        Value::Array(values) => {
            for child in values {
                collect_kimi_fields(child, output, usage, saw_usage);
            }
        }
        _ => {}
    }
}

fn merge_usage(target: &mut Usage, value: &Value) {
    let field = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| value.get(*name).and_then(Value::as_u64))
            .unwrap_or(0)
    };
    target.input = target.input.max(field(&[
        "input",
        "input_tokens",
        "inputTokens",
        "prompt_tokens",
    ]));
    target.output = target.output.max(field(&[
        "output",
        "output_tokens",
        "outputTokens",
        "completion_tokens",
    ]));
    target.cache_read = target.cache_read.max(field(&[
        "cacheRead",
        "cache_read",
        "cache_read_tokens",
        "cached_input_tokens",
    ]));
}

fn kimi_session_id(text: &str) -> String {
    static RESUME: OnceLock<Regex> = OnceLock::new();
    let regex = RESUME.get_or_init(|| {
        Regex::new(
            r"(?i)To resume this session:\s*kimi(?:\.exe)?\s+(?:-S|--session|-r|--resume)\s+([0-9a-zA-Z_-]{8,})",
        )
        .expect("kimi resume regex")
    });
    text.lines()
        .rev()
        .find(|line| line.contains("To resume this session:"))
        .and_then(|line| regex.captures(line))
        .and_then(|capture| capture.get(1))
        .map(|value| value.as_str().to_string())
        .unwrap_or_default()
}

fn parse_cc_switch(result: &ProcessResult) -> Result<ChannelOutput, String> {
    let text = result.stdout.trim().to_string();
    if text.is_empty() {
        return Err(nonempty_error(result, "cc-switch 未返回正文"));
    }
    static USAGE_FIELD: OnceLock<Regex> = OnceLock::new();
    let usage_field = USAGE_FIELD.get_or_init(|| {
        Regex::new(r"\b(input|cache_read|output)=(\d+)").expect("cc-switch usage field regex")
    });
    let mut usage = Usage::default();
    if let Some(line) = result
        .stderr
        .lines()
        .find(|line| line.starts_with("[usage]"))
    {
        for capture in usage_field.captures_iter(line) {
            let value = capture[2].parse().unwrap_or(0);
            match &capture[1] {
                "input" => usage.input = value,
                "cache_read" => usage.cache_read = value,
                "output" => usage.output = value,
                _ => {}
            }
        }
    }
    Ok(ChannelOutput {
        text,
        usage,
        ..ChannelOutput::default()
    })
}

fn json_lines(text: &str) -> impl Iterator<Item = Value> + '_ {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
}

fn nonempty_error(result: &ProcessResult, fallback: &str) -> String {
    let error = result.stderr.trim();
    if error.is_empty() {
        fallback.to_string()
    } else {
        error.chars().take(500).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    #[test]
    fn quota_classifier_covers_status_text_balance_and_plain_errors() {
        let hit = classify_quota("HTTP 429 too many requests", Some(1), None).unwrap();
        assert_eq!(hit.reason, "rate_limit");
        assert!(hit.resets_at.is_none());

        assert!(classify_quota("usage limit reached", Some(1), Some(403)).is_some());

        let session = classify_quota("session limit · resets 1:30pm", Some(0), None).unwrap();
        assert_eq!(session.reason, "quota");
        assert!(session.resets_at.as_deref().is_some_and(|value| chrono::DateTime::parse_from_rfc3339(value).is_ok()));

        let balance = classify_quota("HTTP 402: Insufficient Balance", Some(1), None).unwrap();
        assert_eq!(balance.reason, "balance");

        assert!(classify_quota("本月额度已用尽", Some(1), None).is_some());
        assert!(classify_quota("ordinary command error", Some(1), None).is_none());
    }

    #[test]
    fn quota_classifier_rejects_unmarked_status_reset_prose_and_loose_chinese_words() {
        for text in [
            "error at src/lib.rs:429:5",
            "server resets the connection",
            "server resets 3 connections",
            "403 forbidden",
            "额度配置已加载",
            "配额字段不能为空",
            "ordinary command error",
        ] {
            assert!(classify_quota(text, Some(1), None).is_none(), "误判：{text}");
        }
    }

    #[test]
    fn task34_quota_reset_does_not_use_unrelated_reset_prose_or_log_timestamp() {
        let reset_prose_detected = classify_quota("server resets 3 connections", Some(1), None).is_some();
        let hit = classify_quota(
            "2026-09-16T08:30:00+08:00 ERROR usage limit reached",
            Some(1),
            None,
        ).unwrap();
        assert!(
            !reset_prose_detected && hit.resets_at.is_none(),
            "reset_prose_detected={reset_prose_detected}, log_reset={:?}",
            hit.resets_at,
        );
    }

    #[test]
    fn task35_quota_classifier_accepts_status_code_context_without_bare_numbers() {
        let status_space = classify_quota("status 429", Some(1), None).is_some();
        let http_version = classify_quota("HTTP/1.1 429 Too Many Requests", Some(1), None).is_some();
        let bare_number = classify_quota("worker returned 429 records", Some(1), None).is_some();
        assert!(status_space && http_version && !bare_number, "status_space={status_space}, http_version={http_version}, bare_number={bare_number}");
    }

    #[test]
    fn quota_classifier_parses_retry_after_with_real_time_window() {
        let before = Local::now();
        let hit = classify_quota("usage limit; retry after 60 seconds", Some(1), None).unwrap();
        let reset = DateTime::parse_from_rfc3339(hit.resets_at.as_deref().unwrap()).unwrap();
        let seconds = reset.signed_duration_since(before).num_seconds();
        assert!((59..=61).contains(&seconds), "实际相差 {seconds} 秒");

        let header = classify_quota("usage limit; Retry-After: 120", Some(1), None).unwrap();
        let header_reset = DateTime::parse_from_rfc3339(header.resets_at.as_deref().unwrap()).unwrap();
        let header_seconds = header_reset.signed_duration_since(before).num_seconds();
        assert!((119..=121).contains(&header_seconds), "实际相差 {header_seconds} 秒");
    }

    #[test]
    fn quota_classifier_parses_epoch_http_date_and_prefers_reset_semantics_over_iso() {
        let epoch = classify_quota("Claude AI usage limit reached|1757970000", Some(1), None).unwrap();
        assert_eq!(DateTime::parse_from_rfc3339(epoch.resets_at.as_deref().unwrap()).unwrap().timestamp(), 1_757_970_000);

        let header = classify_quota("usage limit\nRetry-After: Wed, 21 Oct 2015 07:28:00 GMT", Some(1), None).unwrap();
        assert_eq!(DateTime::parse_from_rfc3339(header.resets_at.as_deref().unwrap()).unwrap().timestamp(), 1_445_412_480);

        let semantic = classify_quota("event at 2099-01-01T00:00:00Z; usage limit; retry_after=60", Some(1), None).unwrap();
        assert!(DateTime::parse_from_rfc3339(semantic.resets_at.as_deref().unwrap()).unwrap().year() < 2099);
    }

    #[test]
    fn quota_classifier_resets_clock_uses_local_1330_and_rolls_past_time_to_tomorrow() {
        let now = Local::now();
        let hit = classify_quota("session limit; resets 1:30pm", Some(1), None).unwrap();
        let reset = DateTime::parse_from_rfc3339(hit.resets_at.as_deref().unwrap()).unwrap().with_timezone(&Local);
        assert_eq!((reset.hour(), reset.minute()), (13, 30));
        let expected_days = if (now.hour(), now.minute(), now.second()) >= (13, 30, 0) { 1 } else { 0 };
        assert_eq!(reset.date_naive(), now.date_naive() + ChronoDuration::days(expected_days));
    }

    #[test]
    fn task41_zhipu_coding_plan_usage_cap_is_quota_hit_with_local_reset_time() {
        let body = r#"429: {"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2026-10-01 13:30:41 重置。"}"#;
        let expected = Local
            .from_local_datetime(&chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap().and_hms_opt(13, 30, 41).unwrap())
            .earliest()
            .unwrap();
        // dispatch 把 stderr 与错误文本按行拼接，`429:` 落在第二行行首也要认出。
        for text in [body.to_string(), format!("pi exited\n{body}")] {
            let hit = classify_quota(&text, Some(1), None).unwrap_or_else(|| panic!("未认出：{text}"));
            assert_eq!(hit.reason, "rate_limit", "{text}");
            let reset = DateTime::parse_from_rfc3339(hit.resets_at.as_deref().unwrap()).unwrap();
            assert_eq!(reset.timestamp(), expected.timestamp());
            assert_eq!(reset.with_timezone(&Local).naive_local(), expected.naive_local());
        }

        // 没有状态码时，中文表述单独也足以判为额度用尽。
        let cap = classify_quota("已达到 5 小时的使用上限。", Some(1), None).unwrap();
        assert_eq!(cap.reason, "quota");
        let reset_only = classify_quota("您的限额将在 2026-10-01 13:30:41 重置。", Some(1), None).unwrap();
        assert_eq!(reset_only.reason, "quota");
        assert_eq!(DateTime::parse_from_rfc3339(reset_only.resets_at.as_deref().unwrap()).unwrap().timestamp(), expected.timestamp());
    }

    #[test]
    fn task41_quota_classifier_rejects_cap_word_bare_1429_and_unrelated_reset() {
        for text in [
            "上限参数必须为正整数",
            "使用上限为 100 次，可在配置中修改",
            "1429: unknown error",
            "error at src/lib.rs:1429: unexpected token",
            "line 429: syntax error",
            "worker returned 429: records",
            "已达到最大重试次数上限，请检查网络后重试",
            "请重置密码后再试",
            "密码将在 2026-10-01 13:30:41 重置",
            "连接将在 2026-10-01 13:30:41 重置。",
        ] {
            assert!(classify_quota(text, Some(1), None).is_none(), "误判：{text}");
        }
    }
    use std::time::Duration;

    fn result(stdout: &str) -> ProcessResult {
        ProcessResult {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
            timed_out: false,
            truncated: false,
            stdout_truncated: false,
            timeout: Duration::from_secs(10),
            idle_timed_out: false,
            idle_timeout: None,
            drain_timed_out: false,
        }
    }

    #[test]
    fn streams_output_is_enabled_only_for_pi() {
        assert!(streams_output("pi"));
        for agent in ["codex", "kimi", "agy", "claude", "cc-switch"] {
            assert!(!streams_output(agent));
        }
    }

    #[test]
    fn pi_error_text_omits_session_warning() {
        let mut r = result(""); r.stderr = "Warning: No project session found with id x".into();
        assert_eq!(pi_error_text(&r, "pi 未完成响应"), "pi 未完成响应");
        r.stderr.push_str("\nreal failure");
        assert_eq!(pi_error_text(&r, "fallback"), "real failure");
    }

    #[test]
    fn pi_truncated_failure_is_rewritten_but_identity_mismatch_is_preserved() {
        let mut r = result("{}"); r.truncated = true; r.stdout_truncated = true;
        assert_eq!(parse_output("codex", "", "", &r).unwrap_err().message, "输出超过 4 MB，中间被截断");
        let mismatch = "{\"type\":\"agent_settled\"}\n{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"provider\":\"other\",\"model\":\"other\",\"content\":[{\"type\":\"text\",\"text\":\"x\"}]}}";
        let mut r = result(mismatch); r.truncated = true; r.stdout_truncated = true;
        assert!(parse_output("pi", "asked", "model", &r).unwrap_err().message.starts_with("真身不符"));
    }

    #[test]
    fn pi_missing_settled_with_truncation_reports_truncation() {
        let mut r = result("{\"type\":\"message_start\"}");
        r.truncated = true;
        r.stdout_truncated = true;
        r.stderr = "provider failure".into();
        assert_eq!(parse_output("pi", "p", "m", &r).unwrap_err().message, "输出超过 4 MB，中间被截断");
    }

    #[test]
    fn stderr_only_truncation_does_not_rewrite_parse_error() {
        let mut r = result("{}");
        r.truncated = true;
        assert_eq!(parse_output("codex", "", "", &r).unwrap_err().message, "Codex 未返回正文");
    }

    #[test]
    fn pi_length_stop_reason_remains_incomplete_when_stdout_is_truncated() {
        let output = "{\"type\":\"agent_settled\"}\n{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"provider\":\"p\",\"model\":\"m\",\"stopReason\":\"length\",\"content\":[{\"type\":\"text\",\"text\":\"partial\"}]}}";
        let mut r = result(output);
        r.truncated = true;
        r.stdout_truncated = true;
        let error = parse_output("pi", "p", "m", &r).unwrap_err();
        assert!(error.message.contains("输出未完成"));
        assert_eq!(error.identity, "p/m");
    }

    #[test]
    fn pi_incomplete_stop_reasons_fail_with_identity() {
        for reason in ["length", "aborted"] {
            let output = format!("{{\"type\":\"agent_settled\"}}\n{{\"type\":\"message_end\",\"message\":{{\"role\":\"assistant\",\"provider\":\"p\",\"model\":\"m\",\"stopReason\":\"{reason}\",\"content\":[{{\"type\":\"text\",\"text\":\"partial\"}}]}}}}");
            let error = parse_pi(&result(&output), "p", "m").unwrap_err();
            assert!(error.message.contains("pi 输出未完成")); assert_eq!(error.identity, "p/m");
        }
    }

    #[test]
    fn blind_claude_contains_restricted() {
        let invocation = build_invocation_spec(
            "claude", "", "sonnet", "低", "低", true, None, "x", None, None, None, false,
        )
        .unwrap();
        assert!(invocation.args.iter().any(|arg| arg == "--restricted"));
        assert!(invocation.args.iter().any(|arg| arg == "--no-session-persistence"));
    }

    #[test]
    fn claude_executor_keeps_session_for_revision_rounds() {
        let invocation = build_invocation_spec(
            "claude", "", "sonnet", "低", "低", false, None, "x", None, None, None, true,
        )
        .unwrap();
        assert!(!invocation.args.iter().any(|arg| arg == "--no-session-persistence"));
    }

    #[test]
    fn blind_pi_with_no_context_files_is_fully_isolated() {
        let invocation = build_invocation_spec(
            "pi", "provider", "model", "低", "低", true, None, "x", None, None, None, false,
        )
        .unwrap();
        assert!(invocation
            .args
            .iter()
            .any(|arg| arg == "--no-context-files"));
        assert_eq!(isolation_for("pi", true, false), "完整");
    }

    #[test]
    fn kimi_codex_and_agy_are_fully_isolated_only_when_hardened() {
        for agent in ["kimi", "kimi-code", "codex", "agy"] {
            assert_eq!(isolation_for(agent, true, false), "部分", "{agent}");
            assert_eq!(isolation_for(agent, true, true), "完整", "{agent}");
            assert_eq!(isolation_for(agent, false, true), "部分", "{agent}");
        }
        assert_eq!(isolation_for("claude", true, false), "完整");
    }

    #[test]
    fn version_at_least_reads_versions_with_a_name_in_front() {
        use crate::agent_catalog::version_at_least;
        assert!(version_at_least(Some("codex-cli 0.169.0"), (0, 169)));
        assert!(version_at_least(Some("2.5.2"), (2, 5)));
        assert!(version_at_least(Some("v1.5.6"), (1, 5)));
        assert!(!version_at_least(Some("codex-cli 0.168.9"), (0, 169)));
        assert!(!version_at_least(Some("未检测"), (0, 1)));
        assert!(!version_at_least(None, (0, 1)));
    }

    #[test]
    fn kimi_blind_agent_file_has_no_tools_unless_files_must_be_read() {
        let none = kimi_blind_agent_file(false);
        assert!(none.starts_with("---\nname: aicross-blind\n"), "{none}");
        assert!(none.contains("\ntools: []\n---\n"), "{none}");
        let files = kimi_blind_agent_file(true);
        assert!(files.contains("tools:\n  - Read\n  - Grep\n  - Glob\n---\n"), "{files}");
        for body in [&none, &files] {
            assert!(!body.contains("${base_prompt}") && !body.contains("${agents_md}") && !body.contains("${skills}"), "{body}");
        }
    }

    #[test]
    fn apply_blind_hardening_adds_agent_file_or_codex_home() {
        let invocation = |args: &[&str]| Invocation {
            program: PathBuf::from("x"),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            input: None,
            stdout_skip: None,
            env: Vec::new(),
        };
        let mut kimi = invocation(&["-p", "任务"]);
        assert!(!apply_blind_hardening(&mut kimi, &BlindHardening::KimiAgentFile, false, None));
        assert_eq!(kimi.args, ["-p", "任务"]);
        assert!(apply_blind_hardening(&mut kimi, &BlindHardening::KimiAgentFile, false, Some(Path::new("a.md"))));
        assert_eq!(kimi.args, ["-p", "任务", "--agent-file", "a.md"]);

        let home = BlindHardening::CodexHome(PathBuf::from("h"));
        let mut codex = invocation(&["exec", "-m", "m", "-"]);
        assert!(apply_blind_hardening(&mut codex, &home, false, None));
        let off = |features: &[&str]| -> Vec<String> {
            let mut args = vec!["exec".to_string()];
            args.extend(features.iter().flat_map(|feature| ["--disable".to_string(), feature.to_string()]));
            args.extend(["-m", "m", "-"].map(String::from));
            args
        };
        let always = ["apps", "plugins", "browser_use", "computer_use", "in_app_browser"];
        assert_eq!(codex.args, off(&[&["shell_tool", "view_image"][..], &always[..]].concat()));
        assert_eq!(codex.env, [("CODEX_HOME".to_string(), "h".to_string())]);
        let mut with_files = invocation(&["exec", "-m", "m", "-"]);
        assert!(apply_blind_hardening(&mut with_files, &home, true, None));
        assert_eq!(with_files.args, off(&always), "要读文件时留着命令与看图");
    }

    #[cfg(unix)]
    #[test]
    fn codex_blind_home_links_the_login_file_and_leaves_other_files_alone() {
        let root = crate::paths::test_temp_dir().join(format!("codex-blind-home-{}", uuid::Uuid::new_v4()));
        let real = root.join("real");
        let home = root.join("home");
        std::fs::create_dir_all(&real).unwrap();
        assert_eq!(codex_blind_home_at(&home, &real), None, "没有登录文件时不加固");
        std::fs::write(real.join("auth.json"), "{}").unwrap();
        assert_eq!(codex_blind_home_at(&home, &real), Some(home.clone()));
        assert_eq!(std::fs::read_link(home.join("auth.json")).unwrap(), real.join("auth.json"));
        assert_eq!(codex_blind_home_at(&home, &real), Some(home.clone()), "已有正确链接时照常");
        std::fs::remove_file(home.join("auth.json")).unwrap();
        std::fs::write(home.join("auth.json"), "x").unwrap();
        assert_eq!(codex_blind_home_at(&home, &real), None, "已有普通文件时不动它");
        assert_eq!(std::fs::read_to_string(home.join("auth.json")).unwrap(), "x");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn blind_pi_with_artifacts_keeps_read_only_tools() {
        let prompt = format!("x\n{BLIND_ARTIFACT_NOTICE}");
        let invocation = build_invocation_spec(
            "pi", "provider", "model", "低", "低", true, None, &prompt, None, None, None, false,
        )
        .unwrap();
        let tools = invocation.args.iter().position(|arg| arg == "--tools").unwrap();
        assert_eq!(invocation.args[tools + 1], "read,grep,find,ls");
        assert!(!invocation.args.iter().any(|arg| arg == "--no-tools"));
    }

    #[test]
    fn kimi_invocation_does_not_crop_prompt_and_pointer_is_single_line() {
        let prompt = "中".repeat(10_001);
        let invocation = build_invocation_spec(
            "kimi",
            "",
            "kimi-code/k",
            "中",
            "中",
            true,
            None,
            &prompt,
            None,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(invocation.args[1], prompt);
        let pointer = kimi_pointer_prompt(".aicross/runs/r1/kimi-task-n1.md");
        assert!(!pointer.contains('\n'));
        assert!(pointer.contains(".aicross/runs/r1/kimi-task-n1.md"));
        assert!(pointer.encode_utf16().count() < KIMI_UTF16_PROMPT_LIMIT);
    }

    #[test]
    fn codex_resume_follows_parent_options() {
        let invocation = build_invocation_spec(
            "codex",
            "",
            "gpt-test",
            "高",
            "高",
            false,
            Some("thread-1"),
            "x",
            None,
            None,
            None,
            false,
        )
        .unwrap();
        let resume = invocation
            .args
            .iter()
            .position(|arg| arg == "resume")
            .unwrap();
        for option in ["-m", "-c", "-s", "--skip-git-repo-check", "--json"] {
            assert!(
                invocation
                    .args
                    .iter()
                    .position(|arg| arg == option)
                    .unwrap()
                    < resume
            );
        }
    }

    #[test]
    fn writable_codex_uses_workspace_write_sandbox() {
        let invocation = build_invocation_spec(
            "codex", "", "gpt-test", "低", "低", false, None, "x", None, None, None, true,
        )
        .unwrap();
        let sandbox = invocation.args.iter().position(|arg| arg == "-s").unwrap();
        assert_eq!(invocation.args[sandbox + 1], "workspace-write");
    }

    #[test]
    fn writable_claude_excludes_web_tools_from_allowlist() {
        let invocation = build_invocation_spec(
            "claude", "", "sonnet", "低", "低", false, None, "x", None, None, None, true,
        )
        .unwrap();
        let tools = invocation.args.iter().position(|arg| arg == "--tools").unwrap();
        assert_eq!(invocation.args[tools + 1], "Read,Grep,Glob,Write,Edit,Bash");
        assert!(!invocation.args[tools + 1].contains("WebFetch"));
        assert!(!invocation.args[tools + 1].contains("WebSearch"));
    }

    #[test]
    fn writable_pi_enables_write_tools() {
        let invocation = build_invocation_spec(
            "pi", "provider", "model", "低", "低", false, None, "x", None, None, None, true,
        )
        .unwrap();
        let tools = invocation.args.iter().position(|arg| arg == "--tools").unwrap();
        assert_eq!(invocation.args[tools + 1], "read,write,edit,bash,grep,find,ls");
    }

    #[test]
    fn pi_continuation_preserves_thinking_setting() {
        let invocation = build_invocation_spec(
            "pi",
            "provider",
            "model",
            "中",
            "高",
            false,
            Some("session-1"),
            "x",
            None,
            None,
            None,
            false,
        )
        .unwrap();
        let thinking = invocation
            .args
            .iter()
            .position(|arg| arg == "--thinking")
            .unwrap();
        let session = invocation
            .args
            .iter()
            .position(|arg| arg == "--session-id")
            .unwrap();
        assert_eq!(invocation.args[thinking + 1], "high");
        assert_eq!(invocation.args[session + 1], "session-1");
    }

    #[test]
    fn pi_response_model_mismatch_fails_and_reports_true_identity() {
        let output = include_str!("../../fixtures/channels/pi-response-model-mismatch.jsonl");
        let error = parse_pi(&result(output), "zai-coding-cn", "glm-4.7").unwrap_err();
        assert_eq!(error.kind, ChannelErrorKind::IdentityMismatch);
        assert!(error.message.contains("真身不符"));
        assert_eq!(error.identity, "zai-coding-cn/glm-5.3-flash");
    }

    #[test]
    fn r3_6_pi_accepts_known_deepseek_route_alias_but_not_zai_upgrade() {
        let base = include_str!("../../fixtures/channels/pi-response-model-mismatch.jsonl");
        let deepseek = base.replace("zai-coding-cn", "deepseek").replace("glm-5.3-flash", "deepseek-flash");
        let parsed = parse_pi(&result(&deepseek), "deepseek", "deepseek-v4-flash").unwrap();
        assert_eq!(parsed.identity, "deepseek/deepseek-flash");
        let error = parse_pi(&result(base), "zai-coding-cn", "glm-4.7").unwrap_err();
        assert_eq!(error.kind, ChannelErrorKind::IdentityMismatch);
    }

    #[test]
    fn pi_error_event_surfaces_error_message() {
        let output = include_str!("../../fixtures/channels/pi-error-event.jsonl");
        let error =
            parse_pi(&result(output), "qwen-token-plan-cn", "deepseek-v4-flash").unwrap_err();
        assert!(error.message.contains("AccessDenied.Unpurchased"));
        assert_eq!(error.identity, "qwen-token-plan-cn/deepseek-v4-flash");
    }

    #[test]
    fn pi_reads_camel_case_cache_usage() {
        let output = concat!(
            "{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"provider\":\"p\",\"model\":\"m\",\"content\":[{\"type\":\"text\",\"text\":\"OK\"}],\"usage\":{\"input\":115,\"output\":41,\"cacheRead\":1472},\"stopReason\":\"stop\"}}\n",
            "{\"type\":\"agent_settled\"}\n"
        );
        let parsed = parse_pi(&result(output), "p", "m").unwrap();
        assert_eq!(parsed.usage.input, 115);
        assert_eq!(parsed.usage.output, 41);
        assert_eq!(parsed.usage.cache_read, 1472);
    }

    #[test]
    fn pi_uses_explicit_session_and_app_owned_session_directory() {
        let directory = Path::new("session-store");
        let invocation = build_invocation_spec(
            "pi",
            "provider",
            "model",
            "中",
            "中",
            true,
            Some("fixed-session"),
            "x",
            None,
            Some(directory),
            None,
            false,
        )
        .unwrap();
        let session = invocation
            .args
            .iter()
            .position(|value| value == "--session-id")
            .unwrap();
        let directory_arg = invocation
            .args
            .iter()
            .position(|value| value == "--session-dir")
            .unwrap();
        assert_eq!(invocation.args[session + 1], "fixed-session");
        assert_eq!(invocation.args[directory_arg + 1], "session-store");
    }

    #[test]
    fn kimi_resume_uses_current_cli_session_flag() {
        let invocation = build_invocation_spec(
            "kimi",
            "",
            "kimi-code/model",
            "中",
            "中",
            false,
            Some("session-1234"),
            "x",
            None,
            None,
            None,
            false,
        )
        .unwrap();
        let session = invocation
            .args
            .iter()
            .position(|value| value == "-S")
            .unwrap();
        assert_eq!(invocation.args[session + 1], "session-1234");
    }

    #[test]
    fn kimi_blind_omits_session_flags() {
        let invocation = build_invocation_spec(
            "kimi",
            "",
            "kimi-code/k",
            "中",
            "中",
            true,
            Some("session-1234"),
            "x",
            None,
            None,
            None,
            false,
        )
        .unwrap();
        assert!(!invocation.args.iter().any(|arg| matches!(arg.as_str(), "-S" | "--session" | "--continue")));
    }

    #[test]
    fn kimi_requires_configured_alias() {
        let error = build_invocation_spec(
            "kimi",
            "",
            "bare-model",
            "中",
            "中",
            false,
            None,
            "x",
            None,
            None,
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(error, "Kimi 模型请使用 config.toml 里的别名");
    }

    #[test]
    fn kimi_session_parser_ignores_resume_text_in_answer() {
        let output = concat!(
            "模型正文示例：-r abc12345678\n",
            "To resume this session: kimi -S real-session-123\n"
        );
        assert_eq!(kimi_session_id(output), "real-session-123");
        assert_eq!(kimi_session_id("模型正文示例：-r abc12345678"), "");
    }

    #[test]
    fn kimi_reads_plain_string_assistant_content_and_resume_hint() {
        // 0.42.0 真实事件形状（2026-09-13 留痕 20260913-202357-kimi-*.md）
        let output = concat!(
            "{\"role\":\"meta\",\"type\":\"system.version\",\"version\":\"0.42.0\"}\n",
            "{\"role\":\"assistant\",\"tool_calls\":[{\"type\":\"function\",\"id\":\"t1\",\"function\":{\"name\":\"Read\",\"arguments\":\"{}\"}}]}\n",
            "{\"role\":\"tool\",\"tool_call_id\":\"t1\",\"content\":\"1\\t# 材料原文，不是回答\"}\n",
            "{\"role\":\"assistant\",\"content\":\"# 审查意见\\n\\n结论正文\"}\n",
            "{\"role\":\"meta\",\"type\":\"session.resume_hint\",\"session_id\":\"session_ce1012b1\",\"command\":\"kimi -r session_ce1012b1\",\"content\":\"To resume this session: kimi -r session_ce1012b1\"}\n"
        );
        let parsed = parse_kimi(&result(output)).unwrap();
        assert_eq!(parsed.text, "# 审查意见\n\n结论正文");
        assert!(!parsed.text.contains("材料原文"));
        assert_eq!(parsed.session_id, "session_ce1012b1");
        assert!(parsed.usage_unreported);
    }

    #[test]
    fn kimi_marks_unreported_usage_when_stream_omits_usage_2_6() {
        let output = concat!(
            "{\"role\":\"meta\",\"type\":\"system.version\",\"version\":\"2.6.0\"}\n",
            "{\"role\":\"assistant\",\"content\":\"OK\"}\n",
            "{\"role\":\"meta\",\"type\":\"session.resume_hint\",\"session_id\":\"session_7818f337\",\"command\":\"kimi -r session_7818f337\",\"content\":\"To resume this session: kimi -r session_7818f337\"}\n"
        );
        let parsed = parse_kimi(&result(output)).unwrap();
        assert_eq!(parsed.text, "OK");
        assert!(parsed.usage_unreported);
        assert_eq!(parsed.usage.input, 0);
        assert_eq!(parsed.usage.output, 0);
        assert_eq!(parsed.usage.cache_read, 0);
    }

    #[test]
    fn kimi_collects_stream_usage_when_present() {
        let output = concat!(
            "{\"type\":\"message\",\"content\":[{\"type\":\"text\",\"text\":\"OK\"}],\"usage\":{\"input_tokens\":12,\"output_tokens\":3,\"cache_read_tokens\":4}}\n",
            "To resume this session: kimi -S session-1234\n"
        );
        let parsed = parse_kimi(&result(output)).unwrap();
        assert_eq!(parsed.text, "OK");
        assert!(!parsed.usage_unreported);
        assert_eq!(parsed.usage.input, 12);
        assert_eq!(parsed.usage.output, 3);
        assert_eq!(parsed.usage.cache_read, 4);
        assert_eq!(parsed.session_id, "session-1234");
    }

    #[test]
    fn cc_switch_reads_usage_from_stderr() {
        let mut process = result("answer");
        process.stderr = "[usage] provider=p model=m input=20 fresh=4 cache_create=6 cache_read=10 output=7 turns=1 ms=100\n".into();
        let parsed = parse_cc_switch(&process).unwrap();
        assert_eq!(parsed.usage.input, 20);
        assert_eq!(parsed.usage.cache_read, 10);
        assert_eq!(parsed.usage.output, 7);
        process.stderr = "[usage] output=9 cache_read=8 provider=p input=7\n".into();
        let reordered = parse_cc_switch(&process).unwrap();
        assert_eq!(
            (
                reordered.usage.input,
                reordered.usage.cache_read,
                reordered.usage.output
            ),
            (7, 8, 9)
        );
    }

    #[test]
    fn cc_switch_requires_configured_script_path() {
        let error = build_invocation_spec(
            "cc-switch",
            "",
            "model",
            "中",
            "中",
            false,
            None,
            "x",
            None,
            None,
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(error, "未配置 cc_switch.py 路径");
    }

    #[test]
    fn scheduling_aliases_normalize_to_one_agent_key() {
        assert_eq!(normalize_agent("kimi-code"), "kimi");
        assert_eq!(normalize_agent("kimicode"), "kimi");
        assert_eq!(normalize_agent("cc_switch"), "cc-switch");
    }

    #[test]
    fn claude_null_api_error_status_is_not_an_error() {
        let parsed = parse_claude(&result(
            r#"{"is_error":false,"api_error_status":null,"result":"OK","usage":{}}"#,
        ))
        .unwrap();
        assert_eq!(parsed.text, "OK");
    }

    #[test]
    fn claude_identity_comes_from_model_usage_keys_when_no_top_level_model() {
        let parsed = parse_claude(&result(
            r#"{"is_error":false,"result":"OK","usage":{},"modelUsage":{"claude-fable-5-1":{"inputTokens":3,"outputTokens":5}}}"#,
        ))
        .unwrap();
        assert_eq!(parsed.identity, "claude-fable-5-1");
        let multi = parse_claude(&result(
            r#"{"is_error":false,"result":"OK","usage":{},"modelUsage":{"claude-haiku-4-5-20251001":{"outputTokens":2},"claude-fable-5-1":{"outputTokens":9}}}"#,
        ))
        .unwrap();
        assert_eq!(multi.identity, "claude-fable-5-1");
        let legacy = parse_claude(&result(r#"{"is_error":false,"result":"OK","model":"claude-opus-5"}"#)).unwrap();
        assert_eq!(legacy.identity, "claude-opus-5");
    }

    #[test]
    fn codex_high_maps_to_high_and_never_to_xhigh() {
        assert_eq!(codex_effort("关"), "low");
        assert_eq!(codex_effort("低"), "low");
        assert_eq!(codex_effort("中"), "medium");
        assert_eq!(codex_effort("高"), "high");
        assert_eq!(codex_effort("超高"), "xhigh");
        assert_eq!(codex_effort("已调整为：xhigh"), "xhigh");
        assert_eq!(claude_effort("超高", false), "high");
        assert_eq!(claude_effort("超高", true), "xhigh");
        assert_eq!(claude_effort("高", true), "high");
        assert_eq!(pi_thinking("超高"), "xhigh");
    }

    #[test]
    fn task74_blind_claude_gets_readonly_tools_only_when_blind_files_exist() {
        let inlined = build_invocation_spec_with_blind_files(
            "claude", "", "sonnet", "中", "中", true, false, None, "材料已全内联", None, None, None, false,
        )
        .unwrap();
        let tools_pos = inlined.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(inlined.args[tools_pos + 1], "");
        assert!(inlined.args.iter().any(|a| a == "--restricted"));
        assert!(inlined.args.iter().any(|a| a == "--no-session-persistence"));

        let with_files = build_invocation_spec_with_blind_files(
            "claude", "", "sonnet", "中", "中", true, true, None, "请阅读盲目录里的文件", None, None, None, false,
        )
        .unwrap();
        let tools_pos = with_files.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(with_files.args[tools_pos + 1], "Read,Grep,Glob");
        assert!(with_files.args.iter().any(|a| a == "--restricted"));
        assert!(with_files.args.iter().any(|a| a == "--no-session-persistence"));

        let with_notice = build_invocation_spec_with_blind_files(
            "claude", "", "sonnet", "中", "中", true, false, None, &format!("头部\n{BLIND_ARTIFACT_NOTICE}"), None, None, None, false,
        )
        .unwrap();
        let tools_pos = with_notice.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(with_notice.args[tools_pos + 1], "Read,Grep,Glob");
    }

    #[test]
    fn task107_deterministic_output_quality_catches_empty_envelope_and_truncation() {
        // 零宽/纯空白正文拦截
        assert!(check_deterministic_output_quality("   \n\t\u{200B}\u{FEFF}").is_err());
        // 合法短答案与普通业务 JSON 绝不误杀
        assert!(check_deterministic_output_quality("无").is_ok());
        assert!(check_deterministic_output_quality("通过").is_ok());
        assert!(check_deterministic_output_quality(r#"{"verdict":"ok","issues":[]}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"error":"无"}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"ok":true,"error":"历史错误已处理"}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"success":false,"message":"样品未通过质检"}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"error":{"code":0,"message":"无错误"}}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"code":20000,"message":"success"}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"code":1001,"message":"样品编号已登记"}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"type":"error","message":"样品编号重复"}"#).is_ok());
        assert!(check_deterministic_output_quality(r#"{"status":404,"message":"Not Found"}"#).is_ok());
        // 明确上游 HTTP 200 API 错误信封拦截
        let env_err = check_deterministic_output_quality(
            r#"{"error":{"message":"insufficient quota","type":"insufficient_quota"}}"#,
        )
        .unwrap_err();
        assert!(env_err.contains("错误信封"), "{env_err}");
        assert!(
            check_deterministic_output_quality(r#"{"code":502,"message":"upstream bad gateway"}"#)
                .is_err()
        );
        assert!(
            check_deterministic_output_quality(r#"{"error":{"type":null,"code":"model_not_found","message":"unavailable"}}"#)
                .is_err()
        );
        assert!(
            check_deterministic_output_quality(r#"{"error":{"type":"insufficient_quota"}}"#)
                .is_err()
        );
        assert!(
            check_deterministic_output_quality(r#"{"type":"api_error","message":"upstream bad gateway"}"#)
                .is_err()
        );
        // Codex 中途重连错误后若 turn.completed 成功产出正文，应保留结果不作废
        let codex_recovered = parse_output(
            "codex",
            "",
            "gpt-6.3-astra",
            &result(
                "{\"type\":\"error\",\"message\":\"Reconnecting... 1/5\"}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"final ok\"}}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}",
            ),
        )
        .unwrap();
        assert_eq!(codex_recovered.text, "final ok");
        // Claude / Codex / Kimi 截断标记识别
        let claude_trunc = parse_output(
            "claude",
            "",
            "opus",
            &result(r#"{"result":"partial","stop_reason":"max_tokens"}"#),
        )
        .unwrap_err();
        assert!(claude_trunc.message.contains("截断"), "{}", claude_trunc.message);

        let codex_trunc = parse_output(
            "codex",
            "",
            "gpt-6.3-astra",
            &result(
                "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"half\"}}\n{\"type\":\"turn.completed\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"}}",
            ),
        )
        .unwrap_err();
        assert!(codex_trunc.message.contains("截断"), "{}", codex_trunc.message);

        let kimi_trunc = parse_output(
            "kimi",
            "",
            "k2",
            &result(r#"{"role":"assistant","content":"half","finish_reason":"length"}"#),
        )
        .unwrap_err();
        assert!(kimi_trunc.message.contains("截断"), "{}", kimi_trunc.message);
    }
}
