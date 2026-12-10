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
/// 宿主为命令注入的证书变量。Antigravity 1.5.25–1.5.27 的 run_command 会把它们全部
/// 指向 %TEMP%\proxy_cert_*.pem（2026-12-10 实测清单）。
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

/// 值是否指向宿主生成的临时证书 proxy_cert_*.pem。
fn is_temp_proxy_cert(value: &str) -> bool {
    let name = value.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
    name.starts_with("proxy_cert_") && name.ends_with(".pem")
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
/// 还会打断 wss 与部分 HTTPS 连接。只在识别出注入时才改，其余情况不碰环境。
fn undo_sandbox_proxy() {
    let fixes = sandbox_proxy_fixes(|name| std::env::var(name).ok(), original_env);
    if !fixes.is_empty() {
        SANDBOXED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    for (name, value) in fixes {
        // 单线程阶段，没有并发读环境变量的线程。
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

static SANDBOXED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 本进程是否从会注入临时代理的宿主命令里启动（目前只认出 Antigravity 的 run_command）。
/// 这类宿主在命令结束时还会结束期间出现的所有后代进程，后台引擎要换一种方式创建。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn host_reaps_descendants() -> bool {
    SANDBOXED.load(std::sync::atomic::Ordering::Relaxed)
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
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    };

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
    use super::{append_missing, sandbox_proxy_fixes};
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
