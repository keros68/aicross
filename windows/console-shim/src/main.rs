//! aicross 的 Windows 控制台入口，安装为 `aicross.com`，与 `aicross.exe` 放在同一目录。
//!
//! `aicross.exe` 是窗口程序（windows 子系统）。PowerShell 直接运行窗口程序时，只要不接管道
//! 就不等它结束、不设退出码、也拿不到输出。查找命令时 `.com` 排在 `.exe` 前面，所以在
//! PowerShell 或 cmd 里敲 `aicross` 会先找到这个控制台程序，由它运行同目录的 `aicross.exe`，
//! 继承标准输入输出，等它结束并带回退出码。
//!
//! 不带参数时 `aicross.exe` 打开窗口，不等；`open` 在窗口没开时自己成为窗口进程，最多等
//! 3 秒（参数错、找不到 run 等会在这之前退出并带回提示）。这两种情况不把标准输出交给
//! 窗口进程：它会一直占着调用方的管道，`aicross open … | Out-String` 就会等到窗口关闭。

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// 等待方式：一直等到结束、最多等一会、不等。
#[derive(Debug, PartialEq, Eq)]
enum Wait {
    Exit,
    Brief(Duration),
    None,
}

fn wait_mode(args: &[String]) -> Wait {
    match args.first().map(String::as_str) {
        None => Wait::None,
        Some("open") => Wait::Brief(Duration::from_secs(3)),
        Some(_) => Wait::Exit,
    }
}

fn target() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|error| format!("找不到 aicross 安装目录：{error}"))?;
    let dir = me.parent().ok_or("找不到 aicross 安装目录")?;
    let exe = dir.join("aicross.exe");
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!("找不到 {}", exe.display()))
    }
}

fn exit_code(code: Option<i32>) -> ExitCode {
    // 退出码超出 0–255 时（如进程被结束）按 1 处理。
    ExitCode::from(code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = match target() {
        Ok(exe) => exe,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(3);
        }
    };
    let mode = wait_mode(&args);
    let mut command = Command::new(&exe);
    command.args(&args);
    if mode != Wait::Exit {
        // 可能成为窗口进程：不继承调用方的输入输出；错误提示经管道接回来转述。
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("无法启动 {}：{error}", exe.display());
            return ExitCode::from(3);
        }
    };
    match mode {
        Wait::None => ExitCode::SUCCESS,
        Wait::Exit => match child.wait() {
            Ok(status) => exit_code(status.code()),
            Err(error) => {
                eprintln!("等待 aicross 结束失败：{error}");
                ExitCode::from(1)
            }
        },
        Wait::Brief(limit) => {
            let start = Instant::now();
            while start.elapsed() < limit {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let mut message = String::new();
                        if let Some(mut err) = child.stderr.take() {
                            let _ = err.read_to_string(&mut message);
                        }
                        eprint!("{message}");
                        return exit_code(status.code());
                    }
                    Ok(None) => sleep(Duration::from_millis(50)),
                    Err(_) => break,
                }
            }
            // 还在运行：已成为窗口进程。
            ExitCode::SUCCESS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn waits_for_subcommands_but_not_for_the_window() {
        assert_eq!(wait_mode(&args(&[])), Wait::None);
        assert_eq!(wait_mode(&args(&["open", "run-1"])), Wait::Brief(Duration::from_secs(3)));
        assert_eq!(wait_mode(&args(&["dispatch", "--host", "codex"])), Wait::Exit);
        assert_eq!(wait_mode(&args(&["config", "show"])), Wait::Exit);
    }

    #[test]
    fn exit_codes_outside_a_byte_become_one() {
        assert_eq!(exit_code(Some(4)), ExitCode::from(4));
        assert_eq!(exit_code(Some(-1)), ExitCode::from(1));
        assert_eq!(exit_code(None), ExitCode::from(1));
    }
}
