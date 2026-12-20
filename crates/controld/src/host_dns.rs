use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{Arc, Mutex},
    thread,
};
pub use uu_linux_hybrid_hostd::dns::{ENGINE_DNS_PORT, MAX_PACKET, Question, SYSTEM_DNS_PORT};
fn host_patterns(rules: &str, resolve_hosts: &str) -> regex::bytes::RegexSet {
    let normalized = resolve_hosts.replace(r"\.", ".");
    let resolve_domains = normalized
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.' && ch != '-')
        .filter(|name| crate::route::valid_host(name))
        .map(|name| format!("(?i)^{}$", regex::escape(name)));
    let resolve_suffixes = normalized
        .split('_')
        .map(|rule| rule.trim_start_matches(['!', '+', '-']))
        .filter_map(|rule| rule.strip_prefix("*.").or_else(|| rule.strip_prefix(".*.")))
        .filter(|name| crate::route::valid_host(name))
        .map(|name| format!(r"(?i)^.+\.{}$", regex::escape(name)));
    let patterns = rules
        .split('_')
        .filter_map(|rule| rule.split_whitespace().next())
        .map(|name| name.trim_start_matches(['!', '+']))
        .map(|name| name.split_once(':').map_or(name, |(pattern, _)| pattern))
        .filter(|name| !name.is_empty() && name.len() <= 256)
        .map(|name| format!("(?i)^(?:{name})$"))
        .filter(|pattern| {
            regex::bytes::RegexBuilder::new(pattern)
                .unicode(false)
                .size_limit(256 * 1024)
                .build()
                .is_ok()
        });
    regex::bytes::RegexSetBuilder::new(patterns.chain(resolve_domains).chain(resolve_suffixes))
        .unicode(false)
        .size_limit(4 * 1024 * 1024)
        .build()
        .unwrap_or_else(|_| regex::bytes::RegexSet::empty())
}

type Waiter = (Question, Vec<u8>, SocketAddr);
type Pending = HashMap<String, Vec<Waiter>>;

enum Lookup {
    Start,
    Joined,
    Busy,
}

fn enqueue(pending: &mut Pending, host: &str, waiter: Waiter) -> Lookup {
    if let Some(waiters) = pending.get_mut(host) {
        if waiters.len() >= 32 {
            return Lookup::Busy;
        }
        waiters.push(waiter);
        return Lookup::Joined;
    }
    if pending.len() >= 24 {
        return Lookup::Busy;
    }
    pending.insert(host.to_owned(), vec![waiter]);
    Lookup::Start
}

pub fn start_engine_gateway(rules: &str, resolve_hosts: &str) -> io::Result<()> {
    let patterns = host_patterns(rules, resolve_hosts);
    let listener = Arc::new(UdpSocket::bind((
        uu_linux_hybrid_hostd::PEER,
        ENGINE_DNS_PORT,
    ))?);
    // Coalesce A/AAAA/HTTPS probes for the same name only while dig runs.
    let pending = Arc::new(Mutex::new(Pending::new()));
    thread::spawn(move || {
        let mut buffer = [0; MAX_PACKET];
        while let Ok((size, source)) = listener.recv_from(&mut buffer) {
            let packet = &buffer[..size];
            let Some(question) = Question::parse(packet) else {
                continue;
            };
            if source.ip() != IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)) || !question.is_ipv4() {
                continue;
            }
            let Some(host) = question.hostname(packet) else {
                continue;
            };
            // The prefilter only decides whether to ask the official engine. Actual
            // redirection requires an engine-generated address for the whole QNAME.
            let eligible = patterns.is_empty() || patterns.is_match(host.as_bytes());
            if !eligible {
                let _ = listener.send_to(&question.reply(packet, &[]), source);
                continue;
            }
            let host = host.to_ascii_lowercase();
            let lookup = enqueue(
                &mut pending.lock().unwrap(),
                &host,
                (question, packet.to_vec(), source),
            );
            match lookup {
                Lookup::Joined => continue,
                Lookup::Busy => {
                    let mut busy = question.reply(packet, &[]);
                    busy[3] |= 2; // SERVFAIL, not an unmatched domain
                    let _ = listener.send_to(&busy, source);
                    continue;
                }
                Lookup::Start => {}
            }
            let pending = Arc::clone(&pending);
            let listener = Arc::clone(&listener);
            thread::spawn(move || {
                let output =
                    crate::tun::route_dns(&host).and_then(|child| child.wait_with_output());
                let waiters = pending.lock().unwrap().remove(&host).unwrap();
                for (question, packet, source) in waiters {
                    let reply = engine_reply(question, &packet, output.as_ref().ok());
                    let _ = listener.send_to(&reply, source);
                }
            });
        }
    });
    Ok(())
}

// An empty reply tells hostd to use its original resolver immediately.
// Never forward partial stdout from a failed lookup as an engine mapping.
fn engine_reply(
    question: Question,
    packet: &[u8],
    output: Option<&std::process::Output>,
) -> Vec<u8> {
    let Some(output) = output else {
        return question.reply(packet, &[]);
    };
    if !output.status.success() {
        return question.reply(packet, &[]);
    }
    let answers = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<Ipv4Addr>().ok())
        .take(32)
        .collect::<Vec<_>>();
    question.reply(packet, &answers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_queries_share_capacity_even_at_limit() {
        let packet = b"\x01\x02\x01\0\0\x01\0\0\0\0\0\0\x04test\x07example\0\0\x01\0\x01";
        let waiter = || {
            (
                Question::parse(packet).unwrap(),
                packet.to_vec(),
                SocketAddr::from(([127, 0, 0, 1], 53)),
            )
        };
        let mut pending = Pending::new();
        for i in 0..24 {
            assert!(matches!(
                enqueue(&mut pending, &i.to_string(), waiter()),
                Lookup::Start
            ));
        }
        assert!(matches!(
            enqueue(&mut pending, "extra", waiter()),
            Lookup::Busy
        ));
        assert!(matches!(
            enqueue(&mut pending, "0", waiter()),
            Lookup::Joined
        ));
        assert_eq!(pending.remove("0").unwrap().len(), 2);
        assert!(matches!(
            enqueue(&mut pending, "extra", waiter()),
            Lookup::Start
        ));
    }

    #[test]
    fn completed_lookups_always_answer_hostd() {
        use std::{
            os::unix::process::ExitStatusExt,
            process::{ExitStatus, Output},
        };
        let packet = b"\x01\x02\x01\0\0\x01\0\0\0\0\0\0\x04test\x07example\0\0\x01\0\x01";
        let q = Question::parse(packet).unwrap();
        let output = |status, stdout: &[u8]| {
            Ok::<_, io::Error>(Output {
                status: ExitStatus::from_raw(status << 8),
                stdout: stdout.into(),
                stderr: vec![],
            })
        };
        for result in [
            Err(io::ErrorKind::NotFound.into()),
            output(9, b"192.0.2.9"),
            output(0, b""),
        ] {
            assert_eq!(
                engine_reply(q, packet, result.as_ref().ok()),
                q.reply(packet, &[])
            );
        }
        assert_eq!(
            engine_reply(q, packet, output(0, b"192.0.2.9\n").as_ref().ok()),
            q.reply(packet, &[Ipv4Addr::new(192, 0, 2, 9)])
        );
    }

    #[test]
    fn accepts_unescaped_dots_in_official_ascii_domain_patterns() {
        let rules = r"!music.nintendo.com 192.0.2.7_!cdn\.accounts\.nintendo\.com 192.0.2.8";
        let patterns = host_patterns(
            rules,
            r"https://launcher.store.epicgames.com,source_+*\.suffix\.example",
        );
        assert!(patterns.is_match(b"MUSIC.NINTENDO.COM"));
        assert!(patterns.is_match(b"cdn.accounts.nintendo.com"));
        assert!(patterns.is_match(b"launcher.store.epicgames.com"));
        assert!(patterns.is_match(b"child.suffix.example"));
        assert!(!patterns.is_match(b"store.epicgames.com"));
        assert!(!patterns.is_match(b"suffix.example"));
        assert!(!patterns.is_match(b"music.nintendo.com.example"));
    }
}
