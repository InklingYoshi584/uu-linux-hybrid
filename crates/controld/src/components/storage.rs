//! Managed copies only. Client-supplied IDs are matched against the local inventory.
use super::*;
use crate::engine_run::EngineRun;
use axum::{Extension, extract::Path as Param, routing::post};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn timestamp_ns(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

#[derive(Serialize)]
pub(super) struct CopyInfo {
    pub id: String,
    pub path: PathBuf,
    pub build: i32,
    installed_at: f64,
    #[serde(skip)]
    pending: bool,
}

pub(super) fn copies(versions: &Path) -> io::Result<Vec<CopyInfo>> {
    let mut items = Vec::new();
    let entries = match fs::read_dir(versions) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(items),
        result => result?,
    };
    for entry in entries {
        let entry = entry?;
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        let Some(build) = version_build(&id) else {
            continue;
        };
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let manifest = read_manifest(&path).ok();
        let pending = manifest.as_ref().is_some_and(|m| m.route_issue.is_some());
        let installed = manifest
            .map(|m| m.installed_at_ns)
            .filter(|n| *n > 0)
            .unwrap_or_else(|| {
                entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .map(timestamp_ns)
                    .unwrap_or_default()
            });
        items.push(CopyInfo {
            id,
            path,
            build,
            installed_at: installed as f64 / 1e9,
            pending,
        });
    }
    items.sort_by(|a, b| {
        b.installed_at
            .total_cmp(&a.installed_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(items)
}

#[derive(Serialize)]
struct LocalFile {
    name: String,
    size: u64,
}

#[derive(Serialize)]
struct Item {
    #[serde(flatten)]
    info: CopyInfo,
    active: bool,
    valid: bool,
    compatibility: Compatibility,
    files: Vec<LocalFile>,
}

#[derive(Serialize)]
struct Inventory {
    retention: usize,
    items: Vec<Item>,
}

// Keep both directory descriptors open while unlinking. Never recursively erase
// user files or follow a substituted link, even for explicit removal.
struct Directory {
    root: File,
    x64: Option<File>,
    files: Vec<LocalFile>,
}

fn anchored(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

impl Directory {
    fn inspect(path: &Path, exclusive: bool) -> io::Result<Self> {
        let root = open_component_directory(path)?;
        if exclusive {
            // A concurrent fork may hold the just-released descriptor until exec.
            // Never block on a live probe or another controller's shared lease.
            for attempt in 0..=3 {
                match root.try_lock() {
                    Ok(()) => break,
                    Err(std::fs::TryLockError::WouldBlock) if attempt < 3 => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(std::fs::TryLockError::WouldBlock) => {
                        return Err(io::Error::other("组件正在使用，请稍后重试。"));
                    }
                    Err(std::fs::TryLockError::Error(error)) => return Err(error),
                }
            }
        }
        let mut dir = Self {
            root,
            x64: None,
            files: vec![],
        };
        let uid = unsafe { libc::geteuid() };
        for sub in [false, true] {
            let handle = if sub {
                let Some(handle) = &dir.x64 else { break };
                handle
            } else {
                &dir.root
            };
            if handle.metadata()?.uid() != uid {
                return Err(invalid("组件目录所有者不符"));
            }
            for file in fs::read_dir(anchored(handle))? {
                let file = file?;
                let name = file
                    .file_name()
                    .into_string()
                    .map_err(|_| invalid("组件目录包含未知文件"))?;
                let meta = file.path().symlink_metadata()?;
                if meta.uid() != uid {
                    return Err(invalid("组件文件所有者不符"));
                }
                if !sub && name == "x64" && meta.is_dir() {
                    dir.x64 = Some(open_component_directory(&file.path())?);
                    continue;
                }
                let known = if sub {
                    wine::HTTPS_MODULES.contains(&name.as_str())
                } else {
                    matches!(
                        name.as_str(),
                        "manifest.json" | "cache.data" | "local_proxy.dll"
                    ) || X86_FILES.contains(&name.as_str())
                };
                if !meta.is_file() || !known {
                    return Err(invalid("组件目录包含未知文件或非普通文件，已保留。"));
                }
                dir.files.push(LocalFile {
                    name: if sub { format!("x64/{name}") } else { name },
                    size: meta.len(),
                });
            }
        }
        dir.files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(dir)
    }

    // Listing must not hash every DLL and decode every game catalog. Activation
    // and fallback always go through load_managed for full validation.
    fn compatibility(&self, build: i32) -> Compatibility {
        let Ok(manifest) = read_manifest(&anchored(&self.root)) else {
            return Compatibility::Broken;
        };
        let complete = manifest.build == build
            && manifest.files.contains_key("cache.data")
            && X86_FILES
                .iter()
                .all(|name| manifest.files.contains_key(*name))
            && self.files.len() == manifest.files.len() + 1
            && self.files.iter().all(|file| {
                file.name == "manifest.json" || manifest.files.contains_key(&file.name)
            });
        if complete {
            manifest.route_issue.unwrap_or(Compatibility::Compatible)
        } else {
            Compatibility::Broken
        }
    }

    fn remove(self, path: &Path) -> io::Result<()> {
        let root = anchored(&self.root);
        for file in self.files {
            if let Some(name) = file.name.strip_prefix("x64/") {
                fs::remove_file(anchored(self.x64.as_ref().unwrap()).join(name))?;
            } else {
                fs::remove_file(root.join(file.name))?;
            }
        }
        if self.x64.is_some() {
            fs::remove_dir(root.join("x64"))?;
        }
        fs::remove_dir(path)
    }
}

enum Action {
    Activate(String),
    Recheck(String),
    Delete(Option<String>),
    Retain(usize),
}

impl Components {
    fn retention(&self) -> io::Result<usize> {
        match fs::read_to_string(self.root.join("retention")) {
            Ok(value) => value
                .trim()
                .parse()
                .map_err(|_| invalid("无效的组件保留数量")),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(3),
            Err(err) => Err(err),
        }
    }

    fn inventory(&self) -> io::Result<Inventory> {
        let retention = self.retention()?;
        let active = self.active_version().ok().flatten().map(|(_, path)| path);
        let broken = self.current().is_err();
        let mut items = vec![];
        if self.override_dir.is_none() && self.root.try_exists()? {
            let versions = self.root.join("versions");
            if versions.try_exists()? {
                check_directory_chain(&versions)?;
                for info in copies(&versions)? {
                    let current = active.as_ref() == Some(&info.path);
                    let dir = Directory::inspect(&info.path, false);
                    let compatibility = if current && broken {
                        Compatibility::Broken
                    } else {
                        dir.as_ref()
                            .map_or(Compatibility::Broken, |d| d.compatibility(info.build))
                    };
                    items.push(Item {
                        info,
                        active: current && !broken,
                        valid: compatibility == Compatibility::Compatible,
                        compatibility,
                        files: dir.map(|d| d.files).unwrap_or_default(),
                    });
                }
            }
        }
        Ok(Inventory { retention, items })
    }

    fn replace(&self, name: &str, value: &str) -> io::Result<()> {
        let stage = Scratch::new(&trusted_dir(&self.root.join("versions"))?, "stage")?;
        let temp = stage.0.join(name);
        write_file(&temp, value.as_bytes())?;
        fs::rename(temp, self.root.join(name))
    }

    fn select(
        &self,
        slot: &mut Option<Arc<Component>>,
        component: Option<Arc<Component>>,
    ) -> io::Result<()> {
        installer::check_cancelled(&self.shutting_down)?;
        if let Some(current) = &component {
            let name = current.directory.file_name().unwrap().to_string_lossy();
            self.replace("active", &format!("{name}\n"))?;
        } else if let Err(err) = fs::remove_file(self.root.join("active"))
            && err.kind() != io::ErrorKind::NotFound
        {
            return Err(err);
        }
        *slot = component;
        if let Err(error) = File::open(&self.root).and_then(|dir| dir.sync_all()) {
            tracing::warn!(%error,"组件目录同步失败");
        }
        Ok(())
    }

    pub(super) fn publish(&self, component: Option<Arc<Component>>) -> io::Result<()> {
        self.select(&mut lock(&self.selected), component)
    }

    // The caller holds update.lock. Auto-cleanup never deletes damaged copies.
    pub(super) fn prune(&self) -> io::Result<()> {
        let limit = self.retention()?;
        if limit == 0 {
            return Ok(());
        }
        let active = self.active_version()?.map(|(_, path)| path);
        let mut items = copies(&trusted_dir(&self.root.join("versions"))?)?;
        let mut excess = items.len().saturating_sub(limit);
        // Keep the newest rejected download for a later recheck, even with
        // limit=1 and an older active copy. Reclaim other failed copies first.
        let pending = items
            .first()
            .filter(|item| item.pending)
            .map(|item| item.path.clone());
        items.sort_by_key(|item| item.pending);
        for item in items.into_iter().rev() {
            if excess == 0 {
                break;
            }
            if Some(&item.path) == active.as_ref() || Some(&item.path) == pending.as_ref() {
                continue;
            }
            let Ok(dir) = Directory::inspect(&item.path, true) else {
                continue;
            };
            let Ok(manifest) = check_manifest(&anchored(&dir.root), item.build) else {
                continue;
            };
            if !manifest.files.contains_key("cache.data") {
                continue;
            }
            dir.remove(&item.path)?;
            excess -= 1;
        }
        Ok(())
    }

    pub(crate) fn purge(&self) -> io::Result<()> {
        self.with_update_lock(|| {
            self.apply(Action::Delete(None))?;
            let path = self.root.join("retention");
            if path.is_file() {
                fs::remove_file(path)?;
            }
            Ok(())
        })
    }

    fn apply(&self, action: Action) -> io::Result<()> {
        let versions = trusted_dir(&self.root.join("versions"))?;
        match action {
            Action::Retain(n) => {
                let previous = self.retention()?;
                self.replace("retention", &n.to_string())?;
                if n > 0 && (previous == 0 || n < previous) {
                    self.prune()?;
                }
                Ok(())
            }
            Action::Recheck(id) => {
                let item = copies(&versions)?
                    .into_iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| invalid("组件副本不存在"))?;
                Directory::inspect(&item.path, false)?;
                let (candidate, manifest) = read_candidate(item.path, item.build)?;
                if manifest.route_issue.is_none() {
                    return Err(invalid("此副本已通过检测。"));
                }
                let work = self.work_dir()?;
                let result =
                    validate_route(&candidate.directory, &work, item.build, &self.shutting_down);
                self.record_check(&candidate.directory, manifest, &result)?;
                result.map_err(|err| retained(item.build, err))
            }
            Action::Activate(id) => {
                let item = copies(&versions)?
                    .into_iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| invalid("组件副本不存在"))?;
                Directory::inspect(&item.path, false)?;
                self.publish(Some(load_managed(item.path, item.build)?))?;
                self.prune()
            }
            Action::Delete(id) => {
                let (targets, remaining): (Vec<_>, Vec<_>) = copies(&versions)?
                    .into_iter()
                    .partition(|item| id.as_ref().is_none_or(|id| *id == item.id));
                if id.is_some() && targets.is_empty() {
                    return Err(invalid("组件副本不存在"));
                }
                let mut slot = lock(&self.selected);
                let active = self.active_version().ok().flatten();
                let switching = id.is_none()
                    || active
                        .as_ref()
                        .is_none_or(|(_, path)| targets.iter().any(|item| item.path == *path));
                // Drop the cache lease before acquiring all exclusive locks. On failure the
                // on-disk pointer is unchanged and current() will lazily reload the cache.
                if switching {
                    *slot = None;
                }
                let locked = targets
                    .iter()
                    .map(|item| Directory::inspect(&item.path, true))
                    .collect::<io::Result<Vec<_>>>()?;
                if switching {
                    let fallback = remaining.into_iter().find_map(|item| {
                        Directory::inspect(&item.path, false).ok()?;
                        load_managed(item.path, item.build).ok()
                    });
                    self.select(&mut slot, fallback)?;
                }
                for (item, dir) in targets.iter().zip(locked) {
                    dir.remove(&item.path)?;
                }
                Ok(())
            }
        }
    }
}

type ApiState = (Components, Journal, bool);
type Error = (StatusCode, String);

#[derive(Deserialize)]
struct Preference {
    retention: usize,
}

pub(super) fn routes(run: EngineRun) -> Router<ApiState> {
    Router::new()
        .route(
            "/api/components/local",
            get(list).delete(|State(s), Extension(run)| change(s, run, Action::Delete(None))),
        )
        .route(
            "/api/components/local/{id}",
            axum::routing::delete(|State(s), Extension(run), Param(id)| {
                change(s, run, Action::Delete(Some(id)))
            }),
        )
        .route(
            "/api/components/local/{id}/activate",
            post(|State(s), Extension(run), Param(id)| change(s, run, Action::Activate(id))),
        )
        .route(
            "/api/components/local/{id}/recheck",
            post(|State(s), Extension(run), Param(id)| change(s, run, Action::Recheck(id))),
        )
        .route(
            "/api/components/retention",
            post(|State(s), Extension(run), Json(Preference { retention })| {
                change(s, run, Action::Retain(retention))
            }),
        )
        .layer(Extension(run))
}

async fn list(State((store, _, _)): State<ApiState>) -> Result<Json<Inventory>, Error> {
    tokio::task::spawn_blocking(move || store.inventory())
        .await
        .map_err(update_failure)?
        .map(Json)
        .map_err(update_failure)
}

async fn change(
    (store, journal, writable): ApiState,
    run: EngineRun,
    action: Action,
) -> Result<Json<serde_json::Value>, Error> {
    if !writable || store.override_dir.is_some() {
        return Err((StatusCode::FORBIDDEN, "仅支持在本机管理托管组件。".into()));
    }
    let (label, task) = match action {
        Action::Activate(_) => ("启用客户端组件", "switching"),
        Action::Recheck(_) => ("重新检测路由兼容性", "checking"),
        Action::Delete(_) => ("清除客户端组件", "cleaning"),
        Action::Retain(0 | 1 | 2 | 3 | 5 | 10) => ("设置组件保留数量", "cleaning"),
        Action::Retain(_) => {
            return Err((StatusCode::BAD_REQUEST, "不支持的组件保留数量。".into()));
        }
    };
    let start = run.try_start().ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            "正在启动加速或管理组件，请稍后重试。".into(),
        )
    })?;
    if run.activity().is_some() {
        return Err((StatusCode::CONFLICT, "请先停止当前加速会话。".into()));
    }
    {
        let mut state = lock(&store.update);
        if state.running.is_some() || state.local_task.is_some() {
            return Err((StatusCode::CONFLICT, "组件正在更新或管理中。".into()));
        }
        state.local_task = Some(task);
    }
    tokio::task::spawn_blocking(move || {
        let _guard = start;
        let op = journal.begin("网页", "组件", label);
        let previous = store.active_version().ok();
        let result = store.with_update_lock(|| store.apply(action));
        if previous != store.active_version().ok() {
            journal.invalidate_engine();
        }
        {
            let mut state = lock(&store.update);
            state.local_task = None;
            state.recent = None;
            state.revision += 1;
        }
        store.refresh_checks(&op);
        match result {
            Ok(()) => {
                op.finish(Outcome::Passed, label);
                Ok(Json(serde_json::json!({"ok":true})))
            }
            Err(error) => {
                op.finish(Outcome::Failed, error.to_string());
                Err((StatusCode::CONFLICT, error.to_string()))
            }
        }
    })
    .await
    .map_err(update_failure)?
}

impl Components {
    pub(crate) fn session_ended(&self, journal: &Journal) {
        if self.override_dir.is_some() {
            return;
        }
        let result = self.with_update_lock(|| self.prune());
        if let Err(error) = result {
            tracing::warn!(%error,"会话结束后回收组件失败");
        }
        lock(&self.update).revision += 1;
        journal.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{install_fixture, install_fixture_with_mode, new_store};
    use super::*;

    fn manage(store: &Components, action: Action) -> io::Result<()> {
        store.with_update_lock(|| store.apply(action))
    }

    fn install(store: &Components, build: i32) -> String {
        install_fixture_with_mode(store, build, true, UpdateMode::Repair).unwrap();
        store
            .require()
            .unwrap()
            .directory
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn corrupt_active_copy_is_not_advertised_after_restart() {
        let root = test_scratch("damaged-active");
        let store = new_store(&root.0);
        install(&store, 5264);
        let path = store.require().unwrap().directory.join("cache.data");
        fs::write(path, []).unwrap();
        for store in [store, new_store(&root.0)] {
            assert!(store.current().is_err());
            let items = store.inventory().unwrap().items;
            assert!(!items[0].valid && !items[0].active);
            assert_eq!(items[0].compatibility, Compatibility::Broken);
        }
    }

    #[test]
    fn newest_first_manual_choice_survives_restart_and_delete_selects_latest() {
        let root = test_scratch("uu-copies");
        let store = new_store(&root.0);
        let first = install(&store, 5256);
        let second = install(&store, 5263);
        let third = install(&store, 5263);
        let list = store.inventory().unwrap();
        assert_eq!(list.retention, 3);
        assert_eq!(
            list.items.iter().map(|i| &i.info.id).collect::<Vec<_>>(),
            [&third, &second, &first]
        );
        assert!(list.items[0].active && list.items.iter().all(|i| i.valid));
        assert!(
            list.items[0]
                .files
                .iter()
                .any(|f| f.name == "cache.data" && f.size > 0)
        );
        manage(&store, Action::Activate(first.clone())).unwrap();
        drop(store);
        let store = new_store(&root.0);
        assert_eq!(store.require().unwrap().build, 5256);
        manage(&store, Action::Retain(2)).unwrap();
        assert!(!root.0.join("versions").join(second).exists());
        manage(&store, Action::Delete(Some(first))).unwrap();
        assert!(store.require().unwrap().directory.ends_with(&third));
        manage(&store, Action::Delete(None)).unwrap();
        assert!(store.current().unwrap().is_none());
        let restarted = new_store(&root.0);
        let empty = restarted.inventory().unwrap();
        assert_eq!(empty.retention, 2);
        assert!(empty.items.is_empty());
        assert_ne!(third, install(&restarted, 5263));
        assert!(manage(&restarted, Action::Delete(Some(third))).is_err());
        assert!(restarted.current().unwrap().is_some());
    }

    #[test]
    fn failed_check_survives_restart_without_replacing_active_or_downloading_again() {
        let root = test_scratch("uu-recheck");
        let store = new_store(&root.0);
        manage(&store, Action::Retain(1)).unwrap();
        let old = install(&store, 5256);
        assert!(install_fixture(&store, 5263, false).is_err());
        drop(store);
        let store = new_store(&root.0);
        let items = store.inventory().unwrap().items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].compatibility, Compatibility::Failed);
        assert!(!items[0].valid);
        let id = items[0].info.id.clone();
        assert!(manage(&store, Action::Activate(id.clone())).is_err());
        assert!(store.require().unwrap().directory.ends_with(&old));
        let retry = |check: io::Result<()>| {
            store.with_update_lock(|| {
                store.install(
                    5263,
                    UpdateMode::Check,
                    |_| panic!("must reuse the existing download"),
                    |_| check,
                )
            })
        };
        assert!(retry(Err(io::Error::new(io::ErrorKind::Unsupported, "ABI"))).is_err());
        assert_eq!(
            store.inventory().unwrap().items[0].compatibility,
            Compatibility::Unsupported
        );
        retry(Ok(())).unwrap();
        let items = store.inventory().unwrap().items;
        assert_eq!(items.len(), 1);
        assert!(items[0].active && items[0].valid);
        assert_eq!(items[0].info.id, id);
        assert_eq!(items[0].compatibility, Compatibility::Compatible);
    }

    #[test]
    fn deletion_skips_unverified_fallback_and_pruning_prefers_pending_copies() {
        let root = test_scratch("uu-skip");
        let store = new_store(&root.0);
        let old = install(&store, 5256);
        assert!(install_fixture(&store, 5263, false).is_err());
        let latest = install(&store, 5264);
        manage(&store, Action::Delete(Some(latest))).unwrap();
        assert!(store.require().unwrap().directory.ends_with(old));
        install(&store, 5264);
        manage(&store, Action::Retain(2)).unwrap();
        let items = store.inventory().unwrap().items;
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.valid));
    }

    #[test]
    fn unlimited_and_deferred_cleanup_respect_live_leases() {
        let root = test_scratch("uu-limit");
        let store = new_store(&root.0);
        manage(&store, Action::Retain(0)).unwrap();
        for _ in 0..4 {
            install(&store, 5263);
        }
        assert_eq!(store.inventory().unwrap().items.len(), 4);
        manage(&store, Action::Retain(1)).unwrap();
        let held = store.require().unwrap();
        let latest = install(&store, 5263);
        assert_eq!(store.inventory().unwrap().items.len(), 2);
        assert!(manage(&store, Action::Delete(None)).is_err());
        assert!(store.require().unwrap().directory.ends_with(latest));
        drop(held);
        store.session_ended(&Journal::default());
        assert_eq!(store.inventory().unwrap().items.len(), 1);
    }

    #[test]
    fn damaged_copies_can_be_removed_but_foreign_files_are_never_deleted() {
        let root = test_scratch("uu-remove");
        let store = new_store(&root.0);
        let broken = install(&store, 5256);
        let path = store.require().unwrap().directory.clone();
        let current = install(&store, 5263);
        fs::remove_file(path.join("cache.data")).unwrap();
        assert!(manage(&store, Action::Activate(broken.clone())).is_err());
        assert!(manage(&store, Action::Delete(Some("../active".into()))).is_err());
        fs::write(path.join("notes"), b"private").unwrap();
        assert!(manage(&store, Action::Delete(None)).is_err());
        assert_eq!(fs::read(path.join("notes")).unwrap(), b"private");
        fs::remove_file(path.join("notes")).unwrap();
        manage(&store, Action::Delete(Some(current))).unwrap();
        assert!(store.current().unwrap().is_none());
        manage(&store, Action::Delete(Some(broken))).unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn mutations_cannot_race_start_stop_or_update() {
        let root = test_scratch("uu-busy");
        let store = new_store(&root.0);
        install_fixture(&store, 5263, true).unwrap();
        let run = EngineRun::default();
        let delete = || {
            change(
                (store.clone(), Journal::default(), true),
                run.clone(),
                Action::Delete(None),
            )
        };
        let start = run.try_start().unwrap();
        assert_eq!(delete().await.unwrap_err().0, StatusCode::CONFLICT);
        let guard = run
            .begin("game".into(), "name".into(), "node".into(), 0, 1, 5263)
            .unwrap();
        drop(start);
        assert!(delete().await.is_err());
        run.stop_current();
        assert!(delete().await.is_err());
        assert!(store.require().is_ok());
        drop(guard);
        let store2 = store.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (finish, wait) = std::sync::mpsc::channel();
        let task = tokio::spawn(async move {
            store2
                .update_with(UpdateMode::Check, move || {
                    tx.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok(UpdateResult {
                        build: 5263,
                        changed: false,
                    })
                })
                .await
        });
        rx.await.unwrap();
        assert!(delete().await.is_err());
        finish.send(()).unwrap();
        task.await.unwrap().unwrap();
        let _ = delete().await.unwrap();
        assert!(store.current().unwrap().is_none());
    }
}
