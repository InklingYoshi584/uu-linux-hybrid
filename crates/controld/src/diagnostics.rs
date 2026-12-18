use std::{io, os::unix::fs::PermissionsExt, process::Command, sync::Arc, time::Instant};

use axum::{
    Json, Router,
    extract::{Path as RoutePath, State},
    http::StatusCode,
    routing::{get, post},
};
use uu_linux_hybrid::acceleration::Engine;

use crate::{
    components::Components,
    journal::{Journal, Operation, Outcome, Step},
    tun::{self, OfflineCheck},
    wine::{Client, Probe},
};

type ApiError = (StatusCode, &'static str);

#[derive(Clone)]
struct Diagnostics {
    components: Components,
    journal: Journal,
    account_enabled: bool,
    run: crate::engine_run::EngineRun,
}

pub fn routes<S: Clone + Send + Sync + 'static>(
    components: Components,
    journal: Journal,
    account_enabled: bool,
    run: crate::engine_run::EngineRun,
) -> Router<S> {
    Router::new()
        .route("/api/probe", post(probe_all))
        .route("/api/probe/{engine}", post(probe_one))
        .route("/api/diagnostics", get(snapshot))
        .route("/api/diagnostics/steam-community", post(steam))
        .route("/api/diagnostics/route-bridge", post(route_bridge))
        .with_state(Diagnostics {
            components,
            journal,
            account_enabled,
            run,
        })
}

async fn snapshot(State(state): State<Diagnostics>) -> Json<crate::journal::Snapshot> {
    let started = Instant::now();
    let step = catalog_check(&state.components.current());
    state.journal.refresh_check("catalog", step, started);
    Json(state.journal.snapshot())
}

fn idle(state: &Diagnostics) -> Result<tokio::sync::OwnedMutexGuard<()>, ApiError> {
    state
        .run
        .try_start()
        .filter(|_| state.run.activity().is_none())
        .ok_or((StatusCode::CONFLICT, "正在加速或执行其他操作，请稍后重试。"))
}

fn begin_check<'a>(
    state: &'a Diagnostics,
    title: &'static str,
) -> Result<
    (
        tokio::sync::OwnedMutexGuard<()>,
        std::sync::MutexGuard<'a, ()>,
        Operation,
    ),
    ApiError,
> {
    let op = state.journal.begin("网页", "自检", title);
    let guards = idle(state).and_then(|start| {
        state
            .components
            .engine_gate
            .try_lock()
            .map(|engine| (start, engine))
            .map_err(|_| (StatusCode::CONFLICT, "引擎正忙或正在更新组件，请稍后重试。"))
    });
    match guards {
        Ok((start, engine)) => Ok((start, engine, op)),
        Err(error) => {
            op.finish(Outcome::Failed, error.1);
            Err(error)
        }
    }
}

async fn probe_all(State(state): State<Diagnostics>) -> Result<StatusCode, ApiError> {
    probe(state, &[Engine::Tun2Proxy], true).await
}

async fn probe_one(
    State(state): State<Diagnostics>,
    RoutePath(name): RoutePath<String>,
) -> Result<StatusCode, ApiError> {
    let engines: &'static [_] = match name.as_str() {
        "tun2proxy" => &[Engine::Tun2Proxy],
        "localproxy" => &[Engine::LocalProxy],
        _ => return Err((StatusCode::NOT_FOUND, "未知网络引擎。")),
    };
    probe(state, engines, false).await
}

async fn probe(
    state: Diagnostics,
    engines: &'static [Engine],
    check_environment: bool,
) -> Result<StatusCode, ApiError> {
    tokio::task::spawn_blocking(move || {
        let (_start, _engine, op) = begin_check(&state, "离线自检")?;
        let current = state.components.current();
        let installed = matches!(current, Ok(Some(_)));
        let mut failed = 0;
        let mut skipped = 0;
        if check_environment {
            failed += usize::from(!environment(&op));
            let started = Instant::now();
            let catalog = catalog_check(&current);
            failed += usize::from(catalog.outcome == Outcome::Failed);
            skipped += usize::from(catalog.outcome == Outcome::Skipped);
            op.check("catalog", started, catalog, vec![]);
            failed += usize::from(!storage(&op));
            let started = Instant::now();
            let result = match tun::diagnose(OfflineCheck::Tun) {
                Ok(()) => Step::new(
                    "隔离 TUN",
                    Outcome::Passed,
                    "已通过隔离 TUN 的本地样本收发。",
                ),
                Err(err) => Step::new("隔离 TUN", Outcome::Failed, err),
            };
            failed += usize::from(result.outcome == Outcome::Failed);
            op.check("tun", started, result, vec![]);
            let started = Instant::now();
            let credential = saved_session(state.account_enabled);
            failed += usize::from(credential.outcome == Outcome::Failed);
            skipped += usize::from(credential.outcome == Outcome::Skipped);
            op.check("credential", started, credential, vec![]);
            let started = Instant::now();
            let authorization = match crate::host_link::probe_host() {
                Ok(true) => Step::new(
                    "hostd",
                    Outcome::Passed,
                    "Socket 身份检查通过，服务已响应。",
                ),
                Ok(false) => Step::new("hostd", Outcome::Skipped, "隔离模式，未接入宿主网络。"),
                Err(e) => Step::new("hostd", Outcome::Failed, e.to_string()),
            };
            failed += usize::from(authorization.outcome == Outcome::Failed);
            skipped += usize::from(authorization.outcome == Outcome::Skipped);
            op.check("host_authorization", started, authorization, vec![]);
        }
        for &engine in engines {
            let started = Instant::now();
            if !installed {
                skipped += 1;
                op.check(
                    engine_key(engine),
                    started,
                    Step::new("引擎检测", Outcome::Skipped, "请先启用兼容的客户端组件。"),
                    vec![],
                );
                continue;
            }
            let report = match Client::from_store(&state.components) {
                Ok(client) => client.probe_engine(engine),
                Err(detail) => Probe {
                    detail,
                    ..Probe::default()
                },
            };
            failed += usize::from(!report.passed());
            engine_check(&op, started, engine, report);
        }
        let total = engines.len() + if check_environment { 6 } else { 0 };
        op.finish(
            outcome(failed == 0),
            format!(
                "{} 项通过，{failed} 项失败，{skipped} 项跳过。",
                total - failed - skipped
            ),
        );
        Ok(StatusCode::NO_CONTENT)
    })
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "离线自检任务异常。"))?
}

async fn route_bridge(State(state): State<Diagnostics>) -> Result<StatusCode, ApiError> {
    tokio::task::spawn_blocking(move || {
        const TITLE: &str = "隔离路由桥接";
        let (_start, _engine, op) = begin_check(&state, TITLE)?;
        let started = Instant::now();
        let result = match tun::diagnose(OfflineCheck::Bridge) {
            Ok(()) => Step::new(
                TITLE,
                Outcome::Passed,
                "本地 HTTP 和 UDP 已通过 Linux TUN 和 Wine 路由引擎往返，引擎已停止。",
            ),
            Err(reason) => Step::new(TITLE, Outcome::Failed, reason),
        };
        op.check("route_bridge", started, result.clone(), vec![]);
        op.finish(result.outcome, result.detail);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "路由桥接检测任务异常。"))?
}

pub fn catalog_check(component: &io::Result<Option<Arc<crate::components::Component>>>) -> Step {
    const NAME: &str = "客户端组件";
    match component {
        Ok(Some(item))
            if item.catalog.is_some()
                && crate::components::X86_FILES
                    .iter()
                    .copied()
                    .chain(["cache.data"])
                    .any(|file| {
                        !item.directory.join(file).is_file()
                            || std::fs::File::open(item.directory.join(file)).is_err()
                    }) =>
        {
            Step::new(NAME, Outcome::Failed, "DLL 或游戏目录不可读，请检查组件。")
        }
        Ok(Some(item)) => match &item.catalog {
            Some(catalog) => Step::new(
                NAME,
                Outcome::Passed,
                format!("构建 {} · 已载入 {} 款游戏。", item.build, catalog.len()),
            ),
            None => Step::new(NAME, Outcome::Skipped, "指定的开发样本暂无可用游戏目录。"),
        },
        Ok(None) => Step::new(NAME, Outcome::Skipped, "暂无可用的官方 cache.data。"),
        Err(error) => Step::new(
            NAME,
            Outcome::Failed,
            format!("当前组件不可用（{}）。", error_detail(error)),
        ),
    }
}

fn saved_session(enabled: bool) -> Step {
    const NAME: &str = "本地加密会话";
    if !enabled {
        return Step::new(NAME, Outcome::Skipped, "本次启动未启用账号控制接口。");
    }
    if crate::config::get().is_ok_and(|settings| {
        matches!(
            settings.credential_backend,
            crate::config::CredentialBackend::Disabled
        )
    }) {
        return Step::new(NAME, Outcome::Skipped, "已关闭本地凭据存储。");
    }
    let Some(store) = crate::credentials::Store::for_user() else {
        return Step::new(NAME, Outcome::Failed, "无法定位用户状态目录。");
    };
    match store.load().and_then(|credential| credential.validate()) {
        Ok(()) => Step::new(NAME, Outcome::Passed, "加密凭据可读取且格式有效。"),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !store.exists() => {
            Step::new(NAME, Outcome::Skipped, "本机没有已保存的会话。")
        }
        Err(error) => Step::new(
            NAME,
            Outcome::Failed,
            format!("读取或解密失败（{}）。", error_detail(&error)),
        ),
    }
}

pub(crate) fn host_authorization() -> Step {
    const NAME: &str = "宿主机透明接入授权";
    match crate::host_link::check_authorization() {
        Ok(true) => Step::new(
            NAME,
            Outcome::Skipped,
            "Socket 权限正常，运行离线自检确认服务响应。",
        ),
        Ok(false) => Step::new(
            NAME,
            Outcome::Skipped,
            "当前使用隔离模式。透明接入需要启用宿主机辅助服务。",
        ),
        Err(error) => Step::new(NAME, Outcome::Failed, error.to_string()),
    }
}

pub fn environment(op: &Operation) -> bool {
    let started = Instant::now();
    let mut steps = [
        "unshare",
        "timeout",
        "ip",
        "nft",
        "slirp4netns",
        "dig",
        "curl",
        "openssl",
    ]
    .map(|program| {
        Step::new(
            program,
            outcome(command_available(program)),
            "PATH 中的可执行文件",
        )
    })
    .to_vec();
    if let Ok(settings) = crate::config::get() {
        for (label, executable) in [
            ("wine", &settings.wine),
            ("wineserver", &settings.wineserver),
        ] {
            let name = executable.display().to_string();
            steps.push(Step::new(label, outcome(command_available(&name)), name));
        }
    }
    summarize(op, "environment", "系统环境", started, steps)
}

fn storage(op: &Operation) -> bool {
    let started = Instant::now();
    let mut steps = Vec::new();
    match crate::config::get() {
        Ok(config) => {
            for (label, dir) in [
                ("组件目录", &config.components_dir),
                ("状态目录", &config.state_dir),
                ("缓存目录", &config.cache_dir),
                ("安装临时目录", &config.install_temp_dir),
            ] {
                let result =
                    crate::components::Scratch::new(dir, "diagnostic").and_then(|scratch| {
                        std::fs::read_dir(dir)?;
                        std::fs::File::create_new(scratch.0.join("probe"))?;
                        Ok(())
                    });
                steps.push(match result {
                    Ok(()) => Step::new(label, Outcome::Passed, "可读写"),
                    Err(e) => Step::new(label, Outcome::Failed, e.to_string()),
                });
            }
        }
        Err(e) => steps.push(Step::new("目录配置", Outcome::Failed, e.to_string())),
    }
    summarize(op, "storage", "数据目录", started, steps)
}

fn summarize(
    op: &Operation,
    key: &'static str,
    name: &'static str,
    started: Instant,
    steps: Vec<Step>,
) -> bool {
    let failed = steps
        .iter()
        .filter(|step| step.outcome == Outcome::Failed)
        .count();
    op.check(
        key,
        started,
        Step::new(
            name,
            outcome(failed == 0),
            format!("{} 项可用，{failed} 项缺失或不可读。", steps.len() - failed),
        ),
        steps,
    );
    failed == 0
}

fn command_available(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(program))
                .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        })
    })
}

fn engine_key(engine: Engine) -> &'static str {
    match engine {
        Engine::Tun2Proxy => "tun2proxy",
        Engine::LocalProxy => "localproxy",
    }
}

fn engine_check(op: &Operation, started: Instant, engine: Engine, report: Probe) {
    let status = outcome(report.passed());
    let key = engine_key(engine);
    let mut steps = Vec::new();
    if let Some(abi) = report.compatibility {
        steps.push(Step::new(
            "引擎文件",
            Outcome::Passed,
            abi.sample_build.map_or_else(
                || "路由 ABI 指纹与已验证实现一致".to_owned(),
                |build| format!("文件与构建 {build} 的样本一致"),
            ),
        ));
        steps.push(Step::new(
            "PE 接口",
            Outcome::Passed,
            format!(
                "x86 DLL · {} 个必需导出，{} 个必需导入",
                abi.required_exports, abi.required_imports
            ),
        ));
        steps.push(if abi.start_verified {
            Step::new(
                "启动 ABI",
                Outcome::Passed,
                "兼容层支持此启动布局，本次仅做冷态检查",
            )
        } else {
            Step::new(
                "启动 ABI",
                Outcome::Skipped,
                "该构建仅验证了冷态调用，禁止启动",
            )
        });
    } else {
        steps.push(Step::new("引擎预检", Outcome::Failed, &report.detail));
    }
    steps.extend(
        [
            (
                "DLL 加载",
                report.dll_loaded,
                report.compatibility.is_some(),
                "Windows 加载器",
            ),
            (
                "启动导出",
                report.start_export,
                report.dll_loaded,
                match engine {
                    Engine::LocalProxy => "start_local_proxy",
                    Engine::Tun2Proxy => "start_tun2proxy",
                },
            ),
            (
                "停止导出",
                report.stop_export,
                report.dll_loaded,
                match engine {
                    Engine::LocalProxy => "stop_local_proxy",
                    Engine::Tun2Proxy => "stop_tun2proxy",
                },
            ),
            (
                "冷态停止",
                report.cold_stop,
                report.stop_export,
                "预期返回 -1",
            ),
            (
                "合成 PCAP 帧读取",
                report.pcap_read,
                report.dll_loaded,
                "比对样本帧并验证文件结束",
            ),
            (
                "加载器退出",
                report.clean_exit,
                report.dll_loaded,
                "预期退出码 0",
            ),
        ]
        .into_iter()
        .map(|(name, passed, applicable, detail)| {
            if applicable {
                Step::new(name, outcome(passed), detail)
            } else {
                Step::new(name, Outcome::Skipped, "前置检查未通过")
            }
        }),
    );
    if let Some(detail) = report.capture {
        steps.push(Step::new(
            "回环 UDP 实时捕获",
            outcome(!report.capture_failed),
            detail,
        ));
    }
    op.check(
        key,
        started,
        Step::new(engine.dll(), status, report.detail),
        steps,
    );
}

fn outcome(passed: bool) -> Outcome {
    if passed {
        Outcome::Passed
    } else {
        Outcome::Failed
    }
}

async fn steam(State(state): State<Diagnostics>) -> Result<StatusCode, ApiError> {
    let start = idle(&state)?;
    tokio::task::spawn_blocking(move || {
        let _start = start;
        let op = state.journal.begin("网页", "自检", "Steam 社区直连");
        let started = Instant::now();
        let result = steam_direct();
        op.check("steam_direct", started, result.clone(), vec![]);
        op.finish(result.outcome, result.detail);
    })
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "直连检测任务异常。"))?;
    Ok(StatusCode::NO_CONTENT)
}

fn steam_direct() -> Step {
    const NAME: &str = "Steam 社区直连";
    let response = Command::new("curl")
        .args([
            "--disable",
            "--silent",
            "--location",
            "--max-redirs",
            "5",
            "--max-time",
            "15",
            "--noproxy",
            "*",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--output",
            "/dev/null",
            "--write-out",
            "%{http_code} %{time_total}",
            "https://steamcommunity.com/",
        ])
        .output();
    let result = match response {
        Ok(result) => result,
        Err(error) => {
            return Step::new(NAME, Outcome::Failed, format!("无法运行 curl（{error}）。"));
        }
    };
    let metrics = String::from_utf8_lossy(&result.stdout);
    let mut values = metrics.split_whitespace();
    let http = values
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(0);
    let seconds = values
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0);
    let detail = if result.status.success() {
        format!("HTTP {http} · {seconds:.2} 秒")
    } else {
        let reason = match result.status.code() {
            Some(6) => "域名解析失败",
            Some(7) => "连接失败",
            Some(28) => "连接或响应超时",
            Some(35) => "TLS 握手失败",
            Some(47) => "重定向次数超过上限",
            Some(60) => "TLS 证书校验失败",
            _ => "请求未完成",
        };
        format!(
            "HTTP {http} · {seconds:.2} 秒 · {reason}（curl {}）",
            result.status
        )
    };
    Step::new(
        NAME,
        outcome(result.status.success() && (200..400).contains(&http)),
        detail,
    )
}

pub fn error_detail(error: &io::Error) -> String {
    let kind = match error.kind() {
        io::ErrorKind::NotFound => "资源缺失",
        io::ErrorKind::PermissionDenied => "权限不足",
        io::ErrorKind::InvalidData => "数据格式异常",
        io::ErrorKind::TimedOut => "操作超时",
        io::ErrorKind::ConnectionRefused => "连接被拒绝",
        io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof => "连接意外断开",
        _ => "操作失败",
    };
    match error.raw_os_error() {
        Some(code) => format!("{kind}（系统错误码 {code}）"),
        None => kind.into(),
    }
}
