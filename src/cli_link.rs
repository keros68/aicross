//! macOS 上的 `aicross` 命令：安装包不改 PATH，宿主里的 skill 要靠 PATH 找到引擎，
//! 这里把 `~/.local/bin/aicross` 链接到 .app 里的可执行文件。Windows 由安装器写
//! PATH，Linux 没有安装包，两者都不需要。只在可执行文件位于 `.app/Contents/MacOS/`
//! 时才算需要，开发构建（target/debug）不链接。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// 常见的 PATH 目录里已有、且指向本程序的 `aicross`；按先后取第一个。
fn linked_path(home: &Path, exe: &Path) -> Option<PathBuf> {
    let target = exe.canonicalize().ok()?;
    candidates(home)
        .into_iter()
        .find(|path| path.canonicalize().ok().as_deref() == Some(target.as_path()))
}

fn candidates(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local").join("bin").join("aicross"),
        PathBuf::from("/opt/homebrew/bin/aicross"),
        PathBuf::from("/usr/local/bin/aicross"),
    ]
}

fn link_target(home: &Path) -> PathBuf {
    home.join(".local").join("bin").join("aicross")
}

fn in_app_bundle(exe: &Path) -> bool {
    let text = exe.to_string_lossy();
    text.contains(".app/Contents/MacOS/")
}

fn dir_on_path(dir: &Path, path_var: &str) -> bool {
    std::env::split_paths(path_var).any(|entry| entry == dir)
}

/// `{ needed, linked, target, onPath }`：needed 为 false 时其余字段只作参考。
/// linked 是已指向本程序的路径（没有为 null）；onPath 表示 `~/.local/bin` 在 PATH 上。
pub(crate) fn status_at(home: &Path, exe: &Path, macos: bool, path_var: &str) -> Value {
    let target = link_target(home);
    let needed = macos && in_app_bundle(exe);
    let linked = needed.then(|| linked_path(home, exe)).flatten();
    json!({
        "needed": needed,
        "linked": linked.map(|path| path.to_string_lossy().into_owned()),
        "target": target.to_string_lossy(),
        "onPath": target.parent().is_some_and(|dir| dir_on_path(dir, path_var)),
    })
}

/// 建立或修复 `~/.local/bin/aicross` 链接。已有同名普通文件或目录时不覆盖、报错；
/// 旧链接（指向别处或失效）在同目录原子替换。
pub(crate) fn install_at(home: &Path, exe: &Path) -> Result<(), String> {
    let target = link_target(home);
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if !meta.file_type().is_symlink() {
            return Err(format!("{} 已有同名文件，未覆盖", target.display()));
        }
    }
    let dir = target.parent().ok_or("链接目录无效")?;
    std::fs::create_dir_all(dir).map_err(|error| format!("创建 {} 失败：{error}", dir.display()))?;
    let temp = dir.join(format!(".aicross-link-{}", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    symlink(exe, &temp).map_err(|error| format!("创建链接失败：{error}"))?;
    std::fs::rename(&temp, &target).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("写入 {} 失败：{error}", target.display())
    })
}

#[cfg(unix)]
fn symlink(source: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, link)
}

#[cfg(not(unix))]
fn symlink(_source: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "仅 macOS 需要"))
}

pub(crate) fn status() -> Result<Value, String> {
    let home = dirs_home()?;
    let exe = std::env::current_exe().map_err(|error| format!("读不到程序路径：{error}"))?;
    let path_var = std::env::var("PATH").unwrap_or_default();
    Ok(status_at(&home, &exe, cfg!(target_os = "macos"), &path_var))
}

pub(crate) fn install() -> Result<Value, String> {
    let home = dirs_home()?;
    let exe = std::env::current_exe().map_err(|error| format!("读不到程序路径：{error}"))?;
    if !(cfg!(target_os = "macos") && in_app_bundle(&exe)) {
        return Err("只有 macOS 安装版需要接入命令行".into());
    }
    install_at(&home, &exe)?;
    status()
}

fn dirs_home() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "读不到用户目录".to_string())
}

#[cfg(all(test, not(target_os = "macos")))]
mod non_macos_tests {
    use super::*;

    #[test]
    fn status_is_not_needed_outside_macos() {
        let value = status().unwrap();
        assert_eq!(value["needed"], false);
        assert!(value["linked"].is_null());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aicross-cli-link-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_app(home: &Path) -> PathBuf {
        let exe = home.join("aicross.app/Contents/MacOS/aicross");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        exe
    }

    #[test]
    fn links_once_and_repairs_stale_link() {
        let home = temp_home("link");
        let exe = fake_app(&home);
        let path_var = format!("/usr/bin:{}", home.join(".local/bin").display());
        let before = status_at(&home, &exe, true, &path_var);
        assert_eq!(before["needed"], true);
        assert!(before["linked"].is_null());
        assert_eq!(before["onPath"], true);

        // 旧链接指向别处：替换。
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(home.join("gone"), home.join(".local/bin/aicross")).unwrap();
        install_at(&home, &exe).unwrap();
        let after = status_at(&home, &exe, true, "/usr/bin");
        assert_eq!(after["linked"], home.join(".local/bin/aicross").to_string_lossy().as_ref());
        assert_eq!(after["onPath"], false);
        // 再装一次不出错。
        install_at(&home, &exe).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn refuses_to_overwrite_regular_file_and_skips_dev_builds() {
        let home = temp_home("file");
        let exe = fake_app(&home);
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::write(home.join(".local/bin/aicross"), "mine").unwrap();
        assert!(install_at(&home, &exe).unwrap_err().contains("未覆盖"));
        assert_eq!(std::fs::read_to_string(home.join(".local/bin/aicross")).unwrap(), "mine");

        let dev = home.join("target/debug/aicross");
        assert_eq!(status_at(&home, &dev, true, "")["needed"], false);
        assert_eq!(status_at(&home, &exe, false, "")["needed"], false);
        std::fs::remove_dir_all(home).unwrap();
    }
}
