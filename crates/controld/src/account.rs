mod games;
mod sms;

use std::{
    io,
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Serialize;
use uu_linux_hybrid::control::{self, AccountCredential, GameControl, Membership};

use crate::{
    components::{Component, Components},
    credentials::Store,
    diagnostics::error_detail,
    journal::{Journal, Operation, Outcome, Step},
};

type HttpError = (StatusCode, String);
type Shared = Arc<Mutex<LoginState>>;
#[derive(Default)]
struct LoginState {
    sms: sms::SmsState,
    components: Option<Components>,
    component: std::sync::Weak<Component>,
    account: Option<AccountCredential>,
    control: Option<GameControl>,
    games: games::Cache,
    store: Option<Store>,
    restoring: bool,
    can_retry_restore: bool,
    persisted: bool,
    notice: Option<String>,
    membership: Option<Membership>,
}

impl LoginState {
    fn clear_session(&mut self) {
        self.account = None;
        self.sms.cancel();
        self.control = None;
        self.membership = None;
        self.games.clear();
        self.persisted = false;
        self.can_retry_restore = false;
        self.notice = None;
    }

    fn save_session(&mut self) {
        self.persisted = self
            .store
            .as_ref()
            .zip(self.account.as_ref())
            .is_some_and(|(store, account)| store.save(account).is_ok());
        self.notice =
            (!self.persisted).then(|| "本次会话仅在内存中可用，重启后需要重新登录。".into());
    }

    fn establish(
        &mut self,
        account: AccountCredential,
        restored: Option<(GameControl, bool)>,
        op: &Operation,
        started: Instant,
    ) {
        self.clear_session();
        self.account = Some(account);
        if let Some((control, renewed)) = restored {
            self.membership = control.membership();
            self.control = Some(control);
            self.persisted = !renewed;
        }
        if !self.persisted {
            self.save_session();
        }
        logged_in_check(op, started, self.persisted);
    }

    fn selected_component(&self) -> Result<Arc<Component>, HttpError> {
        self.components
            .as_ref()
            .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "尚未安装官方组件。".into()))?
            .require()
            .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))
    }

    fn refresh_component(&mut self) -> Result<Arc<Component>, HttpError> {
        match self.selected_component() {
            Ok(selected) => {
                self.use_component(Arc::clone(&selected));
                Ok(selected)
            }
            Err(error) => {
                self.games.set_catalog(None);
                self.control = None;
                self.component = Default::default();
                Err(error)
            }
        }
    }

    fn ensure_current_component(&mut self, expected: &Arc<Component>) -> Result<(), HttpError> {
        let selected = self.refresh_component()?;
        if !Arc::ptr_eq(&selected, expected) {
            return Err((StatusCode::CONFLICT, "组件已切换，请刷新游戏配置。".into()));
        }
        Ok(())
    }

    fn use_component(&mut self, selected: Arc<Component>) {
        if self
            .component
            .upgrade()
            .is_none_or(|previous| !Arc::ptr_eq(&previous, &selected))
        {
            self.games.set_catalog(selected.catalog.clone());
            self.control = None;
            self.component = Arc::downgrade(&selected);
        }
    }

    // Cached game metadata must not pin obsolete DLLs after an update.
    fn game_component(&self) -> Result<Arc<Component>, HttpError> {
        self.component
            .upgrade()
            .ok_or_else(|| (StatusCode::CONFLICT, "组件已切换，请刷新游戏配置。".into()))
    }

    fn query_control<T>(
        &mut self,
        op: &Operation,
        request: impl Fn(&mut GameControl) -> io::Result<T>,
    ) -> Result<T, HttpError> {
        self.request_control(op, true, request)
    }

    fn request_control<T>(
        &mut self,
        op: &Operation,
        retry_queries: bool,
        mut request: impl FnMut(&mut GameControl) -> io::Result<T>,
    ) -> Result<T, HttpError> {
        let timestamp = self
            .games
            .list_timestamp()
            .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "暂无官方目录快照。".into()))?
            .to_owned();
        let mut request_with_directory = |control: &mut GameControl| {
            if control.load_directory(&timestamp)? {
                op.step(Step::new(
                    "官方目录",
                    Outcome::Passed,
                    "已同步当前控制连接的目录配置。",
                ));
            }
            request(control)
        };
        let build = self.game_component()?.build;
        let cached = self
            .control
            .take()
            .filter(|control| control.build() == Some(build) && control.is_usable());
        let reused = cached.is_some();
        let mut control = match cached {
            Some(control) => {
                op.step(Step::new("控制会话", Outcome::Passed, "复用已有的控制连接"));
                control
            }
            None => self.reconnect_control(op)?,
        };
        let mut result = request_with_directory(&mut control);
        if retry_queries
            && reused
            && !control.connected()
            && result.as_ref().is_err_and(retryable_disconnect)
        {
            op.step(Step::new(
                "控制会话重连",
                Outcome::Skipped,
                "已有连接在查询期间断开，恢复账号会话后重查一次。",
            ));
            control = self.reconnect_control(op)?;
            result = request_with_directory(&mut control);
        }
        if let Err(error) = &result {
            op.step(Step::new(
                "官方控制请求",
                Outcome::Failed,
                error_detail(error),
            ));
        }
        self.control = control.connected().then_some(control);
        result.map_err(control_error)
    }

    fn reconnect_control(&mut self, op: &Operation) -> Result<GameControl, HttpError> {
        let build = self.game_component()?.build;
        let account = self
            .account
            .as_mut()
            .ok_or_else(|| (StatusCode::UNAUTHORIZED, "请先登录网易账号。".into()))?;
        let started = Instant::now();
        let (control, renewed) = match restore_account(account, build, op) {
            Ok(restored) => restored,
            Err(error) => {
                session_check(op, started, Outcome::Failed, &error.reason);
                if matches!(error.recovery, RestoreRecovery::SignIn) {
                    let notice = format!("{}请使用短信登录。", error.reason);
                    self.clear_session();
                    self.notice = Some(notice.clone());
                    return Err((StatusCode::UNAUTHORIZED, notice));
                }
                return Err((StatusCode::BAD_GATEWAY, error.reason));
            }
        };
        if renewed {
            self.save_session();
        }
        self.membership = control.membership();
        logged_in_check(op, started, self.persisted);
        Ok(control)
    }
}

fn retryable_disconnect(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::UnexpectedEof
    )
}

#[derive(Serialize)]
struct Status {
    authenticated: bool,
    restoring: bool,
    can_retry_restore: bool,
    persisted: bool,
    notice: Option<String>,
    account_label: Option<String>,
    membership: Option<Membership>,
}

pub fn routes(
    components: Components,
    run: crate::engine_run::EngineRun,
    journal: Journal,
) -> Router {
    let store = Store::for_user();
    let has_saved_account = store.as_ref().is_some_and(Store::exists);
    let shared = Arc::new(Mutex::new(LoginState {
        store,
        components: Some(components.clone()),
        restoring: has_saved_account,
        ..LoginState::default()
    }));
    if has_saved_account {
        let account = shared.clone();
        let journal = journal.clone();
        tokio::spawn(async move {
            components.wait_initialized().await;
            tokio::task::spawn_blocking(move || {
                let _ = start_restore(&account, &journal, true);
            });
        });
    } else {
        let op = journal.begin("服务", "账号", "检查保存的会话");
        let reason = "本机没有已保存的账号会话。";
        session_check(&op, Instant::now(), Outcome::Skipped, reason);
        op.finish(Outcome::Skipped, reason);
    }
    Router::new()
        .route("/api/account/status", get(status))
        .merge(sms::routes())
        .route("/api/account/restore", post(restore))
        .route("/api/account/logout", post(logout))
        .merge(games::routes())
        .layer(Extension(journal))
        .layer(Extension(run))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(shared)
}

fn lock(shared: &Shared) -> Result<MutexGuard<'_, LoginState>, HttpError> {
    use std::sync::TryLockError;
    shared.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => (
            StatusCode::CONFLICT,
            "正在处理上一项操作，请稍后再试。".into(),
        ),
        TryLockError::Poisoned(_) => (StatusCode::INTERNAL_SERVER_ERROR, "登录状态不可用。".into()),
    })
}

async fn status(State(shared): State<Shared>) -> Result<Json<Status>, HttpError> {
    let state = lock(&shared)?;
    Ok(Json(Status {
        authenticated: state.account.is_some(),
        restoring: state.restoring,
        can_retry_restore: state.can_retry_restore,
        persisted: state.persisted,
        notice: state.notice.clone(),
        membership: state.membership,
        account_label: state
            .account
            .as_ref()
            .and_then(AccountCredential::masked_phone),
    }))
}

fn session_check(op: &Operation, started: Instant, outcome: Outcome, detail: impl Into<String>) {
    op.check(
        "account",
        started,
        Step::new("登录会话", outcome, detail),
        vec![],
    );
}

fn logged_in_check(op: &Operation, started: Instant, persisted: bool) {
    let steps = if persisted {
        vec![]
    } else {
        vec![Step::new(
            "加密保存",
            Outcome::Failed,
            "请检查凭据存储配置、密钥和目录权限。",
        )]
    };
    op.check(
        "account",
        started,
        Step::new("登录会话", Outcome::Passed, persistence(persisted)),
        steps,
    );
}

fn persistence(persisted: bool) -> &'static str {
    if persisted {
        "会话可用，已加密保存。"
    } else {
        "会话可用，未能加密保存。"
    }
}

struct RestoreFailure {
    reason: String,
    recovery: RestoreRecovery,
}

enum RestoreRecovery {
    Retry,
    LocalCredential,
    CloseOtherClient,
    SignIn,
}

fn restore_account(
    account: &mut AccountCredential,
    build: i32,
    op: &Operation,
) -> Result<(GameControl, bool), RestoreFailure> {
    match account.restore(build) {
        Ok(Ok(restored)) => {
            op.step(Step::new("官方控制会话", Outcome::Passed, "网易已接受会话"));
            Ok(restored)
        }
        // The 5256 sign-in handler maps 425 to an existing acceleration session (0x6e72bc).
        Ok(Err(425)) => Err(RestoreFailure {
            recovery: RestoreRecovery::CloseOtherClient,
            reason: "网易报告已有加速会话（425）。请退出另一台电脑上的 UU，再恢复登录。".into(),
        }),
        Ok(Err(code)) => Err(RestoreFailure {
            recovery: RestoreRecovery::SignIn,
            reason: format!("网易未接受保存的会话（{code}）。"),
        }),
        Err(error) => Err(RestoreFailure {
            recovery: RestoreRecovery::Retry,
            reason: format!("恢复官方控制会话失败（{}）。", error_detail(&error)),
        }),
    }
}

fn start_restore(shared: &Shared, journal: &Journal, startup: bool) -> Result<(), HttpError> {
    let source = if startup { "服务" } else { "网页" };
    let op = journal.begin(source, "账号", "恢复登录会话");
    let started = Instant::now();
    let prepare = || {
        let mut state = if startup {
            shared
                .lock()
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "登录状态不可用。".into()))?
        } else {
            lock(shared)?
        };
        if startup {
            state.restoring = false;
            state.can_retry_restore = state.store.as_ref().is_some_and(Store::exists);
        }
        if state.restoring || state.account.is_some() || state.sms.active() {
            return Err((StatusCode::CONFLICT, "已有登录会话或操作正在进行。".into()));
        }
        let store = state
            .store
            .clone()
            .filter(Store::exists)
            .ok_or_else(|| (StatusCode::NOT_FOUND, "没有保存的账号会话。".into()))?;
        let component = state.selected_component()?;
        state.restoring = true;
        state.can_retry_restore = false;
        state.notice = None;
        Ok((store, component))
    };
    let (store, component) = match prepare() {
        Ok(prepared) => prepared,
        Err(error) => {
            if startup && error.0 == StatusCode::SERVICE_UNAVAILABLE {
                let reason = "请安装官方组件后恢复登录。";
                session_check(&op, started, Outcome::Skipped, reason);
                op.finish(Outcome::Skipped, reason);
            } else {
                op.finish(Outcome::Failed, &error.1);
            }
            return Err(error);
        }
    };

    session_check(&op, started, Outcome::Running, "正在读取并验证保存的会话。");
    let shared = Arc::clone(shared);
    tokio::task::spawn_blocking(move || {
        let restored = store
            .load()
            .map_err(|error| RestoreFailure {
                recovery: RestoreRecovery::LocalCredential,
                reason: format!("读取或解密保存的会话失败（{}）。", error_detail(&error)),
            })
            .and_then(|mut account| {
                op.step(Step::new(
                    "读取本地凭据",
                    Outcome::Passed,
                    "加密会话读取成功",
                ));
                let (control, renewed) = restore_account(&mut account, component.build, &op)?;
                Ok((account, control, renewed))
            });
        let Ok(mut state) = shared.lock() else { return };
        state.restoring = false;
        match restored {
            Ok((account, control, renewed)) => {
                state.use_component(component);
                state.establish(account, Some((control, renewed)), &op, started);
                op.finish(Outcome::Passed, persistence(state.persisted));
            }
            Err(RestoreFailure { reason, recovery }) => {
                state.can_retry_restore = !matches!(recovery, RestoreRecovery::SignIn);
                state.notice = Some(match recovery {
                    RestoreRecovery::Retry => "暂时无法恢复登录，可稍后重试或使用短信登录。".into(),
                    RestoreRecovery::LocalCredential => format!(
                        "{reason}请检查本地凭据文件和加密密钥后重试。容器迁移时需挂载原密钥。"
                    ),
                    RestoreRecovery::CloseOtherClient => reason.clone(),
                    RestoreRecovery::SignIn => format!("{reason}请使用短信登录。"),
                });
                session_check(&op, started, Outcome::Failed, &reason);
                op.finish(Outcome::Failed, reason);
            }
        }
    });
    Ok(())
}

async fn restore(
    State(shared): State<Shared>,
    Extension(journal): Extension<Journal>,
) -> Result<StatusCode, HttpError> {
    start_restore(&shared, &journal, false)?;
    Ok(StatusCode::ACCEPTED)
}

fn control_error(error: std::io::Error) -> HttpError {
    if error.kind() == io::ErrorKind::PermissionDenied
        && error.to_string() == control::REAL_NAME_REQUIRED
    {
        return (StatusCode::FORBIDDEN, control::REAL_NAME_REQUIRED.into());
    }
    (StatusCode::BAD_GATEWAY, error.to_string())
}

async fn logout(
    State(shared): State<Shared>,
    Extension(journal): Extension<Journal>,
    Extension(run): Extension<crate::engine_run::EngineRun>,
) -> Result<StatusCode, HttpError> {
    tokio::task::spawn_blocking(move || {
        let op = journal.begin("网页", "账号", "退出登录");
        let started = Instant::now();
        let result = (|| {
            let mut state = lock(&shared)?;
            if state.restoring {
                return Err((StatusCode::CONFLICT, "正在恢复登录，请稍后再试。".into()));
            }
            if let Some(store) = &state.store {
                store.clear().map_err(|error| {
                    op.step(Step::new(
                        "清除本地凭据",
                        Outcome::Failed,
                        error_detail(&error),
                    ));
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "无法删除已保存的会话。".into(),
                    )
                })?;
            }
            run.stop_current();
            state.clear_session();
            session_check(
                &op,
                started,
                Outcome::Skipped,
                "已退出登录，保存的会话已清除。",
            );
            Ok(StatusCode::NO_CONTENT)
        })();
        op.finish_http(&result, |_| (Outcome::Passed, "已退出登录。".into()));
        result
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "退出登录处理异常。".into(),
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn startup_restore_reserves_the_session_during_component_initialization() {
        let shared = Arc::new(Mutex::new(LoginState {
            restoring: true,
            ..Default::default()
        }));
        let journal = Journal::default();

        assert!(matches!(
            start_restore(&shared, &journal, false),
            Err((StatusCode::CONFLICT, _))
        ));
        let result = logout(
            State(shared.clone()),
            Extension(journal.clone()),
            Extension(Default::default()),
        )
        .await;
        assert!(matches!(result, Err((StatusCode::CONFLICT, _))));

        assert!(matches!(
            start_restore(&shared, &journal, true),
            Err((StatusCode::NOT_FOUND, _))
        ));
        assert!(!shared.lock().unwrap().restoring);
    }

    #[tokio::test]
    async fn memory_session_clears_restore_notice_and_logs_out() {
        let journal = Journal::default();
        let op = journal.begin("测试", "账号", "会话");
        let mut state = LoginState {
            can_retry_restore: true,
            notice: Some("旧提示".into()),
            ..Default::default()
        };
        let account = serde_json::from_value(serde_json::json!({
            "phone":"10000000000", "token":"fixture-token"
        }))
        .unwrap();
        state.establish(account, None, &op, Instant::now());
        let shared = Arc::new(Mutex::new(state));
        let Json(active) = status(State(shared.clone())).await.unwrap();
        assert!(active.authenticated && !active.persisted && !active.can_retry_restore);
        assert_eq!(active.account_label.as_deref(), Some("100****0000"));
        assert!(active.notice.unwrap().contains("内存"));
        let result = logout(
            State(shared.clone()),
            Extension(journal),
            Extension(Default::default()),
        )
        .await
        .unwrap();
        assert_eq!(result, StatusCode::NO_CONTENT);
        let Json(inactive) = status(State(shared)).await.unwrap();
        assert!(
            !inactive.authenticated
                && inactive.account_label.is_none()
                && inactive.notice.is_none()
        );
    }
}
