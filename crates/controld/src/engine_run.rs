use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

use serde::Serialize;

use crate::{
    journal::{Operation, Outcome, Step},
    route::Namespace,
};

#[derive(Clone, Default)]
pub struct EngineRun {
    slot: Arc<Mutex<Slot>>,
    start: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone, Serialize)]
pub struct Failure {
    id: u64,
    gid: String,
    game: String,
    detail: String,
}

#[derive(Default)]
struct Slot {
    failure: Option<Failure>,
    receiver: Option<std::os::unix::net::UnixDatagram>,
    shutting_down: bool,
    last_id: u64,
    metrics: Option<crate::metrics::Metrics>,
    active: Option<Activity>,
    checks: Option<SyncSender<CheckRequest>>,
}

#[derive(Clone, Serialize)]
pub struct Activity {
    pub id: u64,
    pub gid: String,
    game: String,
    pub node: String,
    pub node_index: usize,
    pub component_build: i32,
    #[serde(skip)]
    pub revision: u64,
    pub ready: bool,
    pub host_connected: bool,
    steam_id: Option<u32>,
    steam_status: Option<String>,
    pub stopping: bool,
    #[serde(skip)]
    cancel: Arc<AtomicBool>,
}

pub enum Stop {
    Requested,
    AlreadyStopping,
    Idle,
    Stale,
}

type ProbeResult = io::Result<(u16, usize)>;

struct CheckRequest {
    host: String,
    reply: oneshot::Sender<ProbeResult>,
}

pub struct Guard {
    run: EngineRun,
    id: u64,
    cancel: Arc<AtomicBool>,
    checks: Receiver<CheckRequest>,
}

impl Slot {
    fn sample(&mut self) {
        if let (Some(rx), Some(m)) = (&self.receiver, &mut self.metrics) {
            m.drain(rx);
        }
    }
}
impl EngineRun {
    pub fn try_start(&self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let start = self.start.clone().try_lock_owned().ok()?;
        (!self.slot.lock().unwrap().shutting_down).then_some(start)
    }

    pub fn begin(
        &self,
        gid: String,
        game: String,
        node: String,
        node_index: usize,
        revision: u64,
        component_build: i32,
    ) -> Option<Guard> {
        let mut slot = self.slot.lock().unwrap();
        if slot.active.is_some() || slot.shutting_down {
            return None;
        }
        slot.failure = None;
        slot.last_id += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        let (checks, receiver) = mpsc::sync_channel(1);
        slot.checks = Some(checks);
        slot.active = Some(Activity {
            id: slot.last_id,
            gid,
            game,
            node,
            node_index,
            revision,
            component_build,
            ready: false,
            host_connected: false,
            steam_id: None,
            steam_status: None,
            stopping: false,
            cancel: Arc::clone(&cancel),
        });
        Some(Guard {
            run: self.clone(),
            id: slot.last_id,
            cancel,
            checks: receiver,
        })
    }

    pub fn failure(&self) -> Option<Failure> {
        self.slot.lock().unwrap().failure.clone()
    }
    pub fn metrics(&self) -> Option<crate::metrics::Snapshot> {
        let mut slot = self.slot.lock().unwrap();
        slot.sample();
        Some(slot.metrics.as_ref()?.snapshot(slot.active.as_ref()?.id))
    }
    pub fn activity(&self) -> Option<Activity> {
        self.slot.lock().unwrap().active.clone()
    }

    pub fn verify(
        &self,
        host: String,
        steam_only: bool,
    ) -> Result<oneshot::Receiver<ProbeResult>, &'static str> {
        let slot = self.slot.lock().unwrap();
        if !slot.active.as_ref().is_some_and(|active| {
            active.ready && !active.stopping && (!steam_only || active.gid == crate::route::GAME)
        }) {
            return Err(if steam_only {
                "请先启动 Steam 商店路由会话。"
            } else {
                "请先启动游戏的路由会话。"
            });
        }
        let (reply, result) = oneshot::channel();
        slot.checks
            .as_ref()
            .unwrap()
            .try_send(CheckRequest { host, reply })
            .map_err(|_| "路由会话正在处理检测。")?;
        Ok(result)
    }

    pub fn shutdown(&self) {
        let mut slot = self.slot.lock().unwrap();
        slot.shutting_down = true;
        if let Some(active) = &mut slot.active {
            active.cancel.store(true, Ordering::Release);
            active.stopping = true;
        }
    }

    pub fn stop_current(&self) {
        if let Some(active) = self.activity() {
            self.stop(active.id);
        }
    }

    pub fn stop(&self, id: u64) -> Stop {
        let mut slot = self.slot.lock().unwrap();
        match &mut slot.active {
            Some(active) if active.id == id && active.stopping => Stop::AlreadyStopping,
            Some(active) if active.id == id => {
                active.cancel.store(true, Ordering::Release);
                active.stopping = true;
                Stop::Requested
            }
            None => Stop::Idle,
            _ => Stop::Stale,
        }
    }
}

impl Guard {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn serve(
        self,
        grant: &uu_linux_hybrid::control::RouteGrant,
        mut session: Namespace,
        op: Operation,
    ) {
        let started = Instant::now();
        let mut steps = Vec::new();
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let active = if self.cancel_flag().load(Ordering::Acquire) {
                Ok(())
            } else {
                session.finish_route(grant, None).and_then(|()| {
                    self.run_session(&mut session, &op, started)
                        .map_err(Into::into)
                })
            };
            let rollback = session
                .release_host()
                .inspect(|result| {
                    steps.push(match result {
                        Ok(()) => Step::new(
                            "宿主机网络回滚",
                            Outcome::Passed,
                            "辅助服务已确认清理本次会话的 DNS 分流、策略路由和虚拟网卡。",
                        ),
                        Err(error) => {
                            Step::new("宿主机网络回滚", Outcome::Failed, error.to_string())
                        }
                    });
                })
                .unwrap_or(Ok(()));
            let stopped = session.stop();
            active?;
            rollback?;
            stopped?;
            Ok(())
        })();
        let (outcome, detail) = match result {
            Ok(()) => (
                Outcome::Passed,
                "路由会话已停止，隔离资源已释放。".to_owned(),
            ),
            Err(error) => (Outcome::Failed, error.to_string()),
        };
        if outcome == Outcome::Failed {
            let mut slot = self.run.slot.lock().unwrap();
            slot.failure = slot.active.as_ref().map(|a| Failure {
                id: a.id,
                gid: a.gid.clone(),
                game: a.game.clone(),
                detail: detail.clone(),
            });
        }
        op.check(
            "acceleration",
            started,
            Step::new("加速控制", outcome, &detail),
            steps,
        );
        op.finish(outcome, detail);
    }

    fn run_session(
        &self,
        session: &mut Namespace,
        op: &Operation,
        started: Instant,
    ) -> io::Result<()> {
        let ready = session.wait_ready(self.cancel_flag());
        if self.cancel_flag().load(Ordering::Acquire) {
            return Ok(());
        }
        ready?;
        let host_connected = session.host_connected();
        let Some(gid) = self.mark_ready(host_connected, session.steam_id) else {
            return Ok(());
        };
        if let Err(e) = crate::recent::record(&gid) {
            tracing::warn!(reason = %e, "无法保存最近加速记录");
        }
        op.check(
            "acceleration",
            started,
            Step::new(
                "加速控制",
                Outcome::Passed,
                "官方路由引擎和隔离 TUN 已就绪。",
            ),
            vec![Step::new(
                "宿主机流量接入",
                if host_connected {
                    Outcome::Passed
                } else {
                    Outcome::Skipped
                },
                if host_connected {
                    "已安装本机 DNS 分流，按官方 DNS 映射建立路由。"
                } else {
                    "当前会话使用隔离网络入口。"
                },
            )],
        );
        self.run.slot.lock().unwrap().receiver = session.metrics.take();
        while !self.cancel_flag().load(Ordering::Acquire) && session.running()? {
            let changed = {
                let mut slot = self.run.slot.lock().unwrap();
                slot.sample();
                if let Some(metrics) = slot.metrics.as_mut() {
                    metrics.game = session.game_traffic();
                }
                slot.active.as_mut().is_some_and(|active| {
                    if active.steam_status.as_deref() == session.steam_status() {
                        return false;
                    }
                    active.steam_status = session.steam_status().map(str::to_owned);
                    true
                })
            };
            if changed {
                let (result, detail) = match session.steam_status() {
                    Some("bound") => (Outcome::Passed, "游戏分流规则已安装"),
                    Some("waiting") => (Outcome::Skipped, "等待 Steam 游戏启动"),
                    _ => (Outcome::Skipped, "游戏分组不可用，仅按域名分流"),
                };
                op.step(Step::new("Steam 分流", result, detail));
            }
            if let Ok(check) = self.checks.recv_timeout(Duration::from_millis(120))
                && !check.reply.is_closed()
            {
                let result = session.verify(&check.host, self.cancel_flag());
                let out_of_sync = result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut);
                let _ = check.reply.send(result);
                if out_of_sync {
                    return Err(io::Error::other("路由检测响应超时，已关闭当前会话"));
                }
            }
        }
        if !self.cancel_flag().load(Ordering::Acquire) {
            return Err(io::Error::other("路由引擎或隔离出口已退出"));
        }
        Ok(())
    }

    fn mark_ready(&self, host_connected: bool, steam_id: Option<u32>) -> Option<String> {
        let mut slot = self.run.slot.lock().unwrap();
        let active = slot.active.as_mut()?;
        if active.stopping || active.ready || self.cancel.load(Ordering::Acquire) {
            return None;
        }
        active.ready = true;
        active.host_connected = host_connected;
        active.steam_id = steam_id;
        let gid = active.gid.clone();
        slot.metrics = Some(crate::metrics::Metrics::new());
        Some(gid)
    }

    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut slot = self.run.slot.lock().unwrap();
        slot.active = None;
        slot.receiver = None;
        slot.metrics = None;
        slot.checks = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_endpoint_drains_samples_while_session_thread_is_busy() {
        let run = EngineRun::default();
        let guard = run
            .begin("a".into(), "A".into(), "node".into(), 0, 1, 5264)
            .unwrap();
        guard.mark_ready(true, None);
        let (rx, tx) = std::os::unix::net::UnixDatagram::pair().unwrap();
        rx.set_nonblocking(true).unwrap();
        run.slot.lock().unwrap().receiver = Some(rx);
        tx.send(br#"[1000,{"up":12,"down":34,"tx":1,"rx":2}]"#)
            .unwrap();
        let sample = serde_json::to_value(run.metrics()).unwrap();
        assert_eq!(sample["totals"]["down"], 34);
    }

    #[test]
    fn only_one_start_can_submit_authorization() {
        let run = EngineRun::default();
        let pending = run.try_start().unwrap();
        assert!(run.clone().try_start().is_none());
        assert!(run.activity().is_none());
        drop(pending);
        assert!(run.try_start().is_some());
    }

    #[test]
    fn shutdown_cancels_active_session_and_rejects_late_commit() {
        let run = EngineRun::default();
        let active = run
            .begin("first".into(), "First".into(), "Node".into(), 0, 1, 5263)
            .unwrap();
        let pending = run.try_start().unwrap();
        run.shutdown();
        assert!(active.cancel_flag().load(Ordering::Acquire));
        drop(active);
        assert!(
            run.begin("late".into(), "Late".into(), "Node".into(), 0, 2, 5263)
                .is_none()
        );
        drop(pending);
        assert!(run.try_start().is_none());
    }

    #[test]
    fn only_first_successful_transition_returns_a_recent_game() {
        let run = EngineRun::default();
        let guard = run
            .begin("a".into(), "First".into(), "Node".into(), 0, 1, 5264)
            .unwrap();
        assert!(run.metrics().is_none());
        assert_eq!(guard.mark_ready(true, None).as_deref(), Some("a"));
        assert!(guard.mark_ready(true, None).is_none());
        assert!(run.metrics().is_some());
        drop(guard);
        assert!(run.metrics().is_none());
        let cancelled = run
            .begin("b".into(), "Next".into(), "Node".into(), 0, 1, 5264)
            .unwrap();
        run.stop(cancelled.id());
        assert!(cancelled.mark_ready(false, None).is_none());
    }

    #[test]
    fn stale_stop_cannot_cancel_the_next_task() {
        let run = EngineRun::default();
        let first = run
            .begin("first".into(), "First".into(), "Node".into(), 0, 1, 5263)
            .unwrap();
        let first_id = run.activity().unwrap().id;
        assert!(
            run.begin("other".into(), "Other".into(), "Node".into(), 0, 1, 5263)
                .is_none()
        );
        assert!(matches!(run.stop(first_id), Stop::Requested));
        assert!(first.cancel_flag().load(Ordering::Acquire));
        drop(first);
        assert!(run.activity().is_none());

        let next = run
            .begin("next".into(), "Next".into(), "Node".into(), 0, 2, 5263)
            .unwrap();
        assert!(matches!(run.stop(first_id), Stop::Stale));
        assert!(!next.cancel_flag().load(Ordering::Acquire));
    }
}
