//! Only inspect existing, user-owned application groups. Never move tasks.
use super::*;
use protocol::{ApplicationGroup, MAX_RESULTS, MAX_SELECT, Process, Selection, Source, Targets};
use std::{collections::BTreeMap, os::unix::fs::DirEntryExt};

pub(super) type Groups = BTreeMap<PathBuf, u64>;
const CGROUP: &str = "/sys/fs/cgroup";

#[derive(Clone, Debug, Eq, PartialEq)]
struct Candidate {
    pid: u32,
    started: u64,
    executable: (u64, u64),
    wine: bool,
    name: String,
    path: PathBuf,
    inode: u64,
}

pub(super) struct Discovery {
    root: PathBuf,
    uid: u32,
    net: (u64, u64),
    targets: Targets,
    // One matching process per group, used only until confirmation.
    preview: Vec<Candidate>,
    revision: u64,
    manual: Groups,
}

fn matches_scope(name: &str, app: u32) -> bool {
    name.strip_prefix(&format!("app-steam-app{app}-"))
        .and_then(|s| s.strip_suffix(".scope"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

// The Steam client is launched as a transient service from its desktop entry.
// It hosts the store/community UI, Workshop browsing and Steam content downloads.
fn matches_client(name: &str) -> bool {
    name.strip_prefix("app-steam@")
        .and_then(|s| s.strip_suffix(".service"))
        .is_some_and(|instance| {
            !instance.is_empty()
                && instance.len() <= 128
                && instance
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
}

// Paths are interpolated into nft input. Admit only literal systemd unit names,
// never parent slices or the enclosing desktop/session. Steam has its own lookup.
fn application(root: &Path, path: &str) -> Option<PathBuf> {
    let path = path.strip_prefix('/')?;
    let tail = path.strip_prefix(root.to_str()?)?.strip_prefix('/')?;
    // systemd encodes characters such as '-' as literal \x2d in unit names.
    if tail.len() > 240
        || !tail
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"@_.-:/\\".contains(&c))
        || tail.split('\\').skip(1).any(|s| {
            !s.starts_with('x')
                || !s
                    .as_bytes()
                    .get(1..3)
                    .is_some_and(|n| n.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return None;
    }
    let mut parts = tail.rsplit('/');
    let unit = parts.next()?;
    if !(unit.starts_with("app-") || unit.starts_with("run-"))
        || unit.starts_with("app-steam-app")
        || !(unit.ends_with(".scope") || unit.ends_with(".service"))
        || !parts.all(|s| s.starts_with("app-") && s.ends_with(".slice"))
    {
        return None;
    }
    Some(PathBuf::from(path))
}
fn identity(path: &Path) -> io::Result<(u64, u64)> {
    let m = path.metadata()?;
    Ok((m.dev(), m.ino()))
}
fn start_time(dir: &Path) -> Option<u64> {
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

fn wine_loader(image: &str) -> bool {
    matches!(
        image,
        "wine" | "wine64" | "wine-preloader" | "wine64-preloader"
    )
}
fn wine_name(dir: &Path) -> Option<String> {
    let mut first = Vec::new();
    fs::File::open(dir.join("cmdline"))
        .ok()?
        .take(4096)
        .read_to_end(&mut first)
        .ok()?;
    let end = first.iter().position(|&b| b == 0)?;
    let name = std::str::from_utf8(&first[..end])
        .ok()?
        .rsplit(['/', '\\'])
        .next()?;
    if !name.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    Some(name.to_owned())
}
// argv[0] alone is mutable. Only check mappings after filtering candidates.
fn mapped(dir: &Path, name: &str) -> Option<()> {
    let mut maps = io::BufReader::new(fs::File::open(dir.join("maps")).ok()?.take(1024 * 1024));
    let mut line = String::new();
    while maps.read_line(&mut line).ok()? != 0 {
        if let Some((_, base)) = line.trim_end().rsplit_once('/')
            && base.eq_ignore_ascii_case(name)
        {
            return Some(());
        }
        line.clear();
    }
    None
}

// An nft ancestor match would include every descendant as well.
fn leaf(path: &Path) -> bool {
    fs::read_to_string(Path::new(CGROUP).join(path).join("cgroup.stat"))
        .is_ok_and(|stat| stat.lines().any(|l| l == "nr_descendants 0"))
}

pub(super) fn same_group(path: &Path, inode: u64) -> bool {
    leaf(path)
        && Path::new(CGROUP)
            .join(path)
            .metadata()
            .is_ok_and(|m| m.ino() == inode)
}

fn members(path: &Path) -> Option<BTreeSet<u32>> {
    if !leaf(path) {
        return None;
    }
    let dir = Path::new(CGROUP).join(path);
    let mut text = String::new();
    fs::File::open(dir.join("cgroup.procs"))
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > 4096 {
        return None;
    }
    text.lines().map(|n| n.parse().ok()).collect()
}

impl Discovery {
    pub(super) fn new(uid: u32, root: PathBuf, targets: Targets) -> io::Result<Self> {
        Ok(Self {
            uid,
            root,
            net: identity(Path::new("/proc/self/ns/net"))?,
            targets,
            preview: Vec::new(),
            revision: 0,
            manual: Groups::new(),
        })
    }
    fn candidate(&self, pid: u32, filter: &impl Fn(&str) -> bool) -> Option<Candidate> {
        if matches!(pid, 0 | 1) || pid == std::process::id() {
            return None;
        }
        let dir = PathBuf::from(format!("/proc/{pid}"));
        if dir.metadata().ok()?.uid() != self.uid {
            return None;
        }
        let exe = dir.join("exe");
        let image = exe.read_link().ok()?;
        let native = image.file_name()?.to_str()?;
        let wine = wine_loader(native);
        if matches!(
            native,
            "uu-linux-hybrid-controld"
                | "uu-linux-hybrid-hostd"
                | "wineserver"
                | "wineserver32"
                | "wineserver64"
        ) {
            return None;
        }
        let name = if wine {
            wine_name(&dir)?
        } else {
            native.to_owned()
        };
        if name.len() > 128 || name.chars().any(char::is_control) || !filter(&name) {
            return None;
        }
        let started = start_time(&dir)?;
        if identity(&dir.join("ns/net")).ok()? != self.net {
            return None;
        }
        let membership = fs::read_to_string(dir.join("cgroup")).ok()?;
        let path = application(
            &self.root,
            membership.lines().find_map(|l| l.strip_prefix("0::"))?,
        )?;
        let inode = Path::new(CGROUP).join(&path).metadata().ok()?.ino();
        if wine {
            mapped(&dir, &name)?;
        }
        let executable = identity(&exe).ok()?;
        if dir.metadata().ok()?.uid() != self.uid
            || start_time(&dir)? != started
            || exe.read_link().ok()? != image
        {
            return None;
        }
        Some(Candidate {
            pid,
            started,
            executable,
            wine,
            name,
            path,
            inode,
        })
    }
    fn scan(&self, filter: impl Fn(&str) -> bool, limit: usize) -> io::Result<Vec<Candidate>> {
        Ok(fs::read_dir("/proc")?
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .filter_map(|pid| self.candidate(pid, &filter))
            .take(limit)
            .collect())
    }
    fn steam(&self, app: Option<u32>) -> io::Result<Groups> {
        let mut groups = Groups::new();
        for entry in fs::read_dir(Path::new(CGROUP).join(&self.root))? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let app_group = app.is_some_and(|app| matches_scope(name, app));
            let client_group = self.targets.steam_client && matches_client(name);
            if app_group || client_group {
                groups.insert(self.root.join(name), entry.ino());
            }
        }
        Ok(groups)
    }

    // Wine sockets may belong to wineserver. Never follow a shared server
    // outside the chosen group or attach an unrelated Wine application.
    fn wine_group(&self, extra: impl Iterator<Item = u32>) -> bool {
        let mut server = false;
        for pid in extra {
            let dir = PathBuf::from(format!("/proc/{pid}"));
            if !dir.metadata().is_ok_and(|m| m.uid() == self.uid)
                || identity(&dir.join("ns/net")).ok() != Some(self.net)
            {
                return false;
            }
            let Ok(image) = dir.join("exe").read_link() else {
                return false;
            };
            match image.file_name().and_then(|n| n.to_str()) {
                Some("wineserver" | "wineserver64" | "wineserver32") => server = true,
                Some(exe)
                    if wine_loader(exe)
                        && matches!(
                            wine_name(&dir).as_deref(),
                            Some(
                                "start.exe"
                                    | "services.exe"
                                    | "explorer.exe"
                                    | "winedevice.exe"
                                    | "svchost.exe"
                                    | "plugplay.exe"
                                    | "rpcss.exe"
                                    | "conhost.exe"
                            )
                        ) => {}
                _ => return false,
            }
        }
        server
    }

    // A candidate proves nothing about unrelated tasks sharing its scope.
    fn dedicated(&self, candidates: &[Candidate]) -> Groups {
        let mut groups = Groups::new();
        for c in candidates {
            groups.insert(c.path.clone(), c.inode);
        }
        groups.retain(|path, inode| {
            let expected = candidates
                .iter()
                .filter(|c| c.path == *path && c.inode == *inode)
                .map(|c| c.pid)
                .collect::<BTreeSet<_>>();
            let Some(actual) = members(path) else {
                return false;
            };
            if !expected.is_subset(&actual) {
                return false;
            }
            let wine = candidates.iter().any(|c| c.path == *path && c.wine);
            let isolated = if wine {
                self.wine_group(actual.difference(&expected).copied())
            } else {
                actual == expected
            };
            isolated
                && Path::new(CGROUP)
                    .join(path)
                    .metadata()
                    .is_ok_and(|m| m.ino() == *inode)
        });
        groups
    }

    pub(super) fn find(&mut self) -> io::Result<(Groups, Source)> {
        // Once accepted, a group survives launcher/game restarts but not unit recreation.
        self.manual.retain(|path, inode| same_group(path, *inode));
        if !self.manual.is_empty() {
            return Ok((self.manual.clone(), Source::Manual));
        }
        if self.targets.steam_client || self.targets.app.is_some() {
            let groups = self.steam(self.targets.app)?;
            if !groups.is_empty() {
                return Ok((groups, Source::Steam));
            }
        }
        if self.targets.names.is_empty() {
            return Ok((Groups::new(), Source::Process));
        }
        let candidates = self.scan(
            |name| {
                self.targets
                    .names
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name))
            },
            256,
        )?;
        Ok((self.dedicated(&candidates), Source::Process))
    }

    pub(super) fn invalidate(&mut self) {
        self.preview.clear();
    }
    pub(super) fn auto(&mut self) {
        self.manual.clear();
        self.invalidate();
    }

    fn group_preview(&self, hit: &Candidate, id: usize) -> Option<ApplicationGroup> {
        let mut tasks = members(&hit.path)?;
        if !tasks.remove(&hit.pid) {
            return None;
        }
        // Keep the search hit first. Do not expose arguments or executable paths.
        let mut members = vec![Process {
            pid: hit.pid,
            name: hit.name.clone(),
        }];
        for pid in tasks {
            let dir = PathBuf::from(format!("/proc/{pid}"));
            if dir.metadata().ok()?.uid() != self.uid {
                return None;
            }
            let name = fs::read_to_string(dir.join("comm")).ok()?;
            members.push(Process {
                pid,
                name: name.trim_end().to_owned(),
            });
        }
        same_group(&hit.path, hit.inode).then_some(ApplicationGroup {
            id,
            unit: hit.path.strip_prefix(&self.root).ok()?.to_str()?.to_owned(),
            members,
        })
    }

    pub(super) fn inspect(&mut self, query: &str) -> Result<Event, &'static str> {
        self.invalidate();
        let query = query.trim();
        if !self.targets.manual || query.is_empty() || query.len() > 64 {
            return Err("请输入有效的进程名称或 PID。");
        }
        let hits = if let Ok(pid) = query.parse::<u32>() {
            self.candidate(pid, &|_| true).into_iter().collect()
        } else {
            let query = query.to_lowercase();
            self.scan(|name| name.to_lowercase().contains(&query), 256)
                .map_err(|_| "无法读取用户进程。")?
        };
        self.revision += 1;
        let mut groups = Vec::new();
        let mut preview = Vec::new();
        let mut seen = BTreeSet::new();
        for hit in hits {
            if seen.insert(hit.path.clone())
                && let Some(group) = self.group_preview(&hit, groups.len() + 1)
            {
                groups.push(group);
                preview.push(hit);
                if groups.len() == MAX_RESULTS {
                    break;
                }
            }
        }
        let selection = Event::Selection(Selection {
            revision: self.revision,
            groups,
        });
        // An oversized search must not break the active lease.
        protocol::send(io::sink(), &selection)
            .map_err(|_| "匹配结果过多，请输入更具体的进程名或 PID。")?;
        self.preview = preview;
        Ok(selection)
    }

    pub(super) fn bind(&mut self, revision: u64, group_ids: &[usize]) -> Result<(), &'static str> {
        let stale = "应用分组已变化，请重新搜索。";
        if revision != self.revision || group_ids.is_empty() || group_ids.len() > MAX_SELECT {
            return Err(stale);
        }
        let preview = std::mem::take(&mut self.preview);
        let mut groups = Groups::new();
        for &id in group_ids {
            let hit = preview.get(id.checked_sub(1).ok_or(stale)?).ok_or(stale)?;
            if self.candidate(hit.pid, &|_| true).as_ref() != Some(hit)
                || !same_group(&hit.path, hit.inode)
                || groups.insert(hit.path.clone(), hit.inode).is_some()
            {
                return Err(stale);
            }
        }
        self.manual = groups;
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

#[test]
fn exact_steam_client_service() {
    assert!(matches_client(
        "app-steam@ee8c767811c54ab4b39e8ccc5cc796ad.service"
    ));
    assert!(matches_client("app-steam@autostart.service"));
    for name in [
        "app-steam@.service",
        "app-steam@abc.scope",
        "app-steam-app730-1.scope",
        "app-steam@a/b.service",
        "app-steam@a\"b.service",
        "app-steam@a b.service",
    ] {
        assert!(!matches_client(name), "{name}");
    }
}

#[test]
fn only_literal_application_groups_of_the_owner() {
    let root = Path::new("owner/app.slice");
    for input in [
        "/owner/app.slice/app-test.scope",
        r"/owner/app.slice/app-games.slice/app-my\x2dgame.service",
        r"/owner/app.slice/app-minecraft\x2dlauncher@fd91bf.service",
        "/owner/app.slice/app-steam@ee8c767811c54ab4b39e8ccc5cc796ad.service",
    ] {
        assert!(application(root, input).is_some(), "{input}");
    }
    for input in [
        "/",
        "/owner/app.slice",
        "/other/app.slice/app-x.scope",
        "/owner/app.slice/app-games.slice",
        "/owner/app.slice/../app-x.scope",
        "/owner/app.slice/app-steam-app730-1.scope",
        "/owner/app.slice/app-x\".scope",
        "/owner/app.slice/app-$x.scope",
        r"/owner/app.slice/app-\xzz.scope",
    ] {
        assert!(application(root, input).is_none(), "{input}");
    }
}

#[test]
fn wine_requires_matching_mapped_image() {
    let temp = std::env::temp_dir().join(format!("ulh-wine-test-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    fs::write(temp.join("cmdline"), b"Z:\\Games\\Alpha.exe\0ignored.exe\0").unwrap();
    fs::write(temp.join("maps"), "001-002 r--p 0 0 0 /tmp/XAlpha.exe\n").unwrap();
    let name = wine_name(&temp).unwrap();
    assert_eq!(name, "Alpha.exe");
    assert!(mapped(&temp, &name).is_none());
    fs::write(temp.join("maps"), "001-002 r--p 0 0 0 /tmp/alpha.EXE\n").unwrap();
    assert!(mapped(&temp, &name).is_some());
    fs::remove_dir_all(temp).unwrap();
}
