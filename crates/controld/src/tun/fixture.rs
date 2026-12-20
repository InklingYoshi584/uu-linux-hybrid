use super::*;
pub fn echo_fixture() -> Result<(), Box<dyn std::error::Error>> {
    require_isolation()?;
    let mut tun = Tun::create()?;
    for args in [
        ["addr", "add", "192.0.2.1/24", "dev", &tun.name],
        ["link", "set", "dev", &tun.name, "up"],
    ] {
        if !Command::new("ip").args(args).status()?.success() {
            return Err("无法配置隔离 TUN 网卡".into());
        }
    }

    let app = UdpSocket::bind("192.0.2.1:0")?;
    app.connect("192.0.2.2:42000")?;
    app.set_read_timeout(Some(Duration::from_secs(2)))?;
    let payload = b"uu-linux-hybrid TUN fixture";
    app.send(payload)?;
    let mut packet = [0; 1500];
    loop {
        let size = tun.receive(&mut packet)?;
        let frame = &mut packet[..size];
        if size != 28 + payload.len()
            || frame[0] != 0x45
            || frame[9] != 17
            || frame[12..20] != [192, 0, 2, 1, 192, 0, 2, 2]
            || frame[22..24] != 42000_u16.to_be_bytes()
            || &frame[28..] != payload
        {
            continue;
        }
        // Reversing source and destination preserves the IP and UDP checksums.
        for index in 12..16 {
            frame.swap(index, index + 4);
        }
        frame.swap(20, 22);
        frame.swap(21, 23);
        tun.inject(frame)?;
        break;
    }
    let mut reply = [0; 256];
    let size = app.recv(&mut reply)?;
    if &reply[..size] != payload {
        return Err("TUN 应答数据不匹配".into());
    }
    let name = CString::new(tun.name.as_str())?;
    drop(tun);
    if unsafe { libc::if_nametoindex(name.as_ptr()) } != 0 {
        return Err("关闭描述符后 TUN 网卡仍存在".into());
    }
    println!("隔离 Linux TUN IPv4/UDP 双向收发通过，网卡已释放。");
    Ok(())
}

pub(super) fn configure_fixture_route(tun: &Tun) -> io::Result<()> {
    let host_route = format!("{ORIGIN_IP}/32");
    // Only the fixture clients use the TUN route. The DLL's unbound sockets reach loopback.
    ip(&["addr", "add", &host_route, "dev", "lo"])?;
    ip(&[
        "route",
        "add",
        &host_route,
        "dev",
        &tun.name,
        "table",
        "100",
    ])?;
    ip(&["rule", "add", "pref", "20", "lookup", "local"])?;
    ip(&[
        "rule", "add", "pref", "10", "from", BRIDGE_IP, "to", ORIGIN_IP, "lookup", "100",
    ])?;
    ip(&["rule", "del", "pref", "0", "lookup", "local"])?;
    let sysctl = format!("/proc/sys/net/ipv4/conf/{}", tun.name);
    fs::write(format!("{sysctl}/accept_local"), "1")?;
    fs::write(format!("{sysctl}/rp_filter"), "0")
}

pub(super) fn start_udp_fixture() -> Receiver<io::Result<()>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let result = check_udp_fixture()
            .map_err(|error| io::Error::new(error.kind(), format!("本地 UDP 往返失败（{error}）")));
        let _ = send.send(result);
    });
    receive
}

pub(super) fn check_udp_fixture() -> io::Result<()> {
    const REQUEST: &[u8] = b"uu-linux-hybrid UDP request";
    const RESPONSE: &[u8] = b"uu-linux-hybrid UDP response";
    let origin = UdpSocket::bind((ORIGIN_IP, ORIGIN_PORT))?;
    let client = UdpSocket::bind((BRIDGE_IP, 0))?;
    origin.set_read_timeout(Some(Duration::from_secs(5)))?;
    client.set_read_timeout(Some(Duration::from_secs(5)))?;
    client.connect((ORIGIN_IP, ORIGIN_PORT))?;
    client.send(REQUEST)?;
    let mut packet = [0; 128];
    let (size, peer) = origin.recv_from(&mut packet)?;
    if &packet[..size] != REQUEST {
        return Err(io::Error::other("本地源站未收到 UDP 测试请求"));
    }
    origin.send_to(RESPONSE, peer)?;
    let size = client.recv(&mut packet)?;
    if &packet[..size] != RESPONSE {
        return Err(io::Error::other("测试客户端未收到预期 UDP 应答"));
    }
    Ok(())
}

pub(super) fn fixture_curl() -> io::Result<Child> {
    Command::new("curl")
        .args([
            "--noproxy",
            "*",
            "--interface",
            BRIDGE_IP,
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "9",
            &format!("http://{ORIGIN_IP}:{ORIGIN_PORT}/fixture"),
        ])
        .stdout(Stdio::piped())
        .spawn()
}

pub(super) fn respond(origin: TcpListener) -> io::Result<()> {
    let mut fd = [poll_fd(origin.as_raw_fd())];
    wait_readable(&mut fd, 35_000)?;
    if fd[0].revents & libc::POLLIN == 0 {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let (mut stream, _) = origin.accept()?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut request = BufReader::new(&mut stream).take(8192);
    let mut line = Vec::new();
    request.read_until(b'\n', &mut line)?;
    if !line.starts_with(b"GET /fixture HTTP/") {
        return Err(io::Error::other("本地源站未收到测试请求"));
    }
    loop {
        line.clear();
        if request.read_until(b'\n', &mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line == b"\r\n" {
            break;
        }
    }
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{ORIGIN_BODY}",
        ORIGIN_BODY.len()
    )
}
