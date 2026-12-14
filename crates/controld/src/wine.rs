use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use uu_linux_hybrid::{
    acceleration::Engine,
    control::{MAX_ROUTE_RULE_BYTES, RouteGrant},
};

const MODULES: &[&str] = &["uu_fp.dll", "uu_dp.dll", "msvcp140.dll", "vcruntime140.dll"];
const LOADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/probe.exe"));
const TUN_ADAPTER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/uu-linux-hybrid-wintun.dll"));
const HTTPS_LOADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/https.exe"));
pub(crate) const HTTPS_MODULES: &[&str] = &[
    "uu_neths_helper.exe",
    "sentry_x64.dll",
    "msvcp140.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];
const HTTPS_MAPPING_SIZE: usize = 16_384;

pub struct HttpsProcess {
    child: Child,
    _lock: File,
}

impl HttpsProcess {
    pub fn running(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }

    pub fn stop(mut self) -> io::Result<()> {
        self.close_input();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!("HTTPS 引擎停止返回 {status}")))
                };
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "HTTPS 引擎停止超时",
                ));
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn close_input(&mut self) {
        drop(self.child.stdin.take());
    }
}

impl Drop for HttpsProcess {
    fn drop(&mut self) {
        self.close_input();
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(25));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Default, Clone, Serialize)]
pub struct Probe {
    pub dll_loaded: bool,
    pub start_export: bool,
    pub stop_export: bool,
    pub cold_stop: bool,
    pub pcap_read: bool,
    pub clean_exit: bool,
    pub detail: String,
}

impl Probe {
    pub fn passed(&self) -> bool {
        self.dll_loaded
            && self.start_export
            && self.stop_export
            && self.cold_stop
            && self.pcap_read
            && self.clean_exit
    }
}

#[derive(Serialize)]
pub struct StartProbe {
    pub start_result: i32,
    pub stop_result: i32,
}

impl StartProbe {
    pub fn passed(&self, engine: Engine) -> bool {
        // The offline fixture exercises each startup entry point with synthetic input.
        let expected_start = match engine {
            Engine::LocalProxy => -3,
            Engine::Tun2Proxy => 30017,
        };
        self.start_result == expected_start && self.stop_result == -1
    }
}

pub struct Client {
    root: PathBuf,
    source: PathBuf,
    _component_lease: Option<std::sync::Arc<File>>,
}

pub struct RouteProbe {
    pub child: Child,
    pub log: File,
    prefix: PathBuf,
    _lock: File,
}

impl Drop for RouteProbe {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = stop_server(&self.prefix);
    }
}

const LIVE_ROUTE_DIR: &str = "steam-route";

pub fn reap_abandoned_route() {
    let Ok(settings) = crate::config::get() else {
        return;
    };
    let directory = settings.wine_runtime_dir.join(LIVE_ROUTE_DIR);
    let Ok(lock) = OpenOptions::new()
        .write(true)
        .open(directory.join("probe.lock"))
    else {
        return;
    };
    if lock.try_lock().is_err() {
        return;
    }
    let _ = stop_server(&directory.join("prefix"));
}

fn stop_server(prefix: &std::path::Path) -> io::Result<()> {
    if !prefix.is_dir() {
        return Ok(());
    }
    let server = &crate::config::get()?.wineserver;
    let control = |operation| {
        Command::new("timeout")
            .arg("5s")
            .arg(server)
            .arg(operation)
            .env("WINEPREFIX", prefix)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    let _ = control("-k")?;
    if !control("-w")?.success() {
        return Err(io::Error::other("未能结束 Wine 服务"));
    }
    Ok(())
}

impl Client {
    pub fn new() -> Result<Self, String> {
        let settings = crate::config::get().map_err(|error| error.to_string())?;
        let components =
            crate::components::Components::configured().map_err(|error| error.to_string())?;
        Self::from_store(settings.wine_runtime_dir.clone(), &components)
    }

    pub fn from_store(
        root: PathBuf,
        components: &crate::components::Components,
    ) -> Result<Self, String> {
        let (source, lease) = components
            .probe_source()
            .map_err(|error| error.to_string())?;
        let mut client = Self::at(root, source)?;
        client._component_lease = lease;
        Ok(client)
    }

    pub fn at(root: PathBuf, source: PathBuf) -> Result<Self, String> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            root,
            source,
            _component_lease: None,
        })
    }

    pub fn stop_probe_server(&self) -> io::Result<()> {
        stop_server(&self.root.join("prefix"))
    }

    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn probe_engine(&self, engine: Engine) -> Probe {
        self.probe(engine, None)
    }

    pub fn component_probe(&self, engine: Engine, cancelled: &AtomicBool) -> Probe {
        self.probe(engine, Some(cancelled))
    }

    fn probe(&self, engine: Engine, cancelled: Option<&AtomicBool>) -> Probe {
        self.load(engine, cancelled).unwrap_or_else(|error| Probe {
            detail: error,
            ..Probe::default()
        })
    }

    pub fn probe_start(&self, engine: Engine) -> Result<StartProbe, String> {
        let output = self.run_probe(engine, true, None)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let result = |prefix| {
            stdout
                .lines()
                .find_map(|line| line.strip_prefix(prefix))
                .and_then(|value| value.trim_end().parse::<i32>().ok())
        };
        if output.status.success()
            && let (Some(start_result), Some(stop_result)) =
                (result("start_result="), result("stop_result="))
        {
            return Ok(StartProbe {
                start_result,
                stop_result,
            });
        }
        if output.status.code() == Some(124) {
            return Err("隔离引擎启动检查超时。".into());
        }
        Err(format!("隔离引擎启动检查未通过（{}）。", output.status))
    }

    pub fn start_https(
        &self,
        cdn: &serde_json::Value,
        mut startup: serde_json::Map<String, serde_json::Value>,
        server_time: i64,
    ) -> io::Result<HttpsProcess> {
        startup.insert(
            "stop_event_name".into(),
            "uu-linux-hybrid-https-stop".into(),
        );
        let payloads = [
            serde_json::to_vec(cdn)?,
            serde_json::to_vec(&startup)?,
            server_time.to_string().into_bytes(),
            b"{}".to_vec(),
        ];
        if payloads.iter().any(|data| data.len() >= HTTPS_MAPPING_SIZE) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTPS 引擎配置超出 5256 共享内存容量",
            ));
        }

        let directory = self.root.join("https");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("engine.lock"))?;
        lock.try_lock().map_err(io::Error::other)?;
        for module in HTTPS_MODULES {
            let image = fs::read(self.source.join("x64").join(module))?;
            fs::write(directory.join(module), image)?;
        }
        let loader = directory.join("https.exe");
        fs::write(&loader, HTTPS_LOADER)?;
        let settings = crate::config::get()?;
        let child = Command::new(&settings.wine)
            .env("WINESERVER", &settings.wineserver)
            .arg(loader)
            .current_dir(&directory)
            .env("WINEPREFIX", directory.join("prefix"))
            .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
            .env("WINEDEBUG", "-all")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut process = HttpsProcess { child, _lock: lock };
        let sink = process
            .child
            .stdin
            .as_mut()
            .expect("piped HTTPS engine input");
        for bytes in payloads {
            sink.write_all(&(bytes.len() as u32).to_le_bytes())?;
            sink.write_all(&bytes)?;
        }
        Ok(process)
    }

    fn run_probe(
        &self,
        engine: Engine,
        start_fixture: bool,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Output, String> {
        let (_lock, loader) = self.prepare_probe(&self.root, engine, start_fixture)?;
        let mut command = Command::new("timeout");
        command.args([
            "-k",
            "3s",
            "35s",
            "unshare",
            "--user",
            "--map-current-user",
            "--net",
            "--",
        ]);
        let settings = crate::config::get().map_err(|error| error.to_string())?;
        command
            .arg(&settings.wine)
            .env("WINESERVER", &settings.wineserver);
        configure_probe(&mut command, &self.root, &loader, engine);
        if start_fixture {
            command.arg("start_fixture");
        }
        let output = match cancelled {
            Some(cancelled) => self.run_update_probe(&mut command, cancelled),
            None => command.output(),
        };
        output.map_err(|error| format!("运行隔离加载器失败（{error}）"))
    }

    fn run_update_probe(
        &self,
        command: &mut Command,
        cancelled: &AtomicBool,
    ) -> io::Result<Output> {
        // The update uses a private scratch prefix. File output lets the updater wait for
        // the process group without blocking on a pipe held open by a Wine child.
        let stdout = self.root.join("probe.stdout");
        let stderr = self.root.join("probe.stderr");
        command
            .stdout(File::create(&stdout)?)
            .stderr(File::create(&stderr)?);
        let status = crate::components::run_update_command(command, cancelled)?;
        let read = |path| -> io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            File::open(path)?.take(128 * 1024).read_to_end(&mut bytes)?;
            Ok(bytes)
        };
        Ok(Output {
            status,
            stdout: read(stdout)?,
            stderr: read(stderr)?,
        })
    }

    pub fn route_probe(
        &self,
        port: u16,
        ifindex: u32,
        grant: Option<&RouteGrant>,
    ) -> Result<RouteProbe, String> {
        let directory = self.root.join(if grant.is_some() {
            LIVE_ROUTE_DIR
        } else {
            "route-fixture"
        });
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|error| error.to_string())?;
        let engine = Engine::Tun2Proxy;
        let (lock, loader) = self.prepare_probe(&directory, engine, true)?;
        fs::write(directory.join("uu-linux-hybrid-wintun.dll"), TUN_ADAPTER)
            .map_err(|error| error.to_string())?;
        // Wine can reconnect to an existing server across network namespaces.
        let prefix = directory.join("prefix");
        stop_server(&prefix).map_err(|error| error.to_string())?;
        let settings = crate::config::get().map_err(|error| error.to_string())?;
        let mut command = Command::new(&settings.wine);
        command.env("WINESERVER", &settings.wineserver);
        configure_probe(&mut command, &directory, &loader, engine);
        let log = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(directory.join("probe.out"))
            .map_err(|error| error.to_string())?;
        let mut child = command
            .arg(if grant.is_some() {
                "bridge_live"
            } else {
                "bridge_fixture"
            })
            .env("UU_TUN_PORT", port.to_string())
            .env("UU_TUN_IFINDEX", ifindex.to_string())
            .env("WINEDLLOVERRIDES", "mscoree,mshtml,winedbg=")
            .env(
                "WINEDEBUG",
                if grant.is_some() {
                    "-all".into()
                } else {
                    std::env::var_os("UU_ROUTE_WINEDEBUG").unwrap_or_else(|| "-all".into())
                },
            )
            .stdin(Stdio::piped())
            .stdout(log.try_clone().map_err(|error| error.to_string())?)
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| error.to_string())?;
        if let Some(grant) = grant
            && let Err(error) = write_route_grant(child.stdin.as_mut().unwrap(), grant)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("无法向路由引擎传递节点授权：{error}"));
        }
        Ok(RouteProbe {
            child,
            log,
            prefix,
            _lock: lock,
        })
    }

    fn prepare_probe(
        &self,
        directory: &Path,
        engine: Engine,
        start_fixture: bool,
    ) -> Result<(File, PathBuf), String> {
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("probe.lock"))
            .map_err(|error| format!("无法打开引擎自检锁（{error}）"))?;
        lock.try_lock()
            .map_err(|error| format!("无法锁定引擎自检目录（{error}）"))?;
        for module in MODULES.iter().copied().chain([engine.dll()]) {
            let image = fs::read(self.source.join(module))
                .map_err(|error| format!("读取 {module} 失败（{error}）"))?;
            if start_fixture && module == engine.dll() {
                check_start_abi(engine, &image)?;
            }
            fs::write(directory.join(module), image)
                .map_err(|error| format!("写入 {module} 失败（{error}）"))?;
        }
        let loader = directory.join("probe.exe");
        fs::write(&loader, LOADER).map_err(|error| error.to_string())?;
        Ok((lock, loader))
    }

    fn load(&self, engine: Engine, cancelled: Option<&AtomicBool>) -> Result<Probe, String> {
        let output = self.run_probe(engine, false, cancelled)?;
        let result = String::from_utf8_lossy(&output.stdout);
        let has = |key: &str| result.lines().any(|line| line.trim_end() == key);
        let dll_loaded = has("loaded=1");
        let start_export = has("start_export=1");
        let stop_export = has("stop_export=1");
        let cold_stop = has("cold_stop=1");
        let pcap_read = has("pcap_read=1");

        let detail = if output.status.success()
            && dll_loaded
            && start_export
            && stop_export
            && cold_stop
            && pcap_read
        {
            "已验证冷态调用及官方捕获库的离线帧读取。".into()
        } else if let Some(message) = result
            .lines()
            .find_map(|line| line.strip_prefix("load_error=")?.trim().parse::<u32>().ok())
        {
            format!("Windows DLL 加载失败（错误码 {message}）。")
        } else if output.status.code() == Some(124) {
            "隔离加载超时".into()
        } else if dll_loaded {
            format!("DLL 已加载，部分离线检查未通过（{}）。", output.status)
        } else {
            let diagnostics = String::from_utf8_lossy(&output.stderr);
            if diagnostics.contains("unshare:") && diagnostics.contains("Operation not permitted") {
                "系统不允许创建隔离用户或网络命名空间。".into()
            } else {
                format!("Wine 加载器未能装载 DLL（{}）。", output.status)
            }
        };

        Ok(Probe {
            dll_loaded,
            start_export,
            stop_export,
            cold_stop,
            pcap_read,
            clean_exit: output.status.success(),
            detail,
        })
    }
}

pub(crate) fn engine_build(engine: Engine, hash: &str) -> Option<i32> {
    match (engine, hash) {
        (
            Engine::LocalProxy,
            "9564b78e97af68005f72e5e866c6db4fadf4bbb027aae54d96e1edba874e5a7e",
        )
        | (Engine::Tun2Proxy, "9605c334181c198a9afb19c6a7ed140559a97404fdfbc5309d48d8e9d5690415") => {
            Some(5256)
        }
        (
            Engine::LocalProxy,
            "95d7db7a8f607c1d49fbb7347378628fd36670f8fb2777fe5f31c09e65f4bec6",
        )
        | (Engine::Tun2Proxy, "e2135afc7017441b4481265d6f5c5fbcc935368bd488c8179349194ed31f6427") => {
            Some(5263)
        }
        _ => None,
    }
}

fn check_start_abi(engine: Engine, image: &[u8]) -> Result<(), String> {
    let hash: String = openssl::sha::sha256(image)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let build = engine_build(engine, &hash);
    // Only the 5256 process-mode startup fixture has been verified.
    if build.is_none() || (engine == Engine::LocalProxy && build != Some(5256)) {
        return Err(format!("{} 的启动 ABI 尚未验证。", engine.dll()));
    }
    Ok(())
}

fn write_route_grant(output: &mut impl Write, grant: &RouteGrant) -> io::Result<()> {
    let node = grant.node.to_string();
    let fields = [node.as_str(), &grant.username, &grant.password, &grant.game];
    let mut session_id = 0;
    let mut session_options = [0; 6];
    let mut xor_key = "";
    if let Some(session) = &grant.node_session {
        session_id = session.id.get();
        session_options = [
            u8::from(session.domain_hook),
            session.udp_header_extension,
            u8::from(session.udp_over_tcp),
            u8::from(session.new_udp),
            u8::from(session.kcp),
            u8::from(session.pure_grp),
        ];
        xor_key = &session.xor_key;
    }
    let rules = [
        grant.sni_hosts.as_str(),
        grant.resolve_hosts.as_str(),
        grant.disable_update_hosts.as_str(),
        grant.acl_rules.as_str(),
    ];
    if fields
        .iter()
        .any(|value| value.is_empty() || value.len() > 2048 || value.contains('\0'))
        || grant.port == 0
        || grant.netask_port == 0
        || xor_key.len() > 2048
        || xor_key.contains('\0')
        || grant.tun_dns_mask.is_some_and(|mask| mask > 0x0f)
        || rules
            .iter()
            .any(|field| field.len() > MAX_ROUTE_RULE_BYTES || field.contains('\0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "路由授权字段无效",
        ));
    }
    output.write_all(&grant.port.to_le_bytes())?;
    output.write_all(&grant.netask_port.to_le_bytes())?;
    for port in grant.sni_ports {
        output.write_all(&port.to_le_bytes())?;
    }
    output.write_all(&[grant.tun_dns_mask.unwrap_or(u8::MAX)])?;
    output.write_all(&session_id.to_le_bytes())?;
    output.write_all(&session_options)?;
    for field in fields.into_iter().chain(rules) {
        output.write_all(&(field.len() as u16).to_le_bytes())?;
        output.write_all(field.as_bytes())?;
    }
    output.write_all(&(xor_key.len() as u16).to_le_bytes())?;
    output.write_all(xor_key.as_bytes())?;
    Ok(())
}

fn configure_probe(command: &mut Command, directory: &Path, loader: &Path, engine: Engine) {
    command
        .arg(loader)
        .arg(engine.probe_name())
        .current_dir(directory)
        .env("WINEPREFIX", directory.join("prefix"))
        .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
        .env("WINEDEBUG", "-all")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
}

#[cfg(test)]
mod tests {
    use super::*;
    use uu_linux_hybrid::control::RouteNodeSession;

    #[test]
    fn route_grant_serializes_session_in_loader_order() {
        let mut grant: RouteGrant = serde_json::from_value(serde_json::json!({
            "node": "192.0.2.1", "port": 42000, "netask_port": 42001,
            "username": "fixture", "password": "fixture", "game": "fixture",
            "sni_hosts": "", "sni_ports": [0, 0, 0]
        }))
        .unwrap();
        let mut wire = Vec::new();
        write_route_grant(&mut wire, &grant).unwrap();
        assert_eq!(&wire[17..27], &[0; 10]);
        assert!(wire.ends_with(&[0, 0]));

        grant.acl_rules = "whitelist,198.51.100.9/32:443".into();
        grant.node_session = Some(RouteNodeSession {
            id: 4242.try_into().unwrap(),
            domain_hook: true,
            udp_header_extension: 5,
            udp_over_tcp: true,
            new_udp: true,
            kcp: false,
            pure_grp: true,
            xor_key: "fixture-key".into(),
        });
        wire.clear();
        write_route_grant(&mut wire, &grant).unwrap();
        assert_eq!(&wire[17..27], &[0x92, 0x10, 0, 0, 1, 5, 1, 1, 0, 1]);
        assert!(wire.ends_with(b"\x1d\x00whitelist,198.51.100.9/32:443\x0b\x00fixture-key"));
    }
}
