# 容器部署

第一次安装请看 [README](../README.md#安装)。这里介绍安装器改动的文件、容器配置和日常维护。

## 安装前

- 使用 x86_64 Linux、glibc 和 systemd。用平时运行 Steam 的普通账号登录，确认 `systemctl --user` 可用。
- 安装 iproute2 和 nftables。容器推荐 Podman 和 podman-compose，也可以用 [Docker](#docker)。内核需支持用户命名空间、pidfd 和 `/dev/net/tun`，当前用户要能读写 TUN 设备。
- 安装器需要 Bash、sudo、GNU coreutils、tar、gzip、flock、awk、getent、usermod、gpasswd、groupdel、systemd-sysusers 和 systemd-run。Wine 在镜像里。
- 已在 Debian 13 虚拟机上用 Podman 5.4.2 和 podman-compose 1.3.0 验证两份配置的启动与文件权限。

## 切换安装方式

容器和原生包共用同一个 `uu-linux-hybrid-hostd.socket`。切换前先停止加速。以下操作会保留个人数据，容器的 `data/` 和原生版的用户目录各自独立。

- **容器换原生包**。先按[卸载步骤](#更新和卸载)停掉容器、卸载宿主辅助服务，再安装原生包。只执行 `compose down` 会留下 hostd。
- **原生包换容器**。先用包管理器卸载原生包，再安装容器版 hostd。`uu-linux-hybrid-helper uninstall` 只撤销授权，包文件仍在。

**两边都提示冲突时，先移除原生包。** Debian 用 `sudo apt remove uu-linux-hybrid`，Arch 按已安装的包名用 `sudo pacman -R uu-linux-hybrid-bin` 或 `sudo pacman -R uu-linux-hybrid`。卸载钩子会保留容器管理的 hostd 和授权。要继续用容器，到这里就可以了。要用原生包，再按上面的「容器换原生包」操作。

如果是[手动安装](manual-install.md#停止与卸载)，请按原安装路径卸载。遇到自定义单元时，用 `systemctl cat uu-linux-hybrid-hostd.socket uu-linux-hybrid-hostd@.service` 查看来源。请保留安装清单，卸载器需要用它核对文件和权限。

## 获取配置文件

在专用目录里保存 [推荐版](../compose.yaml) 或 [完整版](../compose.full.yaml)。也可以用下面的命令从镜像里取出匹配的配置，适合在本地构建或无法访问 GitHub 原始文件时使用。请在空目录中操作，以免覆盖已有配置。

```sh
image=ghcr.io/scarecrow928/uu-linux-hybrid:latest
cid=$(podman create "$image") &&
podman cp "$cid":/opt/uu-linux-hybrid/. . &&
podman rm "$cid"
```

## 安装和卸载的范围

用普通用户从可信镜像导出安装器。以下命令便于先审阅再安装。卸载时运行 `bash helper.sh uninstall`。

```sh
image=ghcr.io/scarecrow928/uu-linux-hybrid:latest
podman run --rm "$image" helper export > helper.sh &&
less helper.sh
bash helper.sh install
```

直接安装可用 `podman run --rm "$image" helper export | bash -s -- install`，不用加 `-it`。Bash 读完整个脚本后校验脚本内的安装逻辑和压缩包。SHA-256 可发现传输损坏，镜像来源仍需自行确认。安装和卸载都会先列出涉及的文件、服务和权限。从终端输入 `y` 或 `yes` 确认后，sudo 才可能要求输入密码。直接回车或没有交互终端时不会修改系统。脚本通过 sudo 管理系统部分，用 `systemctl --user` 管理用户部分。日常执行 `podman-compose up -d` 不安装服务。

| 范围 | 文件与作用 |
| --- | --- |
| 系统程序 | `/usr/local/libexec/uu-linux-hybrid-hostd`，只提供网络会话与清理入口 |
| 安装清单 | 系统端使用 `/usr/local/lib/uu-linux-hybrid/hostd.state`，用户端使用中继单元旁的 `.uu-linux-hybrid-hostd-relay.state`。分别记录文件摘要、安装账号和资源归属 |
| 系统单元 | `/etc/systemd/system/` 下的 `uu-linux-hybrid-hostd.socket` 和 `uu-linux-hybrid-hostd@.service` |
| 授权组 | `/usr/local/lib/sysusers.d/uu-linux-hybrid.conf` 声明系统组。系统套接字属主为 root，属组为 uu-linux-hybrid，权限为 0660 |
| 用户中继 | `$XDG_CONFIG_HOME/systemd/user/` 下的 `uu-linux-hybrid-hostd-relay.socket` 和同名 service。未设置 XDG 时使用 `~/.config` |
| 临时资源 | systemd 在 `/run` 和用户运行目录管理套接字和租约，辅助服务在会话结束时撤销网络设置 |

请始终用同一普通用户和配置目录运行。安装器用 `flock` 防止并发操作。重复运行 `install` 会补齐缺失文件、修正权限、启用并启动已停用的套接字。文件和服务正常时不会重启。需要替换宿主程序或单元时，安装器会先停止接入，等待网络租约清理。

中途退出后可以重跑原命令。若提示文件被修改，请先检查提示的路径，备份并移开自定义文件后再重试。不要手动删除清单。原生安装由原包管理器或 Makefile 管理。

辅助程序的[入口](../crates/hostd/src/main.rs)、[网络租约](../crates/hostd/src/lib.rs)、[DNS 转发](../crates/hostd/src/dns.rs)和[安装脚本](../packaging/helper)均可单独查阅。

## 更新和卸载

**只更新网易组件**，在网页点「下载 / 更新客户端」。如果怀疑文件损坏，可选「重新下载并修复」。这两项都不会更新容器镜像。

**更新 uu-linux-hybrid**，先在网页停止加速。在 `compose.yaml` 所在目录用原账号执行以下命令。完整版请在每条 `podman-compose` 后加 `-f compose.full.yaml`。

```sh
podman-compose pull
podman-compose up -d --force-recreate
```

镜像更新不会自动修改宿主机。需要同步更新 `uu-linux-hybrid-hostd` 时，停止加速后重新运行 [README 中的安装命令](../README.md#step-2-安装辅助服务-uu-linux-hybrid-hostd)。若新版还调整了 Compose 配置，请对照仓库里的 YAML 更新本地文件，保留自己的设置。

**查看日志**用 `podman-compose logs -f`。**暂时停用**用 `podman-compose stop`，之后可运行 `podman-compose start`。

**卸载**时，先移除容器，再卸载 `uu-linux-hybrid-hostd`。

```sh
podman-compose down
podman run --rm ghcr.io/scarecrow928/uu-linux-hybrid:latest helper export | bash -s -- uninstall
```

卸载会移除安装器管理的文件、启用链接及其创建的空目录，并撤销安装时新增的组成员资格。只有由安装器创建且已无成员的系统组才会删除。原有组和成员、镜像、配置和 `data/` 都会保留。已运行的进程要等退出后才会释放原有组权限。删除安装目录前，先备份需要保留的组件和登录密钥。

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
| `healthcheck` | 镜像内的 `uu-linux-hybrid-health` 请求回环监听的 `/healthz`，正常返回 204，无需管理密码或网易账号。推荐版使用运行时默认间隔，完整版每 15 秒检查，超时 3 秒，连续失败 3 次标记异常 |
| `stop_grace_period` | 给下载取消、引擎退出和网络清理预留 30 秒 |

完整版中可取消相应行的注释来覆盖管理密码文件、Wine 和 wineserver。容器内的绝对路径须实际存在。环境变量优先于 [TOML 配置](configuration.md)。管理密码文件放在挂载的配置目录中，权限设为 `0600`。

## 数据与迁移

- 完整版的 `config/config.toml` 可留空。镜像中的其他路径见 [Dockerfile](../Dockerfile)。
- `data/components` 保存官方组件，`data/state/account.file.cred` 保存登录密文。`data/state/recent.json` 保存最近加速的游戏 ID。
- `data/cache/images` 和 `data/cache/wine` 在重建容器后保留，备份或迁移时可以跳过。可在「设置 → 缓存管理」分别清理图片或重置 Wine。安装包及验证环境使用容器临时目录。
- 默认密钥为 `data/account.key`，首次启动自动创建，长度 32 字节，权限 `0600`。持有整个数据目录就能解密登录信息，请保护备份。已有密文时丢失密钥会阻止启动。

### 单独保存密钥

先停止容器。在完整版中同时取消 `UU_CREDENTIAL_KEY_PATH` 和 `UU_CONTAINER_KEY` 挂载行的注释。在 `.env` 中设置 `UU_CONTAINER_KEY` 为密钥文件绝对路径。已有登录数据时，将原密钥移到该位置。仅全新安装可用 `(umask 077; set -C; openssl rand 32 > "$HOME/uu-account.key")` 创建新密钥。容器只读挂载该文件。重新启动后备份密钥和数据，分开保管。

迁移前先停止旧容器，复制配置、数据和原密钥，将所有者改为新主机上获得授权的用户，再启动。提示密钥错误时保留密文，换回原密钥后重建容器并在右上角点「恢复会话」，再选「重试恢复」。重启不会自动开始加速。

## 常见问题

- **远程打不开网页**　在自己的电脑运行 `ssh -N -L 8787:127.0.0.1:8787 用户名@服务器地址`，再访问 [控制页](http://127.0.0.1:8787/)。转发只提供管理访问，加速作用于服务器上的应用。
- **卸载后 `groups` 找不到组名**　用 `id -G` 查看当前会话的组号，用 `id -G "$(id -un)"` 查看账号现在的组号。如果旧组号只在前者出现，且 `getent group 941` 查不到记录（将 941 换成提示的组号），保存工作并注销所有会话后重新登录即可。无需重新建组。
- **hostd 未响应**　在「诊断」运行离线自检。启动时只检查套接字权限，手动自检还会请求一次 `ping` 应答。若权限正常但没有应答，检查服务日志，并确认宿主机上的 hostd 与镜像已同步更新。
- **接入权限异常**　检查 `systemctl status uu-linux-hybrid-hostd.socket` 和 `systemctl --user status uu-linux-hybrid-hostd-relay.socket`。用 `getent group uu-linux-hybrid` 核对成员，用 `id -Gn` 和 `systemd-run --user --quiet --wait --pipe --collect id -Gn` 分别检查终端和用户服务的实际组。新加组后请注销所有会话再登录。启用 linger 时用户管理器可能持续运行，可重启系统。
- **已加速但浏览器无变化**　先看「诊断」顶部的「流量接入」是否显示「宿主机已接入」。测试 Steam 时，展开「诊断 → 网络测试」，在「Steam 社区加速链路」点「检测当前会话」。停止加速后可用「检测直连」对照。若会话检测通过，再检查浏览器的加密 DNS、缓存和 IPv6 直连。
- **网易返回 419**　请先在官方客户端核对实名状态。
- **无法创建网络命名空间**　用 `sudo journalctl -k -g userns_create` 查看内核日志。仅在确认是 AppArmor 拒绝创建用户命名空间时，才考虑在现有 `security_opt` 列表末尾加一行 `- apparmor=unconfined` 并重建容器排查。这会降低容器隔离，排查后删除该行并再次重建。

## Docker

实验性支持 Rootful Docker Engine 和 Compose v2。Docker 用 sudo，安装脚本和创建数据目录用平时运行 Steam 的账号。容器直连 hostd，按该账号的 UID 分流。请勿在 root 终端执行下面的步骤。

在空目录保存 [compose.docker.yaml](../compose.docker.yaml)。首次安装先运行下面的命令，已安装 hostd 的用户可跳过。

```sh
sudo docker run --rm ghcr.io/scarecrow928/uu-linux-hybrid:latest helper export | bash -s -- install
```

创建数据目录，把当前账号和 hostd 授权组的编号写入新建的 `.env`，再启动容器。

```sh
mkdir -m 700 data
cat > .env <<EOF
UU_CONTAINER_UID=$(id -u)
UU_CONTAINER_GID=$(id -g)
UU_HOST_GID=$(getent group uu-linux-hybrid | cut -d: -f3)
EOF
sudo docker compose -f compose.docker.yaml up -d
```

打开 [控制页](http://127.0.0.1:8787/)。UID 和 GID 默认均为 1000，授权组编号必填。登录密钥自动保存在 `data/account.key`。重装 hostd 后若组号变化，请更新 `.env` 并重建容器。

Docker 配置放宽了 seccomp 和系统路径限制，供工作进程创建网络命名空间和设置网络参数。容器仍移除全部 capabilities。不要与 Podman 实例同时加速。

更新前先停止加速，执行 `sudo docker compose -f compose.docker.yaml pull` 后重新执行启动命令。卸载时先停止加速，再执行 `sudo docker compose -f compose.docker.yaml down`。如需卸载 hostd，将上面的安装命令末尾改为 `uninstall`。
