# 容器部署

按 [README](../README.md#安装) 安装后，在安装目录运行 `podman-compose up -d`。宿主需支持 pidfd、用户命名空间和 `/dev/net/tun`，并安装 iproute2、nftables。

## 安装和卸载的范围

用普通用户从可信镜像导出安装器。以下命令便于先审阅再安装。卸载时运行 `bash helper.sh uninstall`。

```sh
image=ghcr.io/scarecrow928/uu-linux-hybrid:latest
podman run --rm "$image" helper export > helper.sh &&
less helper.sh
bash helper.sh install
```

直接安装可用 `podman run --rm "$image" helper export | bash -s -- install`，不用加 `-it`。Bash 读完整个脚本后校验脚本内的安装逻辑和压缩包。SHA-256 可发现传输损坏，镜像来源仍需自行确认。sudo 从终端读取密码。脚本通过 sudo 管理系统部分，用 `systemctl --user` 管理用户部分。日常执行 `podman-compose up -d` 不安装服务。

| 范围 | 文件与作用 |
| --- | --- |
| 系统程序 | `/usr/local/libexec/uu-linux-hybrid-hostd`，只提供网络会话与清理入口 |
| 文件清单 | `/usr/local/lib/uu-linux-hybrid/host.sha256` 记录安装的四个系统文件。发现原生安装或清单不符时停止操作 |
| 系统单元 | `/etc/systemd/system/` 下的 `uu-linux-hybrid-host.socket` 和 `uu-linux-hybrid-host@.service` |
| 授权组 | `/usr/local/lib/sysusers.d/uu-linux-hybrid.conf` 声明系统组。系统套接字属主为 root，属组为 uu-linux-hybrid，权限为 0660 |
| 用户中继 | `$XDG_CONFIG_HOME/systemd/user/` 下的 `uu-linux-hybrid-host-relay.socket` 和同名 service。未设置 XDG 时使用 `~/.config` |
| 临时资源 | systemd 在 `/run` 和用户运行目录管理套接字和租约，辅助服务在会话结束时撤销网络设置 |

安装时脚本把调用 sudo 的普通用户加入组。卸载时保留系统组和已有成员，再次安装后这些成员仍可访问。管理员可用 `sudo gpasswd -d 用户名 uu-linux-hybrid` 撤销成员资格，原有进程的组权限在会话结束后释放。

重装或卸载会先停止接入并等待现有会话退出。脚本只删除指定文件，不递归删除目录。自定义用户中继单元会中止操作。辅助程序的[入口](../crates/hostd/src/main.rs)、[网络租约](../crates/hostd/src/lib.rs)、[DNS 转发](../crates/hostd/src/dns.rs)和[安装脚本](../packaging/helper)均可单独查阅。

## 配置说明

[推荐配置](../compose.yaml) 和 [完整配置](../compose.full.yaml) 各自可以独立启动。默认读取安装目录的 `compose.yaml`。使用完整版时执行 `podman-compose -f compose.full.yaml up -d`，后续操作沿用相同文件和目录。变量可保存在同目录的 `.env` 中。

| 设置 | 默认值和作用 |
| --- | --- |
| `UU_CONTAINER_IMAGE` | 默认使用项目的 GHCR 镜像。仅保留最新构建，需要回滚时请事先在本地备份镜像 |
| `UU_CONTAINER_DATA` | 默认 `./data`。仅指定专用目录，镜像会将其权限设为 `0700` |
| `UU_CONTAINER_CONFIG` | 完整版挂载 `./config` 为只读，可指定其他目录 |
| `network_mode: host`、`pid: host` | 与宿主共用网络和进程视图，辅助服务才能识别工作进程。容器能看到宿主进程，网页只绑定本机 |
| `x-podman.in_pod` | 关闭自动建 Pod，避免与用户命名空间冲突 |
| `userns_mode` | keep-id 将调用用户映射到容器内的 1000:1000。宿主文件仍归调用用户所有 |
| `cap_drop`、`security_opt`、`devices` | 禁止提权并移除全部 capabilities。开放 TUN 设备，解除对 `/proc/sys` 的遮蔽，供工作进程在独立网络命名空间设置参数 |
| `UU_LISTEN` | Compose 按 `UU_CONTAINER_PORT` 生成，默认 `127.0.0.1:8787`。无需映射端口 |
| `UU_HOST_RELAY_SOCKET` | 容器内的中继套接字。用户中继转发到系统套接字，辅助服务还会校验用户和目标进程 |
| `UU_HOST_INGRESS` | 镜像默认开启。完整版可用 `UU_CONTAINER_HOST_INGRESS=0` 关闭宿主流量接入 |
| `volumes` | 数据目录可写。宿主设备标识、中继目录、可选配置和独立密钥只读 |
| `healthcheck` | 镜像内的 `uu-linux-hybrid-health` 只检查本地管理 API，未登录也能通过。推荐版使用运行时默认间隔，完整版每 15 秒检查，超时 3 秒，连续失败 3 次标记异常 |
| `stop_grace_period` | 给下载取消、引擎退出和网络清理预留 30 秒 |

完整版中可取消相应行的注释来覆盖短信登录、管理密码文件、Wine 和 wineserver。容器内的绝对路径须实际存在。环境变量优先于 [TOML 配置](configuration.md)。管理密码文件放在挂载的配置目录中，权限设为 `0600`。

## 数据与迁移

- 完整版的 `config/config.toml` 可留空。容器默认启用短信登录，可写入 `sms_login = false` 后重启。镜像中的其他路径见 [Dockerfile](../Dockerfile)。
- `data/components` 保存官方组件，`data/state/account.file.cred` 保存登录密文。缓存和临时 Wine 环境无需迁移。
- 默认密钥为 `data/account.key`，首次启动自动创建，长度 32 字节，权限 `0600`。持有整个数据目录就能解密登录信息，请保护备份。已有密文时丢失密钥会阻止启动。

### 单独保存密钥

先停止容器。在完整版中同时取消 `UU_CREDENTIAL_KEY_PATH` 和 `UU_CONTAINER_KEY` 挂载行的注释。在 `.env` 中设置 `UU_CONTAINER_KEY` 为密钥文件绝对路径。已有登录数据时，将原密钥移到该位置。仅全新安装可用 `(umask 077; set -C; openssl rand 32 > "$HOME/uu-account.key")` 创建新密钥。容器只读挂载该文件。重新启动后备份密钥和数据，分开保管。

迁移前先停止旧容器，复制配置、数据和原密钥，将所有者改为新主机上获得授权的用户，再启动。提示密钥错误时保留密文，换回原密钥后重建容器并在账号页选择「恢复会话」。重启不会自动开始加速。

## 常见问题

- **远程打不开网页**　在自己的电脑运行 `ssh -N -L 8787:127.0.0.1:8787 用户名@服务器地址`，再访问 [控制页](http://127.0.0.1:8787/)。转发只提供管理访问，加速作用于服务器上的应用。
- **提示未授权**　检查 `systemctl status uu-linux-hybrid-host.socket` 和 `systemctl --user status uu-linux-hybrid-host-relay.socket`。用 `getent group uu-linux-hybrid` 核对成员，用 `id -Gn` 和 `systemd-run --user --quiet --wait --pipe --collect id -Gn` 分别检查终端和用户服务的实际组。新加组后请注销所有会话再登录。启用 linger 时用户管理器可能持续运行，可重启系统。
- **已加速但浏览器无变化**　从调试页运行 Steam 检测，核对宿主接入和回包。浏览器自带的加密 DNS、缓存及 IPv6 直连可能影响分流。
- **网易返回 419**　请先在官方客户端核对实名状态。
- **无法创建网络命名空间**　检查宿主审计日志。仅在确认 AppArmor 拒绝 `userns_create` 且接受降低隔离时，为手动 Compose 追加 `-f compose.apparmor.yaml` 后重建。

## 其他运行方式

使用独立密钥并预先创建目录。以下方式直连系统辅助服务，不使用用户中继。应用仍以授权用户运行。将宿主组的数字 GID 通过 `group_add` 和 `UU_HOST_GID` 传给容器，分别用于内核授权和套接字属组检查。

```sh
export UU_CONTAINER_UID="$(id -u)" UU_CONTAINER_GID="$(id -g)"
export UU_CONTAINER_DATA="$PWD" UU_CONTAINER_KEY="$HOME/uu-account.key"
mkdir -p -m 700 config data
export UU_HOST_GID="$(getent group uu-linux-hybrid | cut -d: -f3)"

# Rootful Podman
sudo --preserve-env=UU_CONTAINER_UID,UU_CONTAINER_GID,UU_CONTAINER_DATA,UU_CONTAINER_KEY,UU_CONTAINER_PORT,UU_HOST_GID \
  podman-compose -f compose.host.yaml -f compose.podman.yaml up -d

# Docker，实验性支持
docker compose -f compose.host.yaml -f compose.docker.yaml up -d
```

Docker 覆盖文件放宽了 seccomp 和系统路径限制。使用前请检查 [Docker 配置](../compose.docker.yaml)。同一宿主同时只支持一个透明加速会话。
