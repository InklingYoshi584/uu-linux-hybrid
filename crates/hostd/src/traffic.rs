// One short-lived nft query per interval. Never wait for it in the lease poll loop.
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PERIOD: Duration = Duration::from_secs(3);
const TIMEOUT: Duration = Duration::from_secs(1);

pub(super) struct Sampler {
    next: Instant,
    child: Option<Child>,
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            next: Instant::now() + PERIOD,
            child: None,
        }
    }

    pub fn tick(&mut self, table: &str, revision: u64) {
        let now = Instant::now();
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success()
                        && let Some(output) = child.stdout.take()
                        && let Some((packets, bytes)) = parse(std::io::BufReader::new(output))
                        && let Ok(time) = SystemTime::now().duration_since(UNIX_EPOCH)
                    {
                        let event = crate::protocol::Event::Traffic(crate::protocol::Traffic {
                            packets,
                            bytes,
                            sampled_at_ms: time.as_millis() as u64,
                            revision,
                        });
                        let mut buf = Vec::new();
                        if crate::protocol::send(&mut buf, &event).is_ok() {
                            publish(libc::STDOUT_FILENO, &buf);
                        }
                    }
                    self.child = None;
                }
                Ok(None) if now < self.next - PERIOD + TIMEOUT => {}
                _ => {
                    let _ = child.kill();
                }
            }
        } else if now >= self.next {
            self.next = now + PERIOD;
            self.child = Command::new("/usr/sbin/nft")
                .args(["-jn", "list", "chain", "inet", table, "hits"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok();
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn parse(input: impl Read) -> Option<(u64, u64)> {
    let data: serde_json::Value = serde_json::from_reader(input.take(65536)).ok()?;
    let counter = data["nftables"]
        .as_array()?
        .iter()
        .filter_map(|entry| entry["rule"]["expr"].as_array())
        .flatten()
        .find_map(|expr| expr.get("counter"))?;
    Some((counter["packets"].as_u64()?, counter["bytes"].as_u64()?))
}

fn publish(fd: libc::c_int, line: &[u8]) {
    // The controller socket is also used for lifecycle events. Do not queue
    // telemetry behind unread events. The offline fixture uses a pipe.
    let mut pending: libc::c_int = 0;
    unsafe {
        if libc::ioctl(fd, libc::TIOCOUTQ, &mut pending) == 0 {
            if pending == 0 {
                libc::send(
                    fd,
                    line.as_ptr().cast(),
                    line.len(),
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                );
            }
        } else {
            let mut event = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            if libc::poll(&mut event, 1, 0) == 1 && event.revents == libc::POLLOUT {
                libc::write(fd, line.as_ptr().cast(), line.len());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_missing_sample_is_not_zero() {
        assert_eq!(parse(&b"{}"[..]), None);
        assert_eq!(parse(&b"bad"[..]), None);
        let json = br#"{"nftables":[{"metainfo":{}},{"rule":{"expr":[{"counter":{"packets":0,"bytes":0}}]}}]}"#;
        assert_eq!(parse(&json[..]), Some((0, 0)));
    }

    #[test]
    fn slow_controller_skips_samples_until_drained() {
        use std::os::{fd::AsRawFd, unix::net::UnixStream};
        let (sender, mut reader) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let mut buf = [0; 32];
        publish(sender.as_raw_fd(), b"first");
        publish(sender.as_raw_fd(), b"skip");
        assert_eq!(reader.read(&mut buf).unwrap(), 5);
        publish(sender.as_raw_fd(), b"next");
        assert_eq!(reader.read(&mut buf).unwrap(), 4);
    }

    #[test]
    fn hung_query_is_killed() {
        let mut sampler = Sampler::new();
        sampler.child = Some(Command::new("sleep").arg("20").spawn().unwrap());
        sampler.next = Instant::now() + PERIOD - TIMEOUT;
        sampler.tick("unused", 1);
        assert!(!sampler.child.as_mut().unwrap().wait().unwrap().success());
    }
}
