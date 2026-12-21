use super::*;
use std::os::unix::fs::DirEntryExt;
use std::time::{Duration, Instant};

pub(super) struct GameRoutes {
    uid: u32,
    app: u32,
    firewall: String,
    mark: String,
    root: PathBuf,
    sampler: Option<traffic::Sampler>,
    scope: Option<(String, u64)>,
    watch: Option<fs::File>,
    next: Instant,
    status: &'static str,
}

fn matches_scope(name: &str, app: u32) -> bool {
    name.strip_prefix(&format!("app-steam-app{app}-"))
        .and_then(|s| s.strip_suffix(".scope"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn table(id: u32) -> String {
    (3_000_000_000u64 + (id as u64 % 1_000_000_000)).to_string()
}
fn mark(id: u32) -> String {
    (0x55000000 | (id & 0xffffff)).to_string()
}
fn firewall(id: u32) -> String {
    format!("uu_linux_hybrid_steam_{id}")
}

fn policy_rule(action: &str, id: u32) -> io::Result<()> {
    let table = table(id);
    let mark = mark(id);
    let args = [
        "rule", action, "pref", "16000", "fwmark", &mark, "lookup", &table, "protocol", "242",
    ];
    if action == "del" {
        PolicyRoutes::delete_rule(&table, &args)
    } else {
        ip(&args)
    }
}

pub(super) fn cleanup(id: u32) -> io::Result<()> {
    let firewall = DnsRedirect::remove(&firewall(id));
    firewall.and(policy_rule("del", id))
}

// Watch before the first scan. Reconcile periodically even if the directory
// is recreated, the event queue overflows or inotify is unavailable.
fn watch(root: &Path) -> io::Result<fs::File> {
    let path = std::ffi::CString::new(
        Path::new("/sys/fs/cgroup")
            .join(root)
            .as_os_str()
            .as_encoded_bytes(),
    )?;
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { fs::File::from_raw_fd(fd) };
    if unsafe {
        libc::inotify_add_watch(
            fd,
            path.as_ptr(),
            libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVE,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

impl GameRoutes {
    pub(super) fn watch_fd(&self) -> i32 {
        self.watch.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }
    pub(super) fn changed(&mut self) {
        let mut buf = [0; 4096];
        if let Some(file) = &mut self.watch {
            let _ = file.read(&mut buf);
        }
        self.next = Instant::now();
    }

    pub(super) fn start(
        id: u32,
        uid: u32,
        app: u32,
        link: &HostLink,
        fixture: bool,
    ) -> io::Result<Self> {
        let owner = if fixture {
            fs::read_to_string("/proc/self/uid_map")?
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .ok_or(io::ErrorKind::InvalidData)?
        } else {
            uid
        };
        let root = PathBuf::from(format!(
            "user.slice/user-{owner}.slice/user@{owner}.service/app.slice"
        ));
        let table = table(id);
        let mut game = Self {
            uid,
            app,
            firewall: firewall(id),
            mark: mark(id),
            watch: watch(&root).ok(),
            root,
            scope: None,
            sampler: None,
            next: Instant::now(),
            status: "",
        };
        fs::write(
            format!("/proc/sys/net/ipv4/conf/{}/rp_filter", link.name),
            "2",
        )?;
        ip(&[
            "route", "add", "default", "via", PEER, "dev", &link.name, "table", &table,
        ])?;
        policy_rule("add", id)?;
        game.refresh()?;
        Ok(game)
    }

    fn discover(&self) -> io::Result<Option<(String, u64)>> {
        let mut found = None;
        for entry in fs::read_dir(Path::new("/sys/fs/cgroup").join(&self.root))? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| matches_scope(n, self.app)) else {
                continue;
            };
            if found.is_some() {
                return Err(io::Error::other("多个 Steam scope"));
            }
            found = Some((name.to_owned(), entry.ino()));
        }
        Ok(found)
    }
    pub(super) fn refresh(&mut self) -> io::Result<()> {
        if let Some(sampler) = self.sampler.as_mut() {
            sampler.tick(&self.firewall);
        }
        if Instant::now() < self.next {
            return Ok(());
        }
        self.next = Instant::now() + Duration::from_secs(1);
        let discovered = self.discover();
        let mut state = if discovered.is_err() {
            "unsupported"
        } else {
            "waiting"
        };
        let scope = discovered.unwrap_or(None);
        let changed = scope != self.scope;
        if changed {
            self.sampler = None;
            let table = &self.firewall;
            let mut config = format!("add table inet {table}\ndelete table inet {table}\n");
            if let Some((name, _)) = &scope {
                let path = self.root.join(name);
                writeln!(config, r#"table inet {table} {{
 chain out {{
  type route hook output priority mangle; policy accept;
  meta skuid != {} return
  meta mark != 0 return
  fib daddr type != unicast return
  ip daddr {{ 0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 127.0.0.0/8, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16, 198.18.0.0/15, 224.0.0.0/3 }} return
  ip protocol {{ tcp, udp }} th dport != 53 socket cgroupv2 level {} "{}" counter meta mark set {}
 }}
}}"#, self.uid, path.components().count(), path.display(), self.mark).unwrap();
            }
            if nft(&config).is_err() {
                DnsRedirect::remove(table)?;
                self.scope = None;
                state = "unsupported";
                self.next = Instant::now() + Duration::from_secs(10);
            } else {
                self.scope = scope;
                self.sampler = self.scope.as_ref().map(|_| traffic::Sampler::new());
            }
        }
        if self.scope.is_some() {
            state = "bound"
        }
        if state != self.status || changed && state == "bound" {
            println!("steam {state}");
            self.status = state;
        }
        Ok(())
    }
}
#[test]
fn exact_app_scope() {
    assert!(matches_scope("app-steam-app730-12.scope", 730));
    for n in [
        "app-steam-app7300-12.scope",
        "app-steam-app730-.scope",
        "app-steam-app730-1.service",
        "app-steam-app730-1/2.scope",
    ] {
        assert!(!matches_scope(n, 730))
    }
}
