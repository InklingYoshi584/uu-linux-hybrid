//! Engine results live only as long as the selected component snapshot.
use super::*;
use std::io::Read;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Compatibility {
    Compatible,
    Unsupported,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct Check {
    status: Compatibility,
    detail: String,
}

impl Check {
    fn from_result(result: io::Result<()>, passed: &str) -> Self {
        match result {
            Ok(()) => Self {
                status: Compatibility::Compatible,
                detail: passed.into(),
            },
            Err(error) => Self {
                status: if error.kind() == io::ErrorKind::Unsupported {
                    Compatibility::Unsupported
                } else {
                    Compatibility::Failed
                },
                detail: error.to_string(),
            },
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(super) struct EngineChecks {
    route: Check,
    process: Check,
}

impl EngineChecks {
    pub(super) fn supports(&self, engine: Engine) -> bool {
        let check = match engine {
            Engine::Tun2Proxy => &self.route,
            Engine::LocalProxy => &self.process,
        };
        check.status == Compatibility::Compatible
    }

    pub(super) fn log(&self, op: &Operation) {
        for (name, check) in [("路由引擎", &self.route), ("进程引擎", &self.process)] {
            let outcome = match check.status {
                Compatibility::Compatible => Outcome::Passed,
                Compatibility::Unsupported => Outcome::Skipped,
                Compatibility::Failed => Outcome::Failed,
            };
            op.step(Step::new(name, outcome, &check.detail));
        }
    }

    pub(super) fn require_usable(&self) -> io::Result<()> {
        if self.supports(Engine::Tun2Proxy) || self.supports(Engine::LocalProxy) {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "没有可用引擎。路由引擎：{} 进程引擎：{}",
            self.route.detail, self.process.detail
        )))
    }

    #[cfg(test)]
    pub(super) fn fixture(route: bool, process: bool) -> Self {
        let check = |ok| {
            Check::from_result(
                if ok {
                    Ok(())
                } else {
                    Err(invalid("fixture failed"))
                },
                "fixture",
            )
        };
        Self {
            route: check(route),
            process: check(process),
        }
    }
}

impl Components {
    pub(super) fn progress(&self, step: u8) {
        lock(&self.update).validation_step = Some(step);
        if let Some(runtime) = &self.runtime {
            runtime.journal.notify();
        }
    }

    pub(super) fn validate(&self, path: &Path, build: i32) -> io::Result<EngineChecks> {
        #[cfg(test)]
        if let Some(check) = self.fixture_check {
            return Ok(check(build));
        }
        let parent = if self.override_dir.is_some() {
            config::get().and_then(|settings| trusted_dir(&settings.install_temp_dir))
        } else {
            self.work_dir()
        };
        let probe = |engine, step, message| -> io::Result<Check> {
            installer::check_cancelled(&self.shutting_down)?;
            self.progress(step);
            let result = parent
                .as_deref()
                .map_err(|err| io::Error::other(format!("无法准备引擎检测目录（{err}）。")))
                .and_then(|dir| check_engine(engine, path, dir, build, &self.shutting_down));
            installer::check_cancelled(&self.shutting_down)?;
            Ok(Check::from_result(result, message))
        };
        Ok(EngineChecks {
            route: probe(Engine::Tun2Proxy, 2, "已通过离线 HTTP 和 UDP 桥接检测。")?,
            process: probe(
                Engine::LocalProxy,
                3,
                "已通过 TCP 和 UDP 回环检测，暂未开放进程节点。",
            )?,
        })
    }
}

fn check_engine(
    engine: Engine,
    path: &Path,
    parent: &Path,
    build: i32,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    let image = fs::read(path.join(engine.dll())).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("此组件未提供 {}。", engine.dll()),
            )
        } else {
            io::Error::other(format!("无法读取 {}（{e}）。", engine.dll()))
        }
    })?;
    wine::inspect(engine, &image)
        .map_err(|reason| io::Error::new(io::ErrorKind::Unsupported, reason))?;
    installer::check_cancelled(cancelled)?;
    let scratch = Scratch::new(parent, "probe")?;
    if engine == Engine::LocalProxy {
        let client =
            wine::Client::at(scratch.0.clone(), path.to_owned()).map_err(io::Error::other)?;
        // The same loader invocation requires both cold checks and both echoes.
        let result = client.check_start(engine, Some(cancelled));
        client.stop_probe_server()?;
        return result.map(|_| ()).map_err(io::Error::other);
    }
    // The bridge loader checks cold stop and the capture library before starting.
    // A second Wine prefix just for cold checks would double the peak disk usage.
    wine::capture::detect(cancelled)?;
    let log = scratch.0.join("bridge.stderr");
    let mut command = crate::tun::bridge_command()?;
    command
        .env("UU_ENGINE_DIR", path)
        .env("UU_ENGINE_BUILD", build.to_string())
        .env("UU_CACHE_DIR", &scratch.0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .env("LC_ALL", "C")
        .stderr(File::create(&log)?);
    let status = installer::run(&mut command, cancelled)?;
    if !status.success() {
        let mut stderr = Vec::new();
        File::open(log)?.take(128 * 1024).read_to_end(&mut stderr)?;
        return Err(io::Error::other(crate::tun::offline_error(
            crate::tun::OfflineCheck::Bridge,
            status,
            &stderr,
        )));
    }
    Ok(())
}
