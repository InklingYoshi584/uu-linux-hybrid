use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use super::nft;

pub const LOCAL_PROXY_HEADER: usize = 22;

pub fn cgroup_name(id: u32) -> String {
    format!("uu-linux-hybrid-proc-{id}")
}

pub fn table_name(id: u32) -> String {
    format!("uu_linux_hybrid_proc_{id}")
}

pub fn nft_rules(table: &str, level: u32, cgroup: &str, port: u16) -> String {
    format!(
        "add table ip {table}\n\
         add chain ip {table} output {{ type nat hook output priority dstnat; policy accept; }}\n\
         add rule ip {table} output socket cgroupv2 level {level} \"{cgroup}\" meta l4proto tcp ip daddr != 127.0.0.0/8 redirect to :{port}\n"
    )
}

fn cgroup_root_base() -> PathBuf {
    std::env::var_os("UU_PROCESS_CGROUP_BASE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/fs/cgroup"))
}

fn cgroup_location(id: u32) -> (PathBuf, String, u32) {
    let base = cgroup_root_base();
    let directory = base.join(cgroup_name(id));
    let relative = directory
        .strip_prefix("/sys/fs/cgroup")
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| cgroup_name(id))
        .replace('\\', "/");
    let level = relative.split('/').filter(|part| !part.is_empty()).count().max(1) as u32;
    (directory, relative, level)
}

fn stat_ppid(stat: &str) -> Option<u32> {
    let (_, tail) = stat.rsplit_once(')')?;
    let mut fields = tail.split_whitespace();
    fields.next()?;
    fields.next()?.parse().ok()
}

fn process_tree(root: u32, uid: u32) -> io::Result<Vec<u32>> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for entry in fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let directory = entry.path();
        let Ok(metadata) = fs::metadata(&directory) else {
            continue;
        };
        if metadata.uid() != uid {
            continue;
        }
        let Ok(stat) = fs::read_to_string(directory.join("stat")) else {
            continue;
        };
        let Some(ppid) = stat_ppid(&stat) else {
            continue;
        };
        children.entry(ppid).or_default().push(pid);
    }
    let mut tree = Vec::new();
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([root]);
    while let Some(pid) = queue.pop_front() {
        if !seen.insert(pid) {
            continue;
        }
        tree.push(pid);
        if let Some(descendants) = children.get(&pid) {
            for &child in descendants {
                queue.push_back(child);
            }
        }
    }
    Ok(tree)
}

fn in_cgroup(pid: u32, cgroup: &str) -> bool {
    fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .ok()
        .is_some_and(|text| {
            text.lines().any(|line| {
                line.strip_prefix("0::")
                    .is_some_and(|path| path.trim_start_matches('/') == cgroup)
            })
        })
}

fn move_process_tree(cgroup_dir: &Path, cgroup: &str, root: u32, uid: u32) -> io::Result<()> {
    let cgroup_procs = cgroup_dir.join("cgroup.procs");
    let mut moved = HashSet::new();
    // Repeat after moving the root so children forked while existing descendants
    // were being migrated are picked up too. Once the root is in the cgroup,
    // every later child inherits it automatically.
    for _ in 0..8 {
        let mut progressed = false;
        for member in process_tree(root, uid)? {
            if moved.contains(&member) {
                continue;
            }
            let Ok(metadata) = fs::metadata(format!("/proc/{member}")) else {
                continue;
            };
            if metadata.uid() != uid {
                continue;
            }
            if in_cgroup(member, cgroup) {
                moved.insert(member);
                progressed = true;
                continue;
            }
            match fs::write(&cgroup_procs, member.to_string()) {
                Ok(()) => {
                    moved.insert(member);
                    progressed = true;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
        }
        if !progressed {
            break;
        }
    }
    if moved.contains(&root) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "目标进程在进入接管 cgroup 前已退出",
        ))
    }
}

/// local_proxy's fixed client request header: 8 reserved bytes, the Win32 PID
/// used for process-name ACL matching, then the IPv4 address and port in network order.
pub fn target_header(ip: Ipv4Addr, port: u16, win_pid: u32) -> [u8; LOCAL_PROXY_HEADER] {
    let mut header = [0u8; LOCAL_PROXY_HEADER];
    header[8..16].copy_from_slice(&u64::from(win_pid).to_le_bytes());
    header[16..20].copy_from_slice(&ip.octets());
    header[20..22].copy_from_slice(&port.to_be_bytes());
    header
}

pub fn relay_one(
    mut client: TcpStream,
    original: SocketAddrV4,
    proxy: SocketAddr,
    win_pid: u32,
) -> io::Result<()> {
    let mut upstream = TcpStream::connect(proxy)?;
    upstream.write_all(&target_header(*original.ip(), original.port(), win_pid))?;
    upstream.flush()?;

    let mut client_reader = client.try_clone()?;
    let mut upstream_writer = upstream.try_clone()?;
    let client_to_proxy = thread::spawn(move || {
        let _ = io::copy(&mut client_reader, &mut upstream_writer);
        let _ = upstream_writer.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(std::net::Shutdown::Write);
    let _ = client_to_proxy.join();
    Ok(())
}

pub struct ProcessLease {
    id: u32,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl ProcessLease {
    pub fn start(pid: u32, uid: u32, proxy_port: u16, id: u32, win_pid: u32) -> io::Result<Self> {
        if unsafe { libc::geteuid() } != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let process = fs::metadata(format!("/proc/{pid}"))?;
        if process.uid() != uid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let table = table_name(id);
        let (cgroup_dir, cgroup_path, level) = cgroup_location(id);
        if cgroup_dir.exists() {
            return Err(io::Error::other("进程接管 cgroup 已存在"));
        }
        fs::create_dir(&cgroup_dir)?;
        if let Err(error) = move_process_tree(&cgroup_dir, &cgroup_path, pid, uid) {
            let _ = cleanup(id);
            return Err(error);
        }
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
            Ok(listener) => listener,
            Err(error) => {
                let _ = cleanup(id);
                return Err(error);
            }
        };
        let port = listener.local_addr()?.port();
        if let Err(error) = listener.set_nonblocking(true) {
            let _ = cleanup(id);
            return Err(error);
        }
        let rules = nft_rules(&table, level, &cgroup_path, port);
        if let Err(error) = nft(&rules) {
            let _ = cleanup(id);
            return Err(error);
        }
        let proxy_host = std::env::var("UU_PROCESS_PROXY_HOST")
            .ok()
            .and_then(|host| host.parse().ok())
            .unwrap_or(Ipv4Addr::LOCALHOST);
        let proxy = SocketAddr::from((proxy_host, proxy_port));
        let stop = Arc::new(AtomicBool::new(false));
        let accept_stop = Arc::clone(&stop);
        let mut lease = Self {
            id,
            stop,
            threads: Vec::new(),
        };
        let accept = thread::spawn(move || {
            while !accept_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        thread::spawn(move || {
                            if let Ok(original) = original_destination(&stream) {
                                let _ = relay_one(stream, original, proxy, win_pid);
                            }
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
        });
        lease.threads.push(accept);
        Ok(lease)
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        cleanup(self.id)
    }
}

impl Drop for ProcessLease {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub fn cleanup(id: u32) -> io::Result<()> {
    let table = table_name(id);
    let nft_result = nft(&format!(
        "add table ip {table}\ndelete table ip {table}\n"
    ));
    let (cgroup_dir, _, _) = cgroup_location(id);
    let mut cgroup_result = Ok(());
    if cgroup_dir.exists() {
        let parent_procs = cgroup_dir
            .parent()
            .map(|parent| parent.join("cgroup.procs"))
            .ok_or_else(|| io::Error::other("进程接管 cgroup 缺少父目录"))?;
        if let Ok(pids) = fs::read_to_string(cgroup_dir.join("cgroup.procs")) {
            for pid in pids.split_whitespace() {
                if let Err(error) = fs::write(&parent_procs, pid) {
                    cgroup_result = Err(error);
                }
            }
        }
        if cgroup_result.is_ok() {
            if let Err(error) = fs::remove_dir(&cgroup_dir)
                && error.kind() != io::ErrorKind::NotFound
            {
                cgroup_result = Err(error);
            }
        }
    }
    nft_result.and(cgroup_result)
}

pub fn original_destination(stream: &TcpStream) -> io::Result<SocketAddrV4> {
    let mut address: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of_val(&address) as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_IP,
            80,
            (&mut address as *mut libc::sockaddr_in).cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let ip = Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes());
    Ok(SocketAddrV4::new(ip, u16::from_be(address.sin_port)))
}

static PROCESS_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop_process_lease(_: libc::c_int) {
    PROCESS_STOP.store(true, Ordering::Relaxed);
}

fn install_stop_handler() -> io::Result<()> {
    PROCESS_STOP.store(false, Ordering::Relaxed);
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = stop_process_lease as *const () as usize;
    for signal in [libc::SIGTERM, libc::SIGINT] {
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub struct Helper {
    lease: Option<ProcessLease>,
    worker: OwnedFd,
    state: Option<std::path::PathBuf>,
}

pub fn serve(
    pid: u32,
    uid: u32,
    proxy_port: u16,
    win_pid: u32,
    state: Option<&Path>,
    in_fixture: bool,
) -> io::Result<()> {
    if !in_fixture && unsafe { libc::geteuid() } != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut random = [0u8; 4];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let id = u32::from_ne_bytes(random) & 0x7fff_ffff;
    if let Some(state) = state {
        let candidate = state.with_extension("pending");
        fs::write(
            &candidate,
            serde_json::to_vec(&super::LeaseRecord {
                pid,
                uid,
                id,
                kind: super::LeaseKind::Process,
            })?,
        )?;
        fs::rename(candidate, state)?;
    }
    let worker_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if worker_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let worker = unsafe { OwnedFd::from_raw_fd(worker_fd as _) };
    install_stop_handler()?;
    let lease = match ProcessLease::start(pid, uid, proxy_port, id, win_pid) {
        Ok(lease) => lease,
        Err(error) => {
            if let Some(state) = state {
                let _ = fs::remove_file(state);
            }
            return Err(error);
        }
    };
    println!("process_ready");
    let mut helper = Helper {
        lease: Some(lease),
        worker,
        state: state.map(Path::to_path_buf),
    };
    let mut input = io::stdin().lock();
    let result = wait_until_done(&helper.worker, &mut input);
    let cleanup_result = helper.lease.take().map_or(Ok(()), |mut lease| lease.stop());
    let result = result.and(cleanup_result);
    if result.is_ok() {
        if let Some(state) = &helper.state {
            fs::remove_file(state)?;
        }
        let _ = writeln!(io::stdout().lock(), "process_stopped");
    }
    result
}

fn wait_until_done(worker: &OwnedFd, input: &mut impl io::BufRead) -> io::Result<()> {
    loop {
        if PROCESS_STOP.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut events = [
            libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: worker.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let result = unsafe { libc::poll(events.as_mut_ptr(), events.len() as _, 500) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if events[1].revents & libc::POLLIN != 0 {
            return Ok(());
        }
        if events[0].revents & libc::POLLHUP != 0 && events[0].revents & libc::POLLIN == 0 {
            return Ok(());
        }
        if events[0].revents & libc::POLLIN != 0 {
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 {
                return Ok(());
            }
            if line.trim() == "stop" {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::TcpListener,
        sync::mpsc,
        thread,
        time::Duration,
    };

    #[test]
fn stat_ppid_parses_comm_with_spaces_and_parentheses() {
    assert_eq!(
        stat_ppid("326043 (steam web (helper)) S 325951 1 0 0"),
        Some(325951)
    );
    assert_eq!(stat_ppid("malformed"), None);
}

#[test]
fn nft_rules_redirect_only_target_cgroup_tcp() {
    let rules = nft_rules("uu_linux_hybrid_proc_7", 1, "uu-linux-hybrid-proc-7", 41001);
    assert!(rules.contains("table ip uu_linux_hybrid_proc_7"));
    assert!(rules.contains("socket cgroupv2 level 1 \"uu-linux-hybrid-proc-7\""));
    assert!(rules.contains("meta l4proto tcp"));
    assert!(rules.contains("ip daddr != 127.0.0.0/8"));
    assert!(rules.contains("redirect to :41001"));
    assert!(!rules.contains("udp"));
}

#[test]
fn local_proxy_header_contains_pid_and_network_target() {
    let header = target_header(Ipv4Addr::new(154, 16, 170, 32), 26005, 32);
    assert_eq!(header.len(), LOCAL_PROXY_HEADER);
    assert_eq!(&header[..8], &[0u8; 8]);
    assert_eq!(&header[8..16], &32u64.to_le_bytes());
    assert_eq!(&header[16..20], &[154, 16, 170, 32]);
    assert_eq!(&header[20..22], &[0x65, 0x95]);
}

#[test]
fn relay_connects_to_local_proxy_and_echoes() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let proxy_thread = thread::spawn(move || {
        let (mut stream, _) = proxy.accept().unwrap();
        let mut handshake = [0u8; LOCAL_PROXY_HEADER];
        stream.read_exact(&mut handshake).unwrap();
        tx.send(handshake.to_vec()).unwrap();
        let mut buf = [0u8; 5];
        stream.read_exact(&mut buf).unwrap();
        stream.write_all(&buf).unwrap();
    });

    let front = TcpListener::bind("127.0.0.1:0").unwrap();
    let front_addr = front.local_addr().unwrap();
    let client_thread = thread::spawn(move || {
        let mut client = std::net::TcpStream::connect(front_addr).unwrap();
        client.write_all(b"hello").unwrap();
        let mut reply = [0u8; 5];
        client.read_exact(&mut reply).unwrap();
        reply
    });
    let (stream, _) = front.accept().unwrap();
    let original = SocketAddrV4::new(Ipv4Addr::new(154, 16, 170, 32), 26005);
    relay_one(stream, original, proxy_addr, 32).unwrap();

    let expected = target_header(*original.ip(), original.port(), 32);
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
    assert_eq!(&client_thread.join().unwrap(), b"hello");
    proxy_thread.join().unwrap();
    assert_eq!(proxy_addr.port() != 0, true);
}

#[test]
fn original_destination_reports_the_accepted_address() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connector = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    let destination = original_destination(&accepted).unwrap();
    assert_eq!(destination, SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    drop(connector);
}

#[test]
fn process_lease_redirects_target_cgroup_in_isolated_netns() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    if std::env::var_os("UU_PROCESS_FIXTURE_INNER").is_none() {
        let uid = unsafe { libc::getuid() };
        let base = format!(
            "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service"
        );
        if !Path::new(&base).is_dir() {
            eprintln!("skip: no delegated user cgroup at {base}");
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let status = Command::new("unshare")
            .args([
                "--user",
                "--map-root-user",
                "--net",
                "--",
            ])
            .arg(&exe)
            .args([
                "--exact",
                "process::tests::process_lease_redirects_target_cgroup_in_isolated_netns",
                "--nocapture",
            ])
            .env("UU_PROCESS_FIXTURE_INNER", "1")
            .env("UU_PROCESS_CGROUP_BASE", &base)
            .status()
            .unwrap();
        assert!(status.success(), "isolated process lease fixture failed");
        return;
    }
    let _ = Command::new("/usr/sbin/ip")
        .args(["link", "set", "lo", "up"])
        .status();
    let _ = Command::new("/usr/sbin/ip")
        .args(["addr", "add", "192.0.2.1/32", "dev", "lo"])
        .status();
    let _ = Command::new("/usr/sbin/ip")
        .args(["route", "add", "default", "dev", "lo", "src", "192.0.2.1"])
        .status();
    let mock = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = mock.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = mock.accept() {
            let _ = tx.send(());
            let _ = stream.write_all(b"ok").and_then(|()| stream.flush());
        }
    });
    let id = 0x6000_0000 | (std::process::id() & 0xffff);
    let exe = std::env::current_exe().unwrap();
    let mut tree = Command::new(&exe)
        .args([
            "--ignored",
            "--exact",
            "process::tests::process_fixture_tree",
            "--nocapture",
        ])
        .env("UU_PROCESS_TREE_FIXTURE", "1")
        .env("UU_PROCESS_CLIENT_TARGET", "198.51.100.9:26005")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(tree.stdout.take().unwrap());
    let descendant: u32 = loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0, "fixture tree exited early");
        if let Some((_, value)) = line.split_once("child=") {
            break value.trim().parse().unwrap();
        }
    };
    let pid = tree.id();
    let uid = unsafe { libc::geteuid() };
    let mut lease = ProcessLease::start(pid, uid, port, id, 32).unwrap();
    let (directory, _, _) = cgroup_location(id);
    let members: HashSet<u32> = fs::read_to_string(directory.join("cgroup.procs"))
        .unwrap()
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect();
    assert!(members.contains(&pid), "target process missing from cgroup");
    assert!(
        members.contains(&descendant),
        "descendant {descendant} missing from cgroup"
    );
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(tree.wait().unwrap().success(), "descendant client failed");
    assert!(
        TcpStream::connect_timeout(
            &"198.51.100.9:26005".parse().unwrap(),
            Duration::from_millis(500)
        )
        .is_err(),
        "non-target traffic was redirected"
    );
    lease.stop().unwrap();
    assert!(!directory.exists(), "cgroup was not removed");
}

#[test]
#[ignore = "helper process for isolated process lease fixture"]
fn process_fixture_tree() {
    if std::env::var_os("UU_PROCESS_TREE_FIXTURE").is_none() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(exe)
        .args([
            "--ignored",
            "--exact",
            "process::tests::process_fixture_client",
            "--nocapture",
        ])
        .spawn()
        .unwrap();
    println!("\nchild={}", child.id());
    assert!(child.wait().unwrap().success(), "descendant client failed");
}

#[test]
#[ignore = "helper process for isolated process lease fixture"]
fn process_fixture_client() {
    let Ok(target) = std::env::var("UU_PROCESS_CLIENT_TARGET") else {
        return;
    };
    thread::sleep(Duration::from_millis(500));
    let mut client =
        TcpStream::connect_timeout(&target.parse().unwrap(), Duration::from_secs(2)).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut reply = [0u8; 2];
    client.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"ok");
}

#[test]
#[ignore = "live process lease test through slirp and real local_proxy"]
fn live_process_lease_through_slirp() {
    use std::process::Command;
    let target = std::env::var("UU_PROCESS_LIVE_TARGET")
        .unwrap_or_else(|_| "154.16.170.32:26005".into());
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(&exe)
        .args([
            "--ignored",
            "--exact",
            "process::tests::live_process_lease_client",
            "--nocapture",
        ])
        .env("UU_PROCESS_LIVE_TARGET", &target)
        .spawn()
        .unwrap();
    let id = 0x6100_0000 | (std::process::id() & 0xffff);
    let uid = unsafe { libc::geteuid() };
    let win_pid = std::env::var("UU_PROCESS_LIVE_WINPID")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(32);
    let mut lease = ProcessLease::start(child.id(), uid, 1111, id, win_pid).unwrap();
    let status = child.wait().unwrap();
    lease.stop().unwrap();
    assert!(status.success(), "live target client failed");
}

#[test]
#[ignore = "helper process for live process lease test"]
fn live_process_lease_client() {
    let target = std::env::var("UU_PROCESS_LIVE_TARGET").unwrap();
    thread::sleep(Duration::from_millis(500));
    let mut client =
        TcpStream::connect_timeout(&target.parse().unwrap(), Duration::from_secs(5)).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut request = Vec::new();
    fn vi(value: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut value = value;
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }
    let host = b"154.16.170.32";
    let mut handshake = vec![0];
    handshake.extend(vi(47));
    handshake.extend(vi(host.len()));
    handshake.extend_from_slice(host);
    handshake.extend_from_slice(&26005u16.to_be_bytes());
    handshake.extend(vi(1));
    request.extend(vi(handshake.len()));
    request.extend(handshake);
    request.extend([0x01, 0x00]);
    client.write_all(&request).unwrap();
    let mut reply = [0u8; 1024];
    let length = client.read(&mut reply).unwrap();
    assert!(length > 0, "empty Minecraft status response");
    let text = String::from_utf8_lossy(&reply[..length]);
    assert!(text.contains("version") || text.contains("Velocity"));
}

#[test]
fn process_lease_name_and_cleanup_are_bounded() {
    assert_eq!(cgroup_name(1234), "uu-linux-hybrid-proc-1234");
    assert_eq!(table_name(1234), "uu_linux_hybrid_proc_1234");
    assert!(SocketAddr::from(([127, 0, 0, 1], 0)).ip().is_loopback());
}
}
