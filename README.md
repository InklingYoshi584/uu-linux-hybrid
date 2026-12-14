# uu-linux-hybrid

网易 UU 加速器目前没有 Linux 版。uu-linux-hybrid 是一个第三方 Linux 客户端，可以在浏览器里登录网易账号、选择游戏和管理加速。

Rust 控制端按 Windows 客户端的流程与网易服务交互，Wine 直接运行官方网络协议库。首次安装和更新时，客户端从网易官网下载安装包，提取并校验所需组件。项目镜像不包含网易二进制文件。

## 安装

推荐使用 **Rootless Podman Compose**。镜像包含网页、Rust 控制端、Wine 和宿主辅助程序。无需在电脑上安装开发工具或 Wine。

> 每次推送到 `main` 并通过测试后，工作流会更新 `latest`。首次公开发布前请看[手动构建安装](docs/manual-install.md)。

### 1. 获取镜像

在运行 Steam 的 Linux 账号下操作。需要 x86_64 Linux、glibc、systemd、Podman、podman-compose、iproute2 和 nftables。安装器还需要 Bash、sudo、GNU coreutils、tar 和 gzip。

```sh
image=ghcr.io/scarecrow928/uu-linux-hybrid:latest
mkdir -m 700 ~/uu-linux-hybrid && cd ~/uu-linux-hybrid &&
podman pull "$image" &&
cid=$(podman create "$image") &&
podman cp "$cid":/opt/uu-linux-hybrid/. . &&
podman rm "$cid"
```

这一步只下载镜像并取出安装文件，不启动服务。目录里已有[推荐配置](compose.yaml)和[完整配置](compose.full.yaml)，默认无需编辑。

### 2. 安装宿主辅助服务

Steam 和浏览器运行在宿主机上。普通容器只能管理自己的网络，无法替这些应用设置 DNS 和路由。因此需要一个由 systemd 按需启动的辅助服务。

安装脚本通过 sudo 安装独立的网络辅助程序和 systemd 单元，创建 `uu-linux-hybrid` 系统组，并将当前用户加入该组。组成员可以请求为自己的应用接入加速。Rootless Podman 通过当前用户的 systemd 中继发送请求。[安装脚本](packaging/helper) · [辅助程序](crates/hostd/src/main.rs)

```sh
podman run --rm "$image" helper export | bash -s -- install
```

只使用可信镜像。也可以[先保存并审阅安装器](docs/container.md#安装和卸载的范围)。首次加入组后，请注销该用户的所有会话并重新登录，再启动容器。若用户服务仍未取得权限，可重启系统。

加速时，辅助服务创建临时网卡，为授权用户设置 DNS 分流和路由。停止加速后清理这些规则。网页、账号登录和 Wine 都以普通用户运行。重装会中断正在进行的加速。

### 3. 启动容器

```sh
cd ~/uu-linux-hybrid
podman-compose up -d
```

首次启动自动创建私有目录 `data/` 和登录密钥。更新或重建容器时保留这个目录。

打开 [本机控制页](http://127.0.0.1:8787/)，点「下载 / 更新客户端」。完成后用手机验证码登录，搜索「Steam商店」，点「自动加速」。在概览或游戏详情页可以停止加速。

## 配置

以下是镜像自带的 [compose.yaml](compose.yaml)，可以直接使用。

```yaml
x-podman:
  in_pod: false

services:
  uu-linux-hybrid:
    image: ${UU_CONTAINER_IMAGE:-ghcr.io/scarecrow928/uu-linux-hybrid:latest}
    network_mode: host
    pid: host
    userns_mode: keep-id:uid=1000,gid=1000
    cap_drop: [ALL]
    security_opt:
      - no-new-privileges:true
      - unmask=/proc/sys
    devices: [/dev/net/tun:/dev/net/tun]
    environment:
      UU_LISTEN: "127.0.0.1:${UU_CONTAINER_PORT:-8787}"
      UU_HOST_RELAY_SOCKET: /run/uu-linux-hybrid-host/control.sock
    volumes:
      - ${UU_CONTAINER_DATA:-./data}:/var/lib/uu-linux-hybrid
      - /etc/machine-id:/etc/machine-id:ro
      - ${XDG_RUNTIME_DIR:?}/uu-linux-hybrid-host-relay:/run/uu-linux-hybrid-host:ro
    healthcheck: { test: [CMD, uu-linux-hybrid-health] }
    stop_grace_period: 30s
```

| 选项 | 默认值 | 用途 |
| --- | --- | --- |
| `UU_CONTAINER_PORT` | `8787` | 本机网页端口 |
| `UU_CONTAINER_DATA` | `./data` | 专用数据目录，保存组件、登录密文和密钥。启动时权限设为 `0700` |
| `UU_CONTAINER_IMAGE` | GHCR 的 `latest` | 仅保留最新构建，也可指定本地镜像 |

例如，想换用 8788 端口，可在安装目录的 `.env` 文件中写入 `UU_CONTAINER_PORT=8788`，再运行 `podman-compose up -d`。

需要独立存放密钥、挂载配置文件或调整健康检查时，用 `podman-compose -f compose.full.yaml up -d` 启动。[完整 YAML](compose.full.yaml) · [逐项说明、备份与排错](docs/container.md)

日常管理可在安装目录执行 `podman-compose stop`、`podman-compose start` 或 `podman-compose logs -f`。使用完整版时沿用 `-f compose.full.yaml`。

## 卸载

在安装目录中用原来的普通用户执行。第一行停止并移除容器，第二行停用辅助服务并删除它安装的程序、组声明和 systemd 单元。系统组及已有成员关系会保留。

```sh
podman-compose down
podman run --rm ghcr.io/scarecrow928/uu-linux-hybrid:latest helper export | bash -s -- uninstall
```

安装目录、镜像、配置、官方组件和登录数据会保留。删除安装目录会同时删除默认的登录密钥和数据，请先备份。

## Roadmap

- [ ] 在真实 Linux 桌面上验证 Steam、浏览器和网络回滚。
- [ ] 在 Arch 实机验证原生安装和 systemd 用户服务，发布 AUR 包 `uu-linux-hybrid-bin`。
- [ ] 验证 Steam / Proton 游戏的进程模式。
- [ ] 自动构建并发布容器镜像和发行版安装包。
