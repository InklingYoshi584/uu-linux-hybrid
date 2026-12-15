use super::{HttpError, Shared, lock};
use crate::{
    diagnostics::error_detail,
    journal::{Journal, Outcome, Step},
};
use axum::{Extension, Json, Router, extract::State, http::StatusCode, routing::post};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use uu_linux_hybrid::control::{self, SmsChallenge, SmsError};

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/account/sms/send", post(send))
        .route("/api/account/sms/verify", post(verify))
}

#[derive(Default)]
pub(super) struct SmsState {
    last_send: Option<Instant>,
    pending: Option<Pending>,
}

impl SmsState {
    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }

    pub(super) fn active(&mut self) -> bool {
        self.expire_challenge();
        self.pending.is_some()
    }

    fn expire_challenge(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.created.elapsed() >= CHALLENGE_LIFETIME)
        {
            self.pending = None;
        }
    }
}
const RESEND_DELAY: Duration = Duration::from_secs(60);
const CHALLENGE_LIFETIME: Duration = Duration::from_secs(300);

struct Pending {
    id: String,
    created: Instant,
    challenge: SmsChallenge,
}

#[derive(Deserialize)]
struct PhoneInput {
    phone: String,
}

#[derive(Deserialize)]
struct CodeInput {
    attempt: String,
    code: String,
}

#[derive(Serialize)]
struct SendResult {
    result: u16,
    attempt: Option<String>,
}

#[derive(Serialize)]
struct VerifyResult {
    result: u16,
    authenticated: bool,
}

async fn send(
    State(shared): State<Shared>,
    Extension(journal): Extension<Journal>,
    Json(input): Json<PhoneInput>,
) -> Result<Json<SendResult>, HttpError> {
    tokio::task::spawn_blocking(move || {
        let op = journal.begin("网页", "账号", "发送登录短信");
        let result = (|| {
            let mut state = lock(&shared)?;
            if state.account.is_some() {
                return Err((StatusCode::CONFLICT, "网易账号已登录。".into()));
            }
            if state.restoring {
                return Err((StatusCode::CONFLICT, "正在恢复登录，请稍后再试。".into()));
            }
            if state
                .sms
                .last_send
                .is_some_and(|start| start.elapsed() < RESEND_DELAY)
            {
                return Err((StatusCode::TOO_MANY_REQUESTS, "请间隔 60 秒再试。".into()));
            }

            let mut nonce = [0; 24];
            openssl::rand::rand_bytes(&mut nonce).map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "无法建立本地登录尝试。".into(),
                )
            })?;
            let id: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
            let build = state.selected_component()?.build;
            let outcome = control::send_login_sms(input.phone.trim().to_owned(), build);
            if !matches!(outcome, Err(SmsError::InvalidPhone)) {
                state.sms.last_send = Some(Instant::now());
            }
            let (result, challenge) = outcome.map_err(|error| {
                let error = sms_error(error);
                op.step(Step::new("短信请求", Outcome::Failed, &error.1));
                error
            })?;
            let attempt = challenge.map(|challenge| {
                state.sms.pending = Some(Pending {
                    id: id.clone(),
                    created: Instant::now(),
                    challenge,
                });
                id
            });
            Ok(Json(SendResult { result, attempt }))
        })();
        op.finish_http(&result, |Json(reply)| {
            if reply.attempt.is_some() {
                (
                    Outcome::Passed,
                    format!("网易已受理发码请求（结果码 {}）。", reply.result),
                )
            } else {
                (
                    Outcome::Failed,
                    format!("网易未建立短信验证会话（结果码 {}）。", reply.result),
                )
            }
        });
        result
    })
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "发码处理异常。".into()))?
}

async fn verify(
    State(shared): State<Shared>,
    Extension(journal): Extension<Journal>,
    Json(input): Json<CodeInput>,
) -> Result<Json<VerifyResult>, HttpError> {
    let op = journal.begin("网页", "账号", "验证登录短信");
    let started = Instant::now();
    if input.code.len() != 6 || !input.code.bytes().all(|byte| byte.is_ascii_digit()) {
        op.finish(Outcome::Failed, "验证码格式无效，需要 6 位数字。");
        return Err((StatusCode::BAD_REQUEST, "请输入 6 位短信验证码。".into()));
    }
    tokio::task::spawn_blocking(move || {
        let result = (|| {
            let mut state = lock(&shared)?;
            state.sms.expire_challenge();
            let Some(mut pending) = state
                .sms
                .pending
                .take_if(|pending| pending.id == input.attempt)
            else {
                return Err((
                    StatusCode::GONE,
                    "本次短信会话已结束，请重新获取验证码。".into(),
                ));
            };
            let reply = pending.challenge.verify(&input.code).map_err(|error| {
                op.step(Step::new(
                    "短信验证应答",
                    Outcome::Failed,
                    error_detail(&error),
                ));
                (
                    StatusCode::BAD_GATEWAY,
                    "未能确认网易验证结果。本次连接已结束，可重新获取验证码。".into(),
                )
            })?;
            if reply.result == 200 {
                let token = reply
                    .token
                    .filter(|token| !token.is_empty())
                    .ok_or_else(|| {
                        let reason = "网易应答缺少账号会话，登录未建立。";
                        op.step(Step::new("建立账号会话", Outcome::Failed, reason));
                        (StatusCode::BAD_GATEWAY, reason.into())
                    })?;
                let account = pending.challenge.into_account(token);
                state.establish(account, None, &op, started);
            } else {
                state.sms.pending = Some(pending);
            }
            Ok(Json(VerifyResult {
                result: reply.result,
                authenticated: state.account.is_some(),
            }))
        })();
        op.finish_http(&result, |Json(reply)| {
            if reply.authenticated {
                (Outcome::Passed, "网易已接受验证，账号会话已建立。".into())
            } else {
                (
                    Outcome::Failed,
                    format!("网易未接受验证（结果码 {}）。", reply.result),
                )
            }
        });
        result
    })
    .await
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "验证码处理异常。".into()))?
}

fn sms_error(error: SmsError) -> HttpError {
    match error {
        SmsError::InvalidPhone => (
            StatusCode::BAD_REQUEST,
            "请输入 11 位中国大陆手机号。".into(),
        ),
        SmsError::Prepare(error) => (
            StatusCode::BAD_GATEWAY,
            format!(
                "网易访客会话初始化失败（{}），发码尚未发出。",
                error_detail(&error)
            ),
        ),
        SmsError::GuestRejected(result) => (
            StatusCode::BAD_GATEWAY,
            format!("网易未接受访客会话初始化（{result}），发码尚未发出。"),
        ),
        SmsError::Send(error) => (
            StatusCode::BAD_GATEWAY,
            format!(
                "未能确认网易发码结果（{}），请先检查手机是否收到短信。",
                error_detail(&error)
            ),
        ),
    }
}
