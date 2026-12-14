use std::{
    io,
    net::{IpAddr, Ipv4Addr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};
pub use uu_linux_hybrid_hostd::dns::{ENGINE_DNS_PORT, MAX_PACKET, Question, SYSTEM_DNS_PORT};
fn host_patterns(rules: &str, resolve_hosts: &str) -> regex::bytes::RegexSet {
    let normalized = resolve_hosts.replace(r"\.", ".");
    let resolve_domains = normalized
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.' && ch != '-')
        .filter(|name| crate::steam_probe::valid_host(name))
        .map(|name| format!("(?i)^{}$", regex::escape(name)));
    let resolve_suffixes = normalized
        .split('_')
        .map(|rule| rule.trim_start_matches(['!', '+', '-']))
        .filter_map(|rule| rule.strip_prefix("*.").or_else(|| rule.strip_prefix(".*.")))
        .filter(|name| crate::steam_probe::valid_host(name))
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

pub fn start_engine_gateway(rules: &str, resolve_hosts: &str) -> io::Result<()> {
    let patterns = host_patterns(rules, resolve_hosts);
    let listener = Arc::new(UdpSocket::bind((
        uu_linux_hybrid_hostd::PEER,
        ENGINE_DNS_PORT,
    ))?);
    let active = Arc::new(AtomicUsize::new(0));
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
            if !eligible || active.load(Ordering::Relaxed) >= 24 {
                let _ = listener.send_to(&question.reply(packet, &[]), source);
                continue;
            }
            let packet = packet.to_vec();
            let listener = Arc::clone(&listener);
            let active = Arc::clone(&active);
            active.fetch_add(1, Ordering::Relaxed);
            thread::spawn(move || {
                let _ = serve_engine_query(&listener, &packet, source, question, &host);
                active.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
    Ok(())
}

fn serve_engine_query(
    listener: &UdpSocket,
    packet: &[u8],
    source: std::net::SocketAddr,
    question: Question,
    host: &str,
) -> io::Result<()> {
    let output = crate::tun::route_dns(host)?.wait_with_output()?;
    let answers = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<Ipv4Addr>().ok())
        .take(32)
        .collect::<Vec<_>>();
    if !output.status.success() || answers.is_empty() {
        return Err(io::Error::other("引擎未返回该域名的 DNS 映射"));
    }
    listener.send_to(&question.reply(packet, &answers), source)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
