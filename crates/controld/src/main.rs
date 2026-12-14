mod account;
mod catalog;
mod chromium_probe;
mod cli;
mod components;
mod config;
mod credentials;
mod diagnostics;
mod engine_run;
mod host_dns;
mod host_link;
mod https_fixture;
mod journal;
mod qr;
mod steam_probe;
mod tun;
mod web;
mod wine;

use axum::{Router, middleware};
use std::time::Instant;

use journal::{Journal, Outcome, Step};

async fn shutdown_signal() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("register SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = terminate.recv() => {},
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if let Some(command) = args.next() {
        return cli::run(&command, args);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(serve());
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    result
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_writer(std::io::stderr)
        .init();
    let journal = Journal::default();
    let startup = journal.begin("服务", "启动与配置", "启动控制端");
    let settings = config::get()?;
    let access = web::Access::new(settings.lan_test, settings.web_password_file.as_deref())?;
    let components = components::Components::configured()?;
    let address = settings.listen;
    let sms_login = settings.sms_login;
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            startup.finish(
                Outcome::Failed,
                format!("网页监听 {address} 失败（{error}）。"),
            );
            return Err(error.into());
        }
    };
    startup.step(Step::new("网页监听", Outcome::Passed, address.to_string()));
    let component = components.current();
    let catalog_result = diagnostics::catalog_check(&component);
    let component = match component {
        Ok(component) => component,
        Err(error) => {
            startup.step(Step::new(
                "官方组件配置",
                Outcome::Failed,
                error.to_string(),
            ));
            None
        }
    };
    let source = components
        .probe_source()
        .map(|(path, _)| path)
        .unwrap_or_else(|_| settings.components_dir.join("versions"));
    startup.step(Step::new(
        "官方组件配置",
        if component.is_some() {
            Outcome::Passed
        } else {
            Outcome::Skipped
        },
        component.as_ref().map_or_else(
            || "请下载官方组件".into(),
            |item| format!("构建 {}", item.build),
        ),
    ));
    drop(component);
    let environment_ready = diagnostics::environment(&startup, &source);
    startup.check(
        "host_authorization",
        Instant::now(),
        diagnostics::host_authorization(),
        vec![],
    );
    let catalog_ready = catalog_result.outcome == Outcome::Passed;
    startup.check("catalog", Instant::now(), catalog_result, vec![]);
    startup.check(
        "steam_accelerated",
        Instant::now(),
        Step::new(
            "Steam 社区加速链路",
            Outcome::Skipped,
            "网页当前没有可复用的 Steam 社区会话。",
        ),
        vec![],
    );
    let catalog = catalog::routes(components.clone());
    let run = engine_run::EngineRun::default();
    let account = if sms_login {
        account::routes(components.clone(), run.clone(), journal.clone())
    } else {
        startup.check(
            "account",
            Instant::now(),
            Step::new("登录会话", Outcome::Skipped, "本次启动未启用账号控制接口。"),
            vec![],
        );
        Router::new()
    };
    let (shutdown_flag, shutting_down) = tokio::sync::watch::channel(false);
    let app = web::routes(web::Service {
        account_enabled: sms_login,
        management_auth: access.password_required(),
        journal: journal.clone(),
        shutting_down: shutting_down.clone(),
    })
    .merge(diagnostics::routes(
        components.clone(),
        journal.clone(),
        sms_login,
    ))
    .merge(components::routes(
        components.clone(),
        journal.clone(),
        !settings.lan_test,
    ))
    .merge(catalog)
    .merge(account)
    .merge(qr::routes(journal))
    .layer(middleware::from_fn_with_state(access, web::local_only));

    if environment_ready && catalog_ready {
        startup.finish(Outcome::Passed, "控制端已就绪。");
    } else {
        startup.finish(Outcome::Failed, "网页已就绪，部分本机配置检查未通过。");
    }
    println!("uu-linux-hybrid http://{address}/");
    let shutdown_run = run.clone();
    let shutdown_components = components.clone();
    let mut shutdown_notice = shutting_down.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown_signal().await;
        shutdown_run.shutdown();
        shutdown_components.shutdown();
        shutdown_flag.send_replace(true);
    });
    let grace = std::time::Duration::from_secs(20);
    tokio::select! {
        result = async {
            server.await?;
            components.wait_for_update().await;
            while run.activity().is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(75)).await;
            }
            Ok::<(), std::io::Error>(())
        } => result?,
        _ = async {
            let _ = shutdown_notice.changed().await;
            tokio::time::sleep(grace).await;
        } => {
            tracing::warn!("等待后台任务退出超时");
            return Ok(());
        }
    }
    Ok(())
}
