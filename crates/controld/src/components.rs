mod installer;
mod storage;

pub(crate) use installer::run as run_update_command;

use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uu_linux_hybrid::acceleration::Engine;

use crate::{
    catalog, config,
    diagnostics::catalog_check,
    journal::{Journal, Operation, Outcome, Step},
    wine,
};

pub(crate) const X86_FILES: &[&str] = &[
    "tun2proxy.dll",
    "uu_fp.dll",
    "uu_dp.dll",
    "msvcp140.dll",
    "vcruntime140.dll",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Compatibility {
    Compatible,
    Unsupported,
    Failed,
    Broken,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    #[serde(skip_serializing_if = "Option::is_none")]
    route_issue: Option<Compatibility>,
    #[serde(default)]
    installed_at_ns: u64,
    build: i32,
    architecture: String,
    files: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq)]
struct Stamp {
    name: String,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}
impl Stamp {
    fn read(path: &Path, name: &str) -> io::Result<Self> {
        let m = path.join(name).symlink_metadata()?;
        if !m.is_file() {
            return Err(invalid("组件文件异常"));
        }
        Ok(Self {
            name: name.into(),
            inode: m.ino(),
            size: m.len(),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}
pub struct Component {
    stamps: Vec<Stamp>,
    pub build: i32,
    pub directory: PathBuf,
    pub catalog: Option<Arc<catalog::Catalog>>,
    pub lease: Option<Arc<File>>,
}

impl Component {
    pub fn configure_worker(&self, command: &mut std::process::Command) {
        command
            .env("UU_ENGINE_DIR", &self.directory)
            .env("UU_ENGINE_BUILD", self.build.to_string());
    }

    fn load(directory: PathBuf, build: i32, lease: Arc<File>) -> Arc<Self> {
        let catalog = catalog::load(&directory).ok();
        Arc::new(Self {
            stamps: vec![],
            build,
            directory,
            catalog,
            lease: Some(lease),
        })
    }
}

#[derive(Clone)]
pub struct Components {
    root: PathBuf,
    override_dir: Option<PathBuf>,
    override_build: Option<i32>,
    selected: Arc<Mutex<Option<Arc<Component>>>>,
    pub(crate) engine_gate: Arc<Mutex<()>>,
    update: Arc<Mutex<Update>>,
    shutting_down: Arc<AtomicBool>,
}

type UpdateReply = Result<UpdateResult, (StatusCode, String)>;
type UpdateWatch = watch::Receiver<Option<UpdateReply>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateMode {
    Check,
    Repair,
}

#[derive(Clone, Copy)]
enum UpdateStage {
    Check = 1,
    Download,
    Install,
    Validate,
}

impl UpdateStage {
    fn label(self) -> &'static str {
        match self {
            Self::Check => "检查官方版本",
            Self::Download => "下载官方安装包",
            Self::Install => "安装并提取组件",
            Self::Validate => "校验并启用组件",
        }
    }
}

fn update_failure(error: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::BAD_GATEWAY, error.to_string())
}

#[derive(Default)]
struct Update {
    revision: u64,
    local_task: Option<&'static str>,
    stage: Option<UpdateStage>,
    running: Option<(UpdateMode, UpdateWatch)>,
    recent: Option<(Instant, UpdateResult)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct UpdateResult {
    pub build: i32,
    pub changed: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("component mutex")
}

impl Components {
    pub fn configured() -> io::Result<Self> {
        let settings = config::get()?;
        Ok(Self {
            root: settings.components_dir.clone(),
            override_dir: settings.engine_dir.clone(),
            override_build: settings.engine_build,
            selected: Default::default(),
            engine_gate: Default::default(),
            update: Default::default(),
            shutting_down: Default::default(),
        })
    }

    pub fn current(&self) -> io::Result<Option<Arc<Component>>> {
        let mut selected = lock(&self.selected);
        if let Some(path) = &self.override_dir {
            if let Some(component) = selected.as_ref() {
                return Ok(Some(component.clone()));
            }
            let lease = pin_directory(path)?;
            let build = match read_manifest(path) {
                Ok(manifest) => {
                    if self
                        .override_build
                        .is_some_and(|build| build != manifest.build)
                    {
                        return Err(invalid("配置构建号与本地组件清单不一致"));
                    }
                    manifest.build
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match self.override_build {
                        Some(build) if build > 0 => {
                            verify_claimed_build(build, &hash_file(&path.join("tun2proxy.dll"))?)?;
                            build
                        }
                        Some(_) => return Err(invalid("组件构建号无效")),
                        None => local_build(path)?,
                    }
                }
                Err(error) => return Err(error),
            };
            let component = Component::load(path.clone(), build, lease);
            *selected = Some(component.clone());
            return Ok(Some(component));
        }
        let component = match self.active_version()? {
            Some((build, path)) => {
                if let Some(component) = selected.as_ref().filter(|item| item.directory == path)
                    && component
                        .stamps
                        .iter()
                        .all(|stamp| Stamp::read(&path, &stamp.name).is_ok_and(|now| now == *stamp))
                {
                    return Ok(Some(component.clone()));
                }
                Some(load_managed(path, build)?)
            }
            None => None,
        };
        *selected = component.clone();
        Ok(component)
    }

    pub fn require(&self) -> io::Result<Arc<Component>> {
        self.current()?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "尚未安装官方组件"))
    }

    pub fn probe_source(&self) -> io::Result<(PathBuf, Option<Arc<File>>)> {
        // Developer probes also accept an incomplete explicit sample.
        if let Some(path) = &self.override_dir {
            let lease = match pin_directory(path) {
                Ok(lease) => Some(lease),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            return Ok((path.clone(), lease));
        }
        Ok(match self.current()? {
            Some(component) => (component.directory.clone(), component.lease.clone()),
            None => (self.root.join("versions"), None),
        })
    }

    fn active_version(&self) -> io::Result<Option<(i32, PathBuf)>> {
        match fs::read_to_string(self.root.join("active")) {
            Ok(value) => {
                let name = value.trim();
                version_build(name)
                    .map(|build| Some((build, self.root.join("versions").join(name))))
                    .ok_or_else(|| invalid("启用的组件版本无效"))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn refresh_checks(&self, op: &Operation) {
        let started = Instant::now();
        let current = self.current();
        op.check("catalog", started, catalog_check(&current), vec![]);
    }

    fn verified_active(&self) -> Option<Arc<Component>> {
        let (build, path) = self.active_version().ok().flatten()?;
        load_managed(path, build).ok()
    }

    fn with_update_lock<T>(&self, update: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        if self.override_dir.is_some() {
            return Err(io::Error::other(
                "当前使用手动指定的组件目录，自动更新需要使用托管组件",
            ));
        }
        self.with_store_lock(update)
    }

    pub(crate) fn while_idle(&self, work: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        {
            let mut state = lock(&self.update);
            if state.running.is_some() || state.local_task.is_some() {
                return Err(io::Error::other("组件正在更新或管理中。"));
            }
            state.local_task = Some("cleaning");
        }
        let result = if self.override_dir.is_some() {
            work()
        } else {
            self.with_store_lock(work)
        };
        lock(&self.update).local_task = None;
        result
    }

    fn with_store_lock<T>(&self, update: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        trusted_dir(&self.root)?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.root.join("update.lock"))?;
        file.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => io::Error::other("另一个进程正在更新组件"),
            std::fs::TryLockError::Error(error) => error,
        })?;
        let result = update();
        if let Err(error) = file.unlock() {
            tracing::warn!(%error, "释放组件更新锁失败");
        }
        result
    }

    fn install(
        &self,
        build: i32,
        mode: UpdateMode,
        extract: impl FnOnce(&Path) -> io::Result<()>,
        validate: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<UpdateResult> {
        let versions = trusted_dir(&self.root.join("versions"))?;
        reclaim(&versions, &["stage"])?;
        if let Some(current) = self
            .verified_active()
            .filter(|current| current.build >= build)
        {
            if mode == UpdateMode::Check {
                return Ok(UpdateResult {
                    build: current.build,
                    changed: false,
                });
            }
            if current.build > build {
                return Err(invalid("官网当前提供的是较旧版本，已保留本地组件"));
            }
        }
        // An intact but unsupported download can be tested by a newer
        // controller without fetching the installer again.
        let recovered = if mode == UpdateMode::Check {
            storage::copies(&versions)?
                .into_iter()
                .filter(|item| item.build == build)
                .find_map(|item| read_candidate(item.path, build).ok())
        } else {
            None
        };
        let component = if let Some((candidate, manifest)) = recovered {
            if manifest.route_issue.is_some() {
                let check = validate(&candidate.directory);
                self.record_check(&candidate.directory, manifest, &check)?;
                check.map_err(|error| retained(build, error))?;
            }
            candidate
        } else {
            let stage = Scratch::new(&versions, "stage")?;
            let image = stage.0.join("component");
            private_dir(&image)?;
            extract(&image)?;
            write_manifest(&image, build)?;
            let (candidate, manifest) = read_candidate(image.clone(), build)?;
            let result = validate(&image);
            self.record_check(&image, manifest, &result)?;
            installer::check_cancelled(&self.shutting_down)?;
            sync_component(&image)?;
            let destination = versions.join(format!("{build}-{}", random_suffix()?));
            fs::rename(&image, &destination)?;
            File::open(&versions)?.sync_all()?;
            if let Err(error) = result {
                drop(candidate);
                if let Err(reason) = self.prune() {
                    tracing::warn!(%reason,"回收未启用组件失败");
                }
                return Err(retained(build, error));
            }
            Arc::new(Component {
                build,
                directory: destination,
                stamps: candidate.stamps.clone(),
                catalog: candidate.catalog.clone(),
                lease: candidate.lease.clone(),
            })
        };
        self.publish(Some(component))?;
        if let Err(error) = self.prune() {
            tracing::warn!(%error, "清理旧组件版本失败");
        }
        Ok(UpdateResult {
            build,
            changed: true,
        })
    }

    fn record_check(
        &self,
        path: &Path,
        mut manifest: Manifest,
        result: &io::Result<()>,
    ) -> io::Result<()> {
        installer::check_cancelled(&self.shutting_down)?;
        let issue = result.as_ref().err().map(|error| match error.kind() {
            io::ErrorKind::Unsupported => Compatibility::Unsupported,
            _ => Compatibility::Failed,
        });
        if manifest.route_issue != issue {
            manifest.route_issue = issue;
            let stage = Scratch::new(&self.root.join("versions"), "stage")?;
            let temp = stage.0.join("manifest.json");
            write_file(&temp, &serde_json::to_vec_pretty(&manifest)?)?;
            fs::rename(temp, path.join("manifest.json"))?;
            File::open(path)?.sync_all()?;
        }
        Ok(())
    }

    pub fn install_local(&self, source: &Path) -> io::Result<UpdateResult> {
        let _source_lease = pin_directory(source)?;
        let build = match read_manifest(source) {
            Ok(manifest) => {
                check_manifest(source, manifest.build)?;
                manifest.build
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => local_build(source)?,
            Err(error) => return Err(error),
        };
        verify_claimed_build(build, &hash_file(&source.join("tun2proxy.dll"))?)?;
        self.with_update_lock(|| {
            let work = self.work_dir()?;
            self.install(
                build,
                UpdateMode::Check,
                |target| copy_components(source, target),
                |path| validate_route(path, &work, build, &self.shutting_down),
            )
        })
    }

    pub fn shutdown(&self) {
        let _update = lock(&self.update);
        self.shutting_down.store(true, Ordering::Release);
    }

    pub async fn wait_for_update(&self) {
        let running = lock(&self.update)
            .running
            .as_ref()
            .map(|(_, task)| task.clone());
        if let Some(mut task) = running {
            let _ = task.wait_for(Option::is_some).await;
        }
    }

    fn official_update(&self, mode: UpdateMode, op: &Operation) -> io::Result<UpdateResult> {
        let stage = |stage: UpdateStage| {
            lock(&self.update).stage = Some(stage);
            op.step(Step::new(stage.label(), Outcome::Running, ""));
        };
        self.with_update_lock(|| {
            let work = self.work_dir()?;
            let release = installer::Release::discover(&work, &self.shutting_down)?;
            self.install(
                release.build,
                mode,
                |target| release.extract(target, &work, stage, &self.shutting_down),
                |path| {
                    stage(UpdateStage::Validate);
                    installer::check_cancelled(&self.shutting_down)?;
                    validate_route(path, &work, release.build, &self.shutting_down)
                },
            )
        })
    }

    fn work_dir(&self) -> io::Result<PathBuf> {
        let settings = config::get()?;
        let root = self.root.canonicalize()?;
        let scope = openssl::sha::sha256(root.as_os_str().as_encoded_bytes());
        let name: String = scope.iter().map(|byte| format!("{byte:02x}")).collect();
        let temp = trusted_dir(&trusted_dir(&settings.install_temp_dir)?.join(&name))?;
        reclaim(&temp, &["release", "download", "install", "probe"])?;
        Ok(temp)
    }

    async fn update_with(
        &self,
        mode: UpdateMode,
        work: impl FnOnce() -> UpdateReply + Send + 'static,
    ) -> UpdateReply {
        let mut receiver = {
            let mut state = lock(&self.update);
            installer::check_cancelled(&self.shutting_down).map_err(update_failure)?;
            if state.local_task.is_some() {
                return Err((
                    StatusCode::CONFLICT,
                    "正在管理本地组件，请稍后重试。".into(),
                ));
            }
            if let Some((running_mode, running)) = &state.running {
                if mode == UpdateMode::Repair && *running_mode != UpdateMode::Repair {
                    return Err((
                        StatusCode::CONFLICT,
                        "组件正在更新，请完成后再重新下载。".into(),
                    ));
                }
                running.clone()
            } else if mode == UpdateMode::Check
                && let Some((finished, result)) = state.recent
                && finished.elapsed() < Duration::from_secs(30)
                && self.current().is_ok_and(|current| {
                    current.is_some_and(|current| current.build == result.build)
                })
            {
                return Ok(UpdateResult {
                    changed: false,
                    ..result
                });
            } else {
                let (sender, receiver) = watch::channel(None);
                state.running = Some((mode, receiver.clone()));
                state.stage = Some(UpdateStage::Check);
                let update = self.update.clone();
                tokio::spawn(async move {
                    let result = tokio::task::spawn_blocking(work)
                        .await
                        .unwrap_or_else(|_| Err(update_failure("组件更新任务异常退出")));
                    let mut state = lock(&update);
                    state.recent = result.as_ref().ok().map(|result| (Instant::now(), *result));
                    sender.send_replace(Some(result));
                    state.revision += 1;
                    state.running = None;
                    state.stage = None;
                });
                receiver
            }
        };
        loop {
            if let Some(result) = receiver.borrow_and_update().clone() {
                return result;
            }
            receiver
                .changed()
                .await
                .map_err(|_| update_failure("组件更新任务未返回结果"))?;
        }
    }
}

#[derive(Serialize)]
struct Status {
    revision: String,
    active_id: Option<String>,
    task: &'static str,
    build: Option<i32>,
    error: Option<String>,
    managed: bool,
    updating: bool,
    catalog_ready: bool,
    update_stage: Option<&'static str>,
    update_step: Option<u8>,
}

pub fn routes(
    components: Components,
    journal: Journal,
    writable: bool,
    run: crate::engine_run::EngineRun,
) -> Router {
    Router::new()
        .merge(storage::routes(run))
        .route(
            "/api/components",
            get(status).post(|State(state)| update(state, UpdateMode::Check)),
        )
        .route(
            "/api/components/repair",
            axum::routing::post(|State(state)| update(state, UpdateMode::Repair)),
        )
        .with_state((components, journal, writable))
}

async fn status(
    State((components, _, writable)): State<(Components, Journal, bool)>,
) -> Json<Status> {
    let current = components.current();
    let active_id = current
        .as_ref()
        .ok()
        .and_then(|v| v.as_ref())
        .and_then(|v| v.directory.file_name())
        .map(|v| v.to_string_lossy().into_owned());
    let (build, error, catalog_ready) = match current {
        Ok(Some(component)) => (Some(component.build), None, component.catalog.is_some()),
        Ok(None) => (None, None, false),
        Err(error) => (None, Some(error.to_string()), false),
    };
    let update = lock(&components.update);
    Json(Status {
        revision: format!(
            "{}:{}",
            active_id.as_deref().unwrap_or_default(),
            update.revision
        ),
        active_id,
        task: update.local_task.unwrap_or(match update.stage {
            Some(UpdateStage::Check) => "checking",
            Some(UpdateStage::Download) => "downloading",
            Some(UpdateStage::Install) => "installing",
            Some(UpdateStage::Validate) => "validating",
            None => "idle",
        }),
        build,
        error,
        managed: writable && components.override_dir.is_none(),
        updating: update.running.is_some(),
        catalog_ready,
        update_stage: update.stage.map(UpdateStage::label),
        update_step: update.stage.map(|stage| stage as u8),
    })
}

async fn update(
    (components, journal, writable): (Components, Journal, bool),
    mode: UpdateMode,
) -> Result<Json<UpdateResult>, (StatusCode, String)> {
    if !writable {
        return Err((
            StatusCode::FORBIDDEN,
            "请通过回环监听的服务更新官方组件。".into(),
        ));
    }
    let worker = components.clone();
    components
        .update_with(mode, move || {
            let action = match mode {
                UpdateMode::Check => "检查官方组件更新",
                UpdateMode::Repair => "重新下载官方组件",
            };
            let _guard = worker.engine_gate.try_lock().map_err(|_| {
                (
                    StatusCode::CONFLICT,
                    "正在自检或重置 Wine，请稍后更新。".to_owned(),
                )
            })?;
            let op = journal.begin("网页", "组件", action);
            let result = worker.official_update(mode, &op);

            if result.as_ref().is_ok_and(|result| result.changed) {
                journal.invalidate_engine();
                worker.refresh_checks(&op);
            }
            match &result {
                Ok(result) => op.finish(Outcome::Passed, format!("当前组件构建 {}", result.build)),
                Err(reason) => op.finish(Outcome::Failed, reason.to_string()),
            }
            result.map_err(update_failure)
        })
        .await
        .map(Json)
}

fn retained(build: i32, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("构建 {build} 未启用，已保留本地副本。{error}"),
    )
}

fn version_build(name: &str) -> Option<i32> {
    let name = if let Some((build, suffix)) = name.split_once('-') {
        if !is_random_suffix(suffix) {
            return None;
        }
        build
    } else {
        name
    };
    name.parse::<i32>()
        .ok()
        .filter(|build| *build > 0 && build.to_string() == name)
}

fn local_build(path: &Path) -> io::Result<i32> {
    let hash = hash_file(&path.join("tun2proxy.dll"))?;
    let known = wine::engine_build(Engine::Tun2Proxy, &hash);
    if let Some(build) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(version_build)
    {
        if let Some(actual) = known
            && build != actual
        {
            return Err(invalid("组件目录构建号与路由 DLL 不一致"));
        }
        return Ok(build);
    }
    known.ok_or_else(|| invalid("无法确定手动组件的构建号，请提供组件清单或 UU_ENGINE_BUILD"))
}

fn verify_claimed_build(build: i32, hash: &str) -> io::Result<()> {
    if let Some(actual) = wine::engine_build(Engine::Tun2Proxy, hash)
        && actual != build
    {
        return Err(invalid(&format!(
            "路由 DLL 属于构建 {actual}，组件声明构建 {build}"
        )));
    }
    Ok(())
}

fn pin_directory(path: &Path) -> io::Result<Arc<File>> {
    let lease = File::open(path)?;
    lease.try_lock_shared().map_err(io::Error::other)?;
    // A collector could have removed the name before we obtained the lock.
    let opened = lease.metadata()?;
    let named = path.metadata()?;
    if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(Arc::new(lease))
}

fn read_candidate(path: PathBuf, build: i32) -> io::Result<(Arc<Component>, Manifest)> {
    let lease = pin_directory(&path)?;
    let manifest = check_manifest(&path, build)?;
    // The official installer already matched the downloaded build directory.
    // Identical route DLLs may be shipped in different client builds.
    let catalog = catalog::load(&path)
        .map_err(|error| io::Error::other(format!("官方游戏目录不可用（{error}）")))?;
    Ok((
        Arc::new(Component {
            build,
            stamps: manifest
                .files
                .keys()
                .map(String::as_str)
                .chain(["manifest.json"])
                .map(|name| Stamp::read(&path, name))
                .collect::<io::Result<_>>()?,
            directory: path,
            catalog: Some(catalog),
            lease: Some(lease),
        }),
        manifest,
    ))
}

fn load_managed(path: PathBuf, build: i32) -> io::Result<Arc<Component>> {
    let (component, manifest) = read_candidate(path, build)?;
    if manifest.route_issue.is_some() {
        return Err(invalid("路由引擎尚未通过兼容性检测，请重新检测。"));
    }
    Ok(component)
}

fn open_component_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn read_manifest(path: &Path) -> io::Result<Manifest> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join("manifest.json"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > 65536 {
        return Err(invalid("无效的组件清单"));
    }
    let manifest: Manifest = serde_json::from_reader(io::BufReader::new(file))?;
    if manifest.build <= 0 || manifest.architecture != "x86" {
        return Err(invalid("组件清单构建号或架构无效"));
    }
    Ok(manifest)
}

fn copy_components(source: &Path, target: &Path) -> io::Result<()> {
    for name in X86_FILES {
        fs::copy(source.join(name), target.join(name))?;
    }
    for name in ["cache.data", "local_proxy.dll"] {
        if source.join(name).is_file() {
            fs::copy(source.join(name), target.join(name))?;
        }
    }
    if source.join("x64/uu_neths_helper.exe").is_file() {
        private_dir(&target.join("x64"))?;
        for name in wine::HTTPS_MODULES {
            fs::copy(source.join("x64").join(name), target.join("x64").join(name))?;
        }
    }
    Ok(())
}

fn component_hashes(path: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    for &name in X86_FILES {
        hashes.insert(name.to_owned(), hash_file(&path.join(name))?);
    }
    for name in ["cache.data", "local_proxy.dll"] {
        if path.join(name).is_file() {
            hashes.insert(name.into(), hash_file(&path.join(name))?);
        }
    }
    if path.join("x64").is_dir() {
        for name in wine::HTTPS_MODULES {
            let name = format!("x64/{name}");
            hashes.insert(name.clone(), hash_file(&path.join(name))?);
        }
    }
    Ok(hashes)
}

fn write_manifest(path: &Path, build: i32) -> io::Result<()> {
    let manifest = Manifest {
        route_issue: None,
        installed_at_ns: storage::timestamp_ns(std::time::SystemTime::now()),
        build,
        architecture: "x86".into(),
        files: component_hashes(path)?,
    };
    write_file(
        &path.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )
}

fn check_manifest(path: &Path, build: i32) -> io::Result<Manifest> {
    let manifest = read_manifest(path)?;
    if manifest.build != build || manifest.files != component_hashes(path)? {
        return Err(invalid("组件文件与构建清单不一致"));
    }
    Ok(manifest)
}

fn sync_component(path: &Path) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_component(&entry.path())?;
        } else {
            File::open(entry.path())?.sync_all()?;
        }
    }
    File::open(path)?.sync_all()
}

fn validate_route(
    path: &Path,
    parent: &Path,
    build: i32,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    let engine = Engine::Tun2Proxy;
    let image = fs::read(path.join(engine.dll()))?;
    wine::inspect(engine, &image)
        .map_err(|reason| io::Error::new(io::ErrorKind::Unsupported, reason))?;
    installer::check_cancelled(cancelled)?;
    let scratch = Scratch::new(parent, "probe")?;
    let client = wine::Client::at(scratch.0.clone(), path.to_owned()).map_err(io::Error::other)?;
    let report = client.component_probe(engine, cancelled);
    client.stop_probe_server()?;
    installer::check_cancelled(cancelled)?;
    if !report.passed() {
        return Err(io::Error::other(format!(
            "路由引擎自检失败（{}）",
            report.detail
        )));
    }
    // Exercise startup, HTTP/UDP forwarding and stop without touching a live
    // namespace, credentials or the user's running Wine prefix.
    let mut command = crate::tun::bridge_command()?;
    command
        .env("UU_ENGINE_DIR", path)
        .env("UU_ENGINE_BUILD", build.to_string())
        .env("UU_CACHE_DIR", &scratch.0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if !installer::run(&mut command, cancelled)?.success() {
        return Err(io::Error::other(
            "离线路由桥接自检失败，请检查 Wine、TUN 和网络命名空间。",
        ));
    }
    Ok(())
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("组件文件类型无效"));
    }
    let mut hash = openssl::sha::Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let size = std::io::Read::read(&mut file, &mut buffer)?;
        if size == 0 {
            break;
        }
        hash.update(&buffer[..size]);
    }
    Ok(hash
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

fn invalid(detail: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub(crate) fn trusted_dir(path: &Path) -> io::Result<PathBuf> {
    private_dir(path)?;
    if !path.symlink_metadata()?.is_dir() {
        return Err(invalid("组件工作目录必须是普通目录"));
    }
    let canonical = path.canonicalize()?;
    if canonical != path {
        check_directory_chain(path)?;
    }
    check_directory_chain(&canonical)?;
    Ok(canonical)
}

fn check_directory_chain(path: &Path) -> io::Result<()> {
    let uid = unsafe { libc::geteuid() };
    let ancestors: Vec<_> = path.ancestors().collect();
    let mut private = false;
    for ancestor in ancestors.into_iter().rev() {
        let metadata = ancestor.symlink_metadata()?;
        let owner = metadata.uid();
        let mode = metadata.mode();
        let trusted_owner = owner == 0 || owner == uid;
        let protected = mode & 0o022 == 0 || (owner == 0 && mode & 0o1000 != 0);
        let safe = if ancestor == path {
            metadata.is_dir() && owner == uid && mode & 0o022 == 0
        } else if metadata.is_symlink() {
            trusted_owner
        } else {
            metadata.is_dir() && (private || (trusted_owner && protected))
        };
        if !safe {
            return Err(invalid(&format!(
                "组件工作目录权限或所有者不安全（{}）",
                ancestor.display()
            )));
        }
        private |= metadata.is_dir() && owner == uid && mode & 0o077 == 0;
    }
    Ok(())
}

fn random_suffix() -> io::Result<String> {
    let mut random = [0; 16];
    openssl::rand::rand_bytes(&mut random).map_err(io::Error::other)?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn is_random_suffix(suffix: &str) -> bool {
    suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// Call while holding this component store's update lock. The grace period
// gives bounded installer and probe subprocesses time to exit after a crash.
fn reclaim(parent: &Path, prefixes: &[&str]) -> io::Result<()> {
    const GRACE: Duration = Duration::from_secs(600);
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some((prefix, suffix)) = name.to_str().and_then(|name| name.split_once('-')) else {
            continue;
        };
        let metadata = entry.path().symlink_metadata()?;
        if prefixes
            .iter()
            .any(|name| prefix.strip_prefix('.') == Some(name))
            && is_random_suffix(suffix)
            && metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.modified()?.elapsed().is_ok_and(|age| age >= GRACE)
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(parent: &Path, name: &str) -> io::Result<Self> {
        let parent = trusted_dir(parent)?;
        let path = parent.join(format!(".{name}-{}", random_suffix()?));
        DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::warn!(%error, path = %self.0.display(), "组件临时目录清理失败");
        }
    }
}

#[cfg(test)]
pub(crate) fn test_scratch(name: &str) -> Scratch {
    let path = std::env::temp_dir().join(format!(".{name}-{}", random_suffix().unwrap()));
    DirBuilder::new().mode(0o700).create(&path).unwrap();
    Scratch(path)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    pub(super) fn new_store(root: &Path) -> Components {
        Components {
            root: root.to_owned(),
            override_dir: None,
            override_build: None,
            selected: Default::default(),
            engine_gate: Default::default(),
            update: Default::default(),
            shutting_down: Default::default(),
        }
    }

    fn fixture_catalog(directory: &Path) -> io::Result<()> {
        use std::process::{Command, Stdio};

        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(br#"{"result":200,"array":[],"list_timestamp":"1"}"#)?;
        let bytes = encoder.finish()?;
        let mut encrypt = Command::new("openssl")
            .args([
                "enc",
                "-rc2-ecb",
                "-provider",
                "legacy",
                "-K",
                "75755f6c6f63616c5f63616368655f6b",
                "-out",
            ])
            .arg(directory.join("cache.data"))
            .stdin(Stdio::piped())
            .spawn()?;
        encrypt
            .stdin
            .take()
            .expect("catalog input")
            .write_all(&bytes)?;
        assert!(encrypt.wait()?.success());
        Ok(())
    }

    pub(super) fn install_fixture(
        store: &Components,
        build: i32,
        good: bool,
    ) -> io::Result<UpdateResult> {
        install_fixture_with_mode(store, build, good, UpdateMode::Check)
    }

    pub(super) fn install_fixture_with_mode(
        store: &Components,
        build: i32,
        good: bool,
        mode: UpdateMode,
    ) -> io::Result<UpdateResult> {
        store.with_update_lock(|| {
            store.install(
                build,
                mode,
                |directory| {
                    for name in X86_FILES {
                        write_file(
                            &directory.join(name),
                            format!("{name} fixture {build}").as_bytes(),
                        )?;
                    }
                    fixture_catalog(directory)
                },
                |_| {
                    if good {
                        Ok(())
                    } else {
                        Err(invalid("fixture engine failed to load"))
                    }
                },
            )
        })
    }

    #[test]
    fn failed_upgrade_and_restart_keep_the_current_build_and_success_pins_old_workers() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        assert!(install_fixture(&store, 5256, true).unwrap().changed);
        let old = store.require().unwrap();
        let old_dll = old.directory.join("tun2proxy.dll");
        let old_hash = hash_file(&old_dll).unwrap();

        assert!(install_fixture(&store, 5263, false).is_err());
        assert_eq!(store.require().unwrap().build, 5256);
        assert_eq!(
            store.active_version().unwrap().map(|(build, _)| build),
            Some(5256)
        );
        assert_eq!(new_store(&test.0).require().unwrap().build, 5256);
        assert_eq!(fs::read_dir(test.0.join("versions")).unwrap().count(), 2);
        assert_eq!(hash_file(&old_dll).unwrap(), old_hash);

        assert!(install_fixture(&store, 5263, true).unwrap().changed);
        let new = store.require().unwrap();
        assert_eq!(new.build, 5263);
        assert_eq!(new_store(&test.0).require().unwrap().build, 5263);
        assert_ne!(
            hash_file(&new.directory.join("tun2proxy.dll")).unwrap(),
            old_hash
        );
        assert_eq!(hash_file(&old_dll).unwrap(), old_hash);
        for component in [&old, &new] {
            let mut command = std::process::Command::new("sh");
            command.args([
                "-c",
                "printf '%s ' \"$UU_ENGINE_BUILD\"; cat \"$UU_ENGINE_DIR/tun2proxy.dll\"",
            ]);
            component.configure_worker(&mut command);
            let output = command.output().unwrap();
            assert!(output.status.success());
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!(
                    "{} tun2proxy.dll fixture {}",
                    component.build, component.build
                )
            );
        }
    }

    #[tokio::test]
    async fn repair_bypasses_recent_checks_and_reinstalls_the_same_build() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5263, true).unwrap();
        let original = store.require().unwrap();
        let worker = store.clone();
        store
            .update_with(UpdateMode::Check, move || {
                install_fixture(&worker, 5263, true).map_err(update_failure)
            })
            .await
            .unwrap();

        let worker = store.clone();
        let repaired = store
            .update_with(UpdateMode::Repair, move || {
                install_fixture_with_mode(&worker, 5263, true, UpdateMode::Repair)
                    .map_err(update_failure)
            })
            .await
            .unwrap();
        assert_eq!(
            repaired,
            UpdateResult {
                build: 5263,
                changed: true
            }
        );
        let current = store.require().unwrap();
        assert_ne!(current.directory, original.directory);
        assert!(original.directory.join("tun2proxy.dll").exists());

        assert!(install_fixture_with_mode(&store, 5263, false, UpdateMode::Repair).is_err());
        assert!(install_fixture_with_mode(&store, 5256, true, UpdateMode::Repair).is_err());
        assert_eq!(
            new_store(&test.0).require().unwrap().directory,
            current.directory
        );
    }

    #[test]
    fn repair_prunes_unreferenced_versions_but_preserves_a_shared_lease() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5263, true).unwrap();
        let reader = new_store(&test.0);
        let held = reader.require().unwrap();
        let held_path = held.directory.clone();
        drop(reader);

        for _ in 0..3 {
            install_fixture_with_mode(&store, 5263, true, UpdateMode::Repair).unwrap();
        }
        assert!(held_path.join("tun2proxy.dll").is_file());
        assert_eq!(fs::read_dir(test.0.join("versions")).unwrap().count(), 3);

        drop(held);
        install_fixture_with_mode(&store, 5263, true, UpdateMode::Repair).unwrap();
        assert!(!held_path.exists());
        assert_eq!(fs::read_dir(test.0.join("versions")).unwrap().count(), 3);
    }

    #[test]
    fn pruning_preserves_unrecognized_or_modified_component_directories() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5263, true).unwrap();
        let original = store.require().unwrap();
        let versions = test.0.join("versions");
        let create_candidate = |id, build| {
            let path = versions.join(format!("5263-{id:032x}"));
            private_dir(&path).unwrap();
            copy_components(&original.directory, &path).unwrap();
            private_dir(&path.join("x64")).unwrap();
            for name in wine::HTTPS_MODULES {
                fs::write(path.join("x64").join(name), b"fixture").unwrap();
            }
            write_manifest(&path, build).unwrap();
            path
        };
        fs::write(test.0.join("retention"), "1").unwrap();
        let known = create_candidate(1, 5263);
        let backup = create_candidate(2, 5263);
        let nested_backup = create_candidate(3, 5263);
        let bad_manifest = create_candidate(4, 5263);
        let wrong_build = create_candidate(5, 5256);
        let modified = create_candidate(6, 5263);
        let linked = create_candidate(7, 5263);
        fs::write(backup.join("notes"), b"manually saved").unwrap();
        fs::write(nested_backup.join("x64/saved"), b"manually saved").unwrap();
        fs::write(bad_manifest.join("manifest.json"), b"invalid JSON").unwrap();
        fs::write(modified.join("tun2proxy.dll"), b"manually saved").unwrap();
        let external = test.0.join("preserved.dll");
        fs::copy(linked.join("tun2proxy.dll"), &external).unwrap();
        fs::remove_file(linked.join("tun2proxy.dll")).unwrap();
        std::os::unix::fs::symlink(&external, linked.join("tun2proxy.dll")).unwrap();

        install_fixture_with_mode(&store, 5263, true, UpdateMode::Repair).unwrap();

        assert!(!known.exists());
        for candidate in [
            backup,
            nested_backup,
            bad_manifest,
            wrong_build,
            modified,
            linked,
        ] {
            assert!(
                candidate.join("x64/uu_neths_helper.exe").is_file(),
                "{candidate:?}"
            );
            assert!(candidate.join("manifest.json").is_file(), "{candidate:?}");
        }
        assert!(external.is_file());
    }

    #[test]
    fn resumes_a_verified_build_published_before_activation() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5256, true).unwrap();
        install_fixture(&store, 5263, true).unwrap();

        // Put the pointer back at its pre-activation value to recreate the
        // on-disk state directly after publishing the verified version directory.
        let first = storage::copies(&test.0.join("versions"))
            .unwrap()
            .pop()
            .unwrap();
        fs::write(test.0.join("active"), first.id).unwrap();
        let reopened = new_store(&test.0);
        assert_eq!(reopened.require().unwrap().build, 5256);
        let recovered = reopened
            .with_update_lock(|| {
                reopened.install(
                    5263,
                    UpdateMode::Check,
                    |_| panic!("verified payload is already published"),
                    |_| panic!("published payload already passed validation"),
                )
            })
            .unwrap();
        assert_eq!(
            recovered,
            UpdateResult {
                build: 5263,
                changed: true
            }
        );
        assert_eq!(new_store(&test.0).require().unwrap().build, 5263);
    }

    #[tokio::test]
    async fn broken_same_build_keeps_updates_available_and_is_reinstalled() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5263, true).unwrap();
        let broken = store.require().unwrap().directory.clone();
        fs::remove_file(broken.join("cache.data")).unwrap();
        let reopened = new_store(&test.0);
        let status = status(State((reopened.clone(), Journal::default(), true)))
            .await
            .0;
        assert!(status.managed && status.build.is_none() && status.error.is_some());

        assert!(install_fixture(&reopened, 5263, true).unwrap().changed);
        let repaired = reopened.require().unwrap();
        assert_eq!(repaired.build, 5263);
        assert_ne!(repaired.directory, broken);
        assert!(broken.is_dir());
        assert_eq!(
            new_store(&test.0).require().unwrap().directory,
            repaired.directory
        );
    }

    #[test]
    fn rejects_catalogless_candidates_and_conflicting_dll_builds() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5256, true).unwrap();
        let missing = store.with_update_lock(|| {
            store.install(
                5263,
                UpdateMode::Check,
                |directory| {
                    for name in X86_FILES {
                        write_file(&directory.join(name), b"fixture")?;
                    }
                    Ok(())
                },
                |_| panic!("catalog must be checked before the Wine probe"),
            )
        });
        assert!(missing.unwrap_err().to_string().contains("游戏目录"));
        assert_eq!(store.require().unwrap().build, 5256);

        let known = "9605c334181c198a9afb19c6a7ed140559a97404fdfbc5309d48d8e9d5690415";
        assert!(verify_claimed_build(5256, known).is_ok());
        assert!(verify_claimed_build(5263, known).is_err());
    }

    #[test]
    fn rejects_untrusted_scratch_parents_and_reclaims_only_abandoned_work() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let test = test_scratch("uu-components-test");
        let public = test.0.join("unsafe");
        private_dir(&public).unwrap();
        fs::set_permissions(&public, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Scratch::new(&public, "probe").is_err());
        let alias = test.0.join("alias");
        symlink(&test.0, &alias).unwrap();
        assert!(Scratch::new(&alias, "probe").is_err());

        let store = new_store(&test.0);
        install_fixture(&store, 5256, true).unwrap();
        let versions = test.0.join("versions");
        let new = Scratch::new(&versions, "stage").unwrap();
        let old = Scratch::new(&versions, "stage").unwrap().0.clone();
        // Recreate the persistent directory left by a killed process.
        private_dir(&old).unwrap();
        File::open(&old)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
            .unwrap();
        assert!(!install_fixture(&store, 5256, true).unwrap().changed);
        assert!(!old.exists());
        assert!(new.0.exists() && store.require().unwrap().directory.exists());
    }

    #[tokio::test]
    async fn repeated_check_for_the_same_build_uses_one_discovery() {
        let test = test_scratch("uu-components-test");
        let store = new_store(&test.0);
        install_fixture(&store, 5256, true).unwrap();
        let checks = Arc::new(AtomicUsize::new(0));
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let first = tokio::spawn({
            let store = store.clone();
            let checks = checks.clone();
            async move {
                let worker = store.clone();
                store
                    .update_with(UpdateMode::Check, move || {
                        checks.fetch_add(1, Ordering::SeqCst);
                        started.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(3)).unwrap();
                        install_fixture(&worker, 5256, true).map_err(update_failure)
                    })
                    .await
            }
        });
        ready.await.unwrap();
        let conflict = store
            .update_with(UpdateMode::Repair, || {
                panic!("repair must not join a normal check")
            })
            .await
            .unwrap_err();
        assert_eq!(conflict.0, StatusCode::CONFLICT);

        let second = store.update_with(UpdateMode::Check, || {
            panic!("duplicate discovery while checking")
        });
        tokio::pin!(second);
        tokio::select! {
            biased;
            _ = &mut second => panic!("first check is still running"),
            _ = std::future::ready(()) => {}
        }
        release.send(()).unwrap();

        let result = UpdateResult {
            build: 5256,
            changed: false,
        };
        assert_eq!(first.await.unwrap().unwrap(), result);
        assert_eq!(second.await.unwrap(), result);
        assert_eq!(
            store
                .update_with(UpdateMode::Check, || panic!(
                    "immediate repeat should use the recent result"
                ))
                .await
                .unwrap(),
            result
        );
        assert_eq!(checks.load(Ordering::SeqCst), 1);
    }
}
