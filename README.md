# uu-linux-hybrid 引擎原型

uu-linux-hybrid 是非官方的网易 UU Linux 客户端原型，采用原生 Rust 控制端和独立的 Wine x86 引擎进程。Rust 提供网页、账号会话和启停管理，Wine 中的轻量加载器直接调用本机的官方网络 DLL。引擎异常退出时，网页和账号会话仍由 Rust 进程维持。首个加速验收目标是让测试浏览器通过官方引擎访问 Steam 社区。

从源码启动先运行 `npm --prefix web ci`，再运行 `cargo run`。打开 [本地网页](http://localhost:8787/)，首次启动可以安装官方组件。诊断页的「运行离线自检」检查本机环境、隔离 TUN、本地凭据和两个官方引擎。「检测路由桥接」可单独验证本地 HTTP 和 UDP 流量经 Linux TUN 和 Wine 路由引擎往返。Steam 社区直连需要手动触发。服务运行在 systemd 下时可通过 `journalctl --user -u <服务名>` 查阅日志。

如果运行在远程主机，在浏览器所在电脑执行 `ssh -N -L 8787:127.0.0.1:8787 用户名@服务器地址`。保持 SSH 窗口打开，再访问本机 `http://localhost:8787/`。如果本机 8787 已占用，改用 `-L 18787:127.0.0.1:8787` 和 `http://localhost:18787/`。

构建需要 Rust、Node.js 24 LTS 和 `i686-w64-mingw32-gcc`。Vue 页面由 Vite 构建后嵌入 Rust 二进制，运行时直接由 Rust 提供。诊断需要支持 32 位 Windows 模块的 Wine、curl、timeout，以及可用的 Linux 用户和网络命名空间。目录读取需要带 legacy provider 的 OpenSSL 命令行工具。组件和运行目录默认使用 XDG 路径。开发调试可用 `UU_ENGINE_DIR` 显式指定本地样本。5256 和 5263 的路由 DLL 均已通过离线转发验收。 [样本版本对照](RESEARCH.md#5263-样本对照)

5263 已验证网页短信登录、加密会话恢复，以及 Steam 社区经真实节点和宿主 TUN 取得证书有效的 HTTPS 200。宿主 Chromium 已通过 rootless Podman 访问 Steam 社区。停止后已确认 DNS、路由和临时网卡回滚。 [当前验收](docs/container.md#当前验收) [产品重构 TODO](docs/product-todo.md)

在首次启动页或「客户端组件」页选择「下载 / 更新客户端」。联网安装需要 curl、7z、32 位 Wine、timeout 和 Linux 用户及网络命名空间。常规更新会检查官网下载入口，当前构建完整且已是最新版时跳过下载。候选版通过离线检查后启用，现有会话继续使用启动时的版本。「重新下载并修复」会重新下载安装包，即使当前已经是最新构建。页面按检查、下载、安装提取、校验启用四个阶段显示进度。修复出错时保留原组件和登录状态。手工导入完整本地样本可运行 `cargo run --offline -- --install-components /绝对路径/5263`。现有路由适配依赖已验证的 DLL 布局，遇到布局未知的版本会保留当前构建。 [首装与更新验证](docs/verification.md#组件更新与版本固定)

登录后打开游戏详情，页面自动查询智能匹配区服的节点。切换区服会刷新该区服，左侧「刷新节点」可重查当前区服。翻页和打开节点详情使用本次配置。点击节点可以查看字段并复制脱敏 JSON。运行 `cargo run --offline -- --check-engine-mode 4` 可离线核对已选模式 4 的引擎分支，模式 5 和 8 同样可查。自检会装载对应 DLL、解析启停导出、测试冷态停止并读取合成 PCAP。

「自动加速」按延迟、拥挤度选择路由节点。网易确认加速授权和路由规则后，网页启动持续运行的隔离路由会话。若网易返回 419，请用同一账号在官方 UU 客户端完成实名认证，再回来启动加速。调试页可检测当前 Steam 会话，也可以输入域名检测当前游戏的官方路由规则。选中目标并完成有效的 HTTPS 请求后，结果会记录 HTTP 状态、证书校验和本次回注的 IP 包数。安装系统辅助服务并启用宿主机接入后，网页启动会话时会接管当前 Linux 用户发往系统解析器的 DNS 请求。官方引擎返回的合成地址通过会话路由送入 TUN，其他 DNS 请求由原解析器回答。

概览及当前游戏详情可以停止活动会话。切换游戏或区服配置时先回收上一会话。调试页的「加速控制」和服务日志会显示节点拒绝授权时的结果码、运行中节点连接中断的原因，以及辅助服务是否确认撤销本次 DNS 分流、策略路由和虚拟网卡。离线启停检查可用 `cargo run --offline -- --check-engine-start 5` 和 `cargo run --offline -- --check-engine-start 8` 分别运行。宿主机接入开发使用 `cargo run --offline -- --check-host-link` 在两层隔离网络中验证 veth、目的路由、TUN 转发和自动清理。

### 配置与数据位置

默认读取 `$XDG_CONFIG_HOME/uulinux/config.toml`，未设置 XDG 配置目录时使用 `~/.config`。用 `UU_CONFIG` 指定其他文件。环境变量覆盖 TOML，表中路径在 XDG 变量未设置时使用 Linux 用户目录默认值。TOML 中的数据相对路径以配置文件所在目录为基准，环境变量的相对路径以启动目录为基准。Wine 命令名可通过 PATH 查找。

| TOML 项 | 环境变量 | 默认 |
| --- | --- | --- |
| `listen` | `UU_LISTEN`，`UU_LOCAL_PORT` 可覆盖端口 | `127.0.0.1:8787` |
| `sms_login` | `UU_SMS_LOGIN`，取值 `0` 或 `1` | 原生默认关闭，容器默认启用。需要回环监听 |
| `components_dir` | `UU_COMPONENTS_DIR` | `$XDG_DATA_HOME/uulinux/components` |
| `wine_runtime_dir` | `UU_WINE_RUNTIME_DIR` | `$XDG_DATA_HOME/uulinux/wine`，各引擎的运行 prefix 位于其下 |
| `cache_dir` | `UU_CACHE_DIR` | `$XDG_CACHE_HOME/uulinux` |
| `install_temp_dir` | `UU_INSTALL_TEMP_DIR` | 系统临时目录下的 `uulinux-<UID>` |
| `wine`、`wineserver` | `UU_WINE`、`UU_WINESERVER` | PATH 中的命令。指定 Wine 路径时默认使用同目录的 wineserver |
| `engine_dir`、`engine_build` | `UU_ENGINE_DIR`、`UU_ENGINE_BUILD` | 托管组件。手动目录优先从清单取得构建号 |
| `credential_path` | `UU_CREDENTIAL_PATH` | `$XDG_STATE_HOME/uulinux/account.cred`，文件后端默认用同目录的 `account.file.cred` |
| `credential_backend` | `UU_CREDENTIAL_BACKEND` | `systemd`，也可用 `file` 或 `disabled` |
| `credential_key_path` | `UU_CREDENTIAL_KEY_PATH` | `file` 后端需要独立密钥文件，由运行用户持有且仅该用户可访问。可用 `(umask 077 && openssl rand -out /path/to/key 32)` 生成 |
| `web_password_file` | `UU_WEB_PASSWORD_FILE` | 回环监听可选，非回环监听必填。文件由运行用户持有且仅该用户可访问 |
| `host_relay_socket` | `UU_HOST_RELAY_SOCKET` | 可选。rootless Podman 使用普通用户的 systemd 中继套接字 |

托管目录包含 `active` 和各版本的 `manifest.json`。已安装组件受损时，可重新点击更新恢复同一个构建，正在使用的版本目录会保留。组件工作目录须由运行用户持有，并且禁止其他用户写入。清理缓存时保留托管目录与凭据目录。网页更新需要回环监听，远程管理可使用 SSH 转发。

网页管理密码与网易登录独立。启用时，浏览器使用用户名 `admin`，密码取文件中的一行无空格 ASCII 字符。可用 `(umask 077 && openssl rand -hex 24 > /path/to/admin-password)` 创建。远程管理继续通过 SSH 转发，网页管理认证本身使用 HTTP Basic，凭据应通过加密连接传输。

容器的安装、凭据迁移和停止方式见[容器部署](docs/container.md)。

### 启用宿主机接入

从项目目录构建后，管理员执行一次 `sudo packaging/install-host-helper`，授权当前 Linux 用户使用系统辅助服务。安装仅启动本地 Unix 授权套接字。使用 `UU_SMS_LOGIN=1 cargo run --offline` 启动网页服务，再按游戏条目点击「自动加速」。当前用户有授权套接字时会启用宿主机接入，可用 `UU_HOST_INGRESS=0` 运行隔离会话。管理员安装与网页启停均支持无图形环境。普通浏览器使用系统 DNS 时，在已打开的浏览器中刷新目标页即可触发新连接。

系统辅助服务使用管理员权限创建临时 veth 和当前 Linux 用户的 DNS 分流、目的路由。网页、登录会话和 Wine 引擎以普通用户运行，日常启停直接在网页完成。宿主辅助服务使用 pidfd，需要 Linux 5.3 或更新的内核。

重新安装宿主辅助服务时，安装脚本会先停止接入套接字和辅助会话，等待网络回滚后再替换程序。当前透明加速会话会随之结束。

`cargo run --offline -- --check-steam-host-ingress` 在嵌套的测试网络中用真实节点验收原有 DNS、宿主机分流、无头 Chromium 和停止回滚。需要当前账户已加密保存登录，且安装了 Chromium 和 ChromeDriver。浏览器自带加密 DNS、已缓存的解析结果和 IPv6 直连需要分别核对。

`cargo run --offline -- --check-game-host-ingress <游戏ID> <域名或域名/路径> [更多目标...]` 使用同一个节点会话依次验证多个目标。输出列出每个目标的 DNS、HTTPS 和 TUN 收发结果，并检查停止后的回滚。

运行 `cargo run --offline -- --check-route-bridge` 可在隔离网络中验证 Linux TUN 经 Wine 接入官方路由 DLL、本地 HTTP 和 UDP 请求、回包注入及停止。

`cargo run --offline -- --check-steam-route` 从项目目录运行一次 Steam 社区在线联测。它复用现有的加密登录会话，需要 `dig`、`nft`、`slirp4netns` 和 Wine 可用的 `libpcap`。测试在独立网络命名空间运行，公网出口限于网易配置提供的 UU 节点及 Steam SNI 中继。通过时显示 Steam 的 2xx 状态、证书校验结果和 TUN 回包数量，并正常停止引擎。

`cargo run --offline -- --check-steam-route chromium` 通过 ChromeDriver 启动无头 Chromium，验证 Steam 社区首页的 HTTPS 状态和渲染结果。需要版本匹配的 `chromium` 和 `chromedriver`。命令为这次联测单独启动浏览器，启用浏览器沙箱和证书验证，且只映射 `steamcommunity.com`。结束后自动关闭浏览器和引擎。

并行验证时可用 `UU_LOCAL_PORT=8788` 将新版绑定到另一个回环端口。

运行 `cargo run --offline -- --check-https-engine` 可在隔离网络中自检官方 HTTPS helper 的配置交接、TLS 域名验证、源站转发和停止。需要 Windows x64 兼容的 Wine 和可用的 Linux 用户及网络命名空间。

运行 `cargo run --offline -- --check-login-connection` 可单独检查国内控制节点发现和 TCP 连接。该命令在连接建立后退出，不需要手机号。短信发码依赖后续应用层握手。

运行 `cargo run --offline -- --check-login-hello` 可对国内控制节点做一次无账号握手检查。诊断只输出解密后正文的长度，随即关闭连接。首次构建需要获取 Cargo 依赖并编译随附的 OpenSSL。

运行 `cargo run --offline -- --check-login-heartbeat` 可在同一个登录前连接上验证两次网易会话心跳。该诊断不需要手机号。

短信登录可用 `UU_SMS_LOGIN=1 cargo run --offline` 启动。打开本机控制页后，由使用者单击「获取验证码」。该模式仅在回环监听下启用。发码与验证码提交复用同一条控制连接，控制连接声明启动时选定的组件构建号。

控制页默认打开概览。游戏列表可匿名浏览，支持搜索官方名称、别名和拼音，并可按平台或免费状态筛选。Rust 从本地官方 `cache.data` 读取可搜索条目并分页。右上角「登录」打开手机号和微信扫码选项。

短信发码会先在同一控制连接上初始化访客会话。Linux 通过 `ip` 与 sysfs 识别出站网卡，使用该网卡地址和本应用派生的设备标识。可用 `cargo run --offline -- --check-login-guest` 单独验证这一步，命令无需手机号。

启用本机短信登录后，默认凭据后端使用 `systemd-creds --user` 加密保存。需要支持用户凭据加密的 systemd 256 或更新版本。文件位于 `$XDG_STATE_HOME/uulinux/account.cred`，默认目录是 `~/.local/state`。程序重启时向网易验证保存的会话一次。遇到临时错误时可在网页手动恢复，或者使用短信登录。「退出本机登录」会清除本地会话和加密文件。加密失败时登录仅保留在当前进程内。
