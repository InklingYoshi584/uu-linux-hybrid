use super::*;

// Exercise the Rust writer, the C loader and the installed DLL without a real
// node or credentials. The child has only loopback and a scratch TUN.
#[test]
#[ignore = "requires installed components, Wine, user namespaces and /dev/net/tun"]
fn sni_dns_mapping() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("UU_TUN_PARENT_NETNS").is_none() {
        let settings = crate::config::get()?;
        let scratch = crate::components::Scratch::new(&settings.install_temp_dir, "sni")?;
        let mut cmd = isolated_command("tun::sni_tests::sni_dns_mapping", "60s")?;
        crate::wine::capture::prepare_worker(&mut cmd, crate::wine::capture::preflight()?);
        let status = cmd
            .args(["--ignored", "--exact", "--nocapture"])
            .env("UU_CACHE_DIR", &scratch.0)
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    require_isolation()?;
    let mut tun = Tun::create()?;
    ip(&["link", "set", "lo", "up"])?;
    ip(&["link", "set", &tun.name, "up"])?;
    configure_route(&tun)?;
    let _sink = UdpSocket::bind((PROBE_DNS, 53))?;
    let bridge = UdpSocket::bind("127.0.0.1:0")?;
    bridge.set_read_timeout(Some(Duration::from_millis(100)))?;
    let grant: RouteGrant = serde_json::from_value(serde_json::json!({
        "node": "127.0.0.1", "port": 42000, "netask_port": 42001,
        "username": "fixture-user-12345678", "password": "fixture-pass-12345678",
        "game": "0123456789abcdef01234567", "tun_dns_mask": 15,
        "sni": {
            "hosts": r"explicit\.example 192.0.2.21_default\.example",
            "default_ip": "192.0.2.22", "port_offset": 1000, "extension_port": 8443, "update_port": 8444
        }
    }))?;
    let mut process =
        Client::new()?.start_route(bridge.local_addr()?.port(), tun.index()?, Some(&grant))?;
    let mut probes = None;
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut buf = [0; 4096];
    while process.child.try_wait()?.is_none() {
        assert!(Instant::now() < deadline, "DNS fixture timed out");
        match bridge.recv_from(&mut buf) {
            Ok((n, peer)) => match &buf[..n] {
                [op @ (b'A' | b'D'), ..] => {
                    let action = if *op == b'A' { "replace" } else { "del" };
                    ip(&["addr", action, BRIDGE_ADDRESS, "dev", &tun.name])?;
                    bridge.send_to(&[1], peer)?;
                }
                b"R" if probes.is_none() => probes = Some(thread::spawn(check_mappings)),
                [b'F', packet @ ..] => tun.inject(packet)?,
                b"X" => panic!("DNS capture failed"),
                _ => {}
            },
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e.into()),
        }
        if probes.as_ref().is_some_and(thread::JoinHandle::is_finished) {
            drop(process.child.stdin.take());
        }
    }
    probes.expect("engine did not start").join().unwrap()?;
    assert!(process.child.wait()?.success());
    Ok(())
}

fn check_mappings() -> io::Result<()> {
    for host in ["explicit.example", "default.example"] {
        let out = route_dns(host)?.wait_with_output()?;
        if !out.status.success()
            || !String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|s| s.parse::<Ipv4Addr>().is_ok())
        {
            return Err(io::Error::other(format!("no mapping for {host}")));
        }
    }
    Ok(())
}
