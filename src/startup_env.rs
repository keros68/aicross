//! 窗口启动前整理进程环境。
//!
//! 从开始菜单、Dock 或桌面图标启动时，进程拿到的 PATH 往往比终端里少，
//! npm、pnpm、scoop、Homebrew 等装的 agent CLI 会被探测成「未安装」。
//! 这里在启动时补齐一次，之后探测与派发拉起的子进程都继承它。

/// 在 main() 一开始、尚未起任何线程时调用。
pub(crate) fn prepare() {
    #[cfg(target_os = "windows")]
    win::extend_path_from_registry();

    undo_sandbox_proxy();
    remember_proxy_env();
    let setting = crate::paths::aicross_root()
        .ok()
        .and_then(|root| std::fs::read(root.join("dispatch-settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value.get("dispatchProxy").and_then(|v| v.as_str()).map(str::to_string))
        .and_then(|value| normalize_dispatch_proxy(&value).ok())
        .unwrap_or_default();
    apply_dispatch_proxy(&setting);

    #[cfg(not(target_os = "windows"))]
    unix::adopt_login_shell_path();

    // 个别 Linux 显卡驱动与合成器组合下 WebKitGTK 在 Wayland 上白屏，
    // 设 AICROSS_FORCE_X11=1 改走 X11。
    #[cfg(target_os = "linux")]
    if std::env::var_os("GDK_BACKEND").is_none() && std::env::var_os("AICROSS_FORCE_X11").is_some() {
        // 单线程阶段，没有并发读环境变量的线程。
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

/// 宿主为命令注入的代理变量（Windows 不分大小写，两种写法都列上）。
const PROXY_VARS: [&str; 4] = ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"];
/// 宿主为命令注入的证书变量。Antigravity 1.5.25–1.5.30 的全部命令、以及 1.5.31+ 开启沙箱或命中
/// 插件凭据规则的命令会把它们指向 %TEMP%\proxy_cert_*.pem。
const CA_VARS: [&str; 9] = [
    "AWS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
    "NODE_EXTRA_CA_CERTS",
    "npm_config_cafile",
    "PIP_CERT",
    "REQUESTS_CA_BUNDLE",
    "SSL_CERT_FILE",
];
/// Antigravity（agy CLI / 桌面端）运行命令时注入的宿主标识变量。
/// agy 1.5.31 起非沙箱命令不再注入 proxy_cert_*.pem，但命令结束时仍会结束期间出现的所有后代进程。
const AGY_HOST_VARS: [&str; 4] = [
    "ANTIGRAVITY_AGENT",
    "ANTIGRAVITY_CONVERSATION_ID",
    "ANTIGRAVITY_TRAJECTORY_ID",
    "ANTIGRAVITY_LS_VERSION",
];

/// 值是否指向宿主生成的临时证书 proxy_cert_*.pem。
fn is_temp_proxy_cert(value: &str) -> bool {
    let name = value.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
    name.starts_with("proxy_cert_") && name.ends_with(".pem")
}

/// 值是否包含宿主生成的临时证书文件名（如 agy 1.6.1+ 注入的 GIT_CONFIG_PARAMETERS）。
fn mentions_temp_proxy_cert(value: &str) -> bool {
    value.to_ascii_lowercase().contains("proxy_cert_")
}

/// 是否处在会在命令结束时清退全部后代进程的宿主命令（Antigravity run_command）中。
fn is_reaping_host_env(
    current: impl Fn(&str) -> Option<String>,
    has_temp_proxy_cert: bool,
) -> bool {
    if has_temp_proxy_cert {
        return true;
    }
    AGY_HOST_VARS.iter().any(|name| {
        current(name).is_some_and(|value| {
            let trimmed = value.trim();
            !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
        })
    })
}

/// 值是否是本机回环地址上的代理。
fn is_loopback_proxy(value: &str) -> bool {
    let rest = value.trim().to_ascii_lowercase();
    let rest = rest.strip_prefix("http://").or_else(|| rest.strip_prefix("https://")).unwrap_or(&rest).to_string();
    rest.starts_with("127.0.0.1:") || rest.starts_with("localhost:") || rest.starts_with("[::1]:")
}

/// 识别宿主（目前是 Antigravity 的 run_command）注入的临时代理与临时证书，算出要改的变量。
///
/// 判据：至少一个证书变量指向 proxy_cert_*.pem。只有这时才动代理变量，且只动回环地址上、
/// 与用户原值不同的那个；用户自己的 127.0.0.1:7890 这类代理原样保留。`original` 给出用户
/// 原本的值（Windows 读注册表里的用户与系统环境变量），没有就删掉。返回（变量名，新值或 None）。
/// 上限：宿主换了证书文件名就认不出来，需要跟着改判据。
fn sandbox_proxy_fixes(
    current: impl Fn(&str) -> Option<String>,
    original: impl Fn(&str) -> Option<String>,
) -> Vec<(&'static str, Option<String>)> {
    if !CA_VARS.iter().any(|name| current(name).is_some_and(|v| is_temp_proxy_cert(&v))) {
        return Vec::new();
    }
    let mut fixes = Vec::new();
    for name in CA_VARS {
        if current(name).is_some_and(|v| is_temp_proxy_cert(&v)) {
            fixes.push((name, original(name).filter(|v| !is_temp_proxy_cert(v))));
        }
    }
    if current("GIT_CONFIG_PARAMETERS").is_some_and(|v| mentions_temp_proxy_cert(&v)) {
        fixes.push((
            "GIT_CONFIG_PARAMETERS",
            original("GIT_CONFIG_PARAMETERS").filter(|v| !mentions_temp_proxy_cert(v)),
        ));
    }
    for name in PROXY_VARS {
        let Some(value) = current(name) else { continue };
        let before = original(name);
        if is_loopback_proxy(&value) && before.as_deref() != Some(value.as_str()) {
            fixes.push((name, before));
        }
    }
    fixes
}

/// 后台引擎与它拉起的各家 CLI 不走宿主的临时代理：那个代理随宿主的命令结束而关闭，
/// 还会打断 wss 与部分 HTTPS 连接。只在识别出注入时才改代理与证书变量，其余情况不碰环境；
/// 后代进程清退标记则同时覆盖未注入临时证书的 Antigravity 会话（agy 1.5.31+）。
fn undo_sandbox_proxy() {
    let fixes = sandbox_proxy_fixes(|name| std::env::var(name).ok(), original_env);
    if is_reaping_host_env(|name| std::env::var(name).ok(), !fixes.is_empty()) {
        REAPING_HOST.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    for (name, value) in fixes {
        // 单线程阶段，没有并发读环境变量的线程。
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

/// 派发代理会改动的变量（Windows 不分大小写，大小写两套在 Windows 上是同一个变量）。
const DISPATCH_PROXY_VARS: [&str; 6] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"];

/// Windows 系统代理的状态。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SystemProxy {
    /// 手动代理开着，读得出 http 代理。
    On(String),
    /// 手动代理关着，也没有自动配置脚本：直连。
    Off,
    /// 用了自动配置脚本（PAC），或手动代理只配了 socks、或读不了：判断不了，环境变量不动。
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DispatchProxy {
    /// 跟随环境变量（默认）：不改。
    Env,
    /// 跟随系统代理。
    System(SystemProxy),
    /// 指定地址。
    Fixed(String),
}

/// 设置值的校验与规范化：空串、`system`，或代理地址（只写 `主机:端口` 时补 `http://`）。
pub(crate) fn normalize_dispatch_proxy(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("system") {
        return Ok(value.to_ascii_lowercase());
    }
    let with_scheme = if value.contains("://") { value.to_string() } else { format!("http://{value}") };
    let scheme_ok = ["http://", "https://", "socks5://", "socks5h://"]
        .iter()
        .any(|scheme| with_scheme.to_ascii_lowercase().starts_with(scheme));
    let rest = with_scheme.split_once("://").map(|(_, rest)| rest.trim_end_matches('/')).unwrap_or("");
    // 主机里有冒号的只认方括号写法的 IPv6（与面板、skill 的校验一致）
    let port_ok = rest.rsplit_once(':').is_some_and(|(host, port)| {
        let host_ok = if host.contains(':') {
            // 方括号里只认 IPv6 字符，与面板、skill 的正则一致
            host.strip_prefix('[').and_then(|inner| inner.strip_suffix(']')).is_some_and(|inner| {
                !inner.is_empty() && inner.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
            })
        } else {
            !host.is_empty() && !host.contains(['[', ']'])
        };
        host_ok && port.parse::<u16>().is_ok_and(|port| port > 0)
    });
    if !scheme_ok || !port_ok || rest.contains(char::is_whitespace) {
        return Err("dispatchProxy 只认空串、system，或「主机:端口」形式的代理地址（如 http://127.0.0.1:7891）".into());
    }
    Ok(with_scheme.trim_end_matches('/').to_string())
}

/// Windows 系统代理的 ProxyServer 值 → 代理地址：`主机:端口`，或 `http=…;https=…;socks=…`
/// 里优先取 https、其次 http；只有 socks 时返回 None。
fn parse_proxy_server(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let pick = if value.contains('=') {
        let entries: Vec<(String, String)> = value
            .split(';')
            .filter_map(|part| part.split_once('='))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        ["https", "http"]
            .iter()
            .find_map(|wanted| entries.iter().find(|(k, _)| k == wanted).map(|(_, v)| v.clone()))?
    } else {
        value.to_string()
    };
    normalize_dispatch_proxy(&pick).ok().filter(|v| !v.is_empty() && v != "system")
}

/// 三种派发代理各要怎样改变量：返回（变量名，新值或删除）。
fn dispatch_proxy_plan(mode: &DispatchProxy) -> Vec<(&'static str, Option<String>)> {
    let names: &[&'static str] = if cfg!(windows) { &DISPATCH_PROXY_VARS[..3] } else { &DISPATCH_PROXY_VARS };
    match mode {
        DispatchProxy::Env | DispatchProxy::System(SystemProxy::Unknown) => Vec::new(),
        DispatchProxy::System(SystemProxy::Off) => names.iter().map(|name| (*name, None)).collect(),
        // ALL_PROXY 去掉：留着的话，部分工具会改走旧代理
        DispatchProxy::System(SystemProxy::On(address)) | DispatchProxy::Fixed(address) => names
            .iter()
            .map(|name| (*name, (!name.eq_ignore_ascii_case("ALL_PROXY")).then(|| address.clone())))
            .collect(),
    }
}

/// 启动时（注入清理之后）的代理变量原值；切换派发代理时先还原再改。
static PROXY_SNAPSHOT: std::sync::OnceLock<Vec<(&'static str, Option<String>)>> = std::sync::OnceLock::new();
static FOLLOWS_ENV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn remember_proxy_env() {
    let _ = PROXY_SNAPSHOT.set(DISPATCH_PROXY_VARS.iter().map(|name| (*name, std::env::var(name).ok())).collect());
}

/// 当前派发代理是不是「跟随环境变量」（claude 盲审据此决定要不要带上它设置文件里的代理）。
pub(crate) fn follows_env() -> bool {
    FOLLOWS_ENV.load(std::sync::atomic::Ordering::Relaxed)
}

/// 按派发代理设置改本进程的代理变量；它拉起的子进程都继承。设置无效时按「跟随环境变量」。
/// 上限：窗口进程保存设置时在多线程下逐个改变量，恰在这几微秒里拉起的子进程可能拿到新旧
/// 混合的代理（只影响那一次，下一次拉起即一致）；要彻底消除需给所有子进程启动加同一把锁。
pub(crate) fn apply_dispatch_proxy(setting: &str) {
    let mode = match normalize_dispatch_proxy(setting).unwrap_or_default().as_str() {
        "" => DispatchProxy::Env,
        "system" => DispatchProxy::System(system_proxy()),
        address => DispatchProxy::Fixed(address.to_string()),
    };
    FOLLOWS_ENV.store(mode == DispatchProxy::Env, std::sync::atomic::Ordering::Relaxed);
    if let Some(snapshot) = PROXY_SNAPSHOT.get() {
        for (name, value) in snapshot {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
    for (name, value) in dispatch_proxy_plan(&mode) {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

/// Windows 系统代理的状态；其他系统读不了，按 Unknown（环境变量不动）。
fn system_proxy() -> SystemProxy {
    #[cfg(target_os = "windows")]
    {
        let (enabled, server, auto_config) = win::system_proxy();
        system_proxy_state(enabled, server.as_deref(), auto_config.as_deref())
    }
    #[cfg(not(target_os = "windows"))]
    {
        SystemProxy::Unknown
    }
}

/// 配了自动配置脚本（PAC）时 Windows 先按脚本走，手动代理只是后备：一律判断不了。
/// 两个值都读不到视为从没配过代理，按关着（直连）处理。
fn system_proxy_state(enabled: bool, server: Option<&str>, auto_config: Option<&str>) -> SystemProxy {
    if auto_config.is_some_and(|url| !url.trim().is_empty()) {
        return SystemProxy::Unknown;
    }
    if enabled {
        return server.and_then(parse_proxy_server).map_or(SystemProxy::Unknown, SystemProxy::On);
    }
    SystemProxy::Off
}

/// claude 盲审带 `--restricted` 时不读用户设置文件：从 `~/.claude/settings.json` 的 `env`
/// 里只取网络相关的几项，作为这个子进程的环境变量传入；其余内容不读、不传。
/// 只在「跟随环境变量」时取，选了另外两项以 aicross 的设置为准。
pub(crate) fn claude_settings_network_env() -> Vec<(String, String)> {
    if !follows_env() {
        return Vec::new();
    }
    let Some(home) = dirs::home_dir() else { return Vec::new() };
    let Ok(bytes) = std::fs::read(home.join(".claude").join("settings.json")) else { return Vec::new() };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    network_env_from_claude_settings(&value)
}

fn network_env_from_claude_settings(settings: &serde_json::Value) -> Vec<(String, String)> {
    const KEYS: [&str; 6] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE"];
    let Some(env) = settings.get("env").and_then(|env| env.as_object()) else { return Vec::new() };
    env.iter()
        .filter(|(key, _)| KEYS.iter().any(|wanted| wanted.eq_ignore_ascii_case(key)))
        .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_string())))
        .filter(|(_, value)| !value.trim().is_empty() && !is_temp_proxy_cert(value))
        .collect()
}

static REAPING_HOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 本进程是否从会在命令结束时结束全部后代进程的宿主命令里启动（Antigravity 的 run_command，
/// 无论是否注入了临时代理证书）。Windows 上据此改经 WMI 创建后台引擎。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn host_reaps_descendants() -> bool {
    REAPING_HOST.load(std::sync::atomic::Ordering::Relaxed)
}

/// 用户原本的环境变量值：Windows 先读用户级、再读系统级注册表；其他系统拿不到原值。
fn original_env(name: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        win::registry_env(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        None
    }
}

/// 把 `extra` 里 `current` 还没有的目录按顺序追加到末尾。比较时忽略大小写
/// 和结尾的 `\`；已有的条目原样保留，不删除、不调整顺序。
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn append_missing(current: &str, extra: &[String]) -> String {
    let key = |entry: &str| entry.trim().trim_end_matches('\\').to_lowercase();
    let mut seen: std::collections::HashSet<String> = current
        .split(';')
        .map(key)
        .filter(|entry| !entry.is_empty())
        .collect();
    let mut result = current.to_string();
    for dir in extra {
        let dir_key = key(dir);
        if dir_key.is_empty() || !seen.insert(dir_key) {
            continue;
        }
        if !result.is_empty() {
            result.push(';');
        }
        result.push_str(dir);
    }
    result
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::Path;

    use ::windows::core::{w, PCWSTR};
    use ::windows::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_SZ,
    };

    const INTERNET_SETTINGS: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");

    /// 当前用户的系统代理：是否开启、ProxyServer 原值、自动配置脚本地址。
    pub(super) fn system_proxy() -> (bool, Option<String>, Option<String>) {
        let mut enabled: u32 = 0;
        let mut bytes = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                INTERNET_SETTINGS,
                w!("ProxyEnable"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut enabled as *mut u32).cast()),
                Some(&mut bytes),
            )
        };
        let enabled = status.is_ok() && enabled != 0;
        (
            enabled,
            read_value(HKEY_CURRENT_USER, INTERNET_SETTINGS, w!("ProxyServer")),
            read_value(HKEY_CURRENT_USER, INTERNET_SETTINGS, w!("AutoConfigURL")),
        )
    }

    /// 注册表里系统与用户两级 Path 是新开命令行看到的 PATH。把其中存在、
    /// 而当前进程 PATH 缺的目录追加进来。
    pub(super) fn extend_path_from_registry() {
        let system = read_string(
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
        );
        let user = read_string(HKEY_CURRENT_USER, w!("Environment"));
        let dirs: Vec<String> = [system, user]
            .into_iter()
            .flatten()
            .flat_map(|value| value.split(';').map(str::trim).map(str::to_string).collect::<Vec<_>>())
            .filter(|dir| !dir.is_empty() && Path::new(dir).is_dir())
            .collect();
        if dirs.is_empty() {
            return;
        }
        let current = std::env::var("PATH").unwrap_or_default();
        let merged = super::append_missing(&current, &dirs);
        if merged != current {
            // 单线程阶段，没有并发读环境变量的线程。
            std::env::set_var("PATH", merged);
        }
    }

    /// 注册表里用户级、再系统级的环境变量值；都没有返回 None。
    pub(super) fn registry_env(name: &str) -> Option<String> {
        let value: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let value = PCWSTR(value.as_ptr());
        read_value(HKEY_CURRENT_USER, w!("Environment"), value)
            .or_else(|| {
                read_value(
                    HKEY_LOCAL_MACHINE,
                    w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
                    value,
                )
            })
            .filter(|v| !v.is_empty())
    }

    /// 读 `subkey` 下的 `Path` 值；REG_EXPAND_SZ 里的 %VAR% 由系统展开。
    fn read_string(root: HKEY, subkey: PCWSTR) -> Option<String> {
        read_value(root, subkey, w!("Path"))
    }

    fn read_value(root: HKEY, subkey: PCWSTR, name: PCWSTR) -> Option<String> {
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
        let mut buffer = vec![0u16; 4096];
        // 缓冲不够时系统回填所需字节数，按它扩一次再读；两次都失败就放弃。
        for _ in 0..2 {
            let mut bytes = (buffer.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(
                    root,
                    subkey,
                    name,
                    flags,
                    None,
                    Some(buffer.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            let units = bytes as usize / 2;
            if status.is_ok() {
                let text = &buffer[..units.min(buffer.len())];
                let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
                return Some(OsString::from_wide(&text[..end]).to_string_lossy().into_owned());
            }
            if units <= buffer.len() {
                return None;
            }
            buffer = vec![0u16; units];
        }
        None
    }
}

#[cfg(not(target_os = "windows"))]
mod unix {
    /// 让用户的登录 shell 跑一次 `env`，取输出里的 PATH 行替换进程 PATH。
    /// 交互加登录模式会读 .zprofile、.zshrc 等，与新开终端一致；shell 报错
    /// 或输出里没有像样的 PATH 时保持原值。
    pub(super) fn adopt_login_shell_path() {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        let Ok(output) = std::process::Command::new(&shell).args(["-l", "-i", "-c", "env"]).output() else {
            return;
        };
        if !output.status.success() {
            return;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(path) = text.lines().filter_map(|line| line.strip_prefix("PATH=")).last() {
            if path.contains(':') {
                // 单线程阶段，没有并发读环境变量的线程。
                std::env::set_var("PATH", path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        append_missing, dispatch_proxy_plan, is_reaping_host_env,
        network_env_from_claude_settings, normalize_dispatch_proxy, parse_proxy_server,
        sandbox_proxy_fixes, system_proxy_state, DispatchProxy, SystemProxy,
    };

    #[test]
    fn task96_dispatch_proxy_values_are_validated_and_normalized() {
        assert_eq!(normalize_dispatch_proxy(" ").unwrap(), "");
        assert_eq!(normalize_dispatch_proxy("System").unwrap(), "system");
        assert_eq!(normalize_dispatch_proxy("127.0.0.1:7891").unwrap(), "http://127.0.0.1:7891");
        assert_eq!(normalize_dispatch_proxy("socks5://localhost:1080/").unwrap(), "socks5://localhost:1080");
        assert_eq!(normalize_dispatch_proxy("http://[::1]:7891").unwrap(), "http://[::1]:7891");
        for bad in ["7891", "ftp://h:1", "http://h", "http://h:99999", "http://h :1", "http://::1:7891", "http://[not:ipv6]:7891"] {
            assert!(normalize_dispatch_proxy(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn task96_system_proxy_server_strings() {
        assert_eq!(parse_proxy_server("127.0.0.1:7890").as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(
            parse_proxy_server("http=127.0.0.1:7891;https=127.0.0.1:7892;socks=127.0.0.1:7893").as_deref(),
            Some("http://127.0.0.1:7892")
        );
        assert_eq!(parse_proxy_server("socks=127.0.0.1:7893"), None);
        assert_eq!(parse_proxy_server(""), None);
    }

    #[test]
    fn task96_plans_for_each_mode() {
        assert!(dispatch_proxy_plan(&DispatchProxy::Env).is_empty());
        let fixed = dispatch_proxy_plan(&DispatchProxy::Fixed("http://127.0.0.1:7891".into()));
        for (name, value) in &fixed {
            let want = (!name.eq_ignore_ascii_case("ALL_PROXY")).then_some("http://127.0.0.1:7891");
            assert_eq!(value.as_deref(), want, "{name}");
        }
        assert!(fixed.iter().any(|(name, _)| *name == "HTTPS_PROXY"));
        assert!(dispatch_proxy_plan(&DispatchProxy::System(SystemProxy::Unknown)).is_empty());
        assert_eq!(system_proxy_state(false, None, Some("http://pac/x.pac")), SystemProxy::Unknown);
        assert_eq!(system_proxy_state(true, Some("h:1"), Some("http://pac/x.pac")), SystemProxy::Unknown);
        assert_eq!(system_proxy_state(true, Some("socks=h:1"), None), SystemProxy::Unknown);
        assert_eq!(system_proxy_state(false, Some("h:1"), None), SystemProxy::Off);
        assert_eq!(system_proxy_state(true, Some("h:1"), None), SystemProxy::On("http://h:1".into()));
        let off = dispatch_proxy_plan(&DispatchProxy::System(SystemProxy::Off));
        assert!(off.iter().all(|(_, value)| value.is_none()));
        assert!(off.iter().any(|(name, _)| *name == "ALL_PROXY"));
    }

    #[test]
    fn task96_only_network_keys_are_taken_from_claude_settings() {
        let settings = serde_json::json!({"env": {
            "HTTPS_PROXY": "http://127.0.0.1:7891", "no_proxy": "localhost",
            "ANTHROPIC_AUTH_TOKEN": "secret", "OTEL_LOGS_EXPORTER": "otlp",
            "NODE_EXTRA_CA_CERTS": "C:\\Temp\\proxy_cert_1.pem", "SSL_CERT_FILE": ""
        }, "hooks": {}});
        let mut got = network_env_from_claude_settings(&settings);
        got.sort();
        assert_eq!(
            got,
            vec![
                ("HTTPS_PROXY".to_string(), "http://127.0.0.1:7891".to_string()),
                ("no_proxy".to_string(), "localhost".to_string()),
            ]
        );
        assert!(network_env_from_claude_settings(&serde_json::json!({})).is_empty());
    }
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn agy_injection_restores_user_values() {
        let cert = r"C:\Users\u\AppData\Local\Temp\proxy_cert_123.pem";
        let current = env(&[
            ("HTTP_PROXY", "http://127.0.0.1:53111"),
            ("HTTPS_PROXY", "http://127.0.0.1:53111"),
            ("NODE_EXTRA_CA_CERTS", cert),
            ("PIP_CERT", cert),
            ("ALL_PROXY", "http://127.0.0.1:7890"),
        ]);
        let original = env(&[("HTTP_PROXY", "http://127.0.0.1:7890"), ("HTTPS_PROXY", "http://127.0.0.1:7890")]);
        let fixes = sandbox_proxy_fixes(current, original);
        assert_eq!(
            fixes,
            vec![
                ("NODE_EXTRA_CA_CERTS", None),
                ("PIP_CERT", None),
                ("HTTP_PROXY", Some("http://127.0.0.1:7890".to_string())),
                ("HTTPS_PROXY", Some("http://127.0.0.1:7890".to_string())),
            ]
        );
    }

    #[test]
    fn no_temp_cert_means_no_change() {
        // 用户自己的回环代理与证书：没有 proxy_cert_*.pem 就一律不动
        let current = env(&[("HTTPS_PROXY", "http://127.0.0.1:7890"), ("SSL_CERT_FILE", r"D:\certs\corp.pem")]);
        assert!(sandbox_proxy_fixes(current, env(&[])).is_empty());
    }

    #[test]
    fn user_cert_value_is_restored_and_remote_proxy_kept() {
        let current = env(&[
            ("SSL_CERT_FILE", "/tmp/proxy_cert_9.pem"),
            ("https_proxy", "http://proxy.corp:8080"),
            ("http_proxy", "http://localhost:40001"),
        ]);
        let original = env(&[("SSL_CERT_FILE", "/etc/ssl/corp.pem")]);
        assert_eq!(
            sandbox_proxy_fixes(current, original),
            vec![("SSL_CERT_FILE", Some("/etc/ssl/corp.pem".to_string())), ("http_proxy", None)]
        );
    }

    #[test]
    fn agy_git_config_parameters_with_temp_cert_is_cleaned() {
        let cert = r"C:\Temp\proxy_cert_88.pem";
        let current = env(&[
            ("SSL_CERT_FILE", cert),
            ("GIT_CONFIG_PARAMETERS", "'http.sslCAInfo=C:\\Temp\\proxy_cert_88.pem'"),
        ]);
        assert_eq!(
            sandbox_proxy_fixes(current, env(&[])),
            vec![("SSL_CERT_FILE", None), ("GIT_CONFIG_PARAMETERS", None)]
        );
    }

    #[test]
    fn reaping_host_detected_from_antigravity_env_without_temp_cert() {
        assert!(is_reaping_host_env(env(&[("ANTIGRAVITY_AGENT", "1")]), false));
        assert!(is_reaping_host_env(env(&[("ANTIGRAVITY_CONVERSATION_ID", "conv-1")]), false));
        assert!(is_reaping_host_env(env(&[("ANTIGRAVITY_TRAJECTORY_ID", "traj-1")]), false));
        assert!(is_reaping_host_env(env(&[("ANTIGRAVITY_LS_VERSION", "cli-1.6.4")]), false));
        assert!(is_reaping_host_env(env(&[]), true));
        assert!(!is_reaping_host_env(env(&[]), false));
        assert!(!is_reaping_host_env(env(&[("ANTIGRAVITY_AGENT", "0")]), false));
        assert!(!is_reaping_host_env(env(&[("ANTIGRAVITY_AGENT", "false")]), false));
        assert!(!is_reaping_host_env(env(&[("ANTIGRAVITY_AGENT", "  ")]), false));
    }

    fn dirs(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn appends_only_missing_dirs_in_order() {
        assert_eq!(
            append_missing(r"C:\Windows;C:\Tools\", &dirs(&[r"c:\tools", r"D:\npm", r"D:\npm\", r"E:\bin"])),
            r"C:\Windows;C:\Tools\;D:\npm;E:\bin"
        );
    }

    #[test]
    fn empty_inputs() {
        assert_eq!(append_missing("", &dirs(&[r"D:\npm"])), r"D:\npm");
        assert_eq!(append_missing(r"C:\Windows", &[]), r"C:\Windows");
        assert_eq!(append_missing(r"C:\Windows;", &dirs(&["", "  "])), r"C:\Windows;");
    }
}
