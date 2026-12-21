// One cumulative datagram per second. Dropping a sample never stalls forwarding.
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    os::{
        fd::AsRawFd,
        unix::{net::UnixDatagram, process::CommandExt},
    },
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub struct Counters {
    pub up: u64,
    pub down: u64,
    pub tx: u64,
    pub rx: u64,
}

pub fn attach(command: &mut Command) -> Option<UnixDatagram> {
    let (rx, tx) = UnixDatagram::pair().ok()?;
    rx.set_nonblocking(true).ok()?;
    command.env("UU_SAMPLE_FD", tx.as_raw_fd().to_string());
    // Only the child inherits the sender. fcntl is async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            libc::fcntl(tx.as_raw_fd(), libc::F_SETFD, 0);
            Ok(())
        });
    }
    Some(rx)
}

pub struct Meter {
    fd: i32,
    start: Instant,
    next: u64,
    pub totals: Counters,
}
impl Meter {
    pub fn new() -> Self {
        let fd = std::env::var("UU_SAMPLE_FD")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(-1);
        if fd >= 3 {
            // Keep the private socket out of Wine and helper processes.
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        Self {
            fd,
            start: Instant::now(),
            next: 1000,
            totals: Counters::default(),
        }
    }
    pub fn tick(&mut self) {
        if self.fd < 3 {
            return;
        }
        let ms = self.start.elapsed().as_millis() as u64;
        if ms < self.next {
            return;
        }
        self.next = (ms / 1000 + 1) * 1000;
        if let Ok(bytes) = serde_json::to_vec(&(ms, self.totals)) {
            // The buffer remains live for this synchronous, nonblocking send.
            unsafe {
                libc::send(
                    self.fd,
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                );
            }
        }
    }
}

#[derive(Clone, Serialize)]
pub struct Sample {
    ms: u64,
    #[serde(flatten)]
    rate: Counters,
}
#[derive(Clone, Copy, Serialize)]
pub struct GameTraffic {
    packets: u64,
    bytes: u64,
    sampled_at_ms: u64,
}
impl GameTraffic {
    pub fn parse(value: &str) -> Option<Self> {
        let (packets, rest) = value.split_once(' ')?;
        let (bytes, sampled_at_ms) = rest.split_once(' ')?;
        Some(Self {
            packets: packets.parse().ok()?,
            bytes: bytes.parse().ok()?,
            sampled_at_ms: sampled_at_ms.parse().ok()?,
        })
    }

    fn fresh(&self) -> bool {
        // A synchronous route check may have delayed reading the host socket.
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        (now.as_millis() as u64)
            .checked_sub(self.sampled_at_ms)
            .is_some_and(|age| age < 9000)
    }
}
#[derive(Serialize)]
pub struct Snapshot {
    game: Option<GameTraffic>,
    id: u64,
    elapsed_ms: u64,
    totals: Counters,
    history: Vec<Sample>,
}
pub struct Metrics {
    pub game: Option<GameTraffic>,
    start: Instant,
    ms: u64,
    totals: Counters,
    history: VecDeque<Sample>,
}
impl Metrics {
    pub fn new() -> Self {
        Self {
            game: None,
            start: Instant::now(),
            ms: 0,
            totals: Counters::default(),
            history: VecDeque::new(),
        }
    }
    pub fn drain(&mut self, rx: &UnixDatagram) {
        let mut buf = [0; 256];
        while let Ok(n) = rx.recv(&mut buf) {
            if let Ok((ms, c)) = serde_json::from_slice(&buf[..n]) {
                self.push(ms, c)
            }
        }
    }
    fn push(&mut self, ms: u64, c: Counters) {
        if ms <= self.ms {
            return;
        }
        let dt = ms - self.ms;
        // The worker samples on whole-second boundaries, with poll jitter.
        let missed = ms / 1000 > self.ms / 1000 + 1;
        let rate = |now: u64, prev| {
            now.saturating_sub(prev)
                .saturating_mul(1000)
                .saturating_add(dt / 2)
                / dt
        };
        let p = self.totals;
        self.ms = ms;
        self.totals = c;
        self.history.retain(|s| ms - s.ms < 300_000);
        if missed {
            return;
        }
        if self.history.len() == 300 {
            self.history.pop_front();
        }
        self.history.push_back(Sample {
            ms,
            rate: Counters {
                up: rate(c.up, p.up),
                down: rate(c.down, p.down),
                tx: rate(c.tx, p.tx),
                rx: rate(c.rx, p.rx),
            },
        });
    }
    pub fn snapshot(&self, id: u64) -> Snapshot {
        let elapsed_ms = self.start.elapsed().as_millis() as u64;
        Snapshot {
            game: self.game.filter(GameTraffic::fresh),
            id,
            elapsed_ms,
            totals: self.totals,
            history: self
                .history
                .iter()
                .filter(|s| elapsed_ms.saturating_sub(s.ms) < 300_000)
                .cloned()
                .collect(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_samples_expire_without_fabricating_traffic() {
        let mut m = Metrics::new();
        assert!(GameTraffic::parse("0 ?").is_none());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        m.game = GameTraffic::parse(&format!("0 0 {now}"));
        assert_eq!(m.snapshot(1).game.unwrap().packets, 0);
        m.game = GameTraffic::parse(&format!("3 87 {}", now - 10_000));
        assert!(m.snapshot(1).game.is_none());
    }
    #[test]
    fn socket_reports_cumulative_data_and_tolerates_disconnect() {
        let (rx, tx) = UnixDatagram::pair().unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut meter = Meter {
            fd: tx.as_raw_fd(),
            start: Instant::now() - std::time::Duration::from_secs(1),
            next: 1000,
            totals: Counters::default(),
        };
        meter.totals.down = 1024;
        meter.tick();
        let mut m = Metrics::new();
        m.drain(&rx);
        assert_eq!(m.totals.down, 1024);
        drop(rx);
        meter.next = 0;
        meter.tick();
    }
    #[test]
    fn jitter_does_not_hide_a_missing_interval_or_round_one_packet_to_zero() {
        let mut m = Metrics::new();
        m.push(
            1050,
            Counters {
                tx: 1,
                ..Default::default()
            },
        );
        assert_eq!(m.history[0].rate.tx, 1);
        m.push(
            3010,
            Counters {
                tx: 7,
                ..Default::default()
            },
        );
        assert_eq!(m.history.len(), 1);
        assert_eq!(m.totals.tx, 7);
    }

    #[test]
    fn rates_follow_elapsed_time_and_gaps() {
        let mut m = Metrics::new();
        let c = Counters {
            up: 1100,
            down: 2200,
            tx: 11,
            rx: 22,
        };
        m.push(1100, c);
        let r = m.history[0].rate;
        assert_eq!((r.up, r.down, r.tx, r.rx), (1000, 2000, 10, 20));
        m.push(2100, c);
        assert_eq!(m.history[1].rate.down, 0);
        m.push(6100, c);
        assert_eq!(m.history.len(), 2);
        for i in 7..350 {
            m.push(i * 1000, c)
        }
        assert_eq!(m.history.len(), 300);
        assert_eq!(m.history[0].ms, 50000);
    }
}
