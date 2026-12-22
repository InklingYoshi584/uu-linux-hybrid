use crate::components::{Scratch, run_update_command};
use std::{
    fs, io,
    path::Path,
    process::{Command, Stdio},
    sync::{Mutex, atomic::AtomicBool},
};

const PROBE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/capture.exe"));
const SHIM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/libuu-pcap.so"));
const WORKER_MODE: &str = "UU_ROUTE_PCAP_COPY";
static VERIFIED: Mutex<Option<Mode>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Native,
    Copy,
}

impl Mode {
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Native => "实时捕获通过（Wine 默认路径）",
            Self::Copy => "实时捕获通过（WoW64 高地址复制）",
        }
    }
}

pub(crate) fn reset() {
    *VERIFIED.lock().unwrap() = None;
}

pub(crate) fn preflight() -> io::Result<Mode> {
    detect(&AtomicBool::new(false))
}

pub(crate) fn prepare_worker(command: &mut Command, mode: Mode) {
    command.env(WORKER_MODE, if mode == Mode::Copy { "1" } else { "0" });
}

pub(super) fn configure_engine(command: &mut Command, dir: &Path) -> io::Result<()> {
    if std::env::var_os(WORKER_MODE).as_deref() == Some("1".as_ref()) {
        command.env("LD_PRELOAD", library(dir)?);
    }
    Ok(())
}

fn library(dir: &Path) -> io::Result<std::path::PathBuf> {
    let path = dir.canonicalize()?.join("libuu-pcap.so");
    if path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .any(|b| b.is_ascii_whitespace() || matches!(b, b':' | b'$'))
    {
        return Err(io::Error::other(
            "WoW64 捕获兼容库路径不能包含空白、冒号或美元符号",
        ));
    }
    fs::write(&path, SHIM)?;
    Ok(path)
}

pub(crate) fn detect(cancel: &AtomicBool) -> io::Result<Mode> {
    let mut cached = VERIFIED.lock().unwrap();
    if let Some(mode) = *cached {
        return Ok(mode);
    }
    let settings = crate::config::get()?;
    let dir = Scratch::new(&settings.install_temp_dir, "capture")?;
    fs::write(dir.0.join("capture.exe"), PROBE)?;
    let prefix = dir.0.join("prefix");
    let mode = select(|mode| {
        let mut command = Command::new("timeout");
        super::configure_environment(&mut command, &prefix, &settings.wineserver);
        command
            .current_dir(&dir.0)
            .env("LC_ALL", "C")
            .env("WINEDLLOVERRIDES", "mscoree,mshtml,winedbg=")
            .args([
                "-k",
                "3s",
                "30s",
                "unshare",
                "-Urn",
                "--",
                "sh",
                "-ec",
                // Wine keys its socket by UID. Stop the server as namespace root
                // so a retry cannot reuse sockets from the first network namespace.
                r#"trap '"$WINESERVER" -k || :; "$WINESERVER" -w' EXIT
                   trap 'exit 124' TERM
                   ip link set lo up
                   if [ -n "$2" ]; then
                       LD_PRELOAD="$2" "$1" ./capture.exe
                   else
                       "$1" ./capture.exe
                   fi"#,
                "capture",
            ])
            .arg(&settings.wine)
            .arg(if mode == Mode::Copy {
                library(&dir.0)?
            } else {
                Default::default()
            })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(run_update_command(&mut command, cancel)?.code())
    })?;
    *cached = Some(mode);
    Ok(mode)
}

fn select(mut probe: impl FnMut(Mode) -> io::Result<Option<i32>>) -> io::Result<Mode> {
    let mut mode = Mode::Native;
    let mut code = probe(mode)?;
    if code == Some(42) {
        mode = Mode::Copy;
        code = probe(mode)?;
    }
    match code {
        Some(0) => Ok(mode),
        Some(10..=12) => Err(io::Error::other(
            "Wine 无法加载 wpcap 或枚举回环接口，请检查 libpcap。",
        )),
        Some(13) => Err(io::Error::other(
            "Wine 无法打开回环捕获，请检查网络命名空间权限。",
        )),
        Some(14 | 15) => Err(io::Error::other("Wine 未能读回合成 UDP 数据报。")),
        Some(124) => Err(io::Error::other("Wine 实时捕获超时。")),
        _ => Err(io::Error::other(format!(
            "Wine 实时捕获失败（{mode:?}，退出码 {code:?}）。"
        ))),
    }
}

#[test]
fn only_low_address_failure_retries_once() {
    for (codes, expected) in [
        (vec![0], Some(Mode::Native)),
        (vec![42, 0], Some(Mode::Copy)),
        (vec![13], None),
        (vec![42, 42], None),
        (vec![42, 15], None),
    ] {
        let mut calls = codes.into_iter().zip([Mode::Native, Mode::Copy]);
        assert_eq!(
            select(|mode| {
                let (code, expected) = calls.next().unwrap();
                assert_eq!(mode, expected);
                Ok(Some(code))
            })
            .ok(),
            expected
        );
        assert_eq!(calls.next(), None);
    }
}
