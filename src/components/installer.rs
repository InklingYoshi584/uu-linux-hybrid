use std::{
    fs, io,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use super::{Scratch, UpdateStage, WorkDirs, copy_components, invalid};
use crate::config;

const WINDOWS_DOWNLOAD: &str = "https://adl.netease.com/d/g/uu/c/gw?type=pc";

pub(super) struct Release {
    pub build: i32,
    url: String,
}

impl Release {
    pub fn discover(cache: &Path, cancelled: &AtomicBool) -> io::Result<Self> {
        let scratch = Scratch::new(cache, "release")?;
        let page = scratch.0.join("download.html");
        fetch(WINDOWS_DOWNLOAD, &page, "1048576", cancelled)?;
        Self::from_page(&fs::read_to_string(page)?)
    }

    fn from_page(page: &str) -> io::Result<Self> {
        let pattern = regex::Regex::new(
            r#"(?m)^[ \t]*var pc_link = "(https://uu\.gdl\.netease\.com/([0-9]+)/UU-[0-9.]+\.exe(?:\?[^" \t\r\n]*)?)";"#,
        ).expect("official installer link pattern");
        let mut matches = pattern.captures_iter(page);
        let link = matches
            .next()
            .ok_or_else(|| invalid("官网分发页缺少 Windows 安装包地址"))?;
        if matches.next().is_some() {
            return Err(invalid("官网分发页含多个 Windows 安装包地址"));
        }
        let build = link[2]
            .parse::<i32>()
            .ok()
            .filter(|build| *build > 0)
            .ok_or_else(|| invalid("官网安装包构建号无效"))?;
        Ok(Self {
            build,
            url: link[1].to_owned(),
        })
    }

    pub fn extract(
        &self,
        destination: &Path,
        work: &WorkDirs,
        stage: impl Fn(UpdateStage),
        cancelled: &AtomicBool,
    ) -> io::Result<()> {
        let settings = config::get()?;
        stage(UpdateStage::Download);
        let cache = Scratch::new(&work.cache, "download")?;
        let package = cache.0.join("setup.exe");
        fetch(&self.url, &package, "300000000", cancelled)?;
        check_pe(&package)?;

        stage(UpdateStage::Install);
        let staging = Scratch::new(&work.temp, "install")?;
        let prefix = staging.0.join("prefix");
        let mut command = Command::new("timeout");
        command
            .args([
                "-k",
                "5s",
                "120s",
                "unshare",
                "--map-current-user",
                "--net",
                "--",
                "sh",
                "-c",
            ])
            .arg(
                r#"
                cleanup() {
                    "$2" -k 2>/dev/null || :
                    timeout 5s "$2" -w >/dev/null 2>&1 || :
                }
                trap cleanup EXIT
                trap 'exit 143' TERM
                trap 'exit 130' INT
                "$1" "$3" /silent /install_path 'C:\UUInstall'
            "#,
            )
            .arg("uu-installer")
            .arg(&settings.wine)
            .arg(&settings.wineserver)
            .arg(&package)
            .env("WINESERVER", &settings.wineserver)
            .env("WINEPREFIX", &prefix)
            .env("WINEARCH", "win32")
            .env("WINEDLLOVERRIDES", "mscoree,mshtml=;winemenubuilder.exe=d")
            .env("WINEDEBUG", "-all")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = run(&mut command, cancelled)
            .map_err(|error| io::Error::other(format!("无法启动隔离安装器（{error}）")))?;
        // 5263 returns 9 even after installing the complete payload. Activation
        // additionally requires the matching build directory and both offline probes.
        if !matches!(status.code(), Some(0 | 9)) {
            return Err(io::Error::other(format!("Wine 安装器退出异常（{status}）")));
        }
        let installed = prefix
            .join("drive_c/UUInstall")
            .join(self.build.to_string());
        check_pe(&installed.join("uu.exe"))?;
        if !installed.join("cache.data").is_file() {
            return Err(invalid("安装包缺少对应构建的游戏目录"));
        }
        copy_components(&installed, destination)
    }
}

fn check_pe(path: &Path) -> io::Result<()> {
    let result = Command::new("timeout")
        .args(["15s", "7z", "l", "-tPE"])
        .arg(path)
        .output()?;
    if !result.status.success()
        || !String::from_utf8_lossy(&result.stdout).lines().any(|line| {
            line.strip_prefix("FileVersion: ").is_some_and(|version| {
                !version.is_empty()
                    && version
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'.')
            })
        })
    {
        return Err(invalid("无法从安装产物读取 PE 版本资源"));
    }
    Ok(())
}

fn fetch(url: &str, output: &Path, max_size: &str, cancelled: &AtomicBool) -> io::Result<()> {
    let mut command = Command::new("curl");
    command
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--proto",
            "=https",
            "--max-time",
            "150",
            "--max-filesize",
            max_size,
            "--output",
        ])
        .arg(output)
        .arg(url);
    let result = run(&mut command, cancelled)?;
    if result.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "下载官方分发信息或安装包失败（{result}）"
        )))
    }
}

pub(super) fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "服务停止，组件更新已取消",
        ))
    } else {
        Ok(())
    }
}

// run each installer stage in its own process group, including the Wine cleanup trap.
pub(crate) fn run(command: &mut Command, cancelled: &AtomicBool) -> io::Result<ExitStatus> {
    check_cancelled(cancelled)?;
    let mut child = command.process_group(0).spawn()?;
    let group = -(child.id() as libc::pid_t);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if let Err(error) = check_cancelled(cancelled) {
            unsafe {
                libc::kill(group, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline {
                if child.try_wait()?.is_some() {
                    // timeout may exit before the installation shell finishes its trap.
                    if unsafe { libc::kill(group, 0) } < 0 {
                        return Err(error);
                    }
                }
                thread::sleep(Duration::from_millis(50));
            }
            unsafe {
                libc::kill(group, libc::SIGKILL);
            }
            child.wait()?;
            return Err(error);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_windows_build_link_for_the_expected_cdn() {
        let page = r#"var pc_link = "https://uu.gdl.netease.com/5263/UU-6.25.5.exe?type=pc";"#;
        assert_eq!(Release::from_page(page).unwrap().build, 5263);
        assert!(Release::from_page(&format!("{page}\n{page}")).is_err());
        assert!(Release::from_page(&page.replace("uu.gdl.netease.com", "example.org")).is_err());
    }
}
