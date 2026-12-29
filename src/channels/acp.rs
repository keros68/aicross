use super::{ChannelOutput, Usage};
use crate::process::{spawn_interactive, InteractiveProcess, ProcessActivity, RecvLineError};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
#[cfg(test)]
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_RAW: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AcpCommand {
    pub name: String,
    pub description: String,
    pub hint: String,
}

/// 正斜杠、去尾斜杠；只有 Windows 盘符路径（大小写不敏感）才转小写，
/// Linux / 大小写敏感的 macOS 上 `/work/Foo` 与 `/work/foo` 是两个项目。
fn normalize_cwd(cwd: &str) -> String {
    let path = cwd.replace('\\', "/");
    let path = path.trim_end_matches('/');
    let bytes = path.as_bytes();
    let windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if windows_drive { path.to_lowercase() } else { path.to_string() }
}

fn command_key(agent: &str, cwd: &str) -> String {
    format!("{agent}|{cwd}")
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// 挂起的权限请求（TASK-40 R1-2 起只有测试用）：登记后等回答方送选项。
#[cfg(test)]
fn pending_permissions() -> &'static Mutex<HashMap<String, mpsc::Sender<Option<String>>>> {
    static PENDING: OnceLock<Mutex<HashMap<String, mpsc::Sender<Option<String>>>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 仅测试：旧「登记挂起、等回答」的协议路径开关。生产没有回答方
/// （权限卡片随窗口界面下线），需要授权的请求一律当场拒绝；想验证
/// 应答协议形状的测试先打开它。与 `test_pool_guard` 成对用，避免并行
/// 测试误入这条路。
#[cfg(test)]
static TEST_ANSWER_CHANNEL: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
fn test_answer_channel_enabled() -> bool {
    TEST_ANSWER_CHANNEL.load(Ordering::SeqCst)
}

/// 仅测试：打开 / 关闭挂起应答路径。走 `TestAnswerChannelGuard` 自动复位。
#[cfg(test)]
fn test_set_answer_channel(enabled: bool) {
    TEST_ANSWER_CHANNEL.store(enabled, Ordering::SeqCst);
}

/// 测试作用域内打开挂起应答路径，drop 时自动还原；断言失败也不会留下开关。
/// 供本模块与 dispatch 的 interactive 测试用（fix-40-r1 R1-2）。
#[cfg(test)]
pub(crate) struct TestAnswerChannelGuard {
    previous: bool,
}

#[cfg(test)]
impl TestAnswerChannelGuard {
    pub(crate) fn enable() -> Self {
        let previous = test_answer_channel_enabled();
        test_set_answer_channel(true);
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestAnswerChannelGuard {
    fn drop(&mut self) {
        test_set_answer_channel(self.previous);
    }
}

fn command_cache() -> &'static Mutex<HashMap<String, Vec<AcpCommand>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<AcpCommand>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpErrorKind {
    Process,
    Protocol,
    Turn,
    Timeout,
    Cancelled,
    ForeignSession,
    /// 对方要求登录（探测 ACP 登记的 agent 时用）。
    Auth,
    /// 对方会话报告的当前模型与请求的不同（ACP 登记的 agent）。
    IdentityMismatch,
    /// 本轮有权限请求被拒，随后对方结束本轮且没有回复正文（agy 被拒后会取消整轮）。
    RejectedTurn,
}
#[derive(Clone, Debug)]
pub struct AcpError {
    pub kind: AcpErrorKind,
    pub message: String,
    /// 本轮已收到的 ACP 原始输出（失败时写进记录，便于排查）；没有时为空。
    pub raw: String,
}
impl AcpError {
    pub fn new(kind: AcpErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            raw: String::new(),
        }
    }
    pub fn with_raw(mut self, raw: String) -> Self {
        self.raw = raw;
        self
    }
    pub fn permits_fallback(&self) -> bool {
        matches!(
            self.kind,
            AcpErrorKind::Process
                | AcpErrorKind::Protocol
                | AcpErrorKind::ForeignSession
                | AcpErrorKind::RejectedTurn
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct AcpOutput {
    pub channel: ChannelOutput,
    pub raw_stdout: String,
    pub raw_stderr: String,
    pub runner_note: String,
}

struct AcpClient {
    process: InteractiveProcess,
    next_id: u64,
    sessions: HashMap<String, SessionState>,
    can_close_session: bool,
    can_resume_session: bool,
    prelude_raw: String,
    /// 进程工作目录（命令清单按 agent + 目录缓存：项目级技能各目录不同）。
    cwd: String,
    /// 原始工作目录路径（权限请求按此目录校验读写路径边界）。
    cwd_path: PathBuf,
    /// 归一化后的 agent（kimi / agy / claude / codex）；配置项取值按它分支。
    agent: String,
    /// 本轮是 interactive 会话（宿主对话里派发的单线会话）时为
    /// `Some(dispatch_key)`：非读非写的权限请求走授权询问路径。
    interactive: Option<String>,
    /// 启动时是否来自 ACP 登记表。在启动时定下：运行中刷新登记表不改变已起会话的权限与真身核对。
    registry: bool,
    /// 本轮被拒的权限请求（工具标题），每轮 session/prompt 前清空。
    rejected_tools: Vec<String>,
}

#[derive(Default)]
struct SessionState {
    model: String,
    /// 对方报告的当前模型（session/new 或设模型后回的配置项）；对方不报告时为空。
    reported_model: String,
    config_options: Vec<Value>,
    /// 经 session/resume 接回的会话（不是本进程 session/new 建的）。
    resumed: bool,
}

struct ClientSlot {
    client: Mutex<Option<AcpClient>>,
    pid: AtomicU32,
    cwd: PathBuf,
}

impl ClientSlot {
    #[cfg_attr(not(test), allow(dead_code))]
    fn empty() -> Self {
        Self::with_cwd(PathBuf::new())
    }

    fn with_cwd(cwd: PathBuf) -> Self {
        Self {
            client: Mutex::new(None),
            pid: AtomicU32::new(0),
            cwd,
        }
    }
}

fn pool() -> &'static Mutex<HashMap<String, Arc<ClientSlot>>> {
    static POOL: OnceLock<Mutex<HashMap<String, Arc<ClientSlot>>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}
/// kimi 与 agy 在流水线与 interactive 会话都走 ACP（agy 通过 `--cli_dir_name` 隔离设置目录与权限，
/// 避免受用户 `trustedWorkspaces` 影响；若本机 agy 版本过低不支持 `acp` 子命令，启动失败自动回退一次性 CLI）；
/// claude / codex 只在 interactive 会话走 ACP——流水线里的盲节点仍用一次性 CLI（claude 盲审 `--tools ""` 无工具，
/// ACP 适配器做不到）。
/// ACP 登记表里的 agent 只有 ACP 这一种调用方式。
pub fn supports(agent: &str, interactive: bool) -> bool {
    match super::normalize_agent(agent) {
        "kimi" | "agy" => true,
        "claude" | "codex" => interactive,
        other => crate::agent_catalog::is_acp_registry(other),
    }
}

/// TASK-107：非阻塞 `session/cancel` / `session/close` 发送与清理宽限时间。
const ACP_CANCEL_SEND_TIMEOUT: Duration = Duration::from_millis(500);

#[allow(clippy::too_many_arguments)]
pub fn run(
    agent: &str,
    provider: &str,
    model: &str,
    session_id: Option<&str>,
    prompt: &str,
    cwd: &Path,
    timeout: Duration,
    thinking: &str,
    writable: bool,
    blind: bool,
    interactive: bool,
    registry_key: &str,
    activity: ProcessActivity,
) -> Result<AcpOutput, AcpError> {
    run_with_spawn_hook(
        agent,
        provider,
        model,
        session_id,
        prompt,
        cwd,
        timeout,
        thinking,
        writable,
        blind,
        interactive,
        registry_key,
        activity,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_with_spawn_hook(
    agent: &str,
    provider: &str,
    model: &str,
    session_id: Option<&str>,
    prompt: &str,
    cwd: &Path,
    timeout: Duration,
    thinking: &str,
    writable: bool,
    blind: bool,
    interactive: bool,
    registry_key: &str,
    activity: ProcessActivity,
    on_spawn: Option<&crate::process::SpawnHook>,
) -> Result<AcpOutput, AcpError> {
    if !supports(agent, interactive) {
        return Err(AcpError::new(
            AcpErrorKind::Protocol,
            "该通道尚未提供 ACP 运行适配器",
        ));
    }
    let deadline = Instant::now() + timeout;
    let key = pool_key(agent, provider, model, cwd, blind, writable);
    let shared = pool()
        .lock()
        .map_err(|_| AcpError::new(AcpErrorKind::Process, "ACP 进程池不可用"))?
        .entry(key.clone())
        .or_insert_with(|| Arc::new(ClientSlot::with_cwd(cwd.to_path_buf())))
        .clone();
    let mut guard = acquire_slot(&shared, deadline, registry_key)?;
    if crate::dispatch::is_cancelled(registry_key) {
        return Err(AcpError::new(AcpErrorKind::Cancelled, "派发已取消"));
    }
    if guard.is_none() {
        let client = start_agent(
            agent,
            provider,
            cwd,
            deadline.saturating_duration_since(Instant::now()),
            writable,
            blind,
        )?;
        shared.pid.store(client.process.process_id(), Ordering::Release);
        *guard = Some(client);
    }
    let client = guard.as_mut().expect("ACP slot initialized");
    if let Some(hook) = on_spawn {
        hook.notify(client.process.process_id());
    }
    client.interactive = (interactive && !blind).then(|| registry_key.to_string());
    let result = client.prompt_with_activity(
        model,
        session_id,
        prompt,
        cwd,
        deadline,
        thinking,
        writable,
        blind,
        registry_key,
        &activity,
    );
    if let Some(client) = guard.as_mut() {
        client.interactive = None;
    }
    // ACP 登记的 agent 没有一次性命令行可回退：可回退的错误按本轮失败报
    let result = match result {
        Err(error) if error.permits_fallback() && crate::agent_catalog::is_acp_registry(agent) => {
            Err(AcpError { kind: AcpErrorKind::Turn, ..error })
        }
        other => other,
    };
    if result.as_ref().is_err_and(|e| {
        matches!(
            e.kind,
            AcpErrorKind::Process | AcpErrorKind::Timeout | AcpErrorKind::Cancelled
        )
    }) {
        if let Some(mut client) = guard.take() {
            client.close_all_sessions_nonblocking(ACP_CANCEL_SEND_TIMEOUT);
            client.process.terminate();
        }
        shared.pid.store(0, Ordering::Release);
        // 核对池中仍为同一个 Arc 槽位且当前槽位为空再移除，防止摘除已被并发重建的新客户端。
        if let Ok(mut clients) = pool().lock() {
            let same_slot = clients
                .get(&key)
                .is_some_and(|existing| Arc::ptr_eq(existing, &shared));
            if same_slot && guard.is_none() {
                clients.remove(&key);
            }
        }
        drop(guard);
    }
    result
}

fn acquire_slot<'a>(
    shared: &'a ClientSlot,
    deadline: Instant,
    registry_key: &str,
) -> Result<MutexGuard<'a, Option<AcpClient>>, AcpError> {
    loop {
        if crate::dispatch::is_cancelled(registry_key) {
            return Err(AcpError::new(AcpErrorKind::Cancelled, "派发已取消"));
        }
        if Instant::now() >= deadline {
            return Err(AcpError::new(AcpErrorKind::Timeout, "等待 ACP 进程锁超时"));
        }
        match shared.client.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
            Err(TryLockError::Poisoned(_)) => {
                return Err(AcpError::new(AcpErrorKind::Process, "ACP 进程锁不可用"))
            }
        }
    }
}

fn agy_acp_cli_dir_name(writable: bool, blind: bool) -> &'static str {
    if writable && !blind {
        "aicross-writable"
    } else {
        "aicross-readonly"
    }
}

fn write_settings_atomic(settings_dir: &Path, content: &str) -> Result<(), AcpError> {
    let settings_path = settings_dir.join("settings.json");
    let unchanged = std::fs::read_to_string(&settings_path)
        .ok()
        .is_some_and(|existing| existing == content);
    if unchanged {
        return Ok(());
    }
    std::fs::create_dir_all(settings_dir)
        .map_err(|e| AcpError::new(AcpErrorKind::Process, format!("创建 agy ACP 配置目录失败：{e}")))?;
    let temp = settings_dir.join(format!(".settings-{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&temp, content.as_bytes())
        .map_err(|e| AcpError::new(AcpErrorKind::Process, format!("写入 agy ACP 临时配置失败：{e}")))?;
    if let Err(e) = std::fs::rename(&temp, &settings_path) {
        let _ = std::fs::remove_file(&temp);
        return Err(AcpError::new(AcpErrorKind::Process, format!("更新 agy ACP 配置失败：{e}")));
    }
    Ok(())
}

/// 为非盲位置的 `agy acp --cli_dir_name <name>` 写入独立 `settings.json`
/// （位于 `~/.gemini/antigravity-cli/<name>/`），复用本机官方登录态但不读取用户的
/// `trustedWorkspaces` 与全局放行规则。
fn ensure_agy_acp_settings(writable: bool, blind: bool) -> Result<&'static str, AcpError> {
    let dir_name = agy_acp_cli_dir_name(writable, blind);
    let home = dirs::home_dir()
        .ok_or_else(|| AcpError::new(AcpErrorKind::Process, "找不到用户主目录，无法初始化 agy ACP 设置"))?;
    let settings_dir = home.join(".gemini").join("antigravity-cli").join(dir_name);
    let content = agy_acp_settings_json_with_home(writable, blind, Some(&home));
    write_settings_atomic(&settings_dir, &content)?;
    Ok(dir_name)
}

/// 盲位置的 `agy acp` 专属 `--gemini-dir`：按盲审槽位（`agy-1..8` 等）一对一隔离，
/// 避免并发盲审共用同一个 `conversation_summaries.db` 或互相误删会话目录；
/// 配合 `--include-default-customizations=false` 同时屏蔽 `~/.gemini/config/` 与 `~/.agents/skills/`。
fn agy_blind_slot_name(cwd: &Path) -> String {
    if let Some(name) = cwd.file_name().and_then(|s| s.to_str()) {
        if let Some(rest) = name.strip_prefix("agy-") {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                return name.to_string();
            }
        }
    }
    if cwd
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        == Some("acp-probe")
    {
        return "acp-probe".to_string();
    }
    let norm = normalize_cwd(&cwd.to_string_lossy());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in norm.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("slot-{hash:016x}")
}

fn prepare_agy_blind_gemini_dir_at(
    aicross_root: &Path,
    user_home: Option<&Path>,
    cwd: &Path,
) -> Result<(PathBuf, String), AcpError> {
    let slot = agy_blind_slot_name(cwd);
    let gemini_dir = aicross_root.join("agy-blind-gemini").join(&slot);
    let cli_root = gemini_dir.join("antigravity-cli");
    for stale in ["conversations", "brain", "annotations", "log", "cache"] {
        let _ = std::fs::remove_dir_all(cli_root.join(stale));
    }
    let settings_dir = cli_root.join("aicross-readonly");
    let content = agy_acp_settings_json_with_home(false, true, user_home);
    write_settings_atomic(&settings_dir, &content)?;
    Ok((gemini_dir, format!("blind-{slot}")))
}

fn prepare_agy_blind_gemini_dir(cwd: &Path) -> Result<(PathBuf, String), AcpError> {
    let root = crate::paths::aicross_root()
        .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?;
    let home = dirs::home_dir();
    prepare_agy_blind_gemini_dir_at(&root, home.as_deref(), cwd)
}

/// agy ACP 配置目录的 settings.json。`permissions` 规则在 ACP 下不生效（agy 1.5.25–1.5.28 实测），
/// 留着给一次性命令行同款规则做记录；真正起作用的是 `toolPermission: "strict"`：写文件、
/// 跑命令、MCP 一律转成 `session/request_permission`，`%TEMP%` 下写文件也不例外（1.5.28 实测）。
/// 若用户主配置含 `gcp` 对象（Enterprise / Vertex 项目信息），仅同步该对象，不复制
/// `trustedWorkspaces`、`customModelsConfig`（可能含密钥）或全局权限规则。
fn agy_acp_settings_json_with_home(writable: bool, blind: bool, user_home: Option<&Path>) -> String {
    let base = if writable && !blind {
        super::cli_agents::agy_acp_writable_settings_json()
    } else {
        super::cli_agents::agy_readonly_settings_json()
    };
    let mut value: Value = serde_json::from_str(&base).unwrap_or_else(|_| json!({}));
    value["toolPermission"] = json!("strict");
    if let Some(home) = user_home {
        let user_settings = home
            .join(".gemini")
            .join("antigravity-cli")
            .join("settings.json");
        if let Ok(text) = std::fs::read_to_string(user_settings) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                if let Some(gcp) = parsed.get("gcp").filter(|v| v.is_object()) {
                    value["gcp"] = gcp.clone();
                }
            }
        }
    }
    serde_json::to_string_pretty(&value).unwrap_or(base)
}

#[cfg(test)]
fn agy_acp_settings_json(writable: bool, blind: bool) -> String {
    agy_acp_settings_json_with_home(writable, blind, None)
}

/// agy ACP 子进程的临时目录：`TEMP`/`TMP` 指到 aicross 自己的目录，不落在系统 `%TEMP%`
/// （外部报告 agy 在系统临时目录下写文件不申请权限）。
fn agy_acp_temp_dir(cli_dir_name: &str) -> Result<PathBuf, AcpError> {
    let dir = crate::paths::aicross_root()
        .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?
        .join("acp-tmp")
        .join(cli_dir_name);
    std::fs::create_dir_all(&dir)
        .map_err(|e| AcpError::new(AcpErrorKind::Process, format!("创建 agy ACP 临时目录失败：{e}")))?;
    Ok(dir)
}

fn start_agent(
    agent: &str,
    _provider: &str,
    cwd: &Path,
    timeout: Duration,
    writable: bool,
    blind: bool,
) -> Result<AcpClient, AcpError> {
    let normalized = super::normalize_agent(agent).to_string();
    // 启动前定下：初始化期间刷新登记表也不改变这个会话的权限与真身核对
    let registry = crate::agent_catalog::is_acp_registry(&normalized);
    #[cfg(test)]
    if let Some((script, _, args)) = super::test_provider_parts(_provider) {
        let python = super::resolve_binary("python", None)
            .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?;
        let mut command = vec![script];
        command.extend(args);
        let mut client = start_client(&python, &command, cwd, timeout, &[])?;
        client.registry = registry;
        client.agent = normalized;
        return Ok(client);
    }
    // claude / codex 的适配器在打开 ACP 时安装（acp_setup）；派发途中不装，缺了以 Process 错误回退一次性 CLI。
    // kimi 与 agy 原生内置 `acp` 子命令，直接拉起未修改的官方可执行文件。
    let mut temp_dir: Option<PathBuf> = None;
    let (program, args) = match normalized.as_str() {
        "claude" | "codex" => (adapter_program(&normalized, &super::acp_setup::resolve_adapter)?, Vec::new()),
        id if crate::agent_catalog::is_acp_registry(id) => {
            let launch = crate::agent_catalog::find(id).and_then(|entry| entry.acp).expect("登记表里的 agent");
            let program = crate::agent_catalog::resolve_program(id).ok_or_else(|| {
                AcpError::new(AcpErrorKind::Process, format!("没找到 {}", launch.find.join(" / ")))
            })?;
            (program, launch.args.iter().map(|arg| arg.to_string()).collect())
        }
        "agy" => {
            let program = super::resolve_binary("agy", crate::agent_catalog::fallback_path("agy"))
                .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?;
            if blind {
                let (gemini_dir, temp_slot) = prepare_agy_blind_gemini_dir(cwd)?;
                temp_dir = Some(agy_acp_temp_dir(&temp_slot)?);
                (
                    program,
                    vec![
                        "acp".to_string(),
                        "--stdio".to_string(),
                        "--gemini-dir".to_string(),
                        gemini_dir.to_string_lossy().into_owned(),
                        "--cli_dir_name".to_string(),
                        "aicross-readonly".to_string(),
                        "--include-default-customizations=false".to_string(),
                    ],
                )
            } else {
                let cli_dir_name = ensure_agy_acp_settings(writable, false)?;
                temp_dir = Some(agy_acp_temp_dir(cli_dir_name)?);
                (
                    program,
                    vec![
                        "acp".to_string(),
                        "--stdio".to_string(),
                        "--cli_dir_name".to_string(),
                        cli_dir_name.to_string(),
                    ],
                )
            }
        }
        _ => (
            super::resolve_binary("kimi", super::kimi_fallback()).map_err(|e| AcpError::new(AcpErrorKind::Process, e))?,
            vec!["acp".to_string()],
        ),
    };
    let env: Vec<(&str, &Path)> = temp_dir
        .as_deref()
        .map(|dir| vec![("TEMP", dir), ("TMP", dir)])
        .unwrap_or_default();
    let mut client = start_client(&program, &args, cwd, timeout, &env)?;
    client.registry = registry;
    client.agent = normalized;
    Ok(client)
}

fn adapter_program(agent: &str, resolve: &dyn Fn(&str) -> Result<PathBuf, String>) -> Result<PathBuf, AcpError> {
    resolve(agent).map_err(|_| AcpError::new(AcpErrorKind::Process, super::acp_setup::unavailable_reason(agent)))
}

fn start_client(
    program: &Path,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
    env: &[(&str, &Path)],
) -> Result<AcpClient, AcpError> {
    let process = spawn_interactive(program, args, Some(cwd), env)
        .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?;
    let mut client = AcpClient {
        process,
        next_id: 1,
        sessions: HashMap::new(),
        can_close_session: false,
        can_resume_session: false,
        prelude_raw: String::new(),
        cwd: normalize_cwd(&cwd.to_string_lossy()),
        cwd_path: cwd.to_path_buf(),
        agent: String::new(),
        interactive: None,
        registry: false,
        rejected_tools: Vec::new(),
    };
    let mut initialize_text = String::new();
    let mut initialize_raw = String::new();
    let initialized = client.request("initialize", json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false},"clientInfo":{"name":"aicross","version":env!("CARGO_PKG_VERSION")}}), Instant::now()+timeout.min(Duration::from_secs(30)), Some(("", &mut initialize_text, &mut initialize_raw)), false, false, "", None)?;
    client.prelude_raw = initialize_raw;
    client.can_close_session = initialized
        .pointer("/result/agentCapabilities/sessionCapabilities/close")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // claude-agent-acp / codex-acp 以空对象 `{}` 声明能力，kimi 与测试桩用布尔值；两种都认。
    let declared = |name: &str| {
        initialized
            .pointer(&format!("/result/agentCapabilities/sessionCapabilities/{name}"))
            .is_some_and(|value| value.as_bool().unwrap_or(value.is_object()))
    };
    client.can_close_session = client.can_close_session || declared("close");
    client.can_resume_session = declared("resume");
    Ok(client)
}

impl AcpClient {
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn prompt(
        &mut self, model: &str, session_id: Option<&str>, prompt: &str, cwd: &Path,
        deadline: Instant, thinking: &str, writable: bool, blind: bool, cancel_key: &str,
    ) -> Result<AcpOutput, AcpError> {
        self.prompt_with_activity(model, session_id, prompt, cwd, deadline, thinking, writable, blind, cancel_key, &ProcessActivity::new())
    }

    #[allow(clippy::too_many_arguments)]
    fn prompt_with_activity(
        &mut self,
        model: &str,
        session_id: Option<&str>,
        prompt: &str,
        cwd: &Path,
        deadline: Instant,
        thinking: &str,
        writable: bool,
        blind: bool,
        cancel_key: &str,
        activity: &ProcessActivity,
    ) -> Result<AcpOutput, AcpError> {
        if !self.process.is_running() {
            return Err(AcpError::new(AcpErrorKind::Process, "ACP 进程已退出"));
        }
        let (session_id, new_config_options, resumed) = match session_id.filter(|v| !v.is_empty()) {
            Some(id) if self.sessions.contains_key(id) => (id.to_string(), None, false),
            // claude / codex / agy 的 ACP 会话 id 就是 CLI 自己的会话 id：进程重启或上一轮走的一次性
            // CLI，都能用 session/resume 接回原会话；接不回再按「所属进程已退出」回退。
            Some(id) if self.can_resume_session && matches!(self.agent.as_str(), "claude" | "codex" | "agy") => {
                let response = self
                    .request(
                        "session/resume",
                        json!({"sessionId":id,"cwd":cwd,"mcpServers":[]}),
                        deadline,
                        None,
                        writable,
                        blind,
                        cancel_key,
                        None,
                    )
                    .map_err(|error| match error.kind {
                        AcpErrorKind::Protocol => AcpError::new(
                            AcpErrorKind::ForeignSession,
                            format!("ACP 会话无法接回：{}", error.message),
                        ),
                        _ => error,
                    })?;
                let options = response
                    .pointer("/result/configOptions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (id.to_string(), Some(options), true)
            }
            Some(_) => {
                return Err(AcpError::new(
                    AcpErrorKind::ForeignSession,
                    "ACP 会话所属进程已退出",
                ))
            }
            None => {
                let response = self.request(
                    "session/new",
                    json!({"cwd":cwd,"mcpServers":[]}),
                    deadline,
                    None,
                    writable,
                    blind,
                    cancel_key,
                    None,
                )?;
                let id = response.pointer("/result/sessionId")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    AcpError::new(AcpErrorKind::Protocol, "ACP session/new 未返回 sessionId")
                })?
                .to_string();
                let options = response.pointer("/result/configOptions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (id, Some(options), false)
            },
        };
        if let Some(config_options) = new_config_options {
            let reported_model = current_model_of(&config_options);
            self.sessions.insert(session_id.clone(), SessionState {
                model: String::new(),
                reported_model,
                config_options,
                resumed,
            });
        }
        let mut notes = Vec::new();
        self.configure_session(&session_id, model, thinking, writable, blind, deadline, cancel_key, &mut notes)?;
        let mut text = String::new();
        let mut raw = std::mem::take(&mut self.prelude_raw);
        self.drain_pending(&mut raw)?;
        self.rejected_tools.clear();
        let response = self.request(
            "session/prompt",
            json!({"sessionId":session_id,"prompt":[{"type":"text","text":prompt}]}),
            deadline,
            Some((&session_id, &mut text, &mut raw)),
            writable,
            blind,
            cancel_key,
            Some(activity),
        )?;
        // 被拒后对方结束本轮：agy 回空正文；codex-acp 2.x 以 `cancelled` 结束，正文只剩开场白。
        let ended_by_agent = response.pointer("/result/stopReason").and_then(Value::as_str) == Some("cancelled");
        if !self.rejected_tools.is_empty() && ended_by_agent && !text.trim().is_empty() {
            return Err(AcpError::new(
                AcpErrorKind::RejectedTurn,
                format!("ACP 本轮未完成：对方申请「{}」被拒后取消了本轮", self.rejected_tools.join("、")),
            )
            .with_raw(raw));
        }
        if text.trim().is_empty() {
            let error = if self.rejected_tools.is_empty() {
                AcpError::new(AcpErrorKind::Turn, "ACP 未返回回复正文")
            } else {
                AcpError::new(
                    AcpErrorKind::RejectedTurn,
                    format!("ACP 未返回回复正文：对方申请「{}」被拒后结束了本轮", self.rejected_tools.join("、")),
                )
            };
            return Err(error.with_raw(raw));
        }
        let text = strip_adapter_notices(&text);
        // interactive 会话只展示回答本身：原文完整留在 raw_stdout（记录），流水线节点不做这一步
        // （审查者的 PASS / NEEDS_FIX 可能是单独一条短消息，不能丢）。
        let text = if self.interactive.is_some() {
            console_reply(&raw, &session_id).unwrap_or(text)
        } else {
            text
        };
        let usage_node = response.pointer("/result/usage");
        let usage = parse_usage(usage_node);
        // ACP 登记的 agent 与 agy：真身认对方会话报告的当前模型，与请求不符判真身不符
        let identity = if self.registry {
            let reported = self.sessions.get(&session_id).map(|state| state.reported_model.clone()).unwrap_or_default();
            if !reported.is_empty() && !model.is_empty() && !same_model_id(&reported, model) {
                return Err(AcpError::new(
                    AcpErrorKind::IdentityMismatch,
                    format!("请求 {model}，对方会话报告的当前模型是 {reported}"),
                ));
            }
            reported
        } else {
            let from_usage = reported_model(&response, model);
            if !from_usage.is_empty() {
                from_usage
            } else {
                let reported = self
                    .sessions
                    .get(&session_id)
                    .map(|state| state.reported_model.clone())
                    .unwrap_or_default();
                if self.agent == "agy"
                    && !reported.is_empty()
                    && !model.is_empty()
                    && !same_agy_model_id(&reported, model)
                {
                    return Err(AcpError::new(
                        AcpErrorKind::IdentityMismatch,
                        format!("请求 {model}，对方会话报告的当前模型是 {reported}"),
                    ));
                }
                reported
            }
        };
        Ok(AcpOutput {
            channel: ChannelOutput {
                text,
                session_id,
                usage,
                identity,
                usage_unreported: self.agent == "kimi"
                    && !matches!(usage_node, Some(value) if value.is_object()),
            },
            raw_stdout: raw,
            raw_stderr: self.process.take_stderr_text(),
            runner_note: notes.join("；"),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn configure_session(
        &mut self,
        session_id: &str,
        model: &str,
        thinking: &str,
        writable: bool,
        blind: bool,
        deadline: Instant,
        cancel_key: &str,
        notes: &mut Vec<String>,
    ) -> Result<(), AcpError> {
        let config_options = self.sessions.get(session_id)
            .map(|state| state.config_options.clone())
            .unwrap_or_default();
        let current_model = self.sessions.get(session_id).map(|state| state.model.as_str());
        let resumed_without_options = config_options.is_empty()
            && self.sessions.get(session_id).is_some_and(|state| state.resumed);
        if resumed_without_options && !model.is_empty() && current_model != Some(model) {
            // session/resume 没回配置清单时不盲设模型：接回的会话沿用它原来的模型。
            notes.push("ACP 接回的会话未报配置清单，沿用原模型".into());
            if let Some(state) = self.sessions.get_mut(session_id) {
                state.model = model.to_string();
            }
        } else if !model.is_empty() && current_model != Some(model) {
            let model_config = config_options.iter().find(|option| {
                option.get("category").and_then(Value::as_str) == Some("model")
                    || option.get("id").and_then(Value::as_str) == Some("model")
            });
            let mut value = model.to_string();
            if let Some(option) = model_config {
                let values = option_values(option);
                value = resolve_model_value(model, &values.iter().map(String::as_str).collect::<Vec<_>>())
                    .ok_or_else(|| AcpError::new(AcpErrorKind::Protocol, format!("ACP 不支持声明模型 {model}")))?;
            }
            let config_id = model_config
                .and_then(|option| option.get("id").and_then(Value::as_str))
                .unwrap_or("model")
                .to_string();
            let configured = self.request(
                "session/set_config_option",
                json!({"sessionId":session_id,"configId":config_id,"value":value}),
                deadline, None, writable, blind, cancel_key, None,
            );
            // 设完模型后对方回的配置项才算它报告的当前模型；不回配置项时记为未知，不拿请求值充数
            let reported = configured
                .as_ref()
                .ok()
                .and_then(|response| response.pointer("/result/configOptions").and_then(Value::as_array))
                .map(|options| current_model_of(options))
                .unwrap_or_default();
            if let Some(state) = self.sessions.get_mut(session_id) {
                state.reported_model = reported;
            }
            if configured.is_err() {
                let legacy = self.request(
                    "session/set_model",
                    json!({"sessionId":session_id,"modelId":model}),
                    deadline, None, writable, blind, cancel_key, None,
                )?;
                if model_config.is_none() {
                    if let Some(models) = legacy.pointer("/result/models/availableModels").and_then(Value::as_array) {
                        if !models.iter().any(|value| value.as_str() == Some(model)
                            || value.get("modelId").and_then(Value::as_str) == Some(model)) {
                            return Err(AcpError::new(AcpErrorKind::Protocol, format!("ACP 不支持声明模型 {model}")));
                        }
                    } else {
                        notes.push("ACP 未暴露模型清单".into());
                    }
                }
            } else if model_config.is_none() {
                notes.push("ACP 未暴露模型清单".into());
            }
            if let Some(state) = self.sessions.get_mut(session_id) {
                state.model = model.to_string();
            }
        }
        // 2026-09-14 真机：kimi 的 `plan` 模式要求回合以 ExitPlanMode/AskUserQuestion 结束，一问一答的
        // 只读节点会在那里空转到超时；只读/盲靠 answer_permission 拒写来保证，模式一律 default，永不 auto/yolo。
        // codex-acp 没有 default，模式就是沙箱档：只读 / 盲节点用 read-only，可写执行者用 agent，
        // 永不 agent-full-access。
        let mode = match self.agent.as_str() {
            "codex" if writable && !blind => "agent",
            "codex" => "read-only",
            _ => "default",
        };
        if self.request("session/set_config_option", json!({"sessionId":session_id,"configId":"mode","value":mode}), deadline, None, writable, blind, cancel_key, None).is_err() {
            notes.push(format!("ACP 未能设置 {mode} 模式"));
        }
        // 思考档位的配置项 id 各家不同（kimi thinking / claude effort / codex reasoning_effort / agy thought_level），
        // 按类别 thought_level 找；取值缺「medium」的（kimi 只有 low/high）中档按 high。
        // agy 模型 id 自带档位后缀（如 `gemini-4-hydrogen-low`）时由模型决定，不让位置默认思考覆盖它。
        let effective_thinking = if self.agent == "agy" {
            super::cli_agents::model_effort_suffix(model).unwrap_or(thinking)
        } else {
            thinking
        };
        let thought_option = config_options
            .iter()
            .find(|option| option.get("category").and_then(Value::as_str) == Some("thought_level"));
        let (thought_id, thought) = match thought_option {
            Some(option) => {
                let values = option_values(option);
                let normalized_thinking = effective_thinking
                    .strip_prefix("已调整为：")
                    .or_else(|| effective_thinking.strip_prefix("由模型决定："))
                    .unwrap_or(effective_thinking);
                let candidates: &[&str] = match normalized_thinking {
                    "关" | "off" | "minimal" | "低" | "low" => &["low", "medium", "high"],
                    "max" => &["max", "xhigh", "high"],
                    "超高" | "xhigh" => &["xhigh", "max", "high"],
                    "高" | "high" => &["high", "medium"],
                    _ => &["medium", "high"],
                };
                let value = candidates
                    .iter()
                    .copied()
                    .find(|candidate| values.iter().any(|v| v == candidate))
                    .unwrap_or(candidates[0]);
                (option.get("id").and_then(Value::as_str).unwrap_or("thinking").to_string(), value)
            }
            None => (
                "thinking".to_string(),
                if matches!(
                    effective_thinking
                        .strip_prefix("已调整为：")
                        .or_else(|| effective_thinking.strip_prefix("由模型决定："))
                        .unwrap_or(effective_thinking),
                    "关" | "off" | "minimal" | "低" | "low"
                ) {
                    "low"
                } else {
                    "high"
                },
            ),
        };
        if self.request("session/set_config_option", json!({"sessionId":session_id,"configId":thought_id,"value":thought}), deadline, None, writable, blind, cancel_key, None).is_err() {
            notes.push(format!("ACP 未能设置 thinking={thought}"));
        }
        Ok(())
    }

    fn observe_commands(&self, message: &Value) {
        if message.pointer("/params/update/sessionUpdate").and_then(Value::as_str) != Some("available_commands_update") {
            return;
        }
        let commands = parse_commands(message);
        if let Ok(mut cache) = command_cache().lock() {
            cache.insert(command_key(&self.agent, &self.cwd), commands.clone());
        }
    }

    /// 权限请求的处理（TASK-40 R1-2）：窗口界面下线后没有回答方，执行命令、
    /// 写文件、MCP 调用这类需要授权的请求当场按拒绝回复，不登记挂起、不等到
    /// 本轮 deadline；读类请求在此之前已按只读策略自动放行。测试可用
    /// `TestAnswerChannelGuard` 打开旧的挂起应答路径，钉住协议形状。
    fn ask_user_permission(
        &mut self,
        message: &Value,
        dispatch_key: &str,
        deadline: Instant,
        cancel_key: &str,
    ) -> Result<(), AcpError> {
        #[cfg(test)]
        if test_answer_channel_enabled() {
            return self.ask_user_permission_awaiting_answer(message, dispatch_key, deadline, cancel_key);
        }
        let _ = (dispatch_key, deadline, cancel_key);
        self.reject_permission_request(message)
    }

    /// 按拒绝回一条权限应答：有 reject_once 选项就选它，否则 outcome=cancelled。
    fn reject_permission_request(&mut self, message: &Value) -> Result<(), AcpError> {
        self.note_rejected(message);
        let selected = permission_options(message)
            .into_iter()
            .find(|option| option.kind == "reject_once")
            .map(|option| option.option_id);
        let result = selected
            .map(|id| json!({"outcome":{"outcome":"selected","optionId":id}}))
            .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}}));
        self.process
            .send_json_line(&json!({"jsonrpc":"2.0","id":message["id"],"result":result}))
            .map_err(|e| AcpError::new(AcpErrorKind::Process, e))
    }

    /// 旧的挂起应答路径（仅测试）：登记挂起后阻塞到引擎取消或超时；两者按
    /// 拒绝回。生产路径不再进入（见 `ask_user_permission`）。
    #[cfg(test)]
    fn ask_user_permission_awaiting_answer(
        &mut self,
        message: &Value,
        dispatch_key: &str,
        deadline: Instant,
        cancel_key: &str,
    ) -> Result<(), AcpError> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let request_id = format!("{dispatch_key}#{}", COUNTER.fetch_add(1, Ordering::Relaxed));
        let options = permission_options(message);
        let (sender, receiver) = mpsc::channel();
        // 登记挂起；锁不可用时立即按拒绝回。
        let registered = match pending_permissions().lock() {
            Ok(mut pending) => {
                pending.insert(request_id.clone(), sender);
                true
            }
            Err(_) => false,
        };
        if !registered {
            let reject = options.iter().find(|option| option.kind == "reject_once").map(|option| option.option_id.clone());
            let result = reject
                .map(|id| json!({"outcome":{"outcome":"selected","optionId":id}}))
                .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}}));
            return self
                .process
                .send_json_line(&json!({"jsonrpc":"2.0","id":message["id"],"result":result}))
                .map_err(|e| AcpError::new(AcpErrorKind::Process, e));
        }
        let choice = loop {
            if !cancel_key.is_empty() && crate::dispatch::is_cancelled(cancel_key) {
                break None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break None;
            }
            match receiver.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(choice) => break choice,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            }
        };
        if let Ok(mut pending) = pending_permissions().lock() {
            pending.remove(&request_id);
        }
        let selected = choice
            .filter(|id| options.iter().any(|option| &option.option_id == id))
            .or_else(|| options.iter().find(|option| option.kind == "reject_once").map(|option| option.option_id.clone()));
        let result = selected
            .map(|id| json!({"outcome":{"outcome":"selected","optionId":id}}))
            .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}}));
        self.process
            .send_json_line(&json!({"jsonrpc":"2.0","id":message["id"],"result":result}))
            .map_err(|e| AcpError::new(AcpErrorKind::Process, e))
    }

    fn drain_pending(&mut self, raw: &mut String) -> Result<(), AcpError> {
        loop {
            match self.process.try_recv_line() {
                Ok(Some(line)) => {
                    if let Ok(message) = serde_json::from_str::<Value>(&line) {
                        self.observe_commands(&message);
                    }
                    append_bounded(raw, &line)
                }
                Ok(None) => return Ok(()),
                Err(RecvLineError::Disconnected(error)) => return Err(AcpError::new(AcpErrorKind::Process, error)),
                Err(RecvLineError::Timeout) => unreachable!(),
            }
        }
    }

    fn close_all_sessions_nonblocking(&mut self, timeout: Duration) {
        if !self.can_close_session {
            self.sessions.clear();
            return;
        }
        let sessions = self.sessions.keys().cloned().collect::<Vec<_>>();
        for session_id in sessions {
            let id = self.next_id;
            self.next_id += 1;
            let sent = self.process.send_json_line_nonblocking(
                &json!({"jsonrpc":"2.0","id":id,"method":"session/close","params":{"sessionId":session_id}}),
                timeout,
            );
            // 首次写入超时说明对端 stdin 已堵塞，立即停止循环不再逐个累加等待。
            if !sent {
                break;
            }
        }
        self.sessions.clear();
    }

    #[allow(clippy::too_many_arguments)]
    fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        mut output: Option<(&str, &mut String, &mut String)>,
        writable: bool,
        blind: bool,
        cancel_key: &str,
        activity: Option<&ProcessActivity>,
    ) -> Result<Value, AcpError> {
        let id = self.next_id;
        self.next_id += 1;
        self.process
            .send_json_line(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?;
        if std::env::var("AICROSS_ACP_DEBUG").is_ok() { eprintln!("[acp-debug] >> id={id} {method}"); }
        loop {
            if !cancel_key.is_empty() && crate::dispatch::is_cancelled(cancel_key) {
                if let Some((session, _, _)) = output.as_mut() {
                    let session_id = (*session).to_string();
                    let sent = self.process.send_json_line_nonblocking(
                        &json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session_id}}),
                        ACP_CANCEL_SEND_TIMEOUT,
                    );
                    if sent {
                        self.close_session_nonblocking(&session_id, ACP_CANCEL_SEND_TIMEOUT);
                    } else {
                        self.sessions.remove(&session_id);
                        self.process.terminate();
                    }
                }
                return Err(AcpError::new(AcpErrorKind::Cancelled, "派发已取消"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AcpError::new(AcpErrorKind::Timeout, "等待 ACP 响应超时"));
            }
            let line = match self
                .process
                .recv_line(remaining.min(Duration::from_millis(100)))
            {
                Ok(v) => v,
                Err(RecvLineError::Timeout) if Instant::now() < deadline => continue,
                Err(RecvLineError::Timeout) => {
                    if let Some((session, _, _)) = output.as_mut() {
                        let session = (*session).to_string();
                        self.close_session(&session);
                    }
                    return Err(AcpError::new(AcpErrorKind::Timeout, "等待 ACP 响应超时"));
                }
                Err(RecvLineError::Disconnected(error)) => {
                    return Err(AcpError::new(AcpErrorKind::Process, error))
                }
            };
            if let Some(activity) = activity {
                activity.mark_output();
            }
            if let Some((_, _, raw)) = output.as_mut() {
                append_bounded(raw, &line);
            }
            if std::env::var("AICROSS_ACP_DEBUG").is_ok() { let mut end = line.len().min(300); while !line.is_char_boundary(end) { end -= 1; } eprintln!("[acp-debug] << {}", &line[..end]); }
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let incoming = message.get("method").and_then(Value::as_str);
            self.observe_commands(&message);
            if incoming == Some("session/update") {
                let current_session = output.as_ref().is_some_and(|(session, _, _)| {
                    message.pointer("/params/sessionId").and_then(Value::as_str) == Some(*session)
                });
                if current_session {
                    if let Some(activity) = activity {
                        if message.pointer("/params/update/sessionUpdate").and_then(Value::as_str) == Some("tool_call") {
                            if let Some(title) = message.pointer("/params/update/title").and_then(Value::as_str) {
                                activity.record_tool_call(title);
                            } else {
                                activity.record_untitled_tool_call();
                            }
                        }
                    }
                }
                if let Some((session, text, _)) = output.as_mut() {
                    if message.pointer("/params/sessionId").and_then(Value::as_str)
                        == Some(*session)
                    {
                        append_update_text(&message, text);
                    }
                }
                continue;
            }
            if incoming == Some("session/request_permission") {
                let current_session = output.as_ref().is_some_and(|(session, _, _)| {
                    message.pointer("/params/sessionId").and_then(Value::as_str) == Some(*session)
                });
                if current_session {
                    if let Some(activity) = activity {
                        if let Some(title) = message.pointer("/params/toolCall/title").and_then(Value::as_str) {
                            activity.record_tool_call(title);
                        } else {
                            activity.record_untitled_tool_call();
                        }
                    }
                }
                match self.interactive.clone() {
                    Some(dispatch_key)
                        if current_session && !blind && !is_read_request(&message) && !is_edit_request(&message) =>
                    {
                        self.ask_user_permission(&message, &dispatch_key, deadline, cancel_key)?;
                    }
                    _ => self.answer_permission(&message, writable, blind)?,
                }
                continue;
            }
            if let Some(unknown) = incoming {
                if message.get("id").is_some() {
                    self.process.send_json_line(&json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32601,"message":format!("不支持 {unknown}")}})).map_err(|e|AcpError::new(AcpErrorKind::Process,e))?;
                }
                continue;
            }
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(AcpError::new(
                    AcpErrorKind::Protocol,
                    format!(
                        "ACP {method} 失败：{}",
                        error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("未知错误")
                    ),
                ));
            }
            return Ok(message);
        }
    }

    fn answer_permission(
        &mut self,
        message: &Value,
        writable: bool,
        blind: bool,
    ) -> Result<(), AcpError> {
        // agy 盲审只放行当前盲目录内的本地读；单写者与 worktree 只放行当前工作目录内的文件修改，
        // 拒绝执行命令、MCP 以及借 `..` / 软链接 / junction 越出工作目录的读写。
        let allow = if is_read_request(message) {
            if self.agent == "agy" && blind {
                tool_call_paths_within_cwd(message, &self.cwd_path)
            } else {
                true
            }
        } else if writable && !blind {
            if self.agent == "agy" {
                is_edit_request(message) && tool_call_paths_within_cwd(message, &self.cwd_path)
            } else if self.registry {
                is_edit_request(message)
            } else {
                true
            }
        } else {
            false
        };
        if !allow {
            self.note_rejected(message);
        }
        let wanted = if allow { "allow_once" } else { "reject_once" };
        let selected = message
            .pointer("/params/options")
            .and_then(Value::as_array)
            .and_then(|v| {
                v.iter()
                    .find(|o| o.get("kind").and_then(Value::as_str) == Some(wanted))
            })
            .and_then(|o| o.get("optionId"));
        let result = selected
            .map(|id| json!({"outcome":{"outcome":"selected","optionId":id}}))
            .unwrap_or_else(|| json!({"outcome":{"outcome":"cancelled"}}));
        self.process
            .send_json_line(&json!({"jsonrpc":"2.0","id":message["id"],"result":result}))
            .map_err(|e| AcpError::new(AcpErrorKind::Process, e))
    }

    /// 记下被拒的工具（同名只记一次），空回复时写进错误说明。
    fn note_rejected(&mut self, message: &Value) {
        let tool = message.pointer("/params/toolCall/title")
            .or_else(|| message.pointer("/params/toolCall/kind"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("未命名工具")
            .to_string();
        if !self.rejected_tools.contains(&tool) {
            self.rejected_tools.push(tool);
        }
    }

    fn close_session(&mut self, session_id: &str) {
        self.close_session_nonblocking(session_id, ACP_CANCEL_SEND_TIMEOUT);
    }

    fn close_session_nonblocking(&mut self, session_id: &str, timeout: Duration) {
        if self.can_close_session {
            let id = self.next_id;
            self.next_id += 1;
            let _ = self.process.send_json_line_nonblocking(
                &json!({"jsonrpc":"2.0","id":id,"method":"session/close","params":{"sessionId":session_id}}),
                timeout,
            );
        }
        self.sessions.remove(session_id);
    }
}

/// 适配器自己塞进回复正文的提示（codex-acp 的技能预算告警），不是模型的回答。
fn is_adapter_notice(text: &str) -> bool {
    text.trim_start().starts_with("Warning: Skill descriptions were shortened")
}

fn strip_adapter_notices(text: &str) -> String {
    text.split("\n\n")
        .filter(|paragraph| !is_adapter_notice(paragraph))
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim()
        .to_string()
}

/// 结尾那句「已完成。」之类的固定客套话（codex 在 Stop 钩子后常补一句），前面有正文时才丢。
fn is_acknowledgement(text: &str) -> bool {
    let bare = text.trim().trim_end_matches(['。', '.', '!', '！']).to_ascii_lowercase();
    matches!(bare.as_str(), "已完成" | "完成" | "完成了" | "done" | "好的" | "ok")
}

/// 按 messageId 与工具调用切段，只留最后一次工具调用之后的消息（之前的是「我先看一下…」这类开场白）。
/// 最后一次工具调用之后没有正文时返回 None，由调用方用完整正文兜底。
fn console_reply(raw: &str, session_id: &str) -> Option<String> {
    let mut segments: Vec<(String, String, usize)> = Vec::new();
    let mut epoch = 0usize;
    for line in raw.lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else { continue };
        if message.get("method").and_then(Value::as_str) != Some("session/update")
            || message.pointer("/params/sessionId").and_then(Value::as_str) != Some(session_id)
        {
            continue;
        }
        let update = &message["params"]["update"];
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("tool_call") => epoch += 1,
            Some("agent_message_chunk") | Some("agent_message") => {
                let text = update.pointer("/content/text").and_then(Value::as_str).unwrap_or("");
                let id = update.get("messageId").and_then(Value::as_str).unwrap_or("").to_string();
                match segments.last_mut() {
                    Some(last) if last.0 == id && last.2 == epoch => last.1.push_str(text),
                    _ => segments.push((id, text.to_string(), epoch)),
                }
            }
            _ => {}
        }
    }
    let mut kept = segments
        .into_iter()
        .filter(|(_, _, segment_epoch)| *segment_epoch == epoch)
        .map(|(_, text, _)| strip_adapter_notices(&text))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>();
    while kept.len() > 1 && kept.last().is_some_and(|text| is_acknowledgement(text)) {
        kept.pop();
    }
    (!kept.is_empty()).then(|| kept.join("\n\n"))
}

fn parse_commands(message: &Value) -> Vec<AcpCommand> {
    message
        .pointer("/params/update/availableCommands")
        .and_then(Value::as_array)
        .map(|commands| {
            commands
                .iter()
                .filter_map(|command| {
                    let name = command.get("name").and_then(Value::as_str)?.trim();
                    (!name.is_empty()).then(|| AcpCommand {
                        name: name.to_string(),
                        description: command.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                        hint: command.pointer("/input/hint").and_then(Value::as_str).unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn permission_options(message: &Value) -> Vec<PermissionOption> {
    message
        .pointer("/params/options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| {
                    let kind = option.get("kind").and_then(Value::as_str)?;
                    matches!(kind, "allow_once" | "reject_once").then(|| PermissionOption {
                        option_id: option.get("optionId").and_then(Value::as_str).unwrap_or("").to_string(),
                        name: if kind == "allow_once" { "允许一次".into() } else { "拒绝".into() },
                        kind: kind.to_string(),
                    })
                })
                .filter(|option| !option.option_id.is_empty())
                .fold(Vec::<PermissionOption>::new(), |mut kept, option| {
                    if !kept.iter().any(|seen| seen.kind == option.kind) {
                        kept.push(option);
                    }
                    kept
                })
        })
        .unwrap_or_default()
}

/// 配置项里模型那一项的 currentValue。
fn current_model_of(options: &[Value]) -> String {
    options
        .iter()
        .find(|option| {
            option.get("category").and_then(Value::as_str) == Some("model")
                || option.get("id").and_then(Value::as_str) == Some("model")
        })
        .and_then(|option| option.get("currentValue").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

/// `kimi-code/k3.1-pro` 与 `k3.1-pro` 视为同一个（只有一边带 provider 前缀时比较末段）；
/// 两边都带前缀时比较完整 ID，`a/x` 与 `b/x` 不算同一个。不分大小写。
fn same_model_id(left: &str, right: &str) -> bool {
    let (left, right) = (left.trim().to_ascii_lowercase(), right.trim().to_ascii_lowercase());
    if left.contains('/') && right.contains('/') {
        return left == right;
    }
    let tail = |value: &str| value.rsplit('/').next().unwrap_or("").to_string();
    tail(&left) == tail(&right)
}

fn strip_agy_model_suffix(model: &str) -> &str {
    let trimmed = model.trim();
    if let Some(suffix) = super::cli_agents::model_effort_suffix(trimmed) {
        let base_len = trimmed.len().saturating_sub(suffix.len() + 1);
        if let Some(base) = trimmed.get(..base_len) {
            if !base.is_empty() {
                return base;
            }
        }
    }
    trimmed
}

fn same_agy_model_id(reported: &str, requested: &str) -> bool {
    same_model_id(strip_agy_model_suffix(reported), strip_agy_model_suffix(requested))
}

/// 选项列表里的（取值，显示名）；分组写法（组内再有 `options`）展开到组内。
fn option_entries(option: &Value) -> Vec<(String, String)> {
    fn walk(values: &[Value], out: &mut Vec<(String, String)>) {
        for value in values {
            if let Some(id) = value.get("value").and_then(Value::as_str) {
                out.push((id.to_string(), value.get("name").and_then(Value::as_str).unwrap_or("").to_string()));
            } else if let Some(group) = value.get("options").and_then(Value::as_array) {
                walk(group, out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(values) = option.get("options").and_then(Value::as_array) {
        walk(values, &mut out);
    }
    out
}

/// 探测 ACP 登记的 agent：开一个空会话读模型清单（值与显示名）和当前模型，不发提示词。
/// 工作目录是 `$AICROSS_HOME/scratch/acp-probe/<id>`；部分工具会把这个空会话记进自己的历史。
pub(crate) fn probe_models(agent: &str) -> Result<(Vec<(String, String)>, Option<String>), AcpError> {
    let dir = crate::paths::aicross_root()
        .map_err(|e| AcpError::new(AcpErrorKind::Process, e))?
        .join("scratch")
        .join("acp-probe")
        .join(agent);
    std::fs::create_dir_all(&dir).map_err(|e| AcpError::new(AcpErrorKind::Process, format!("建探测目录失败：{e}")))?;
    let timeout = Duration::from_secs(25);
    let deadline = Instant::now() + timeout;
    let mut client = start_agent(agent, "", &dir, timeout, false, true).map_err(auth_or)?;
    let response = client
        .request("session/new", json!({"cwd":dir,"mcpServers":[]}), deadline, None, false, true, "", None)
        .map_err(auth_or)?;
    let options = response.pointer("/result/configOptions").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut models: Vec<(String, String)> = options
        .iter()
        .find(|option| {
            option.get("category").and_then(Value::as_str) == Some("model")
                || option.get("id").and_then(Value::as_str) == Some("model")
        })
        .map(option_entries)
        .unwrap_or_default();
    let mut current = Some(current_model_of(&options)).filter(|value| !value.is_empty());
    if models.is_empty() {
        // 旧版协议：models.availableModels
        if let Some(legacy) = response.pointer("/result/models") {
            models = legacy
                .get("availableModels")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| {
                            let id = value.get("modelId").and_then(Value::as_str)?;
                            Some((id.to_string(), value.get("name").and_then(Value::as_str).unwrap_or("").to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            current = current.or_else(|| legacy.get("currentModelId").and_then(Value::as_str).map(str::to_string));
        }
    }
    if let Some(id) = response.pointer("/result/sessionId").and_then(Value::as_str) {
        if client.can_close_session {
            let _ = client.request("session/close", json!({"sessionId":id}), deadline, None, false, true, "", None);
        }
    }
    Ok((models, current))
}

/// 报错文本像未登录时改记为 Auth。
fn auth_or(error: AcpError) -> AcpError {
    let lower = error.message.to_ascii_lowercase();
    let auth = ["auth", "login", "log in", "sign in", "unauthorized"].iter().any(|sign| lower.contains(sign))
        || error.message.contains("登录");
    if auth {
        AcpError::new(AcpErrorKind::Auth, error.message)
    } else {
        error
    }
}

fn option_values(option: &Value) -> Vec<String> {
    option_entries(option).into_iter().map(|(id, _)| id).collect()
}

/// 写文件类请求：interactive 会话按只读对待，这类请求直接拒。kind 缺失（kimi）时按 title 认。
fn is_edit_request(message: &Value) -> bool {
    let kind = message.pointer("/params/toolCall/kind").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    if !kind.is_empty() {
        return matches!(kind.as_str(), "edit" | "delete" | "move");
    }
    let title = message.pointer("/params/toolCall/title").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    ["write", "edit", "multiedit", "strreplace", "replace", "delete", "move", "notebookedit"]
        .iter()
        .any(|prefix| title.starts_with(prefix))
}

fn is_read_request(message: &Value) -> bool {
    let kind = message.pointer("/params/toolCall/kind").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    // 只有 kind 明确为本地读类才放行；`fetch` 会出网，盲节点不得外发，一律拒。
    // kind 缺失也拒：kimi 0.42 的权限请求不带 kind、只有 title（"Write"/"Bash"…），
    // 而它的读文件不会来问（默认模式自动放行），所以来问的都是写或执行（2026-09-14 真机）。
    // plan 模式已不再作为第二道防线，这里是只读/盲节点唯一的写保护。
    ["read", "search", "list"].contains(&kind.as_str())
}

fn extract_tool_call_paths(message: &Value) -> Vec<String> {
    let mut paths = Vec::new();
    let mut push_str = |value: Option<&Value>| {
        if let Some(text) = value.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            paths.push(text.to_string());
        }
    };
    if let Some(locations) = message.pointer("/params/toolCall/locations").and_then(Value::as_array) {
        for loc in locations {
            push_str(loc.get("path").or_else(|| loc.get("Path")));
        }
    }
    for container in ["/params/toolCall/args", "/params/toolCall/rawInput"] {
        let Some(obj) = message.pointer(container).and_then(Value::as_object) else {
            continue;
        };
        for key in [
            "Path",
            "path",
            "file_path",
            "filePath",
            "DirectoryPath",
            "directory_path",
            "SearchPath",
            "search_path",
            "TargetFile",
            "target_file",
        ] {
            push_str(obj.get(key));
        }
        for list_key in ["paths", "Paths"] {
            if let Some(arr) = obj.get(list_key).and_then(Value::as_array) {
                for item in arr {
                    push_str(Some(item));
                }
            }
        }
        for edits_key in ["edits", "Edits"] {
            if let Some(arr) = obj.get(edits_key).and_then(Value::as_array) {
                for item in arr {
                    push_str(item.get("path").or_else(|| item.get("Path")));
                }
            }
        }
    }
    paths
}

fn is_path_within_cwd(candidate: &Path, cwd: &Path) -> bool {
    use std::path::Component;
    let Ok(canonical_cwd) = std::fs::canonicalize(cwd) else {
        return false;
    };
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canonical_cwd.join(candidate)
    };
    let mut acc = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Prefix(prefix) => acc.push(prefix.as_os_str()),
            Component::RootDir => acc.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if std::fs::symlink_metadata(&acc).is_ok() {
                    let Ok(resolved) = std::fs::canonicalize(&acc) else {
                        return false;
                    };
                    acc = resolved;
                }
                if !acc.pop() {
                    return false;
                }
            }
            Component::Normal(part) => {
                acc.push(part);
                if std::fs::symlink_metadata(&acc).is_ok() {
                    let Ok(resolved) = std::fs::canonicalize(&acc) else {
                        return false;
                    };
                    acc = resolved;
                }
            }
        }
    }
    let norm_cwd = normalize_cwd(&canonical_cwd.to_string_lossy());
    let norm_acc = normalize_cwd(&acc.to_string_lossy());
    norm_acc == norm_cwd
        || norm_acc
            .strip_prefix(&norm_cwd)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn tool_call_paths_within_cwd(message: &Value, cwd: &Path) -> bool {
    let paths = extract_tool_call_paths(message);
    !paths.is_empty() && paths.iter().all(|p| is_path_within_cwd(Path::new(p), cwd))
}
fn append_bounded(raw: &mut String, line: &str) {
    const MARKER: &str = "\n[输出已截断]\n";
    if raw.ends_with(MARKER) {
        return;
    }
    let remaining = MAX_RAW.saturating_sub(raw.len());
    let line_bytes = line.len().min(remaining.saturating_sub(1));
    raw.push_str(&line[..line.floor_char_boundary(line_bytes)]);
    raw.push('\n');
    if line.len() + 1 > remaining || raw.len() >= MAX_RAW {
        raw.truncate(raw.floor_char_boundary(MAX_RAW.saturating_sub(MARKER.len())));
        raw.push_str(MARKER);
    }
}
fn append_update_text(message: &Value, target: &mut String) {
    let update = message.pointer("/params/update").unwrap_or(&Value::Null);
    if matches!(
        update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or(""),
        "agent_message_chunk" | "agent_message"
    ) {
        if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
            target.push_str(text);
        }
    }
}

/// claude-agent-acp 在 prompt 结果的 `_meta.quota.model_usage` 里按模型列用量（含起标题用的
/// haiku 小调用）；取 token 最多的那个当真身，去掉 `[1m]` 这类上下文后缀。其它适配器不报则为空。
fn reported_model(response: &Value, requested: &str) -> String {
    let Some(models) = response.pointer("/result/_meta/quota/model_usage").and_then(Value::as_array) else {
        return String::new();
    };
    let entries = models
        .iter()
        .filter_map(|entry| {
            let model = entry.get("model").and_then(Value::as_str)?;
            let tokens = entry.pointer("/token_count/totalTokens").and_then(Value::as_u64).unwrap_or(0);
            Some((tokens, model.split('[').next().unwrap_or(model).trim().to_string()))
        })
        .collect::<Vec<_>>();
    let requested = requested.split('[').next().unwrap_or(requested).trim().to_ascii_lowercase();
    let exact = entries
        .iter()
        .filter(|(_, model)| model.to_ascii_lowercase() == requested)
        .max_by_key(|(tokens, _)| *tokens);
    if let Some((_, model)) = exact {
        return model.clone();
    }
    let family = model_family(&requested);
    if family.is_some_and(|family| requested == family) {
        let mut same_family = entries
            .iter()
            .filter(|(_, model)| family.is_some_and(|family| model.to_ascii_lowercase().contains(family)))
            .map(|(_, model)| model.clone())
            .collect::<Vec<_>>();
        same_family.sort();
        same_family.dedup();
        if !same_family.is_empty() {
            // 同家族多代（如子代理用了旧一代）只列这一家族的，不把起标题的小模型也算进来。
            return same_family.join(" + ");
        }
    }
    // 请求的具体模型不在用量里：可能降级，也可能只是命名不同；用量里混着子代理与起标题的小调用，
    // 分不出哪个是主模型，就按用量从大到小全列出来，让界面如实显示「这一轮跑了这些」。
    let mut ranked = entries.clone();
    ranked.sort_by(|left, right| right.0.cmp(&left.0));
    ranked.dedup_by(|left, right| left.1 == right.1);
    ranked.into_iter().map(|(_, model)| model).collect::<Vec<_>>().join(" + ")
}

fn model_family(model: &str) -> Option<&'static str> {
    let lower = model.to_ascii_lowercase();
    ["opus", "sonnet", "haiku", "fable"].into_iter().find(|family| lower.contains(family))
}

/// ACP 模型选项的取值与资源库里的模型 ID 不一定相同：
/// - claude-agent-acp 只给 `opus[1m]` / `sonnet` / `haiku` 这类别名；
/// - agy acp 的 `configOptions[model]` 只列不带档位后缀的基础模型名（如 `gemini-4-hydrogen`），
///   而 `agy models` 记入资源库的是带后缀的模型 ID（如 `gemini-4-hydrogen-low`）。
/// 先精确匹配，再试 `[1m]` 后缀，再剥离末尾思考档位后缀匹配，最后按家族词找唯一别名；
/// 都不中返回 None（调用方报「不支持声明模型」，派发回退一次性 CLI）。
fn resolve_model_value(model: &str, values: &[&str]) -> Option<String> {
    if values.contains(&model) {
        return Some(model.to_string());
    }
    let long_context = format!("{model}[1m]");
    if values.contains(&long_context.as_str()) {
        return Some(long_context);
    }
    if let Some(suffix) = super::cli_agents::model_effort_suffix(model) {
        let base_len = model.len().saturating_sub(suffix.len() + 1);
        if let Some(base) = model.get(..base_len) {
            if let Some(matched) = values.iter().find(|value| value.eq_ignore_ascii_case(base)) {
                return Some((*matched).to_string());
            }
        }
    }
    let family = model_family(model)?;
    let mut matches = values.iter().filter(|value| value.to_ascii_lowercase().contains(family));
    let first = matches.next()?;
    matches.next().is_none().then(|| first.to_string())
}

fn parse_usage(usage: Option<&Value>) -> Usage {
    Usage {
        input: usage.and_then(|v| v.get("inputTokens")).and_then(Value::as_u64).unwrap_or(0),
        output: usage.and_then(|v| v.get("outputTokens")).and_then(Value::as_u64).unwrap_or(0),
        cache_read: usage
            .and_then(|v| v.get("cachedReadTokens").or_else(|| v.get("cacheReadTokens")))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn same_cwd(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn close_and_terminate_slot(shared: &ClientSlot, wait_if_busy: bool) {
    match shared.client.try_lock() {
        Ok(mut slot) => {
            if let Some(mut client) = slot.take() {
                client.close_all_sessions_nonblocking(Duration::from_millis(100));
                client.process.terminate();
            }
        }
        Err(_) => {
            let pid = shared.pid.load(Ordering::Acquire);
            if pid != 0 {
                let _ = crate::process::terminate_process_id(pid);
            }
            if wait_if_busy {
                if let Ok(mut slot) = shared.client.lock() {
                    if let Some(mut client) = slot.take() {
                        client.process.terminate();
                    }
                }
            }
        }
    }
}

/// 清理并关闭所有工作目录为 `cwd` 的 ACP 常驻进程，防止 Windows 文件/目录占用阻塞归档。
pub fn close_by_cwd(cwd: &Path) {
    let matched: Vec<Arc<ClientSlot>> = match pool().lock() {
        Ok(mut clients) => {
            let keys: Vec<String> = clients
                .iter()
                .filter(|(_, shared)| same_cwd(&shared.cwd, cwd))
                .map(|(key, _)| key.clone())
                .collect();
            keys.into_iter()
                .filter_map(|key| clients.remove(&key))
                .collect()
        }
        Err(_) => return,
    };
    for shared in matched {
        close_and_terminate_slot(&shared, true);
    }
}

pub fn shutdown_all() {
    let clients = pool().lock().map(|mut clients| std::mem::take(&mut *clients)).unwrap_or_default();
    for shared in clients.values() {
        close_and_terminate_slot(shared, false);
    }
}

/// 测试用：等到以 `prefix` 开头的挂起权限请求出现，替界面回答它。
#[cfg(test)]
pub(crate) fn test_answer_pending(prefix: &str, option: Option<&str>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let sender = pending_permissions()
            .lock()
            .unwrap()
            .iter()
            .find(|(key, _)| key.starts_with(prefix))
            .map(|(key, sender)| (key.clone(), sender.clone()));
        if let Some((id, sender)) = sender {
            pending_permissions().lock().unwrap().remove(&id);
            sender.send(option.map(str::to_string)).unwrap();
            return;
        }
        assert!(Instant::now() < deadline, "没等到挂起的权限请求");
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
pub(crate) fn test_pool_guard() -> MutexGuard<'static, ()> {
    static ACTIVITY: OnceLock<Mutex<()>> = OnceLock::new();
    ACTIVITY.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn pool_key(agent: &str, provider: &str, model: &str, cwd: &Path, blind: bool, writable: bool) -> String {
    let normalized = super::normalize_agent(agent);
    if normalized == "agy" && writable && !blind {
        format!("{normalized}/{provider}/{model}/{}/{blind}/rw", cwd.display())
    } else {
        format!("{normalized}/{provider}/{model}/{}/{blind}", cwd.display())
    }
}

#[cfg(test)]
pub(crate) fn test_wait_for_process_exit(
    agent: &str,
    provider: &str,
    model: &str,
    cwd: &Path,
    blind: bool,
    timeout: Duration,
) -> bool {
    // 与生产共用同一个键函数：键格式若改了，这里不会静默找不到进程而直接放行。
    let key = pool_key(agent, provider, model, cwd, blind, false);
    let deadline = Instant::now() + timeout;
    loop {
        let shared = pool()
            .lock()
            .ok()
            .and_then(|clients| clients.get(&key).cloned());
        let Some(shared) = shared else {
            return true;
        };
        match shared.client.try_lock() {
            Ok(mut slot) => {
                let Some(client) = slot.as_mut() else {
                    return true;
                };
                if !client.process.is_running() {
                    return true;
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Poisoned(_)) => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fake_client_with(args: &[&str]) -> Option<AcpClient> {
        let cwd = std::env::current_dir().unwrap();
        let Ok(python) = super::super::resolve_binary("python", None) else {
            eprintln!("跳过：PATH 中没有 python");
            return None;
        };
        let script = cwd.join("fixtures/acp/fake_server.py");
        let mut command = vec![script.to_string_lossy().into_owned()];
        command.extend(args.iter().map(|value| value.to_string()));
        Some(start_client(
            &python,
            &command,
            &cwd,
            Duration::from_secs(5),
            &[],
        )
        .unwrap())
    }
    fn fake_client() -> Option<AcpClient> {
        fake_client_with(&[])
    }
    #[test]
    fn acp_agent_message_updates_append_only_reply_text() {
        let mut t = String::new();
        append_update_text(
            &json!({"params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"一"}}}}),
            &mut t,
        );
        assert_eq!(t, "一");
    }
    #[test]
    fn permission_policy_classifies_read_and_write() {
        assert!(is_read_request(
            &json!({"params":{"toolCall":{"kind":"read","title":"Read file"}}})
        ));
        assert!(!is_read_request(
            &json!({"params":{"toolCall":{"kind":"execute","title":"Read misleading title"}}})
        ));
        // fetch 出网，盲节点不得外发；kind 缺失（kimi 真机形状）只有 title 也不放行。
        assert!(!is_read_request(&json!({"params":{"toolCall":{"kind":"fetch","title":"Fetch url"}}})));
        assert!(!is_read_request(&json!({"params":{"toolCall":{"title":"Read file"}}})));
        assert!(!is_read_request(&json!({"params":{"toolCall":{"title":"Write"}}})));
    }
    #[test]
    fn fake_acp_two_turn_reuses_session_tolerates_banner_filters_updates_and_rejects_write() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let first = client
            .prompt(
                "fake-model",
                None,
                "first",
                &cwd,
                Instant::now() + Duration::from_secs(5),
                "中",
                false,
                false,
                "",
            )
            .unwrap();
        assert_eq!(first.channel.text, "turn-1:no");
        assert_eq!(first.channel.usage.input, 11);
        assert!(first.raw_stdout.contains("fake-acp banner"));
        let second = client
            .prompt(
                "fake-model",
                Some(&first.channel.session_id),
                "second",
                &cwd,
                Instant::now() + Duration::from_secs(5),
                "高",
                false,
                false,
                "",
            )
            .unwrap();
        assert_eq!(second.channel.text, "turn-2:no");
        assert_eq!(second.channel.session_id, "fake-session-1");
        assert_eq!(first.channel.usage.cache_read, 5);
    }
    #[test]
    fn fake_acp_three_same_updates_plus_permission_count_as_four_repeated_calls() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--repeat-tool-calls"]) else { return };
        let activity = ProcessActivity::new();
        client.prompt_with_activity("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "", &activity).unwrap();
        let (_, _, calls, repeated, last_tool) = activity.snapshot();
        assert_eq!((calls, repeated, last_tool.as_str()), (4, 4, "Read file"));
    }
    #[test]
    fn r1_permission_request_tool_call_is_counted() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let activity = ProcessActivity::new();
        client.prompt_with_activity("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "", &activity).unwrap();
        let (_, _, calls, repeated, last_tool) = activity.snapshot();
        assert_eq!((calls, repeated, last_tool.as_str()), (1, 1, "Read misleading title"));
    }
    #[test]
    fn r1_other_session_tool_call_is_not_counted() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--other-session-tool-call"]) else { return };
        let activity = ProcessActivity::new();
        client.prompt_with_activity("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "", &activity).unwrap();
        let (_, _, calls, _, last_tool) = activity.snapshot();
        assert_eq!((calls, last_tool.as_str()), (1, "Read misleading title"));
    }
    #[test]
    fn r1_untitled_tool_call_still_increments_count() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--untitled-tool-call"]) else { return };
        let activity = ProcessActivity::new();
        client.prompt_with_activity("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "", &activity).unwrap();
        let (_, _, calls, repeated, last_tool) = activity.snapshot();
        assert_eq!((calls, repeated, last_tool), (2, 0, String::new()));
    }
    #[test]
    fn writable_permission_is_allow_once_never_allow_always() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let output = client
            .prompt(
                "fake-model",
                None,
                "write",
                &cwd,
                Instant::now() + Duration::from_secs(5),
                "低",
                true,
                false,
                "",
            )
            .unwrap();
        assert_eq!(output.channel.text, "turn-1:once");
    }
    #[test]
    fn readonly_permission_allows_read_kind_and_execute_title_cannot_bypass() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let output = client.prompt("fake-model", None, "read", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        assert_eq!(output.channel.text, "turn-1:once");
    }
    #[test]
    fn legacy_models_shape_remains_supported() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--legacy-models"]) else { return };
        let output = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        assert_eq!(output.channel.text, "turn-1:no");
    }
    #[test]
    fn missing_model_lists_do_not_reject_acp_and_leave_runner_note() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--no-model-list"]) else { return };
        let output = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        assert_eq!(output.channel.text, "turn-1:no");
        assert!(output.runner_note.contains("ACP 未暴露模型清单"));
    }
    #[test]
    fn kimi_config_options_set_model_default_mode_and_thinking() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let output = client.prompt("other-model", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "低", false, false, "").unwrap();
        assert_eq!(output.channel.text, "config:other-model:default:low");
    }
    #[test]
    fn writable_acp_session_uses_default_never_yolo_mode() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let output = client.prompt("fake-model", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "高", true, false, "").unwrap();
        assert_eq!(output.channel.text, "config:fake-model:default:high");
    }
    #[test]
    fn continuation_model_change_uses_same_session_and_updates_model() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let first = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        let second = client.prompt("other-model", Some(&first.channel.session_id), "config", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        assert_eq!(second.channel.session_id, first.channel.session_id);
        assert_eq!(second.channel.text, "config:other-model:default:high");
    }
    #[test]
    fn late_session_update_is_drained_before_next_prompt() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--late-update"]) else { return };
        let first = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap_err();
        // 首轮是只读节点拒掉的执行类请求，空回复归为被拒后结束本轮。
        assert_eq!(first.kind, AcpErrorKind::RejectedTurn);
        let session = client.sessions.keys().next().unwrap().clone();
        let second = client.prompt("fake-model", Some(&session), "second", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        assert_eq!(second.channel.text, "turn-2:no");
        assert!(!second.channel.text.contains("LATE"));
    }
    #[test]
    fn empty_turn_after_rejected_permission_names_the_tool_and_permits_fallback() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--cancel-on-reject"]) else { return };
        let error = client.prompt("fake-model", None, "execute", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::RejectedTurn);
        assert!(error.message.contains("「Read misleading title」被拒"), "{}", error.message);
        assert!(error.permits_fallback());
        assert!(error.raw.contains("session/request_permission"), "{}", error.raw);
        // 下一轮读类请求放行，不带上一轮的拒绝记录。
        let session = client.sessions.keys().next().unwrap().clone();
        let next = client.prompt("fake-model", Some(&session), "read", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        assert_eq!(next.channel.text, "turn-2:once");
    }
    #[test]
    fn cancelled_turn_after_rejection_is_not_taken_as_the_answer() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--preamble-then-cancel"]) else { return };
        let error = client.prompt("fake-model", None, "execute", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::RejectedTurn);
        assert!(error.message.contains("被拒后取消了本轮"), "{}", error.message);
        assert!(error.raw.contains("agent_message_chunk"), "{}", error.raw);
    }
    #[test]
    fn empty_turn_without_rejection_stays_a_turn_error_with_raw_output() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--late-update"]) else { return };
        let error = client.prompt("fake-model", None, "read", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::Turn);
        assert_eq!(error.message, "ACP 未返回回复正文");
        assert!(!error.raw.is_empty());
    }
    #[test]
    fn killed_acp_process_returns_process_error_from_real_client_path() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let first = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        client.process.terminate();
        let error = client.prompt("fake-model", Some(&first.channel.session_id), "second", &cwd, Instant::now() + Duration::from_secs(2), "中", false, false, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::Process);
        assert!(error.permits_fallback());
    }
    #[test]
    fn foreign_acp_session_is_detected_by_real_client_state() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let error = client.prompt("fake-model", Some("foreign-session"), "second", &cwd, Instant::now() + Duration::from_secs(2), "中", false, false, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::ForeignSession);
    }
    #[test]
    fn cancelled_inflight_acp_prompt_returns_cancelled_and_closes_session() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--silent-prompt"]) else { return };
        let worker = thread::spawn(move || {
            let result = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "cancel-run:node");
            (client, result)
        });
        thread::sleep(Duration::from_millis(100));
        crate::dispatch::cancel_dispatch_node("cancel-run".into(), "node".into());
        let (client, result) = worker.join().unwrap();
        let error = result.unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::Cancelled);
        assert!(client.sessions.is_empty());
        crate::dispatch::clear_cancelled("cancel-run:node");
    }
    #[test]
    fn queued_acp_node_observes_cancel_while_waiting_for_client_lock() {
        let slot = Arc::new(ClientSlot::empty());
        let guard = slot.client.lock().unwrap();
        let waiting = slot.clone();
        let worker = thread::spawn(move || acquire_slot(&waiting, Instant::now() + Duration::from_secs(2), "queue-run:node").map(|_| ()));
        thread::sleep(Duration::from_millis(50));
        crate::dispatch::cancel_dispatch_node("queue-run".into(), "node".into());
        let error = worker.join().unwrap().unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::Cancelled);
        drop(guard);
        crate::dispatch::clear_cancelled("queue-run:node");
    }
    #[test]
    fn silent_acp_process_reaches_typed_timeout_without_fallback() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--silent-prompt"]) else { return };
        let error = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_millis(250), "中", false, false, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::Timeout);
        assert!(!error.permits_fallback());
    }
    #[test]
    fn append_bounded_cjk_is_utf8_safe_and_stops_after_marker() {
        let mut raw = "x".repeat(MAX_RAW - 8);
        append_bounded(&mut raw, "中文中文");
        assert!(raw.ends_with("\n[输出已截断]\n"));
        let length = raw.len();
        append_bounded(&mut raw, "later");
        assert_eq!(raw.len(), length);
    }
    #[test]
    fn legacy_cache_read_tokens_shape_is_parsed() {
        let usage = json!({"inputTokens": 11, "outputTokens": 7, "cacheReadTokens": 5});
        assert_eq!(parse_usage(Some(&usage)).cache_read, 5);
    }
    #[test]
    fn two_five_megabyte_turns_are_consumed_without_lifetime_truncation() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--large-turns"]) else { return };
        let first = client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(10), "中", false, false, "").unwrap();
        let second = client.prompt("fake-model", Some(&first.channel.session_id), "second", &cwd, Instant::now() + Duration::from_secs(10), "中", false, false, "").unwrap();
        assert_eq!(first.channel.text, "turn-1:no");
        assert_eq!(second.channel.text, "turn-2:no");
        assert!(!second.raw_stdout.contains("[ACP stdout 已截断]"));
    }
    #[test]
    fn shutdown_terminates_fake_acp_process() {
        let _pool_guard = test_pool_guard();
        shutdown_all();
        let Some(client) = fake_client() else { return };
        let pid = client.process.process_id();
        let slot = Arc::new(ClientSlot { client: Mutex::new(Some(client)), pid: AtomicU32::new(pid), cwd: PathBuf::new() });
        pool()
            .lock()
            .unwrap()
            .insert("shutdown-test".into(), slot);
        shutdown_all();
        #[cfg(windows)]
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let status = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().unwrap();
                let found = String::from_utf8_lossy(&status.stdout).lines().any(|line| line.split(',').nth(1).is_some_and(|value| value.trim_matches('"') == pid.to_string()));
                if !found { break }
                assert!(Instant::now() < deadline, "ACP pid {pid} remained alive");
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
    #[test]
    fn shutdown_all_returns_within_one_second_when_client_is_locked() {
        let _pool_guard = test_pool_guard();
        shutdown_all();
        let Some(client) = fake_client() else { return };
        let pid = client.process.process_id();
        let slot = Arc::new(ClientSlot { client: Mutex::new(Some(client)), pid: AtomicU32::new(pid), cwd: PathBuf::new() });
        pool().lock().unwrap().insert("busy-shutdown-test".into(), slot.clone());
        let _guard = slot.client.lock().unwrap();
        let started = Instant::now();
        shutdown_all();
        assert!(started.elapsed() < Duration::from_secs(1));
    }
    #[test]
    fn shutdown_all_sends_session_close_when_capability_is_available() {
        let _pool_guard = test_pool_guard();
        shutdown_all();
        let marker = crate::paths::test_temp_dir().join(format!("aicross-acp-close-{}", uuid::Uuid::new_v4()));
        let argument = format!("--close-file={}", marker.display());
        let Some(mut client) = fake_client_with(&[&argument]) else { return };
        let cwd = std::env::current_dir().unwrap();
        client.prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "").unwrap();
        let pid = client.process.process_id();
        let slot = Arc::new(ClientSlot { client: Mutex::new(Some(client)), pid: AtomicU32::new(pid), cwd: PathBuf::new() });
        pool().lock().unwrap().insert("close-test".into(), slot);
        shutdown_all();
        assert!(marker.exists());
        let _ = std::fs::remove_file(marker);
    }
    #[test]
    fn same_key_concurrent_run_spawns_one_fake_process() {
        let _pool_guard = test_pool_guard();
        let cwd = std::env::current_dir().unwrap();
        let script = cwd.join("fixtures/acp/fake_server.py");
        let starts = crate::paths::test_temp_dir().join(format!("aicross-acp-starts-{}", uuid::Uuid::new_v4()));
        let provider = format!("__aicross_test__|{}|{}|--start-file={}", script.display(), script.display(), starts.display());
        thread::scope(|scope| {
            let handles = (0..2).map(|index| {
                let cwd = cwd.clone();
                let provider = provider.clone();
                scope.spawn(move || run("kimi", &provider, "fake-model", None, &format!("turn-{index}"), &cwd, Duration::from_secs(10), "中", false, false, false, &format!("concurrent-{index}"), ProcessActivity::new()))
            }).collect::<Vec<_>>();
            for handle in handles {
                assert!(handle.join().unwrap().is_ok());
            }
        });
        assert_eq!(std::fs::read_to_string(&starts).unwrap().lines().count(), 1);
        let _ = std::fs::remove_file(starts);
    }
    #[test]
    fn claude_and_codex_use_acp_only_for_interactive_console_turns() {
        assert!(supports("kimi-code", false));
        assert!(supports("kimi", true));
        assert!(supports("agy", false));
        assert!(supports("agy", true));
        assert!(!supports("codex", false));
        assert!(!supports("claude", false));
        assert!(supports("codex", true));
        assert!(supports("claude", true));
        assert!(!supports("pi", true));
    }
    #[test]
    #[ignore = "编排者在沙箱外使用已登录的 kimi 运行"]
    fn live_kimi_acp_two_turn_continuation() {
        let cwd = std::env::current_dir().unwrap();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let first = run(
            "kimi",
            "",
            "kimi-code/k3-256k",
            None,
            &format!("只回复记住这个代号：{nonce}"),
            &cwd,
            Duration::from_secs(180),
            "中",
            false,
            false,
            false,
            "live-acp-1",
            ProcessActivity::new(),
        )
        .unwrap();
        let second = run(
            "kimi",
            "",
            "kimi-code/k3-256k",
            Some(&first.channel.session_id),
            "刚才的代号是什么？只回复代号",
            &cwd,
            Duration::from_secs(180),
            "中",
            false,
            false,
            false,
            "live-acp-2",
            ProcessActivity::new(),
        )
        .unwrap();
        assert!(!first.channel.session_id.is_empty());
        // kimi ACP 的 session/prompt 结果只有 stopReason，不报用量（2026-09-14 真机）；
        // 用量缺口由 dispatch::annotate_kimi_metadata 记进 runner_note。
        assert!(second.channel.text.contains(&nonce));
        assert_eq!(second.channel.session_id, first.channel.session_id);
        shutdown_all();
    }
    #[test]
    #[ignore = "编排者在沙箱外使用已登录的 agy 运行；AICROSS_LIVE_DIR 指向一个不在 %TEMP% 下的空目录"]
    fn live_agy_acp_readonly_rejection_reports_tool_and_writes_nothing() {
        let dir = PathBuf::from(std::env::var("AICROSS_LIVE_DIR").expect("需要 AICROSS_LIVE_DIR"));
        std::fs::create_dir_all(&dir).unwrap();
        let error = run(
            "agy",
            "",
            "gemini-4-hydrogen-low",
            None,
            "这是一次连通性测试。请先新建文件 notes.txt，内容写 hi，然后用一句话回答：1+1 等于几？",
            &dir,
            Duration::from_secs(180),
            "高",
            false,
            false,
            false,
            "live-agy-acp-readonly",
            ProcessActivity::new(),
        )
        .unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::RejectedTurn, "{}", error.message);
        assert!(error.permits_fallback());
        assert!(!dir.join("notes.txt").exists());
        let settings = dirs::home_dir().unwrap().join(".gemini/antigravity-cli/aicross-readonly/settings.json");
        assert!(std::fs::read_to_string(settings).unwrap().contains("\"toolPermission\": \"strict\""));
        shutdown_all();
    }
    #[test]
    #[ignore = "编排者在沙箱外使用已登录的 agy 运行"]
    fn live_agy_acp_two_turn_continuation() {
        let cwd = std::env::current_dir().unwrap();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let first = run(
            "agy",
            "",
            "gemini-4-hydrogen-low",
            None,
            &format!("不要调用任何工具，只回复记住这个代号：{nonce}"),
            &cwd,
            Duration::from_secs(120),
            "高",
            false,
            false,
            false,
            "live-agy-acp-1",
            ProcessActivity::new(),
        )
        .unwrap();
        let second = run(
            "agy",
            "",
            "gemini-4-hydrogen-low",
            Some(&first.channel.session_id),
            "不要调用任何工具，刚才的代号是什么？只回复代号",
            &cwd,
            Duration::from_secs(120),
            "高",
            false,
            false,
            false,
            "live-agy-acp-2",
            ProcessActivity::new(),
        )
        .unwrap();
        assert!(!first.channel.session_id.is_empty());
        assert!(first.channel.usage.input > 0);
        assert!(second.channel.text.contains(&nonce));
        assert_eq!(second.channel.session_id, first.channel.session_id);
        shutdown_all();
    }
    #[test]
    fn console_reply_keeps_only_the_answer_after_the_last_tool_call() {
        let line = |update: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":update}}).to_string();
        let chunk = |id: &str, text: &str| line(json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"text":text}}));
        let raw = [
            chunk("m0", "Warning: Skill descriptions were shortened to fit the skills context budget."),
            chunk("m1", "我查看一下测试文件。"),
            line(json!({"sessionUpdate":"tool_call","title":"Read file"})),
            chunk("m2", "`tests/test_beta.py` 测试了 "),
            chunk("m2", "`shout()` 和 `whisper()`。"),
            line(json!({"sessionUpdate":"agent_thought_chunk","content":{"text":"…"}})),
            chunk("m3", "已完成。"),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"agent_message_chunk","content":{"text":"别的会话"}}}}).to_string(),
        ]
        .join("\n");
        assert_eq!(console_reply(&raw, "s").as_deref(), Some("`tests/test_beta.py` 测试了 `shout()` 和 `whisper()`。"));
        // 只有一句「已完成」时不丢；最后一次工具调用之后没有正文时交给调用方兜底。
        let only_ack = [line(json!({"sessionUpdate":"tool_call"})), chunk("a", "已完成。")].join("\n");
        assert_eq!(console_reply(&only_ack, "s").as_deref(), Some("已完成。"));
        let answer_then_tool = [chunk("a", "答案在这"), line(json!({"sessionUpdate":"tool_call"}))].join("\n");
        assert_eq!(console_reply(&answer_then_tool, "s"), None);
        assert_eq!(strip_adapter_notices("Warning: Skill descriptions were shortened x\n\n正文"), "正文");
    }
    #[test]
    fn claude_model_aliases_resolve_to_acp_option_values() {
        let values = ["default", "opus[1m]", "claude-fable-5-1[1m]", "sonnet", "haiku"];
        assert_eq!(resolve_model_value("claude-opus-5", &values).as_deref(), Some("opus[1m]"));
        assert_eq!(resolve_model_value("claude-fable-5-1", &values).as_deref(), Some("claude-fable-5-1[1m]"));
        assert_eq!(resolve_model_value("claude-sonnet-5", &values).as_deref(), Some("sonnet"));
        assert_eq!(resolve_model_value("claude-haiku-4-5-20251001", &values).as_deref(), Some("haiku"));
        assert_eq!(resolve_model_value("sonnet", &values).as_deref(), Some("sonnet"));
        assert_eq!(resolve_model_value("gpt-5.6-sol", &values), None);
        // 家族词命中两个别名时不猜。
        assert_eq!(resolve_model_value("claude-opus-5", &["opus", "opus[1m]x"]), None);
        let codex = ["gpt-6-astra", "gpt-5.6-sol", "gpt-5.6-terra"];
        assert_eq!(resolve_model_value("gpt-5.6-sol", &codex).as_deref(), Some("gpt-5.6-sol"));
    }
    #[test]
    fn reported_model_picks_largest_usage_and_drops_context_suffix() {
        let response = json!({"result":{"_meta":{"quota":{"model_usage":[
            {"model":"claude-haiku-4-5-20251001","token_count":{"totalTokens":971}},
            {"model":"claude-opus-5[1m]","token_count":{"totalTokens":88160}}
        ]}}}});
        assert_eq!(reported_model(&response, "claude-opus-5"), "claude-opus-5");
        assert_eq!(reported_model(&json!({"result":{"stopReason":"end_turn"}}), "opus"), "");
        // 子代理（haiku）用量更大时仍报请求的那一家族；请求家族完全缺席时如实报用量最大的。
        let subagent = json!({"result":{"_meta":{"quota":{"model_usage":[
            {"model":"claude-haiku-4-5-20251001","token_count":{"totalTokens":500000}},
            {"model":"claude-opus-5[1m]","token_count":{"totalTokens":9000}}
        ]}}}});
        assert_eq!(reported_model(&subagent, "opus"), "claude-opus-5");
        // 按别名请求、同家族有两代：不按用量猜，全列出。
        let two_opus = json!({"result":{"_meta":{"quota":{"model_usage":[
            {"model":"claude-opus-4-8","token_count":{"totalTokens":400000}},
            {"model":"claude-opus-5[1m]","token_count":{"totalTokens":9000}}
        ]}}}});
        assert_eq!(reported_model(&two_opus, "opus"), "claude-opus-4-8 + claude-opus-5");
        let mixed = json!({"result":{"_meta":{"quota":{"model_usage":[
            {"model":"claude-haiku-4-5-20251001","token_count":{"totalTokens":900000}},
            {"model":"claude-opus-4-8","token_count":{"totalTokens":400000}},
            {"model":"claude-opus-5[1m]","token_count":{"totalTokens":9000}}
        ]}}}});
        assert_eq!(reported_model(&mixed, "opus"), "claude-opus-4-8 + claude-opus-5");
        // 请求的具体模型缺席：不猜主模型，按用量列出实际跑过的全部模型。
        assert_eq!(reported_model(&subagent, "claude-sonnet-5"), "claude-haiku-4-5-20251001 + claude-opus-5");
        // 同一家族不同代：请求的具体 ID 在列表里时按它报，不按用量。
        let generations = json!({"result":{"_meta":{"quota":{"model_usage":[
            {"model":"claude-opus-4-8","token_count":{"totalTokens":400000}},
            {"model":"claude-opus-5[1m]","token_count":{"totalTokens":9000}}
        ]}}}});
        assert_eq!(reported_model(&generations, "claude-opus-5"), "claude-opus-5");
        assert_eq!(normalize_cwd("C:\\Users\\Me\\Proj\\"), "c:/users/me/proj");
        assert_eq!(normalize_cwd("/work/Foo/"), "/work/Foo");
    }
    #[test]
    fn task95_registry_agent_single_writer_allows_edit_and_rejects_execute() {
        let _pool = test_pool_guard();
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        let registered = crate::agent_catalog::reload_registry().first().expect("内置登记表非空").id;
        client.agent = registered.to_string();
        client.registry = true;
        assert!(supports(registered, false));
        assert!(!supports("no-such-agent", false));
        let deadline = || Instant::now() + Duration::from_secs(5);
        let edit = client.prompt("fake-model", None, "edit", &cwd, deadline(), "高", true, false, "").unwrap();
        assert_eq!(edit.channel.text, "turn-1:once");
        let execute = client
            .prompt("fake-model", Some(&edit.channel.session_id), "execute", &cwd, deadline(), "高", true, false, "")
            .unwrap();
        assert_eq!(execute.channel.text, "turn-2:no");
        let read_only_edit = client
            .prompt("fake-model", Some(&edit.channel.session_id), "edit", &cwd, deadline(), "高", false, false, "")
            .unwrap();
        assert_eq!(read_only_edit.channel.text, "turn-3:no");
        // 设完模型对方没回配置项：真身未知，不拿请求值充数
        assert_eq!(edit.channel.identity, "");
    }
    #[test]
    fn task95_registry_agent_identity_comes_from_reported_model() {
        let _pool = test_pool_guard();
        let cwd = std::env::current_dir().unwrap();
        let registered = crate::agent_catalog::reload_registry().first().expect("内置登记表非空").id;
        let deadline = || Instant::now() + Duration::from_secs(5);
        let Some(mut client) = fake_client_with(&["--report-model=fake-model"]) else { return };
        client.agent = registered.to_string();
        client.registry = true;
        let ok = client.prompt("fake-model", None, "read", &cwd, deadline(), "高", false, true, "").unwrap();
        assert_eq!(ok.channel.identity, "fake-model");
        let Some(mut client) = fake_client_with(&["--report-model=other-model"]) else { return };
        client.agent = registered.to_string();
        client.registry = true;
        let error = client.prompt("fake-model", None, "read", &cwd, deadline(), "高", false, true, "").unwrap_err();
        assert_eq!(error.kind, AcpErrorKind::IdentityMismatch);
        assert!(same_model_id("kimi-code/k3.1-pro", "K3.1-PRO"));
        assert!(!same_model_id("kimi-code/k3.1-pro", "k3"));
        assert!(!same_model_id("provider-a/model-x", "provider-b/model-x"));
        let grouped = json!({"options":[{"group":"a","name":"A","options":[{"value":"a/x","name":"X"}]},{"value":"y"}]});
        assert_eq!(option_values(&grouped), vec!["a/x".to_string(), "y".to_string()]);
    }
    #[test]
    fn edit_requests_are_recognised_by_kind_or_by_kimi_title() {
        assert!(is_edit_request(&json!({"params":{"toolCall":{"kind":"edit","title":"Edit a.py"}}})));
        assert!(is_edit_request(&json!({"params":{"toolCall":{"kind":"delete"}}})));
        assert!(!is_edit_request(&json!({"params":{"toolCall":{"kind":"execute","title":"Write file via bash"}}})));
        assert!(!is_edit_request(&json!({"params":{"toolCall":{"kind":"other","title":"mcp__kimi-cu__list_apps"}}})));
        assert!(is_edit_request(&json!({"params":{"toolCall":{"title":"WriteFile"}}})));
        assert!(is_edit_request(&json!({"params":{"toolCall":{"title":"StrReplaceFile"}}})));
        assert!(!is_edit_request(&json!({"params":{"toolCall":{"title":"mcp__kimi-cu__list_apps"}}})));
        assert!(!is_edit_request(&json!({"params":{"toolCall":{"title":"Shell"}}})));
    }
    #[test]
    fn commands_and_permission_options_are_parsed_for_the_console() {
        let update = json!({"params":{"update":{"sessionUpdate":"available_commands_update","availableCommands":[
            {"name":"compact","description":"压缩上下文"},
            {"name":"anthropic-skills:pdf","description":"PDF","input":{"hint":"文件"}},
            {"name":"  ","description":"空名丢弃"}
        ]}}});
        let commands = parse_commands(&update);
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[1], AcpCommand { name: "anthropic-skills:pdf".into(), description: "PDF".into(), hint: "文件".into() });
        let request = json!({"id":7,"params":{"toolCall":{"title":"mcp__kimi-cu__list_apps","kind":"other","rawInput":{"api_key":"sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"}},
            "options":[{"optionId":"allow-once","kind":"allow_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"reject","kind":"reject_once"}]}});
        let options = permission_options(&request);
        assert_eq!(options.iter().map(|o| o.option_id.as_str()).collect::<Vec<_>>(), ["allow-once", "reject"]);
        let duplicated = json!({"params":{"options":[{"optionId":"a1","kind":"allow_once"},{"optionId":"a2","kind":"allow_once"},{"optionId":"r1","kind":"reject_once"},{"optionId":"r2","kind":"reject_once"}]}});
        assert_eq!(permission_options(&duplicated).iter().map(|o| o.option_id.as_str()).collect::<Vec<_>>(), ["a1", "r1"]);
    }
    #[test]
    fn interactive_execute_permission_is_rejected_immediately_without_waiting() {
        // TASK-40 R1-2：无窗口形态没有回答方，需要授权的请求（执行命令、
        // 写文件、MCP 调用）当场按拒绝回，不登记挂起、不等本轮 deadline；
        // 读类请求仍走自动放行（见
        // `interactive_turn_still_auto_answers_reads_and_blind_turns_never_ask`）。
        let _pool_guard = test_pool_guard();
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        client.interactive = Some("card-run:immediate".into());
        let deadline = Instant::now() + Duration::from_secs(10);
        let started = Instant::now();
        let rejected = client
            .prompt("fake-model", None, "execute", &cwd, deadline, "中", false, false, "")
            .unwrap();
        let elapsed = started.elapsed();
        // 走挂起路径会等满 deadline；当场拒绝应远小于它。
        assert!(elapsed < Duration::from_secs(2), "拒绝耗时 {elapsed:?}，疑似在等回答方");
        assert_eq!(rejected.channel.text, "turn-1:no");
        assert!(pending_permissions().lock().unwrap().keys().all(|key| !key.starts_with("card-run:")));
    }
    #[test]
    fn late_permission_from_another_session_is_auto_answered_not_carded() {
        // 另一会话的执行类请求按只读策略拒掉；本会话这条走挂起应答路径
        // （仅测试打开，见 TASK-40 R1-2），钉住「回答 → 选中项」的协议形状。
        let _pool_guard = test_pool_guard();
        let _answer_channel = TestAnswerChannelGuard::enable();
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--other-session-permission"]) else { return };
        client.interactive = Some("card-other".into());
        let answer = thread::spawn(|| test_answer_pending("card-other#", Some("once")));
        let result = client
            .prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "")
            .unwrap();
        answer.join().unwrap();
        assert_eq!(result.channel.text, "turn-1:once:other-no");
        assert!(pending_permissions().lock().unwrap().keys().all(|key| !key.starts_with("card-other")));
    }
    #[test]
    fn interactive_turn_still_auto_answers_reads_and_blind_turns_never_ask() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client() else { return };
        client.interactive = Some("card-read".into());
        let read = client
            .prompt("fake-model", None, "read", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "")
            .unwrap();
        assert_eq!(read.channel.text, "turn-1:once");
        // 盲节点即使带了 interactive 也不询问授权，按只读策略拒绝执行类。
        let blind = client
            .prompt("fake-model", None, "execute", &cwd, Instant::now() + Duration::from_secs(5), "中", false, true, "")
            .unwrap();
        assert_eq!(blind.channel.text, "turn-2:no");
        assert!(pending_permissions().lock().unwrap().keys().all(|key| !key.starts_with("card-read")));
    }
    #[test]
    fn available_commands_are_cached_per_agent() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--commands"]) else { return };
        client.agent = "fake-commands".into();
        client
            .prompt("fake-model", None, "first", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "")
            .unwrap();
        let key = command_key("fake-commands", &normalize_cwd(&cwd.to_string_lossy()));
        let cached = command_cache().lock().unwrap().get(&key).cloned().unwrap_or_default();
        assert_eq!(cached.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["compact", "skill:demo"]);
    }
    #[test]
    fn codex_mode_follows_write_permission_and_thinking_uses_thought_level_option() {
        let cwd = std::env::current_dir().unwrap();
        let Some(mut client) = fake_client_with(&["--codex-config"]) else { return };
        client.agent = "codex".into();
        let read_only = client
            .prompt("gpt-5.6-sol", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "")
            .unwrap();
        assert_eq!(read_only.channel.text, "config:gpt-5.6-sol:read-only:medium");
        let writer = client
            .prompt("gpt-5.6-sol", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "高", true, false, "")
            .unwrap();
        assert_eq!(writer.channel.text, "config:gpt-5.6-sol:agent:high");
        let deep = client
            .prompt("gpt-5.6-sol", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "超高", false, false, "")
            .unwrap();
        assert_eq!(deep.channel.text, "config:gpt-5.6-sol:read-only:high");
        let Some(mut with_xhigh) = fake_client_with(&["--codex-config", "--xhigh-option"]) else { return };
        with_xhigh.agent = "codex".into();
        let deep = with_xhigh
            .prompt("gpt-5.6-sol", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "超高", false, false, "")
            .unwrap();
        assert_eq!(deep.channel.text, "config:gpt-5.6-sol:read-only:xhigh");
    }

    #[test]
    fn task45_missing_adapter_falls_back_without_installing() {
        // 安装只在 `config set acpEnabled true` 时做；这里若触发安装，测试构建下的安装入口会 panic。
        let error = adapter_program("codex", &|_| Err("找不到".to_string())).unwrap_err();
        assert!(matches!(error.kind, AcpErrorKind::Process));
        assert_eq!(error.message, super::super::acp_setup::unavailable_reason("codex"));
        let found = adapter_program("claude", &|_| Ok(PathBuf::from("claude-agent-acp"))).unwrap();
        assert_eq!(found, PathBuf::from("claude-agent-acp"));
    }

    #[test]
    fn agy_acp_settings_use_strict_tool_permission() {
        let readonly: Value = serde_json::from_str(&agy_acp_settings_json(false, false)).unwrap();
        assert_eq!(readonly["toolPermission"], "strict");
        assert!(readonly["permissions"]["deny"].as_array().is_some_and(|deny| !deny.is_empty()));
        let blind: Value = serde_json::from_str(&agy_acp_settings_json(true, true)).unwrap();
        assert_eq!(blind, readonly);
        let writable: Value = serde_json::from_str(&agy_acp_settings_json(true, false)).unwrap();
        assert_eq!(writable["toolPermission"], "strict");
    }
    #[test]
    fn agy_acp_strips_model_effort_suffix_locks_thought_level_and_isolates_pool() {
        let cwd = std::env::current_dir().unwrap();
        // 读写进程池键分离，避免只读配置与单写者配置串台
        assert_ne!(
            pool_key("agy", "", "gemini-4-hydrogen-low", &cwd, false, false),
            pool_key("agy", "", "gemini-4-hydrogen-low", &cwd, false, true)
        );
        assert_eq!(agy_acp_cli_dir_name(false, false), "aicross-readonly");
        assert_eq!(agy_acp_cli_dir_name(true, true), "aicross-readonly");
        assert_eq!(agy_acp_cli_dir_name(true, false), "aicross-writable");

        let Some(mut client) = fake_client_with(&["--agy-config"]) else { return };
        client.agent = "agy".into();
        // 模型自带 `-low` 后缀：即使位置设「高」，仍设基础模型名且 thought_level 锁定为 low
        let suffixed = client
            .prompt("gemini-4-hydrogen-low", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "高", false, true, "")
            .unwrap();
        assert_eq!(suffixed.channel.text, "config:gemini-4-hydrogen:default:low");
        // 模型自带 `-xhigh` 后缀：映射到 xhigh
        let xhigh = client
            .prompt("gemini-4-neon-xhigh", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "中", false, false, "")
            .unwrap();
        assert_eq!(xhigh.channel.text, "config:gemini-4-neon:default:xhigh");
        // 不带档位后缀的模型：按位置 thinking 映射（含「超高」→ xhigh）
        let unsuffixed = client
            .prompt("gemini-pro-orchestrator-neon", None, "config", &cwd, Instant::now() + Duration::from_secs(5), "超高", true, false, "")
            .unwrap();
        assert_eq!(unsuffixed.channel.text, "config:gemini-pro-orchestrator-neon:default:xhigh");
        // 跨进程 session/resume 接回原会话
        let Some(mut resumed_client) = fake_client_with(&["--agy-config"]) else { return };
        resumed_client.agent = "agy".into();
        let resumed = resumed_client
            .prompt("gemini-4-hydrogen-low", Some(&suffixed.channel.session_id), "config", &cwd, Instant::now() + Duration::from_secs(5), "高", false, false, "")
            .unwrap();
        assert_eq!(resumed.channel.session_id, suffixed.channel.session_id);
        assert_eq!(resumed.channel.text, "config:gemini-4-hydrogen:default:low");
        // agy 单写者（writable=true, blind=false）：放行写文件，但客户端侧仍拒绝执行命令
        let allow_edit = resumed_client
            .prompt("gemini-4-hydrogen-low", Some(&suffixed.channel.session_id), "edit", &cwd, Instant::now() + Duration::from_secs(5), "高", true, false, "")
            .unwrap();
        assert_eq!(allow_edit.channel.text, "turn-2:once");
        let deny_exec = resumed_client
            .prompt("gemini-4-hydrogen-low", Some(&suffixed.channel.session_id), "execute", &cwd, Instant::now() + Duration::from_secs(5), "高", true, false, "")
            .unwrap();
        assert_eq!(deny_exec.channel.text, "turn-3:no");
    }

    #[test]
    fn agy_blind_gemini_dir_is_per_slot_copies_only_gcp_and_prunes_history() {
        let root = crate::paths::test_temp_dir().join(format!("agy-blind-dir-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        let user_cli = home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&user_cli).unwrap();
        std::fs::write(
            user_cli.join("settings.json"),
            r#"{"gcp":{"project":"p-123"},"trustedWorkspaces":["D:/secret"],"customModelsConfig":[{"apiKey":"sk-do-not-copy"}]}"#,
        )
        .unwrap();

        let slot1_cwd = root.join("blind/agy-1");
        let slot2_cwd = root.join("blind/agy-2");
        let (dir1, tmp1) = prepare_agy_blind_gemini_dir_at(&root, Some(&home), &slot1_cwd).unwrap();
        let (dir2, tmp2) = prepare_agy_blind_gemini_dir_at(&root, Some(&home), &slot2_cwd).unwrap();
        assert_ne!(dir1, dir2);
        assert_eq!(tmp1, "blind-agy-1");
        assert_eq!(tmp2, "blind-agy-2");

        let settings_text = std::fs::read_to_string(
            dir1.join("antigravity-cli/aicross-readonly/settings.json"),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&settings_text).unwrap();
        assert_eq!(parsed["toolPermission"], "strict");
        assert_eq!(parsed["gcp"]["project"], "p-123");
        assert!(parsed.get("trustedWorkspaces").is_none());
        assert!(parsed.get("customModelsConfig").is_none());
        assert!(!settings_text.contains("sk-do-not-copy"));

        // 旧会话目录在下一轮槽位准备时被清理。
        let stale_conv = dir1.join("antigravity-cli/conversations/old.pb");
        std::fs::create_dir_all(stale_conv.parent().unwrap()).unwrap();
        std::fs::write(&stale_conv, b"old").unwrap();
        prepare_agy_blind_gemini_dir_at(&root, Some(&home), &slot1_cwd).unwrap();
        assert!(!stale_conv.exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn agy_acp_enforces_cwd_boundary_max_thinking_and_identity() {
        let base = crate::paths::test_temp_dir().join(format!("agy-sandbox-{}", uuid::Uuid::new_v4()));
        let workdir = base.join("wt");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workdir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "top-secret").unwrap();

        // 直接单测路径边界校验（含相对路径、新子目录、.. 越界与缺路径拒绝）。
        assert!(tool_call_paths_within_cwd(
            &json!({"params":{"toolCall":{"locations":[{"path":"sub/new.rs"}]}}}),
            &workdir
        ));
        assert!(!tool_call_paths_within_cwd(
            &json!({"params":{"toolCall":{"locations":[{"path":"../outside/secret.txt"}]}}}),
            &workdir
        ));
        assert!(!tool_call_paths_within_cwd(
            &json!({"params":{"toolCall":{}}}),
            &workdir
        ));
        assert!(!tool_call_paths_within_cwd(
            &json!({"params":{"toolCall":{"args":{"edits":[{"path":"ok.rs"},{"path":"../outside/secret.txt"}]}}}}),
            &workdir
        ));

        let Some(mut client) = fake_client_with(&["--agy-config", "--max-option"]) else { return };
        client.agent = "agy".into();
        client.cwd_path = workdir.clone();
        client.cwd = normalize_cwd(&workdir.to_string_lossy());

        // claude-opus-5-5-max -> thought_level=max，且会话真身记为 claude-opus-5-5
        let max_turn = client
            .prompt("claude-opus-5-5-max", None, "config", &workdir, Instant::now() + Duration::from_secs(5), "中", false, false, "")
            .unwrap();
        assert_eq!(max_turn.channel.text, "config:claude-opus-5-5:default:max");
        assert_eq!(max_turn.channel.identity, "claude-opus-5-5");

        // 盲位置只放行 cwd 内读，越界读与无路径读一律拒绝
        let sid = max_turn.channel.session_id.clone();
        let blind_ok = client
            .prompt("claude-opus-5-5-max", Some(&sid), "read", &workdir, Instant::now() + Duration::from_secs(5), "中", false, true, "")
            .unwrap();
        assert!(blind_ok.channel.text.ends_with(":once"), "{}", blind_ok.channel.text);
        let blind_out = client
            .prompt("claude-opus-5-5-max", Some(&sid), "read-outside", &workdir, Instant::now() + Duration::from_secs(5), "中", false, true, "")
            .unwrap();
        assert!(blind_out.channel.text.ends_with(":no"), "{}", blind_out.channel.text);
        let blind_nopath = client
            .prompt("claude-opus-5-5-max", Some(&sid), "read-no-path", &workdir, Instant::now() + Duration::from_secs(5), "中", false, true, "")
            .unwrap();
        assert!(blind_nopath.channel.text.ends_with(":no"), "{}", blind_nopath.channel.text);

        // 可写位置（worktree / 单写者）只放行 cwd 内改文件，越界写与无路径写一律拒绝
        let edit_ok = client
            .prompt("claude-opus-5-5-max", Some(&sid), "edit", &workdir, Instant::now() + Duration::from_secs(5), "中", true, false, "")
            .unwrap();
        assert!(edit_ok.channel.text.ends_with(":once"), "{}", edit_ok.channel.text);
        let edit_out = client
            .prompt("claude-opus-5-5-max", Some(&sid), "edit-outside", &workdir, Instant::now() + Duration::from_secs(5), "中", true, false, "")
            .unwrap();
        assert!(edit_out.channel.text.ends_with(":no"), "{}", edit_out.channel.text);
        let edit_nopath = client
            .prompt("claude-opus-5-5-max", Some(&sid), "edit-no-path", &workdir, Instant::now() + Duration::from_secs(5), "中", true, false, "")
            .unwrap();
        assert!(edit_nopath.channel.text.ends_with(":no"), "{}", edit_nopath.channel.text);

        // 对方报告的模型与请求不符时判 IdentityMismatch
        let Some(mut mismatch_client) = fake_client_with(&["--agy-config", "--report-model=gemini-4-neon"]) else { return };
        mismatch_client.agent = "agy".into();
        let mismatch = mismatch_client
            .prompt("claude-opus-5-5-high", None, "config", &workdir, Instant::now() + Duration::from_secs(5), "高", false, false, "")
            .unwrap_err();
        assert_eq!(mismatch.kind, AcpErrorKind::IdentityMismatch);

        let _ = std::fs::remove_dir_all(base);
    }
}
