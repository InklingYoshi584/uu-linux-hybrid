use crate::{
    components::{Components, trusted_dir},
    config::Config,
    engine_run::EngineRun,
    images,
    journal::{Journal, Outcome},
    wine,
};
use axum::{
    Json, Router,
    http::StatusCode,
    routing::{delete, get},
};
use std::{fs, io, os::unix::fs::MetadataExt, path::Path};

type Error = (StatusCode, String);

pub(crate) fn usage(root: &Path) -> io::Result<u64> {
    let meta = match root.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        result => result?,
    };
    if meta.is_file() {
        return Ok(meta.blocks() * 512);
    }
    if !meta.is_dir() {
        return Ok(0);
    }
    let mut bytes = 0;
    for item in fs::read_dir(root)? {
        bytes += usage(&item?.path())?;
    }
    Ok(bytes)
}

pub fn routes(
    store: Components,
    journal: Journal,
    settings: &'static Config,
    writable: bool,
    run: EngineRun,
) -> Router {
    let root = &settings.cache_dir;
    let events = journal.clone();
    let diagnostics = store.engine_gate.clone();
    Router::new()
        .route("/api/cache", get(move || async move {
            tokio::task::spawn_blocking(move || {
                let images = images::usage(&root.join("images")).ok();
                let wine = usage(&root.join("wine")).ok();
                Json(serde_json::json!({
                    "images": images.map(|(count,bytes)| serde_json::json!({"count":count,"bytes":bytes})),
                    "wine_bytes": wine,
                    "wine_busy": diagnostics.try_lock().is_err() || fs::File::open(root.join("wine")).is_ok_and(|dir| dir.try_lock().is_err()),
                    "writable": writable,
                }))
            }).await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR,"读取缓存失败"))
        }))
        .route("/api/cache/images", delete(move || async move {
            clean(writable, journal, "清理游戏图片", move || images::clear(&root.join("images"))).await
        }))
        .route("/api/cache/wine", delete(move || async move {
            let history = events.clone();
            clean(writable, events, "重置 Wine 环境", move || {
                let _start = run.try_start().ok_or_else(|| io::Error::other("正在启动加速或管理组件。"))?;
                if run.activity().is_some() { return Err(io::Error::other("请先停止当前加速会话。")); }
                let _engine = store.engine_gate.try_lock().map_err(|_| io::Error::other("正在自检或更新组件，请稍后重试。"))?;
                store.while_idle(|| {
                    let cache = trusted_dir(root)?;
                    history.invalidate_engine();
                    wine::reset_cache(&cache.join("wine"))
                })
            }).await
        }))
}

async fn clean(
    writable: bool,
    journal: Journal,
    label: &'static str,
    action: impl FnOnce() -> io::Result<()> + Send + 'static,
) -> Result<StatusCode, Error> {
    if !writable {
        return Err((StatusCode::FORBIDDEN, "请在本机管理缓存。".into()));
    }
    tokio::task::spawn_blocking(move || {
        let op = journal.begin("网页", "缓存", label);
        match action() {
            Ok(()) => {
                op.finish(Outcome::Passed, label);
                Ok(StatusCode::NO_CONTENT)
            }
            Err(e) => {
                op.finish(Outcome::Failed, e.to_string());
                Err((StatusCode::CONFLICT, e.to_string()))
            }
        }
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "缓存清理异常。".to_owned(),
        )
    })?
}
