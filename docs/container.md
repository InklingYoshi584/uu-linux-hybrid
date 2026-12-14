# 容器部署

适用于 Linux amd64。容器内以普通用户运行控制端与 32 位 Wine。现有 systemd 宿主辅助服务负责 DNS 和路由。浏览器和 Steam 应由辅助服务授权的同一宿主用户运行。新安装可按 README 启用宿主辅助服务，已有安装直接复用。 [宿主机接入](../README.md#启用宿主机接入)

容器共享宿主网络和 PID 命名空间，辅助服务按宿主 PID 查找独立的 Wine worker。Compose 移除容器 capabilities，只读挂载授权套接字目录和用于登录设备标识的宿主 machine-id，并限制网页监听在宿主回环。Podman 覆盖文件允许 worker 在新建网络命名空间内写入 TUN 所需的 sysctl。Docker 覆盖文件还允许创建这些命名空间，本机尚无 Docker 引擎可供联测。 [网络权限设计](phase-0.md#容器如何获得宿主网络授权) [Docker seccomp](https://docs.docker.com/engine/security/seccomp/)

## 首次启动

从仓库根目录以授权用户执行一次。业务数据卷保存组件和账号密文。配置、密钥、缓存和 Wine 运行文件分别挂载。

```sh
umask 077
export UU_CONTAINER_UID="$(id -u)" UU_CONTAINER_GID="$(id -g)"
export UU_CONTAINER_DATA="$PWD/.uulinux/container"
export UU_CONTAINER_KEY="$UU_CONTAINER_DATA/account.key"
mkdir -p "$UU_CONTAINER_DATA"/config "$UU_CONTAINER_DATA"/data \
  "$UU_CONTAINER_DATA"/cache "$UU_CONTAINER_DATA"/runtime
if [ ! -e "$UU_CONTAINER_KEY" ]; then
  (set -C; openssl rand 32 > "$UU_CONTAINER_KEY")
fi
```

Podman 优先使用 rootless。从仓库根目录安装用户侧套接字和服务。systemd 按需启动 `systemd-socket-proxyd`，把同一用户的控制请求转给已安装的宿主辅助服务。中继只传递 Unix 套接字的控制消息，游戏数据继续走 TUN。

```sh
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
install -d "$units"
install -m 0644 packaging/uulinux-host-relay.socket packaging/uulinux-host-relay.service "$units/"
systemctl --user daemon-reload
systemctl --user enable --now uulinux-host-relay.socket
podman-compose -f compose.yaml -f compose.podman.yaml -f compose.rootless.yaml up -d --build
```

`keep-id` 让容器和中继能校验同一个普通用户 UID。中继目录和套接字分别使用 `0700` 和 `0600`，容器只读挂载该目录，并校验目录、套接字和对端的 UID。宿主辅助服务继续校验中继的宿主 UID，以及目标 worker 的 UID 与网络命名空间。 [systemd-socket-proxyd](https://www.freedesktop.org/software/systemd/man/latest/systemd-socket-proxyd.html)

rootful Podman 仍可直接连接宿主辅助套接字。镜像内通过 Compose 的 `user` 以授权用户运行。

```sh
sudo --preserve-env=UU_CONTAINER_UID,UU_CONTAINER_GID,UU_CONTAINER_DATA,UU_CONTAINER_KEY,UU_CONTAINER_PORT \
  podman-compose -f compose.yaml -f compose.podman.yaml up -d --build
```

如果宿主审计日志显示容器 AppArmor 配置拒绝 `userns_create`，可为此服务追加 `-f compose.apparmor.yaml`，并用 `--force-recreate` 重新创建容器。该覆盖只关闭这个容器的 AppArmor 配置。Compose 仍以授权的普通用户运行服务，保留 capabilities 清除和 `no-new-privileges`。重建后，先在容器中执行 `unshare --map-root-user --net --mount true` 检查 worker 所需的命名空间。

使用宿主系统 Docker 服务时，可用以下命令。容器用户必须映射到宿主辅助服务授权的 UID。

```sh
export UU_CONTAINER_USERNS=host
docker compose -f compose.yaml -f compose.docker.yaml up -d --build
```

打开 [本地网页](http://127.0.0.1:8787/)，点击「下载 / 更新客户端」。等待组件启用后浏览游戏或点右上角登录。来自其他机器的浏览器可用 SSH 转发。端口冲突时设置 `UU_CONTAINER_PORT`，并在浏览器使用对应端口。健康检查只判断管理 API 能否响应，首装时也可使用网页。

仅验证网页、首装或账号恢复时，可用 `UU_CONTAINER_USERNS=keep-id UU_CONTAINER_HOST_INGRESS=0 podman-compose -f compose.yaml -f compose.podman.yaml up -d --build` 进入隔离模式。隔离会话使用独立流量入口，宿主浏览器和游戏走原有网络。

## 重建和迁移

用相同的配置重新创建容器，组件和账号状态会从挂载目录读取。迁移到另一台主机时，先停止旧容器，再复制 `data` 和独立密钥。如果配置有改动，也复制 `config`。缓存和运行目录可重新创建。目录与密钥须由新宿主上的容器运行用户持有，密钥保持 `0600`，通过 `UU_CONTAINER_KEY` 指定位置。若恢复提示检查密钥，先核对绑定文件和权限，换回原密钥后，从网页右上角打开账号页，点击「恢复会话」，或重启容器。错误密钥导致的恢复失败会保留加密文件。

使用启动时相同的 Compose 参数和运行用户执行 `stop`。控制端向辅助服务申请清理。可用网页调试日志或宿主 journal 核对回滚。停止容器会保留绑定目录。安装器和候选更新在各自的临时目录处理。

## 当前验收

Debian 13 amd64 镜像使用 Debian Wine 10。用 Podman 从空目录启动，在 Chromium 点击「下载 / 更新客户端」，下载并启用构建 5263。重新打开网页可见短信入口和 12,734 款游戏。换成单数据卷布局重建后，原构建和目录仍可读取。容器以 UID 1000 运行，实际 capabilities 为零。

在同一镜像内，通过隔离网络运行 `--check-route-bridge` 与 `--check-host-link`。官方 5263 路由 DLL 完成本地 HTTP 和 UDP 转发，回注 6 个 IP 包。隔离的 DNS、策略路由和 veth 在正常停止及异常退出后均清理。另用合成密文从 Chromium 验证账号页的错误密钥提示、恢复会话按钮和密文保留，空闲容器收到 SIGTERM 后退出码为 0。

rootful Podman 已用同一镜像启动。应用在宿主侧为 UID/GID 1000，有效 capabilities 为零，开启 `NoNewPrivs`，与宿主共享 user、PID 和网络命名空间。网页诊断确认授权套接字权限通过，Chromium 可打开 5263 的短信登录入口。此检查覆盖启动和授权前置条件。

真实账号已在 rootless 容器网页登录，使用原数据卷重建后恢复。把业务数据与独立密钥迁到 rootful 实例时，先用目标原有的错误密钥验证恢复失败，比较确认密文逐字节一致，再换回原密钥通过网页恢复账号。

首次在 rootful 实例点击「自动加速」时，宿主审计日志确认默认 AppArmor 配置拒绝 `userns_create`。应用 AppArmor 覆盖重建后，容器以原卷自动恢复登录。通过 Chromium 点击「自动加速」启动 Steam 商店路由会话，活动状态确认宿主接入成功。调试页的 Steam 社区探针返回 HTTPS 200，证书校验通过，本次回注 51 个 IP 包。

向容器入口进程发送 SIGTERM 后，进程退出、容器 cgroup 移除，宿主辅助服务确认回滚。系统 DNS 查询在加速时返回分流地址，停止后恢复为启动前的解析结果。`/etc/resolv.conf` 校验值及 IPv4 策略规则与启动前一致，加速路由和虚拟网卡均已消失。

rootless Podman 通过用户中继验收了真实宿主辅助套接字的连接和链路租约。辅助服务能为独立的 rootless worker 创建 veth，正常停止和客户端断开后均回收。容器内的隔离 DNS、路由、TUN 和异常退出检查也已通过。

rootless 容器使用原数据卷和密钥从网页恢复登录。点击 Steam 商店自动加速后，活动状态确认宿主接入，Steam 社区探针返回 HTTPS 200，证书校验通过并回注 65 个 IP 包。宿主 Chromium 通过系统 DNS 打开 Steam 社区，主文档返回 200。

使用 `podman stop` 停止正在加速的 rootless 容器，退出码为 0。宿主 DNS 查询恢复到启动前的结果，解析配置和 IPv4 策略规则与启动前一致，加速路由及虚拟网卡均被移除。重启容器后原账号仍能自动恢复。
