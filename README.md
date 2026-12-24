# UU Linux Hybrid

<!-- toc -->

- [叠甲](#%E5%8F%A0%E7%94%B2)
- [为什么叫 hybrid](#%E4%B8%BA%E4%BB%80%E4%B9%88%E5%8F%AB-hybrid)
- [安装](#%E5%AE%89%E8%A3%85)
  - [容器](#%E5%AE%B9%E5%99%A8)
    - [Step 1. 拉取镜像](#step-1-%E6%8B%89%E5%8F%96%E9%95%9C%E5%83%8F)
    - [Step 2. 安装辅助服务 `uu-linux-hybrid-hostd`](#step-2-%E5%AE%89%E8%A3%85%E8%BE%85%E5%8A%A9%E6%9C%8D%E5%8A%A1-uu-linux-hybrid-hostd)
    - [Step 3. 启动容器](#step-3-%E5%90%AF%E5%8A%A8%E5%AE%B9%E5%99%A8)
  - [原生软件包](#%E5%8E%9F%E7%94%9F%E8%BD%AF%E4%BB%B6%E5%8C%85)
    - [AUR](#aur)
    - [DEB](#deb)
  - [开始使用](#%E5%BC%80%E5%A7%8B%E4%BD%BF%E7%94%A8)
    - [启停](#%E5%90%AF%E5%81%9C)
    - [进入页面](#%E8%BF%9B%E5%85%A5%E9%A1%B5%E9%9D%A2)
- [Build from Source](#build-from-source)
  - [Dependencies](#dependencies)
  - [Build](#build)
  - [Run](#run)

<!-- tocstop -->

## 叠甲

本项目是网易 UU 加速器的非官方 Linux 移植。 设计原则之一是兼容Windows 官方客户端行为，复用官方加速引擎，遵循原有账号、会员及加速授权机制。

本项目与网易及网易 UU 加速器官方无关联，不随软件分发官方闭源组件。用户需在管理面板手动下载更新客户端，仅与UU官方交互。

如果本项目涉及侵权或其他法律问题可直接 email 作者，包括必要时删除相关内容或停止项目维护。

本项目代码采用 [MIT 许可证](LICENSE)，不包含网易官方组件的授权。

使用此第三方客户端可能因用户自身行为造成风险，请遵守[网易 UU 加速器使用许可及服务协议](https://uu.163.com/license/20221221/38387_1058618.html)。

## 为什么叫 hybrid

项目采用混合架构，而非通过 Wine 或 VM 运行完整的 Windows 客户端。

-   **Rust**：原生 Linux 控制端，负责账号、游戏列表、节点选择及会话管理。

-   **Vue**：轻量 Web UI，无需桌面环境。

-   **Wine**：在独立进程中运行官方加速引擎dll。

-   **Linux Network Helper**：负责宿主机网络接入、DNS 分流、路由管理及退出清理。


![UU Linux Hybrid 架构图](docs/images/uu-linux-hybrid-arch.png)

## 安装

### 容器

自带wine等运行依赖，减小发行版差异。以下以 Rootless Podman + podman-compose 为例。Docker用户查看[Docker 部署](docs/container.md#docker)。

#### Step 1. 拉取镜像

```bash
podman pull ghcr.io/scarecrow928/uu-linux-hybrid:latest
```
也可用此命令更新镜像，本仓库只提供 `latest` 。

#### Step 2. 安装辅助服务 `uu-linux-hybrid-hostd`

辅助服务用于创建虚拟网卡和路由，由`systemd`管理。
```bash
podman run --rm ghcr.io/scarecrow928/uu-linux-hybrid:latest helper export | bash -s -- install

```

<details>
<summary>卸载 uu-linux-hybrid-hostd</summary>

先停止加速，执行 `podman compose down` 后再卸载。

```bash
podman run --rm ghcr.io/scarecrow928/uu-linux-hybrid:latest helper export | bash -s -- uninstall
```

</details>

安装、卸载会先列出改动，请求用户授权 `[y/N]` 后才进行。要求sudo权限，以安装hostd路由服务和对应systemd单元文件。安装、卸载会分别将用户加入、移除 `uu-linux-hybrid` 组，首次加入需注销重登录生效。

<details>
<summary>具体装了哪些文件？</summary>

```text
/usr/local/libexec/uu-linux-hybrid-hostd
/usr/local/lib/uu-linux-hybrid/hostd.state
/usr/local/lib/sysusers.d/uu-linux-hybrid.conf
/etc/systemd/system/uu-linux-hybrid-hostd.socket
/etc/systemd/system/uu-linux-hybrid-hostd@.service
~/.config/systemd/user/.uu-linux-hybrid-hostd-relay.state
~/.config/systemd/user/uu-linux-hybrid-hostd-relay.socket
~/.config/systemd/user/uu-linux-hybrid-hostd-relay.service
```

最后三个是 Rootless Podman 用的用户中继和安装清单。如果设置了 `XDG_CONFIG_HOME`，就用它代替 `~/.config`。

[安装脚本](packaging/helper) · [权限和卸载说明](docs/container.md#安装和卸载的范围)

</details>

#### Step 3. 启动容器

推荐以 compose 方式启动容器。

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

保存为 `compose.yaml`，在同一目录启动容器。

```sh
podman-compose up -d
```

| 配置项                 | 默认值                                   | 用途                                                                 |
| ---------------------- | ---------------------------------------- | -------------------------------------------------------------------- |
| `image`                | GHCR 的 `latest`                         | 用 `UU_CONTAINER_IMAGE` 指定其他镜像                                 |
| `x-podman.in_pod`      | `false`                                  | 关闭自动建 Pod，避免与 keep-id 冲突                                  |
| `network_mode` / `pid` | `host`                                   | 共享宿主网络和进程视图，方便 hostd 识别加速进程                      |
| `userns_mode`          | `keep-id:uid=1000,gid=1000`              | 将当前用户映射到容器内的 1000，宿主 UID 不用改                       |
| `cap_drop`             | `ALL`                                    | 移除容器的额外权限                                                   |
| `security_opt`         | 禁止提权，开放 `/proc/sys`               | 供加速进程配置独立网络环境                                           |
| `devices`              | `/dev/net/tun`                           | 创建 TUN 虚拟网卡                                                    |
| `UU_LISTEN`            | `127.0.0.1:8787`                         | 管理面板地址，用 `UU_CONTAINER_PORT` 改端口                          |
| `UU_HOST_RELAY_SOCKET` | `/run/uu-linux-hybrid-host/control.sock` | 通过用户中继联系 hostd                                               |
| `volumes`              | `./data` 可写，机器 ID 和中继目录只读    | `UU_CONTAINER_DATA` 指定数据目录，内含组件、账号数据、最近游戏和缓存 |
| `healthcheck`          | `uu-linux-hybrid-health`                 | 检查管理面板能否访问                                                 |
| `stop_grace_period`    | `30s`                                    | 给退出和恢复网络留点时间                                             |

<details>
<summary>完整版 compose.full.yaml</summary>

需要挂载配置文件、单独存放密钥或调整健康检查时，用 [完整版](compose.full.yaml)。保存后执行 `podman-compose -f compose.full.yaml up -d`。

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
      # 独立密钥需同时启用下方同名挂载。
      # UU_CREDENTIAL_KEY_PATH: /run/secrets/uu-linux-hybrid-key
      # UU_WEB_PASSWORD_FILE: /etc/uu-linux-hybrid/admin-password
      # UU_WINE: /usr/bin/wine
      # UU_WINESERVER: /usr/bin/wineserver
      UU_HOST_INGRESS: "${UU_CONTAINER_HOST_INGRESS:-1}"
    volumes:
      - ${UU_CONTAINER_CONFIG:-./config}:/etc/uu-linux-hybrid:ro
      # - ${UU_CONTAINER_KEY:?}:/run/secrets/uu-linux-hybrid-key:ro
      - ${UU_CONTAINER_DATA:-./data}:/var/lib/uu-linux-hybrid
      - /etc/machine-id:/etc/machine-id:ro
      - ${XDG_RUNTIME_DIR:?}/uu-linux-hybrid-host-relay:/run/uu-linux-hybrid-host:ro
    healthcheck:
      test: [CMD, uu-linux-hybrid-health]
      interval: 15s
      timeout: 3s
      retries: 3
    stop_grace_period: 30s
```

[配置说明、更新和数据迁移](docs/container.md)

</details>

### 原生软件包

提供arch和deb系列的原生软件包。此方法可同步更新hostd服务。请勿与容器版本混合安装。

#### AUR

提供构建包和bin包。

安装bin包：
```bash
yay -S uu-linux-hybrid-bin
```

或从源码构建：
```bash
yay -S uu-linux-hybrid
```

#### DEB

建议使用Debian 13或更新的发行版系统。从 [Releases](https://github.com/Scarecrow928/uu-linux-hybrid/releases) 下载 `.deb`。Wine 需要 32 位依赖，在下载目录运行：

```bash
sudo dpkg --add-architecture i386
sudo apt update
sudo apt install ./uu-linux-hybrid_*_amd64.deb
```

### 开始使用

#### 启停

容器安装时，helper的install/uninstall 脚本会帮助启停容器外的`hostd`服务。

原生包安装后，服务默认未启动，需要对当前用户授权、启用登录自启动，脚本会事先`[y/N]`确认：

```bash
uu-linux-hybrid-helper install
```

install 会将用户加入 `uu-linux-hybrid` 组，用户需注销重登陆。

停止、清除授权：

```bash
# 撤销授权，停止服务，保留个人数据
uu-linux-hybrid-helper uninstall

# 检查服务状态
uu-linux-hybrid-helper status

# 撤销授权并清除组件、缓存、配置和登录信息
uu-linux-hybrid-helper purge
```

#### 进入页面

安装并启动服务后，在浏览器中打开：[http://127.0.0.1:8787](http://127.0.0.1:8787)

首次使用时，在网页中安装官方客户端组件，登录 UU 账号，选择游戏即可开始加速。
加速模式可选“路由模式”或“进程模式”。进程模式会列出当前用户的进程，选择目标游戏 PID 后接管该进程及其同用户子进程的 TCP 流量；加速 Steam 创意工坊时选择 Steam 主进程（`steam`），会自动包含 `steamwebhelper` 及下载连接。该模式需要本机 `uu-linux-hybrid-hostd` 辅助服务，容器中继模式不支持。

## Build from Source

### Dependencies

- 编译用 GNU Make、Rust、Node.js 24、npm、C 编译器、Perl 和 MinGW-w64（`i686-w64-mingw32-gcc`）。
- 运行需要支持 32 位程序的 Wine、与 Wine 匹配的 libpcap、systemd、TUN、iproute2 和 nftables 等。[完整依赖](docs/manual-install.md#原生安装)

### Build

默认安装到 `/usr/local`。如果已经用容器装过 hostd，先按上面的步骤卸载，避免两套服务冲突。

```bash
git clone https://github.com/Scarecrow928/uu-linux-hybrid.git
cd uu-linux-hybrid
npm --prefix web ci
make build
sudo make install
```

提交前检查（可选）：`git config core.hooksPath .githooks`；手动更新运行 `npx markdown-toc -i README.md --bullets=-`。

### Run

手动安装后，先让 systemd 读取新配置，再用普通用户运行 helper。

```bash
sudo systemd-sysusers /usr/local/lib/sysusers.d/uu-linux-hybrid.conf
sudo systemctl daemon-reload
systemctl --user daemon-reload
uu-linux-hybrid-helper install
```

[手动构建安装](docs/manual-install.md) · [原生配置](docs/configuration.md) · [项目架构](docs/project.md)
