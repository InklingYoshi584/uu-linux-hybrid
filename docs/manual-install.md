# 手动构建安装

以下命令均从源码仓库根目录执行。两种方式任选一种。宿主机网络授权的作用和范围见[辅助服务说明](container.md#安装和卸载的范围)。已有授权时无需重复安装。容器安装器会将调用 sudo 的用户加入 `uu-linux-hybrid` 组。原生安装用下文的 helper 授权。首次加入后请注销所有会话并重新登录。

原生构建自动读取当前 Git 提交。镜像构建通过 `UU_BUILD_COMMIT` 传入完整提交号。源码包没有 Git 信息时显示「未知」，不影响使用。构建时间默认取编译时刻，支持 `SOURCE_DATE_EPOCH`。

## 只构建镜像

准备[容器依赖](container.md#安装前)。构建工具运行在镜像内。用普通用户执行以下命令，导出到独立目录，避免覆盖源码。

```sh
export UU_CONTAINER_IMAGE=localhost/uu-linux-hybrid:local
podman build --build-arg UU_BUILD_COMMIT="$(git rev-parse HEAD 2>/dev/null || true)" -t "$UU_CONTAINER_IMAGE" . &&
mkdir -m 700 -p .uu-linux-hybrid/install &&
cd .uu-linux-hybrid/install &&
cid=$(podman create "$UU_CONTAINER_IMAGE") &&
podman cp "$cid":/opt/uu-linux-hybrid/. . &&
podman rm "$cid"
```

宿主机需要与镜像内程序兼容的 glibc 和 libgcc。安装前脚本会以普通用户执行 hostd 的版本检查。如果无法运行，可选择下方原生安装。

```sh
podman run --rm "$UU_CONTAINER_IMAGE" helper export | bash -s -- install
```

卸载时沿用相同镜像，将末尾的 `install` 改为 `uninstall`。

重新登录后，回到仓库根目录执行以下命令。

```sh
cd .uu-linux-hybrid/install
export UU_CONTAINER_IMAGE=localhost/uu-linux-hybrid:local
podman-compose up -d
```

后续重建时沿用相同的镜像变量。更新本项目时重新构建镜像，再用相同数据目录执行 `podman-compose up -d --force-recreate`。网页中的「下载 / 更新客户端」只更新网易组件。

## 原生安装

在 x86_64 Linux 上准备 GNU Make、Rust、Node.js 24、npm、C 编译工具、Perl 和 `i686-w64-mingw32-gcc`。Vite 在构建时打包网页，Rust 嵌入静态资源和 Wine 加载器。运行时需要支持 32 位 Windows 程序的 Wine、与 Wine 匹配的 libpcap、curl、7z、timeout、带 legacy provider 的 OpenSSL、iproute2、nftables、dig、slirp4netns、TUN 和用户、网络、挂载命名空间。Arch 官方 Wine 使用纯 WoW64，安装 x86_64 的 libpcap 即可。Debian 13 的传统 Wine 需要启用 i386 并安装 `wine32:i386` 和 `libpcap0.8t64:i386`。系统可以同时安装 wine64。程序自行设置独立的 Wine 前缀，由 Wine 选择架构。

### 构建并复制文件

普通用户构建完成后，用 sudo 安装已有产物。默认前缀为 `/usr/local`。

```sh
npm --prefix web ci
make build
sudo make install
```

只需要宿主程序时，改用 `make build-host` 和 `sudo make install-host`。仅需 Rust 工具链、链接器及 Make。Rootless Podman 的用户中继随容器安装器部署，原生控制端直连系统套接字。

### 授权与启动

手动安装后先创建专属组并刷新单元。Arch 软件包由 pacman 完成这一步。

```sh
sudo systemd-sysusers /usr/local/lib/sysusers.d/uu-linux-hybrid.conf
sudo systemctl daemon-reload
systemctl --user daemon-reload
uu-linux-hybrid-helper install
```

[原生 helper](../packaging/native-helper) 需要 Bash、sudo、shadow、util-linux 和 systemd。请用运行 Steam 的普通用户执行。它会列出需要执行的命令，输入 y 后才按需调用 sudo。已经配置好的项目会跳过，失败后可以直接重试。

用户服务由软件包的 `default.target.wants` 链接拉起，`ConditionGroup` 只允许授权组成员启动。无需单独 enable。首次加入 `uu-linux-hybrid` 组后，注销全部会话并重新登录，控制端将自动启动。运行 `uu-linux-hybrid-helper status` 查看账号授权、用户管理器的实际组权限和两个单元的状态。如果启用了 linger，用户管理器可能一直未重启，可保存工作后重启电脑。

只安装 hostd 时没有原生 helper。创建组并刷新系统单元后，手动执行 `sudo usermod -aG uu-linux-hybrid "$(id -un)"` 和 `sudo systemctl enable --now uu-linux-hybrid-hostd.socket`。

打开 [本机控制页](http://127.0.0.1:8787/)。监听地址和数据目录见 [原生配置](configuration.md)。

### 停止与卸载

手动安装先运行 `uu-linux-hybrid-helper uninstall`。它会停止当前用户的控制端，撤销当前用户的组授权。还有其他授权用户时会保留系统套接字，此时请保留共享安装。旧会话的组权限在注销后失效。

如需删除个人数据，在移除程序前用普通用户运行 `uu-linux-hybrid-helper purge`，核对路径和占用后确认。它同时撤销授权，清除默认 XDG 位置的托管组件、图片、整个项目 Wine 前缀、最近游戏、登录凭据和配置文件。外部密钥、未知组件文件及部分锁文件会保留。自定义目录请手动处理。

手动安装且无人使用时，从源码根目录执行以下命令。系统组、配置、组件和账号数据会保留。

```sh
sudo make uninstall
sudo systemctl daemon-reload
systemctl --user daemon-reload
```

只安装 hostd 时，确认无人使用后执行 `sudo systemctl disable --now uu-linux-hybrid-hostd.socket`、`sudo gpasswd -d "$(id -un)" uu-linux-hybrid` 和 `sudo make uninstall-host`，再刷新系统单元。

## Arch Linux 本地包

两个包二选一。`uu-linux-hybrid` 从源码构建，`uu-linux-hybrid-bin` 使用预编译程序。尚未发布到 AUR。已有容器安装的 hostd 时，先停止加速并按[容器卸载说明](container.md#安装和卸载的范围)移除旧服务，避免 /etc 下的同名单元覆盖包内配置。

在软件包所在目录运行以下命令。源码包的文件名去掉 `-bin`。

```sh
sudo pacman -U ./uu-linux-hybrid-bin-[0-9]*-x86_64.pkg.tar.zst
uu-linux-hybrid-helper install
```

按提示注销再登录，到 [本机控制页](http://127.0.0.1:8787/) 运行离线自检。检查授权用 `uu-linux-hybrid-helper status`。

升级前停止加速，执行 `systemctl --user stop uu-linux-hybrid.service`。升级后再次运行 `uu-linux-hybrid-helper install` 即可补齐未启动的服务。

直接用 `sudo pacman -Rns uu-linux-hybrid-bin` 或 `sudo pacman -Rns uu-linux-hybrid` 卸载。卸载会停止本机所有使用该包的会话、回滚网络、禁用系统套接字并移除专属组的本地成员。保留系统组和个人数据。仅取消当前用户授权时使用 `uu-linux-hybrid-helper uninstall`。清除个人数据见[停止与卸载](#停止与卸载)。

## 发行版打包

用普通用户完成构建，指定 `PREFIX=/usr` 和包管理器的临时根目录。安装规则只复制文件。创建组、刷新单元和卸载由目标发行版管理，使用者按需加入授权组并启用服务。

```sh
make DESTDIR="${pkgdir:?请指定包暂存目录}" PREFIX=/usr install
```

| 相对于 PREFIX 的路径 | 安装内容 |
| --- | --- |
| `bin/` | `uu-linux-hybrid-controld`、`uu-linux-hybrid-helper` |
| `lib/systemd/user/` | `uu-linux-hybrid.service` 和 `default.target.wants/` 下的相对链接 |
| `libexec/` | `uu-linux-hybrid-hostd` |
| `lib/systemd/system/` | `uu-linux-hybrid-hostd.socket` 和 `uu-linux-hybrid-hostd@.service` |
| `lib/sysusers.d/` | `uu-linux-hybrid.conf` |

`install-host` 安装表中后三项。可用 `SYSTEM_UNIT_DIR`、`USER_UNIT_DIR`、`SYSUSERS_DIR` 指定目标系统的绝对搜索路径。单元中的运行路径只使用 `PREFIX`。设置非默认 Cargo 输出路径时可指定 `RELEASE_DIR`。卸载时沿用安装时的前缀和目录选项。

### 构建两个 Arch 包

在装有 base-devel 的 Arch x86_64 环境中以普通用户操作。先安装 [运行依赖](../packaging/arch/PKGBUILD.in) 和 [构建依赖](../packaging/arch/source.in)。按 UTC 日期和当天序号填版本号。以下命令只打包 HEAD，在独立目录中执行 makepkg，不安装或发布。

```sh
version=20261219.1
out=$(mktemp -d)
git archive --prefix="uu-linux-hybrid-$version/" --format=tar.gz \
  -o "$out/uu-linux-hybrid-$version.tar.gz" HEAD \
  Cargo.lock Cargo.toml LICENSE Makefile web crates engine packaging
script="$PWD/packaging/arch/build"
(cd "$out" && "$script" "$version")
ls -l "$out"
```

脚本先构建源码包，再将该包的 `usr/` 用作 `-bin` 的载荷。两个目录各自只需向 AUR 提交 `PKGBUILD` 与 `.SRCINFO`。它们引用 GitHub Release `v版本号` 下的源码归档和源码包生成的 `.pkg.tar.zst`。发布前须上传构建时计算过 SHA-256 的原文件，重新打包后要重新生成校验值。本地测试直接使用生成的包即可。

Arch 构建链接系统 OpenSSL，沿用网页锁文件指定的 npm 镜像。设置页和诊断信息中的发行版本来自编译时的 `UU_RELEASE_VERSION`，与网易组件构建号独立。
