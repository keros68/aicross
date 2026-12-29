use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

// ── Windows：子进程绑进 kill-on-close 的 Job Object ────────────────────────
// 每个派发出的 CLI 子进程（cmd → claude.exe → node.exe）都挂到进程级 Job
// Object 上（JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE）。引擎进程退出（正常退出、
// 崩溃、任务管理器强杀）时内核关闭 job 句柄，一并终止所有后代进程。没有这
// 一层，孤儿 claude.exe 会在引擎退出后继续占着 ~/.claude/ 的会话锁。
#[cfg(target_os = "windows")]
mod windows_job {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    /// 整个进程共用一个 job，第一次用到时创建，句柄到进程结束才由系统关闭。
    /// 句柄本身可跨线程使用，包一层让它能放进 static。
    struct SharedJob(HANDLE);
    unsafe impl Send for SharedJob {}
    unsafe impl Sync for SharedJob {}

    fn shared_job() -> Option<HANDLE> {
        static SHARED: OnceLock<Option<SharedJob>> = OnceLock::new();
        SHARED.get_or_init(create_kill_on_close_job).as_ref().map(|job| job.0)
    }

    fn create_kill_on_close_job() -> Option<SharedJob> {
        let job = unsafe { CreateJobObjectW(None, None) }
            .map_err(|error| eprintln!("创建 Job Object 失败：{error}"))
            .ok()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        if let Err(error) = set {
            eprintln!("设置 Job Object 失败：{error}");
            unsafe {
                let _ = CloseHandle(job);
            }
            return None;
        }
        Some(SharedJob(job))
    }

    /// 绑定失败（如老系统上已在别的 job 里）只记一行，不影响派发；正常退出时
    /// 引擎仍会自己结束子进程。
    pub fn assign_pid(pid: u32) {
        let Some(job) = shared_job() else { return };
        let process = match unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) } {
            Ok(process) => process,
            Err(error) => {
                eprintln!("打开子进程 {pid} 失败：{error}");
                return;
            }
        };
        if let Err(error) = unsafe { AssignProcessToJobObject(job, process) } {
            eprintln!("子进程 {pid} 绑定 Job Object 失败：{error}");
        }
        unsafe {
            let _ = CloseHandle(process);
        }
    }

    /// 只在测试里用：查某 pid 是否已挂进进程级 kill-on-close Job。
    /// `IsProcessInJob` 对着我们自己的 job 句柄查，嵌套在外层 Job 里也不误报。
    #[cfg(test)]
    pub(crate) fn is_pid_in_job(pid: u32) -> bool {
        use windows::Win32::System::JobObjects::IsProcessInJob;
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_INFORMATION,
        };
        let Some(job) = shared_job() else { return false };
        unsafe {
            let proc = match OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) {
                Ok(h) => h,
                Err(_) => return false,
            };
            let mut in_job = Default::default();
            let contained =
                IsProcessInJob(proc, job, &mut in_job).is_ok() && in_job.as_bool();
            let _ = CloseHandle(proc);
            contained
        }
    }
}

/// 把已启动的子进程绑进 kill-on-close Job Object（仅 Windows 生效）。
pub(crate) fn assign_process_to_job(pid: u32) {
    #[cfg(target_os = "windows")]
    windows_job::assign_pid(pid);
    #[cfg(not(target_os = "windows"))]
    let _ = pid;
}

pub const MAX_PROCESS_OUTPUT: u64 = 4 * 1024 * 1024;
pub const MAX_INTERACTIVE_OUTPUT: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct ProcessActivity {
    started: Arc<Mutex<Instant>>,
    last_output: Arc<Mutex<Instant>>,
    tools: Arc<Mutex<ToolActivity>>,
}

#[derive(Debug, Default)]
struct ToolActivity {
    calls: u64,
    repeated: u64,
    last_tool: String,
}

impl ProcessActivity {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            started: Arc::new(Mutex::new(now)),
            last_output: Arc::new(Mutex::new(now)),
            tools: Arc::new(Mutex::new(ToolActivity::default())),
        }
    }

    pub fn mark_output(&self) {
        if let Ok(mut last) = self.last_output.lock() {
            *last = Instant::now();
        }
    }

    pub fn record_tool_call(&self, title: &str) {
        self.mark_output();
        if let Ok(mut tools) = self.tools.lock() {
            tools.calls += 1;
            tools.repeated = if tools.last_tool == title { tools.repeated + 1 } else { 1 };
            tools.last_tool = title.to_string();
        }
    }

    pub fn record_untitled_tool_call(&self) {
        self.mark_output();
        if let Ok(mut tools) = self.tools.lock() {
            tools.calls += 1;
        }
    }

    pub fn reset_attempt(&self) {
        if let Ok(mut started) = self.started.lock() {
            *started = Instant::now();
        }
        if let Ok(mut tools) = self.tools.lock() {
            *tools = ToolActivity::default();
        }
    }

    /// 用量快照（耗时 / 空闲 / 工具调用计数）。进度事件管道随窗口界面下线
    /// （fix-40-r1 R1-9），当前只有测试读取。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn snapshot(&self) -> (u64, u64, u64, u64, String) {
        let now = Instant::now();
        let idle = self.last_output.lock().map(|last| now.duration_since(*last)).unwrap_or_default();
        let tools = self.tools.lock().ok();
        (
            self.started.lock().map(|started| now.duration_since(*started)).unwrap_or_default().as_millis() as u64,
            idle.as_millis() as u64,
            tools.as_ref().map_or(0, |value| value.calls),
            tools.as_ref().map_or(0, |value| value.repeated),
            tools.as_ref().map_or_else(String::new, |value| value.last_tool.clone()),
        )
    }
}

fn interactive_queue_limit(marker_bytes: usize) -> usize {
    MAX_INTERACTIVE_OUTPUT.saturating_add(marker_bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub enum RecvLineError {
    Timeout,
    Disconnected(String),
}

pub struct InteractiveProcess {
    child: std::process::Child,
    stdin: Arc<Mutex<std::process::ChildStdin>>,
    stdout: mpsc::Receiver<InteractiveLine>,
    stdout_queued_bytes: Arc<AtomicUsize>,
    stderr: std::sync::Arc<Mutex<Vec<u8>>>,
}

struct InteractiveLine {
    value: Result<String, String>,
    bytes: usize,
}

impl InteractiveProcess {
    #[cfg(test)]
    fn queued_stdout_bytes(&self) -> usize {
        self.stdout_queued_bytes.load(Ordering::Acquire)
    }
    pub fn send_json_line(&mut self, value: &serde_json::Value) -> Result<(), String> {
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| "ACP stdin 锁不可用".to_string())?;
        serde_json::to_writer(&mut *stdin, value)
            .map_err(|error| format!("序列化 ACP 请求失败：{error}"))?;
        stdin
            .write_all(b"\n")
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("写入 ACP 进程失败：{error}"))
    }

    /// TASK-107：非阻塞发送 JSON 行（如 `session/cancel`）。在独立线程写入并最多等待
    /// `timeout`；若对端管道堵塞导致写超时，直接返回 `false`，不卡死取消流程。
    pub fn send_json_line_nonblocking(&self, value: &serde_json::Value, timeout: Duration) -> bool {
        let Ok(mut payload) = serde_json::to_vec(value) else {
            return false;
        };
        payload.push(b'\n');
        let stdin = Arc::clone(&self.stdin);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let ok = stdin
                .lock()
                .ok()
                .is_some_and(|mut guard| guard.write_all(&payload).and_then(|_| guard.flush()).is_ok());
            let _ = tx.send(ok);
        });
        rx.recv_timeout(timeout).unwrap_or(false)
    }

    pub fn recv_line(&self, timeout: Duration) -> Result<String, RecvLineError> {
        match self.stdout.recv_timeout(timeout) {
            Ok(line) => {
                self.stdout_queued_bytes.fetch_sub(line.bytes, Ordering::AcqRel);
                line.value.map_err(RecvLineError::Disconnected)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RecvLineError::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(RecvLineError::Disconnected("ACP 进程已退出".to_string()))
            }
        }
    }

    pub fn try_recv_line(&self) -> Result<Option<String>, RecvLineError> {
        match self.stdout.try_recv() {
            Ok(line) => {
                self.stdout_queued_bytes.fetch_sub(line.bytes, Ordering::AcqRel);
                line.value.map(Some).map_err(RecvLineError::Disconnected)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(RecvLineError::Disconnected("ACP 进程已退出".to_string()))
            }
        }
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn process_id(&self) -> u32 {
        self.child.id()
    }

    pub fn take_stderr_text(&self) -> String {
        let bytes = self
            .stderr
            .lock()
            .map(|mut value| std::mem::take(&mut *value))
            .unwrap_or_default();
        String::from_utf8_lossy(&bytes).to_string()
    }

    pub fn terminate(&mut self) {
        terminate_process_tree(&mut self.child);
    }
}

impl Drop for InteractiveProcess {
    fn drop(&mut self) {
        if self.is_running() {
            self.terminate();
        }
    }
}

// fetch_update 在新版 Rust 里改名 try_update 并标记弃用；try_update 刚稳定，
// 旧版编译器没有，继续用 fetch_update。
#[allow(deprecated)]
pub fn spawn_interactive(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    env: &[(&str, &Path)],
) -> Result<InteractiveProcess, String> {
    let mut command = process_command(program, args);
    command
        .env("AI_CROSS_PEER", "1")
        .env("PYTHONUTF8", "1")
        .envs(env.iter().map(|(key, value)| (*key, *value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 {} 失败：{error}", program.display()))?;
    crate::process::assign_process_to_job(child.id());
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "打开 ACP stdin 失败".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "打开 ACP stdout 失败".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "打开 ACP stderr 失败".to_string())?;
    let (sender, receiver) = mpsc::channel();
    let stdout_queued_bytes = Arc::new(AtomicUsize::new(0));
    let queued_bytes = stdout_queued_bytes.clone();
    thread::spawn(move || {
        let mut marked_truncated = false;
        for line in BufReader::new(stdout).lines() {
            let item = line.map_err(|error| format!("读取 ACP stdout 失败：{error}"));
            let failed = item.is_err();
            let item_bytes = item.as_ref().map_or(0, |line| line.len() + 1);
            let reserved = queued_bytes.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current.saturating_add(item_bytes) <= MAX_INTERACTIVE_OUTPUT)
                    .then_some(current + item_bytes)
            }).is_ok();
            if reserved {
                marked_truncated = false;
                if sender.send(InteractiveLine { value: item, bytes: item_bytes }).is_err() {
                    queued_bytes.fetch_sub(item_bytes, Ordering::AcqRel);
                    break;
                }
            } else if !marked_truncated {
                marked_truncated = true;
                let marker = "[ACP stdout 已截断]".to_string();
                let marker_bytes = marker.len() + 1;
                if queued_bytes.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                    (current.saturating_add(marker_bytes) <= interactive_queue_limit(marker_bytes))
                        .then_some(current + marker_bytes)
                }).is_ok() && sender.send(InteractiveLine { value: Ok(marker), bytes: marker_bytes }).is_err() {
                    queued_bytes.fetch_sub(marker_bytes, Ordering::AcqRel);
                    break;
                }
            }
            if failed {
                break;
            }
        }
    });
    let stderr_bytes = std::sync::Arc::new(Mutex::new(Vec::new()));
    let stderr_target = stderr_bytes.clone();
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut chunk = [0_u8; 8192];
        loop {
            let Ok(read) = reader.read(&mut chunk) else {
                break;
            };
            if read == 0 {
                break;
            }
            if let Ok(mut target) = stderr_target.lock() {
                let remaining = MAX_PROCESS_OUTPUT.saturating_sub(target.len() as u64) as usize;
                target.extend_from_slice(&chunk[..read.min(remaining)]);
            }
        }
    });
    Ok(InteractiveProcess {
        child,
        stdin: Arc::new(Mutex::new(stdin)),
        stdout: receiver,
        stdout_queued_bytes,
        stderr: stderr_bytes,
    })
}

fn process_command(program: &Path, args: &[String]) -> Command {
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        // .cmd / .bat 交给标准库：它自己经 cmd.exe 启动并按批处理规则转义参数。
        // 以前手工拼 `cmd /d /s /c <程序> <参数>`，程序路径带空格（`C:\Program Files\nodejs\npm.cmd`、
        // 用户名带空格的 `%APPDATA%\npm\claude.cmd`）时 /s 剥掉引号，报「'C:\Program' 不是内部或外部命令」（09-18）。
        let mut command = Command::new(program);
        command.args(args);
        command.creation_flags(0x0800_0000);
        command
    };
    #[cfg(not(windows))]
    let command = {
        let mut command = Command::new(program);
        command.args(args);
        command
    };
    command
}

/// TASK-107：主子进程退出后等待 stdout/stderr 管道排空的上限，防止继承句柄的孙进程导致无限挂死。
pub const POST_EXIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct SpawnHook(Arc<dyn Fn(u32) + Send + Sync>);

impl SpawnHook {
    pub fn new<F>(f: F) -> Self
    where
        F: Fn(u32) + Send + Sync + 'static,
    {
        Self(Arc::new(f))
    }

    pub fn notify(&self, pid: u32) {
        (self.0)(pid);
    }
}

impl std::fmt::Debug for SpawnHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpawnHook(..)")
    }
}

#[derive(Debug)]
pub struct ProcessResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub truncated: bool,
    pub stdout_truncated: bool,
    pub timeout: Duration,
    pub idle_timed_out: bool,
    pub idle_timeout: Option<Duration>,
    /// TASK-107：主进程退出后 stdout/stderr 排空超过上限（通常由继承管道的孙进程持有）。
    pub drain_timed_out: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ProcessOptions {
    pub idle_timeout: Option<Duration>,
    pub stdout_skip: Option<fn(&[u8]) -> bool>,
    /// 只给这个子进程加的环境变量。
    pub env: Vec<(String, String)>,
    /// TASK-107：子进程 spawn 并绑进 Job 后立即回调（用于持久化子进程物理身份）。
    pub on_spawn: Option<SpawnHook>,
    /// TASK-107：进程退出后等待管道排空的上限；`None` 默认 `POST_EXIT_DRAIN_TIMEOUT`（2s）。
    pub drain_timeout: Option<Duration>,
}

pub fn timeout_message(result: &ProcessResult) -> String {
    if result.idle_timed_out {
        let seconds = result.idle_timeout.unwrap_or_default();
        format!("连续 {} 秒无输出", seconds.as_secs() + u64::from(seconds.subsec_nanos() > 0))
    } else {
        format!("执行超过 {} 秒", result.timeout.as_secs() + u64::from(result.timeout.subsec_nanos() > 0))
    }
}

pub fn pi_message_update_line(line: &[u8]) -> bool {
    let mut rest = line;
    let ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    while rest.first().is_some_and(|b| ws(*b)) { rest = &rest[1..]; }
    if rest.first() != Some(&b'{') { return false; }
    rest = &rest[1..];
    while rest.first().is_some_and(|b| ws(*b)) { rest = &rest[1..]; }
    if !rest.starts_with(b"\"type\"") { return false; }
    rest = &rest[6..];
    while rest.first().is_some_and(|b| ws(*b)) { rest = &rest[1..]; }
    if rest.first() != Some(&b':') { return false; }
    rest = &rest[1..];
    while rest.first().is_some_and(|b| ws(*b)) { rest = &rest[1..]; }
    rest.starts_with(b"\"message_update\"")
}

fn running_processes() -> &'static Mutex<HashMap<String, u32>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    RUNNING.get_or_init(|| Mutex::new(HashMap::new()))
}

#[allow(dead_code)]
pub fn run_process(
    program: &Path,
    args: &[String],
    input: Option<&str>,
    timeout: Duration,
    cwd: Option<&Path>,
) -> Result<ProcessResult, String> {
    run_process_with_options(program, args, input, timeout, cwd, None, ProcessOptions::default())
}

pub fn run_process_with_options(
    program: &Path,
    args: &[String],
    input: Option<&str>,
    timeout: Duration,
    cwd: Option<&Path>,
    activity: Option<ProcessActivity>,
    options: ProcessOptions,
) -> Result<ProcessResult, String> {
    run_process_registered_with_options(program, args, input, timeout, cwd, None, activity, options)
}

pub fn run_process_registered(
    program: &Path,
    args: &[String],
    input: Option<&str>,
    timeout: Duration,
    cwd: Option<&Path>,
    registry_key: Option<&str>,
) -> Result<ProcessResult, String> {
    run_process_registered_with_options(program, args, input, timeout, cwd, registry_key, None, ProcessOptions::default())
}

pub fn run_process_registered_with_options(
    program: &Path,
    args: &[String],
    input: Option<&str>,
    timeout: Duration,
    cwd: Option<&Path>,
    registry_key: Option<&str>,
    activity: Option<ProcessActivity>,
    options: ProcessOptions,
) -> Result<ProcessResult, String> {
    let mut command = process_command(program, args);
    command
        .env("AI_CROSS_PEER", "1")
        .env("PYTHONUTF8", "1")
        .envs(options.env.iter().map(|(key, value)| (key, value)))
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 {} 失败：{error}", program.display()))?;
    // 一次性派发与冒烟同样挂进 kill-on-close Job（TASK-42）：引擎被杀时，
    // 它正在等待的 CLI 子进程随之结束，不留继续扣额度的孤儿。孙进程按继承
    // 规则自动进入同一个 Job。非 Windows 无操作（保持现状，文档已注明）。
    assign_process_to_job(child.id());
    if let Some(hook) = &options.on_spawn {
        hook.notify(child.id());
    }
    if let Some(key) = registry_key {
        if let Ok(mut running) = running_processes().lock() {
            running.insert(key.to_string(), child.id());
        }
    }

    let deadline = Instant::now() + timeout;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "读取子进程 stdout 失败".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "读取子进程 stderr 失败".to_string())?;
    let last_output = Arc::new(Mutex::new(Instant::now()));
    let stdout_reader = bounded_reader(stdout, activity.clone(), last_output.clone(), options.stdout_skip);
    let stderr_reader = bounded_reader(stderr, activity, last_output.clone(), None);
    let stdin_writer = input.and_then(|input| {
        child.stdin.take().map(|mut stdin| {
            let input = input.as_bytes().to_vec();
            let (tx, rx) = mpsc::channel();
            let handle = thread::spawn(move || {
                let err = match stdin.write_all(&input) {
                    Err(error) if error.kind() != ErrorKind::BrokenPipe => Some(error),
                    _ => None,
                };
                let _ = tx.send(err);
            });
            (handle, rx)
        })
    });
    let mut timed_out = false;
    let mut idle_timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                let now = Instant::now();
                let total_timed_out = now >= deadline;
                let idle_elapsed = last_output.lock().map(|last| now.duration_since(*last)).unwrap_or_default();
                let idle_limit_reached = options.idle_timeout.is_some_and(|idle| idle_elapsed >= idle);
                if !total_timed_out && !idle_limit_reached {
                    thread::sleep(Duration::from_millis(25));
                    continue;
                }
                timed_out = true;
                idle_timed_out = !total_timed_out && idle_limit_reached;
                terminate_process_tree(&mut child);
                break None;
            }
            Err(error) => {
                terminate_process_tree(&mut child);
                remove_registered(registry_key);
                return Err(format!("等待子进程失败：{error}"));
            }
        }
    };
    remove_registered(registry_key);
    let drain_deadline = Instant::now() + options.drain_timeout.unwrap_or(POST_EXIT_DRAIN_TIMEOUT);
    let (stdout, stdout_truncated, stdout_drain_timed_out) =
        finish_bounded_reader(stdout_reader, drain_deadline);
    let (stderr, stderr_truncated, stderr_drain_timed_out) =
        finish_bounded_reader(stderr_reader, drain_deadline);
    let (stdin_error, stdin_drain_timed_out) = match stdin_writer {
        Some((handle, rx)) => {
            let rem = drain_deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(rem) {
                Ok(err) => {
                    let _ = handle.join();
                    (err, false)
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    drop(handle);
                    (None, true)
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = handle.join();
                    (None, false)
                }
            }
        }
        None => (None, false),
    };
    if let Some(error) = stdin_error {
        return Err(format!("写入子进程 stdin 失败：{error}"));
    }
    Ok(ProcessResult {
        code,
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        timed_out,
        truncated: stdout_truncated || stderr_truncated,
        stdout_truncated,
        timeout,
        idle_timed_out,
        idle_timeout: options.idle_timeout,
        drain_timed_out: stdout_drain_timed_out || stderr_drain_timed_out || stdin_drain_timed_out,
    })
}

fn remove_registered(key: Option<&str>) {
    if let (Some(key), Ok(mut running)) = (key, running_processes().lock()) {
        running.remove(key);
    }
}

pub fn cancel_registered(key: &str) -> bool {
    let pid = running_processes()
        .lock()
        .ok()
        .and_then(|running| running.get(key).copied());
    if let Some(pid) = pid {
        let _ = terminate_process_id(pid);
        true
    } else {
        false
    }
}

/// `--version` 探测超时：全量探测并行拉起全部 agent，Windows 冷启动或安全软件扫描下
/// 2 秒容易超时退化为「已检测」，进而把 agy 1.5.0+ 误判为旧版纯文本通道。
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// 跑 `<binary> <version_arg>` 取版本行；版本参数由支持清单给（TASK-61）。
#[allow(dead_code)]
pub fn version_with_arg(binary: &Path, version_arg: &str) -> Option<String> {
    let result = run_process(
        binary,
        &[version_arg.to_string()],
        None,
        VERSION_PROBE_TIMEOUT,
        None,
    )
    .ok()?;
    if result.timed_out {
        return None;
    }
    let output = if result.stdout.trim().is_empty() {
        result.stderr.as_str()
    } else {
        result.stdout.as_str()
    };
    output
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| {
            let mut value = line.trim().to_string();
            value.truncate(value.floor_char_boundary(120));
            value
        })
}

struct BoundedOutputState {
    output: Vec<u8>,
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    overflow: bool,
    line_prefix: Vec<u8>,
}

impl BoundedOutputState {
    fn new() -> Self {
        Self {
            output: Vec::new(),
            head: Vec::new(),
            tail: std::collections::VecDeque::new(),
            overflow: false,
            line_prefix: Vec::with_capacity(128),
        }
    }

    fn snapshot(&self) -> (Vec<u8>, bool) {
        let mut output = self.output.clone();
        let mut head = self.head.clone();
        let mut tail = self.tail.clone();
        let mut overflow = self.overflow;
        if !self.line_prefix.is_empty() {
            append_output(&self.line_prefix, &mut output, &mut head, &mut tail, &mut overflow);
        }
        if overflow {
            if let Some(index) = tail.iter().position(|b| *b == b'\n') {
                if index + 1 < tail.len() {
                    for _ in 0..=index {
                        tail.pop_front();
                    }
                }
            }
            head.extend(tail);
            (head, true)
        } else {
            (output, false)
        }
    }
}

type Reader = (
    thread::JoinHandle<()>,
    mpsc::Receiver<(Vec<u8>, bool)>,
    Arc<Mutex<BoundedOutputState>>,
);

fn bounded_reader<R: Read + Send + 'static>(
    mut reader: R,
    activity: Option<ProcessActivity>,
    last_output: Arc<Mutex<Instant>>,
    skip: Option<fn(&[u8]) -> bool>,
) -> Reader {
    let (sender, receiver) = mpsc::channel();
    let state = Arc::new(Mutex::new(BoundedOutputState::new()));
    let state_for_thread = Arc::clone(&state);
    let handle = thread::spawn(move || {
        let mut dropping = false;
        let mut decided_line = false;
        let mut chunk = [0_u8; 8192];
        loop {
            let Ok(read) = reader.read(&mut chunk) else { break };
            if read == 0 { break; }
            if let Ok(mut last) = last_output.lock() { *last = Instant::now(); }
            if let Some(activity) = &activity { activity.mark_output(); }
            if let Ok(mut guard) = state_for_thread.lock() {
                let BoundedOutputState {
                    output,
                    head,
                    tail,
                    overflow,
                    line_prefix,
                } = &mut *guard;
                for &byte in &chunk[..read] {
                    if dropping {
                        if byte == b'\n' { dropping = false; line_prefix.clear(); decided_line = false; }
                        continue;
                    }
                    if decided_line {
                        append_output(&[byte], output, head, tail, overflow);
                        if byte == b'\n' { decided_line = false; }
                        continue;
                    }
                    line_prefix.push(byte);
                    if byte == b'\n' || line_prefix.len() == 128 {
                        if skip.is_some_and(|filter| filter(line_prefix)) {
                            dropping = byte != b'\n';
                            line_prefix.clear();
                            continue;
                        }
                        append_output(line_prefix, output, head, tail, overflow);
                        line_prefix.clear();
                        decided_line = byte != b'\n';
                    }
                }
            }
        }
        let final_out = state_for_thread
            .lock()
            .map(|guard| guard.snapshot())
            .unwrap_or_default();
        let _ = sender.send(final_out);
    });
    (handle, receiver, state)
}

fn append_output(bytes: &[u8], output: &mut Vec<u8>, head: &mut Vec<u8>, tail: &mut std::collections::VecDeque<u8>, overflow: &mut bool) {
    const HEAD: usize = 1024 * 1024;
    const TAIL: usize = 3 * 1024 * 1024;
    if !*overflow {
        output.extend_from_slice(bytes);
        if output.len() <= MAX_PROCESS_OUTPUT as usize { return; }
        *overflow = true;
        head.extend_from_slice(&output[..HEAD]);
        if let Some(index) = head.iter().rposition(|b| *b == b'\n') { head.truncate(index + 1); }
        tail.extend(output[output.len().saturating_sub(TAIL)..].iter().copied());
        output.clear();
    } else {
        tail.extend(bytes.iter().copied());
    }
    while tail.len() > TAIL { tail.pop_front(); }
}

fn finish_bounded_reader(reader: Reader, deadline: Instant) -> (Vec<u8>, bool, bool) {
    let (handle, receiver, state) = reader;
    let remaining = deadline.saturating_duration_since(Instant::now());
    match receiver.recv_timeout(remaining) {
        Ok((output, truncated)) => {
            let _ = handle.join();
            (output, truncated, false)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let (output, truncated) = state
                .lock()
                .map(|guard| guard.snapshot())
                .unwrap_or_default();
            // 不阻塞在被孙进程占用的管道读线程上；返回已累积输出并标记 drain_timed_out。
            drop(handle);
            (output, truncated, true)
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let (output, truncated) = state
                .lock()
                .map(|guard| guard.snapshot())
                .unwrap_or_default();
            let _ = handle.join();
            (output, truncated, false)
        }
    }
}

/// TASK-107：子进程物理存活与身份核查结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildLiveness {
    /// 进程仍在运行，且启动时间与记录一致。
    Alive,
    /// 进程已退出，或 PID 已被不同启动时间的新进程复用。
    Dead,
    /// 无法确认进程身份（如缺少记录的启动时间、权限不足或系统接口不可用）；禁止误杀或自动重派。
    Unknown,
}

#[cfg(windows)]
fn windows_process_creation_time(handle: windows::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetProcessTimes;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    if ok.is_err() {
        return None;
    }
    Some(((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64)
}

/// 查询指定 PID 的启动时间标识（Windows 为 FILETIME 十进制串，Linux 为 `/proc/<pid>/stat` starttime，
/// macOS 为 `ps -o lstart=` 裁剪串）；查不到返回空串。
pub fn process_started_at_by_pid(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return String::new();
        };
        let started = windows_process_creation_time(handle)
            .map(|t| t.to_string())
            .unwrap_or_default();
        unsafe {
            let _ = CloseHandle(handle);
        }
        return started;
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return String::new();
        };
        let Some(after_comm) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
            return String::new();
        };
        let mut fields = after_comm.split_whitespace();
        let state = fields.next().unwrap_or("");
        // 僵尸/已死进程不再视为存活
        if matches!(state, "Z" | "X" | "x") {
            return String::new();
        }
        // stat 字段 3 已消耗，starttime 是字段 22（剩余第 18 项）。
        return fields.nth(18).unwrap_or("").to_string();
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let Ok(out) = Command::new("ps")
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            return String::new();
        };
        if !out.status.success() {
            return String::new();
        }
        return String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    #[cfg(all(not(windows), not(unix)))]
    {
        String::new()
    }
}

/// 查询指定 PID 的进程组 ID（Unix 返回 `getpgid`；Windows 无 POSIX pgid，返回 `None`）。
pub fn process_pgid(pid: u32) -> Option<u32> {
    #[cfg(unix)]
    {
        let pid = unix_pid(pid)?;
        let pgid = unsafe { libc::getpgid(pid) };
        (pgid > 0).then_some(pgid as u32)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// TASK-107：按 `(pid, recorded_started_at)` 严格核查子进程是否仍存活且身份一致。
pub fn verify_child_liveness(pid: u32, recorded_started_at: &str) -> ChildLiveness {
    if pid == 0 {
        return ChildLiveness::Dead;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, STILL_ACTIVE};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            Ok(h) => h,
            Err(err) => {
                // 仅在内核明确报进程不存在（ERROR_INVALID_PARAMETER）时判 Dead，其余权限/系统错误一律判 Unknown。
                if err.code() == ERROR_INVALID_PARAMETER.to_hresult() {
                    return ChildLiveness::Dead;
                }
                return ChildLiveness::Unknown;
            }
        };
        let mut exit_code = 0u32;
        let exit_query = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
        let creation = windows_process_creation_time(handle);
        unsafe {
            let _ = CloseHandle(handle);
        }
        if exit_query.is_err() {
            return ChildLiveness::Unknown;
        }
        if exit_code != STILL_ACTIVE.0 as u32 {
            return ChildLiveness::Dead;
        }
        if recorded_started_at.trim().is_empty() {
            return ChildLiveness::Unknown;
        }
        match creation {
            Some(c) if c.to_string() == recorded_started_at.trim() => ChildLiveness::Alive,
            Some(_) => ChildLiveness::Dead,
            None => ChildLiveness::Unknown,
        }
    }
    #[cfg(unix)]
    {
        let Some(up) = unix_pid(pid) else {
            return ChildLiveness::Dead;
        };
        let rc = unsafe { libc::kill(up, 0) };
        if rc != 0 {
            let errno = std::io::Error::last_os_error().raw_os_error();
            if errno == Some(libc::ESRCH) {
                return ChildLiveness::Dead;
            }
            if errno == Some(libc::EPERM) {
                return ChildLiveness::Unknown;
            }
        }
        if recorded_started_at.trim().is_empty() {
            return ChildLiveness::Unknown;
        }
        let current = process_started_at_by_pid(pid);
        if current.is_empty() {
            return ChildLiveness::Unknown;
        }
        if current == recorded_started_at.trim() {
            ChildLiveness::Alive
        } else {
            ChildLiveness::Dead
        }
    }
    #[cfg(all(not(windows), not(unix)))]
    {
        let _ = recorded_started_at;
        ChildLiveness::Unknown
    }
}

/// TASK-107：仅在物理身份二次核验确认为 `Alive` 时终止子进程；身份为 `Unknown` 时拒绝终止。
/// Windows 侧在同一进程句柄保持打开期间完成核验与终止，消除核验→终止之间的 PID 复用窗口。
pub fn terminate_verified_child(pid: u32, recorded_started_at: &str) -> Result<bool, String> {
    if pid == 0 {
        return Ok(false);
    }
    if recorded_started_at.trim().is_empty() {
        return Err(format!(
            "无法确认子进程 PID={pid} 的身份（缺少启动时间或权限不足），拒绝终止，请人工核对"
        ));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, STILL_ACTIVE};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_TERMINATE,
        };
        let handle = match unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, false, pid)
        } {
            Ok(h) => h,
            Err(err) => {
                if err.code() == ERROR_INVALID_PARAMETER.to_hresult() {
                    return Ok(false);
                }
                return Err(format!(
                    "无法确认子进程 PID={pid} 的身份（权限不足或系统拒绝打开句柄），拒绝终止，请人工核对"
                ));
            }
        };
        let mut exit_code = 0u32;
        let exit_ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) }.is_ok();
        let creation = windows_process_creation_time(handle);
        if !exit_ok {
            unsafe { let _ = CloseHandle(handle); }
            return Err(format!("无法读取子进程 PID={pid} 退出状态，拒绝终止"));
        }
        if exit_code != STILL_ACTIVE.0 as u32 {
            unsafe { let _ = CloseHandle(handle); }
            return Ok(false);
        }
        match creation {
            Some(c) if c.to_string() == recorded_started_at.trim() => {
                // 保持进程句柄打开，内核在 CloseHandle 前不会回收该 PID，安全结束整个进程树。
                let tree_ok = terminate_process_id(pid);
                if tree_ok {
                    unsafe { let _ = CloseHandle(handle); }
                    Ok(true)
                } else {
                    // 进程树终止失败时仅结束直接子进程仍可能残留孙进程，不可误报为完整终止。
                    let direct_ok = unsafe { TerminateProcess(handle, 1) }.is_ok();
                    unsafe { let _ = CloseHandle(handle); }
                    if direct_ok {
                        Err(format!(
                            "已终止直接子进程 PID={pid}，但进程树清理失败（可能仍有孙进程存活），请人工核对后再回滚"
                        ))
                    } else {
                        Err(format!("终止子进程 PID={pid} 失败，请手动检查"))
                    }
                }
            }
            Some(_) => {
                unsafe { let _ = CloseHandle(handle); }
                Ok(false)
            }
            None => {
                unsafe { let _ = CloseHandle(handle); }
                Err(format!(
                    "无法确认子进程 PID={pid} 的身份（读不到启动时间），拒绝终止，请人工核对"
                ))
            }
        }
    }
    #[cfg(not(windows))]
    {
        match verify_child_liveness(pid, recorded_started_at) {
            ChildLiveness::Alive => {
                if terminate_process_id(pid) {
                    Ok(true)
                } else {
                    Err(format!("终止子进程 PID={pid} 失败，请手动检查"))
                }
            }
            ChildLiveness::Dead => Ok(false),
            ChildLiveness::Unknown => Err(format!(
                "无法确认子进程 PID={pid} 的身份（缺少启动时间或权限不足），拒绝终止，请人工核对"
            )),
        }
    }
}

pub fn terminate_process_tree(child: &mut std::process::Child) {
    let _ = terminate_process_id(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

pub fn terminate_process_id(process_id: u32) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let process_id = process_id.to_string();
        return Command::new("taskkill.exe")
            .args(["/PID", &process_id, "/T", "/F"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
    }
    #[cfg(unix)]
    {
        // 与 taskkill /T 对应：先按 pgrep -P 逐层收集子孙进程，再从根往下逐个结束。
        // 收集与结束之间新拉起的孙进程、或已 setsid 脱离的进程收不到。
        let Some(root) = unix_pid(process_id) else {
            return false;
        };
        let descendants = unix_descendants(root);
        // SAFETY: kill receives positive process ids and a constant signal; it
        // does not dereference pointers.
        let root_killed = unsafe { libc::kill(root, libc::SIGKILL) == 0 };
        kill_pids(&descendants);
        return root_killed;
    }
    #[cfg(all(not(windows), not(unix)))]
    {
        let _ = process_id;
        false
    }
}

/// u32 pid 转成可交给 kill 的正数 pid_t；0 与超出 i32 正数范围的值返回 None，
/// 避免转成 0 或负数后 kill 作用到进程组或全部进程。
#[cfg(unix)]
pub(crate) fn unix_pid(process_id: u32) -> Option<i32> {
    i32::try_from(process_id).ok().filter(|pid| *pid > 0)
}

/// `root` 的全部子孙进程（不含 `root`），按离根由近到远排列。
#[cfg(unix)]
fn unix_descendants(root: i32) -> Vec<i32> {
    let mut tree = vec![root];
    let mut index = 0;
    while index < tree.len() {
        tree.extend(unix_child_pids(tree[index]));
        index += 1;
    }
    tree.split_off(1)
}

#[cfg(unix)]
fn kill_pids(pids: &[i32]) {
    for pid in pids {
        // SAFETY: 进程号来自 pgrep 且已过滤为正数，信号是常量。
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
}

// ── Unix：引擎收到结束信号时带走子孙进程 ────────────────────────────────
// 与 Windows 的 kill-on-close Job Object 对应，但只覆盖 SIGTERM、SIGHUP、
// SIGINT：引擎被 SIGKILL 或崩溃时，子孙进程仍会留下。处理函数只置标志位，
// 由一个线程每 100 ms 查一次；信号处理方式不随 exec 传给子进程。
#[cfg(unix)]
static TERMINATION_SIGNAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn record_termination_signal(signal: libc::c_int) {
    TERMINATION_SIGNAL.store(signal, Ordering::SeqCst);
}

/// 命令行子命令启动时调用一次（窗口进程不调用）。仅 Unix 生效。
pub(crate) fn kill_children_on_termination() {
    #[cfg(unix)]
    {
        let handler = record_termination_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            // SAFETY: 处理函数只写一个原子量，是异步信号安全的。
            unsafe { libc::signal(signal, handler) };
        }
        thread::spawn(|| loop {
            let signal = TERMINATION_SIGNAL.load(Ordering::SeqCst);
            if signal != 0 {
                if let Some(own) = unix_pid(std::process::id()) {
                    kill_pids(&unix_descendants(own));
                }
                // SAFETY: _exit 不运行析构与退出钩子，直接结束进程。
                unsafe { libc::_exit(128 + signal) };
            }
            thread::sleep(Duration::from_millis(100));
        });
    }
}

#[cfg(unix)]
fn unix_child_pids(parent: i32) -> Vec<i32> {
    // pgrep 没有匹配时退出码为 1，只看输出。
    Command::new("pgrep")
        .args(["-P", &parent.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.trim().parse::<i32>().ok())
                .filter(|pid| *pid > 0)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[cfg(windows)]
    const TEST_NEWLINE: &str = "\r\n";
    #[cfg(not(windows))]
    const TEST_NEWLINE: &str = "\n";

    #[cfg(windows)]
    #[test]
    fn cmd_script_under_a_path_with_spaces_runs_and_receives_arguments() {
        let dir = crate::paths::test_temp_dir().join(format!("aicross cmd {}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("echo args.cmd");
        std::fs::write(&script, "@echo off\r\necho [%~1] [%~2]\r\n").unwrap();
        let result = run_process(
            &script,
            &["hello world".to_string(), "--flag=a,b".to_string()],
            None,
            Duration::from_secs(20),
            None,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(result.code, Some(0), "stderr: {}", result.stderr);
        assert_eq!(result.stdout.trim(), "[hello world] [--flag=a,b]");
    }

    fn shell() -> (std::path::PathBuf, Vec<String>) {
        #[cfg(windows)]
        {
            (
                std::path::PathBuf::from("pwsh.exe"),
                vec!["-NoProfile".to_string(), "-Command".to_string()],
            )
        }
        #[cfg(not(windows))]
        {
            (std::path::PathBuf::from("/bin/sh"), vec!["-c".to_string()])
        }
    }

    /// 一次性派发路径（run_process → run_process_registered_with_options）
    /// spawn 后必须把子进程挂进 kill-on-close Job（TASK-42）：直启子进程再拉
    /// 一个孙子后退出，孙子靠继承留在同一个 Job 里。改回不挂 Job，这条就红。
    #[cfg(windows)]
    #[test]
    fn oneshot_grandchild_lands_in_the_kill_on_close_job() {
        let (program, mut args) = shell();
        args.push(
            "$p = Start-Process pwsh -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 15' -PassThru -WindowStyle Hidden; Write-Output $p.Id"
                .to_string(),
        );
        let result = run_process(&program, &args, None, Duration::from_secs(60), None)
            .expect("直启子进程");
        assert_eq!(result.code, Some(0), "stderr: {}", result.stderr);
        let pid: u32 = result
            .stdout
            .trim()
            .parse()
            .expect("孙子进程 pid 应打印到 stdout");
        assert!(
            windows_job::is_pid_in_job(pid),
            "孙子进程 {pid} 不在 kill-on-close Job 里"
        );
        terminate_process_id(pid);
    }

    #[test]
    fn run_process_times_out_and_terminates_the_child_tree() {
        let marker = crate::paths::test_temp_dir().join(format!("aicross-timeout-{}", Uuid::new_v4()));
        let (program, mut args) = shell();
        #[cfg(windows)]
        args.push(format!(
            "Start-Sleep -Milliseconds 2500; Set-Content -LiteralPath '{}' -Value done",
            marker.display()
        ));
        #[cfg(not(windows))]
        args.push(format!("sleep 3; printf done > '{}'", marker.display()));
        let result = run_process(&program, &args, None, Duration::from_millis(100), None)
            .expect("timeout result");
        assert!(result.timed_out);
        assert_eq!(timeout_message(&result), "执行超过 1 秒");
        thread::sleep(Duration::from_millis(3000));
        assert!(!marker.exists(), "timed-out process left a running child");
    }

    #[test]
    fn run_process_truncates_and_marks_output() {
        let (program, mut args) = shell();
        #[cfg(windows)]
        args.push(format!(
            "[Console]::Out.Write('x' * {})",
            MAX_PROCESS_OUTPUT + 128
        ));
        #[cfg(not(windows))]
        args.push(format!(
            "head -c {} /dev/zero | tr '\\0' x",
            MAX_PROCESS_OUTPUT + 128
        ));
        let result = run_process(&program, &args, None, Duration::from_secs(10), None)
            .expect("large output");
        assert_eq!(result.stdout.len(), MAX_PROCESS_OUTPUT as usize);
        assert!(result.truncated);
    }

    fn run_script_with_options(script: String, options: ProcessOptions) -> ProcessResult {
        let (program, mut args) = shell();
        args.push(script);
        run_process_registered_with_options(&program, &args, None, Duration::from_secs(15), None, None, None, options).unwrap()
    }

    #[test]
    fn line_filter_drops_matching_lines_and_keeps_others() {
        #[cfg(windows)]
        let script = "[Console]::Out.WriteLine('{\"type\":\"message_update\",\"delta\":1}'); [Console]::Out.WriteLine('keep')";
        #[cfg(not(windows))]
        let script = "printf '{\"type\":\"message_update\",\"delta\":1}\\nkeep\\n'";
        let result = run_script_with_options(
            script.into(),
            ProcessOptions { stdout_skip: Some(pi_message_update_line), ..Default::default() },
        );
        assert_eq!(result.stdout, format!("keep{TEST_NEWLINE}"));
        assert!(!result.truncated);
    }

    #[test]
    fn filtered_lines_do_not_count_toward_output_limit() {
        #[cfg(windows)]
        let script = format!("[Console]::Out.Write(('{{\"type\":\"message_update\",\"x\":\"' + ('x' * {}) + '\"}}' + [Environment]::NewLine + 'keep' + [Environment]::NewLine))", MAX_PROCESS_OUTPUT + 100);
        #[cfg(not(windows))]
        let script = format!("printf '{{\"type\":\"message_update\",\"x\":\"'; head -c {} /dev/zero | tr '\\0' x; printf '\"}}\\nkeep\\n'", MAX_PROCESS_OUTPUT + 100);
        let result = run_script_with_options(
            script,
            ProcessOptions { stdout_skip: Some(pi_message_update_line), ..Default::default() },
        );
        assert_eq!(result.stdout, format!("keep{TEST_NEWLINE}"));
        assert!(!result.truncated);
    }

    #[test]
    fn overlong_filtered_line_is_discarded_without_buffering() {
        #[cfg(windows)]
        let script = format!("[Console]::Out.Write(('{{\"type\":\"message_update\",\"x\":\"' + ('x' * {}) + '\"}}' + [Environment]::NewLine + 'keep' + [Environment]::NewLine))", MAX_PROCESS_OUTPUT * 3);
        #[cfg(not(windows))]
        let script = format!("printf '{{\"type\":\"message_update\",\"x\":\"'; head -c {} /dev/zero | tr '\\0' x; printf '\"}}\\nkeep\\n'", MAX_PROCESS_OUTPUT * 3);
        let result = run_script_with_options(
            script,
            ProcessOptions { stdout_skip: Some(pi_message_update_line), ..Default::default() },
        );
        assert_eq!(result.stdout, format!("keep{TEST_NEWLINE}"));
        assert!(!result.truncated);
    }

    #[test]
    fn oversized_output_keeps_head_and_tail_and_final_line() {
        let (program, mut args) = shell();
        #[cfg(windows)]
        args.push("[Console]::Out.Write((('head' + [Environment]::NewLine) * 250000) + ('MIDDLE-START' + [Environment]::NewLine) + ('x' * 6000000) + [Environment]::NewLine + ('FINAL-COMPLETE' + [Environment]::NewLine))".into());
        #[cfg(not(windows))]
        args.push("yes head | head -n 250000; printf 'MIDDLE-START\\n'; head -c 6000000 /dev/zero | tr '\\0' x; printf '\\nFINAL-COMPLETE\\n'".into());
        let result = run_process(&program, &args, None, Duration::from_secs(15), None).unwrap();
        assert!(result.truncated);
        assert!(result.stdout.starts_with(&format!("head{TEST_NEWLINE}")));
        assert!(result.stdout.contains(&format!("FINAL-COMPLETE{TEST_NEWLINE}")));
        assert!(!result.stdout.contains("MIDDLE-START"));
        assert!(result.stdout.len() <= MAX_PROCESS_OUTPUT as usize);
        assert!(result.stdout.ends_with(&format!("FINAL-COMPLETE{TEST_NEWLINE}")));
    }

    #[test]
    fn oversized_single_final_line_keeps_its_tail_when_it_ends_with_newline() {
        let (program, mut args) = shell();
        #[cfg(windows)]
        args.push(format!("[Console]::Out.Write((('head' + [Environment]::NewLine) * 200000) + ('x' * {}) + [Environment]::NewLine)", 3_500_000));
        #[cfg(not(windows))]
        args.push("yes head | head -n 200000; head -c 3500000 /dev/zero | tr '\\0' x; printf '\\n'".into());
        let result = run_process(&program, &args, None, Duration::from_secs(15), None).unwrap();
        assert!(result.truncated);
        assert!(result.stdout.ends_with(&format!("x{}", TEST_NEWLINE)));
        assert!(result.stdout.contains(&"x".repeat(64)));
    }

    #[test]
    fn oversized_multiline_output_has_no_blank_gap_between_head_and_tail() {
        let (program, mut args) = shell();
        #[cfg(windows)]
        args.push(format!("[Console]::Out.Write((('head' + [Environment]::NewLine) * 250000) + ('tail' + [Environment]::NewLine) + ('x' * {}))", MAX_PROCESS_OUTPUT));
        #[cfg(not(windows))]
        args.push(format!("yes head | head -n 250000; printf 'tail\\n'; head -c {} /dev/zero | tr '\\0' x", MAX_PROCESS_OUTPUT));
        let result = run_process(&program, &args, None, Duration::from_secs(15), None).unwrap();
        assert!(result.truncated);
        assert!(!result.stdout.contains(&format!("{TEST_NEWLINE}{TEST_NEWLINE}")));
    }

    #[test]
    fn idle_timeout_terminates_silent_process_and_marks_idle() {
        #[cfg(windows)]
        let script = "[Console]::Out.WriteLine('started'); Start-Sleep -Seconds 5";
        #[cfg(not(windows))]
        let script = "echo started; sleep 5";
        let result = run_script_with_options(
            script.into(),
            ProcessOptions { idle_timeout: Some(Duration::from_secs(1)), ..Default::default() },
        );
        assert!(result.timed_out);
        assert!(result.idle_timed_out);
        assert_eq!(timeout_message(&result), "连续 1 秒无输出");
        assert!(result.stdout.contains("started"));
    }

    #[test]
    fn continuous_output_does_not_trigger_idle_timeout() {
        let (program, mut args) = shell();
        #[cfg(windows)]
        args.push("while ($true) { [Console]::Out.WriteLine('tick'); Start-Sleep -Milliseconds 100 }".into());
        #[cfg(not(windows))]
        args.push("while true; do echo tick; sleep 0.1; done".into());
        let result = run_process_registered_with_options(
            &program, &args, None, Duration::from_secs(5), None, None, None,
            ProcessOptions { idle_timeout: Some(Duration::from_secs(2)), ..Default::default() },
        ).unwrap();
        assert!(result.timed_out);
        assert!(!result.idle_timed_out);
        assert!(result.stdout.lines().count() > 2);
    }

    #[test]
    fn pi_message_update_filter_matches_expected_prefix() {
        assert!(pi_message_update_line(b" {  \"type\"  :  \"message_update\",\"x\":1}"));
        assert!(pi_message_update_line(b"{\"type\":\"message_update\""));
        assert!(!pi_message_update_line(b"{\"type\":\"agent_settled\"}"));
        assert!(!pi_message_update_line(b"prefix {\"type\":\"message_update\"}"));
    }

    #[test]
    fn interactive_stdout_queue_recovers_after_oversized_unconsumed_line() {
        let Ok(python) = crate::channels::resolve_binary("python", None) else {
            eprintln!("跳过：PATH 中没有 python");
            return;
        };
        let args = vec!["-c".to_string(), format!("print('x'*{})\nprint('after')", MAX_INTERACTIVE_OUTPUT + 1024)];
        let mut process = spawn_interactive(&python, &args, None, &[]).unwrap();
        let first = process.recv_line(Duration::from_secs(5)).unwrap();
        assert_eq!(first, "[ACP stdout 已截断]");
        assert_eq!(process.recv_line(Duration::from_secs(2)).unwrap(), "after");
        process.terminate();
    }

    #[test]
    fn interactive_stdout_truncation_marker_is_delivered_at_full_queue_boundary() {
        let Ok(python) = crate::channels::resolve_binary("python", None) else {
            eprintln!("跳过：PATH 中没有 python");
            return;
        };
        let first_len = MAX_INTERACTIVE_OUTPUT - 17;
        let args = vec!["-c".to_string(), format!("import time\nprint('x'*{first_len})\nprint('y'*32)\ntime.sleep(1)")];
        let mut process = spawn_interactive(&python, &args, None, &[]).unwrap();
        let expected = first_len + 1 + "[ACP stdout 已截断]".len() + 1;
        let deadline = Instant::now() + Duration::from_secs(10);
        while process.queued_stdout_bytes() < expected && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(process.queued_stdout_bytes(), expected, "生产者应先处理完普通行与截断标记");
        assert_eq!(process.recv_line(Duration::from_secs(10)).unwrap().len(), first_len);
        assert_eq!(process.recv_line(Duration::from_secs(2)).unwrap(), "[ACP stdout 已截断]");
        assert_eq!(process.try_recv_line().unwrap(), None, "超限普通行不应入队");
        process.terminate();
    }

    #[test]
    fn oneshot_output_then_silent_two_seconds_reports_idle_from_last_output() {
        let Ok(python) = crate::channels::resolve_binary("python", None) else {
            eprintln!("跳过：PATH 中没有 python");
            return;
        };
        let activity = ProcessActivity::new();
        run_process_registered_with_options(
            &python, &["-c".into(), "import time; print('first', flush=True); time.sleep(2.1)".into()], None,
            Duration::from_secs(5), None, None, Some(activity.clone()), ProcessOptions::default(),
        ).unwrap();
        assert!(activity.snapshot().1 >= 2000);
    }

    #[test]
    fn oneshot_second_output_resets_idle_below_half_second() {
        let Ok(python) = crate::channels::resolve_binary("python", None) else {
            eprintln!("跳过：PATH 中没有 python");
            return;
        };
        let activity = ProcessActivity::new();
        run_process_registered_with_options(
            &python, &["-c".into(), "import time; print('first', flush=True); time.sleep(2.1); print('second', flush=True)".into()], None,
            Duration::from_secs(5), None, None, Some(activity.clone()), ProcessOptions::default(),
        ).unwrap();
        assert!(activity.snapshot().1 < 500);
    }

    #[test]
    fn r1_reset_attempt_clears_tool_counts_and_restarts_elapsed_only() {
        let activity = ProcessActivity::new();
        activity.record_tool_call("Read file");
        thread::sleep(Duration::from_millis(20));
        activity.reset_attempt();
        let (elapsed, idle, calls, repeated, last_tool) = activity.snapshot();
        assert!(elapsed < 100);
        assert!(idle >= 20, "重置尝试不应伪造新的子进程输出");
        assert_eq!((calls, repeated, last_tool), (0, 0, String::new()));
    }

    #[cfg(unix)]
    #[test]
    fn unix_pid_rejects_zero_and_out_of_range_values() {
        assert_eq!(unix_pid(0), None);
        assert_eq!(unix_pid(u32::MAX), None);
        assert_eq!(unix_pid(i32::MAX as u32 + 1), None);
        assert_eq!(unix_pid(42), Some(42));
    }

    /// 结束进程树：shell 拉起的后台 sleep（孙进程）随根进程一起结束。
    #[cfg(unix)]
    #[test]
    fn terminate_process_tree_kills_grandchildren_on_unix() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let root = unix_pid(child.id()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let grandchildren = loop {
            let found = unix_child_pids(root);
            if !found.is_empty() {
                break found;
            }
            assert!(Instant::now() < deadline, "sh 没有拉起 sleep");
            thread::sleep(Duration::from_millis(20));
        };
        terminate_process_tree(&mut child);
        let deadline = Instant::now() + Duration::from_secs(5);
        for pid in grandchildren {
            // 孙进程被结束后由 init 回收；kill(pid, 0) 失败即已不存在。
            while unsafe { libc::kill(pid, 0) } == 0 {
                assert!(Instant::now() < deadline, "孙进程 {pid} 仍在运行");
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// 只结束子孙进程：根进程留着，它拉起的后台 sleep 被结束。
    #[cfg(unix)]
    #[test]
    fn kill_pids_of_descendants_leaves_the_root_running() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & sleep 30 & wait; sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let root = unix_pid(child.id()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let descendants = loop {
            let found = unix_descendants(root);
            if found.len() == 2 {
                break found;
            }
            assert!(Instant::now() < deadline, "sh 没有拉起两个 sleep");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(!descendants.contains(&root));
        kill_pids(&descendants);
        let deadline = Instant::now() + Duration::from_secs(5);
        for pid in descendants {
            while unsafe { libc::kill(pid, 0) } == 0 {
                assert!(Instant::now() < deadline, "子进程 {pid} 仍在运行");
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(child.try_wait().unwrap().is_none(), "根进程不应被结束");
        terminate_process_tree(&mut child);
    }

    #[test]
    fn version_probe_timeout_leaves_headroom_for_parallel_cold_starts() {
        assert!(VERSION_PROBE_TIMEOUT >= Duration::from_secs(8));
    }

    #[test]
    fn task107_post_exit_drain_timeout_unblocks_and_preserves_stdout() {
        let Some(python) = crate::channels::resolve_binary("python", None).ok() else {
            return;
        };
        let spawned_pid = Arc::new(Mutex::new(None));
        let hook_pid = Arc::clone(&spawned_pid);
        let started = Instant::now();
        let script = "import subprocess, sys; print('before-exit-marker', flush=True); subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(4)'], close_fds=False); sys.exit(0)";
        let result = run_process_registered_with_options(
            &python,
            &["-c".to_string(), script.to_string()],
            None,
            Duration::from_secs(10),
            None,
            None,
            None,
            ProcessOptions {
                on_spawn: Some(SpawnHook::new(move |pid| {
                    *hook_pid.lock().unwrap() = Some(pid);
                })),
                drain_timeout: Some(Duration::from_millis(250)),
                ..ProcessOptions::default()
            },
        )
        .unwrap();
        let elapsed = started.elapsed();
        assert!(spawned_pid.lock().unwrap().is_some(), "on_spawn 回调未触发");
        assert!(result.drain_timed_out, "孙进程占用管道应触发 drain_timed_out");
        assert!(
            result.stdout.contains("before-exit-marker"),
            "drain 超时时不应丢失已读 stdout：{}",
            result.stdout
        );
        assert!(
            elapsed < Duration::from_secs(3),
            "drain 应在 250ms 附近返回而非卡住 4s（实际 {:?}）",
            elapsed
        );
    }

    #[test]
    fn task107_verify_child_liveness_distinguishes_alive_dead_and_unknown() {
        let pid = std::process::id();
        let started = process_started_at_by_pid(pid);
        if !started.is_empty() {
            assert_eq!(verify_child_liveness(pid, &started), ChildLiveness::Alive);
            assert_eq!(verify_child_liveness(pid, "wrong-start-time"), ChildLiveness::Dead);
        }
        // 缺少 started_at 时必须判定 Unknown，且 terminate_verified_child 必须拒绝误杀。
        assert_eq!(verify_child_liveness(pid, ""), ChildLiveness::Unknown);
        let err = terminate_verified_child(pid, "").unwrap_err();
        assert!(err.contains("拒绝终止"), "{err}");
        assert_eq!(verify_child_liveness(0, "123"), ChildLiveness::Dead);
    }
}
