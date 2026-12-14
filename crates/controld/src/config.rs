use std::{
    env, fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use serde::Deserialize;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialBackend {
    #[default]
    Systemd,
    File,
    Disabled,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileConfig {
    listen: Option<SocketAddr>,
    sms_login: Option<bool>,
    components_dir: Option<PathBuf>,
    wine_runtime_dir: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    install_temp_dir: Option<PathBuf>,
    wine: Option<PathBuf>,
    wineserver: Option<PathBuf>,
    engine_dir: Option<PathBuf>,
    engine_build: Option<i32>,
    credential_path: Option<PathBuf>,
    credential_backend: Option<CredentialBackend>,
    credential_key_path: Option<PathBuf>,
    web_password_file: Option<PathBuf>,
    host_relay_socket: Option<PathBuf>,
}

pub struct Config {
    pub listen: SocketAddr,
    pub lan_test: bool,
    pub sms_login: bool,
    pub components_dir: PathBuf,
    pub wine_runtime_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub install_temp_dir: PathBuf,
    pub wine: PathBuf,
    pub wineserver: PathBuf,
    pub engine_dir: Option<PathBuf>,
    pub engine_build: Option<i32>,
    pub credential_path: PathBuf,
    pub credential_backend: CredentialBackend,
    pub credential_key_path: Option<PathBuf>,
    pub web_password_file: Option<PathBuf>,
    pub host_relay_socket: Option<PathBuf>,
    pub host_gid: Option<u32>,
}

pub fn get() -> io::Result<&'static Config> {
    static CONFIG: OnceLock<Result<Config, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| Config::load().map_err(|error| error.to_string()))
        .as_ref()
        .map_err(|reason| io::Error::other(reason.clone()))
}

impl Config {
    fn load() -> io::Result<Self> {
        let cwd = env::current_dir()?;
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let xdg = |key: &str, suffix: &str| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| home.as_ref().map(|home| home.join(suffix)))
        };
        let explicit = env::var_os("UU_CONFIG").map(|p| cwd.join(p));
        let config = explicit.clone().or_else(|| {
            xdg("XDG_CONFIG_HOME", ".config").map(|path| path.join("uu-linux-hybrid/config.toml"))
        });
        let file = match config.as_deref().map(fs::read_to_string) {
            Some(Ok(contents)) => toml::from_str::<FileConfig>(&contents)
                .map_err(|error| io::Error::other(format!("配置文件格式错误（{error}）")))?,
            Some(Err(error)) if explicit.is_some() || error.kind() != io::ErrorKind::NotFound => {
                return Err(error);
            }
            _ => FileConfig::default(),
        };
        let base = config.as_deref().and_then(Path::parent).unwrap_or(&cwd);
        let path = |key: &str, file: Option<PathBuf>| {
            env::var_os(key)
                .map(|value| cwd.join(value))
                .or_else(|| file.map(|value| base.join(value)))
        };
        let required = |path: Option<PathBuf>, key| {
            path.ok_or_else(|| io::Error::other(format!("未设置 {key}，也无法定位用户目录")))
        };
        let executable = |key: &str, file: Option<PathBuf>| {
            let resolve = |root: &Path, value: PathBuf| {
                if value.components().count() == 1
                    && !value.is_absolute()
                    && value.parent() == Some(Path::new(""))
                {
                    value
                } else {
                    root.join(value)
                }
            };
            env::var_os(key)
                .map(|value| resolve(&cwd, value.into()))
                .or_else(|| file.map(|value| resolve(base, value)))
        };

        let lan_test = env::var("UU_LAN_TEST").as_deref() == Ok("1");
        let mut listen = parse_env("UU_LISTEN")?
            .or(file.listen)
            .unwrap_or(SocketAddr::from((
                if lan_test {
                    [0, 0, 0, 0]
                } else {
                    [127, 0, 0, 1]
                },
                8787,
            )));
        if let Some(port) = parse_env::<std::num::NonZeroU16>("UU_LOCAL_PORT")? {
            listen.set_port(port.get());
        }
        if listen.port() == 0 {
            return Err(io::Error::other("网页监听端口不能为 0"));
        }
        let sms_login = !lan_test
            && listen.ip().is_loopback()
            && parse_env::<u8>("UU_SMS_LOGIN")?
                .map(|value| match value {
                    0 => Ok(false),
                    1 => Ok(true),
                    _ => Err(io::Error::other("UU_SMS_LOGIN 只接受 0 或 1")),
                })
                .transpose()?
                .or(file.sms_login)
                .unwrap_or_else(|| env::var("UU_SMS_LOGIN_DEFAULT").as_deref() == Ok("1"));
        let wine = executable("UU_WINE", file.wine).unwrap_or_else(|| "wine".into());
        let wineserver = executable("UU_WINESERVER", file.wineserver).unwrap_or_else(|| {
            if wine.is_absolute() {
                wine.with_file_name("wineserver")
            } else {
                "wineserver".into()
            }
        });
        let wineserver = if wineserver.is_absolute() {
            wineserver
        } else {
            env::var_os("PATH")
                .and_then(|path| {
                    use std::os::unix::fs::PermissionsExt;
                    env::split_paths(&path)
                        .map(|dir| cwd.join(dir).join(&wineserver))
                        .find(|candidate| {
                            candidate.metadata().is_ok_and(|info| {
                                info.is_file() && info.permissions().mode() & 0o111 != 0
                            })
                        })
                })
                .unwrap_or(wineserver)
        };
        let cache_dir = required(
            path("UU_CACHE_DIR", file.cache_dir)
                .or_else(|| xdg("XDG_CACHE_HOME", ".cache").map(|p| p.join("uu-linux-hybrid"))),
            "UU_CACHE_DIR",
        )?;
        let credential_backend = match env::var("UU_CREDENTIAL_BACKEND").as_deref() {
            Ok("systemd") => CredentialBackend::Systemd,
            Ok("file") => CredentialBackend::File,
            Ok("disabled") => CredentialBackend::Disabled,
            Err(env::VarError::NotPresent) => file.credential_backend.unwrap_or_default(),
            _ => return Err(io::Error::other("UU_CREDENTIAL_BACKEND 配置无效")),
        };
        let credential_key_path = path("UU_CREDENTIAL_KEY_PATH", file.credential_key_path);
        if matches!(credential_backend, CredentialBackend::File) && credential_key_path.is_none() {
            return Err(io::Error::other("文件凭据后端需要指定密钥文件路径"));
        }
        let credential_filename = match credential_backend {
            CredentialBackend::File => "account.file.cred",
            _ => "account.cred",
        };
        Ok(Self {
            listen,
            lan_test: lan_test || !listen.ip().is_loopback(),
            sms_login,
            components_dir: required(
                path("UU_COMPONENTS_DIR", file.components_dir).or_else(|| {
                    xdg("XDG_DATA_HOME", ".local/share")
                        .map(|p| p.join("uu-linux-hybrid/components"))
                }),
                "UU_COMPONENTS_DIR",
            )?,
            wine_runtime_dir: required(
                path("UU_WINE_RUNTIME_DIR", file.wine_runtime_dir).or_else(|| {
                    xdg("XDG_DATA_HOME", ".local/share").map(|p| p.join("uu-linux-hybrid/wine"))
                }),
                "UU_WINE_RUNTIME_DIR",
            )?,
            install_temp_dir: path("UU_INSTALL_TEMP_DIR", file.install_temp_dir).unwrap_or_else(
                || env::temp_dir().join(format!("uu-linux-hybrid-{}", unsafe { libc::geteuid() })),
            ),
            cache_dir,
            wine,
            wineserver,
            engine_dir: path("UU_ENGINE_DIR", file.engine_dir),
            engine_build: parse_env("UU_ENGINE_BUILD")?.or(file.engine_build),
            credential_path: required(
                path("UU_CREDENTIAL_PATH", file.credential_path).or_else(|| {
                    xdg("XDG_STATE_HOME", ".local/state")
                        .map(|p| p.join("uu-linux-hybrid").join(credential_filename))
                }),
                "UU_CREDENTIAL_PATH",
            )?,
            credential_backend,
            credential_key_path,
            web_password_file: path("UU_WEB_PASSWORD_FILE", file.web_password_file),
            host_gid: parse_env("UU_HOST_GID")?,
            host_relay_socket: path("UU_HOST_RELAY_SOCKET", file.host_relay_socket),
        })
    }
}

fn parse_env<T: std::str::FromStr>(name: &str) -> io::Result<Option<T>> {
    match env::var(name) {
        Ok(value) => value
            .parse()
            .map(Some)
            .map_err(|_| io::Error::other(format!("{name} 配置无效"))),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(io::Error::other(error)),
    }
}
