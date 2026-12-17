# 手动构建安装

以下命令均从源码仓库根目录执行。两种方式任选一种。宿主机网络授权的作用和范围见[辅助服务说明](container.md#安装和卸载的范围)。已有授权时无需重复安装。容器安装器会将调用 sudo 的用户加入 `uu-linux-hybrid` 组。原生安装时按下文手动加组。首次加入后请注销所有会话并重新登录。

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

在 x86_64 Linux 上准备 GNU Make、Rust、Node.js 24、npm、C 编译工具、Perl 和 `i686-w64-mingw32-gcc`。Vite 在构建时打包网页，Rust 嵌入静态资源和 Wine 加载器。运行时需要支持 32 位 Windows 程序的 Wine、32 位 libpcap、curl、7z、timeout、带 legacy provider 的 OpenSSL、iproute2、nftables、dig、slirp4netns、TUN 和用户、网络、挂载命名空间。依赖包名见 [Dockerfile](../Dockerfile)。

### 构建并复制文件

普通用户构建完成后，用 sudo 安装已有产物。默认前缀为 `/usr/local`。

```sh
npm --prefix web ci
make build
sudo make install
```

只需要宿主程序时，改用 `make build-host` 和 `sudo make install-host`。仅需 Rust 工具链、链接器及 Make。Rootless Podman 的用户中继随容器安装器部署，原生控制端直连系统套接字。

### 授权与启动

安装完成后，创建专属组，授权运行 Steam 的用户并启用系统套接字。

```sh
sudo systemd-sysusers /usr/local/lib/sysusers.d/uu-linux-hybrid.conf
sudo usermod -aG uu-linux-hybrid "$(id -un)"
sudo systemctl daemon-reload
sudo systemctl enable --now uu-linux-hybrid-hostd.socket
```

重新登录后，以普通用户启动控制端。只安装 hostd 时跳过这一步。

```sh
systemctl --user daemon-reload
systemctl --user enable --now uu-linux-hybrid.service
```

打开 [本机控制页](http://127.0.0.1:8787/)。监听地址和数据目录见 [原生配置](configuration.md)。

### 停止与卸载

先停止加速。仅安装 hostd 时跳过用户服务命令，使用 `sudo make uninstall-host`。升级前也应先停止正在使用的服务，等待网络回滚。

```sh
systemctl --user disable --now uu-linux-hybrid.service
sudo systemctl disable --now uu-linux-hybrid-hostd.socket
sudo systemctl stop 'uu-linux-hybrid-hostd@*.service'
```

确认上述命令成功后，从源码根目录执行卸载。配置、组件、账号数据、系统组与成员关系都会保留。

```sh
sudo make uninstall
sudo systemctl daemon-reload
systemctl --user daemon-reload
```

## 发行版打包

用普通用户完成构建，指定 `PREFIX=/usr` 和包管理器的临时根目录。安装规则只复制文件。创建组、刷新单元和卸载由目标发行版管理，使用者按需加入授权组并启用服务。

```sh
make DESTDIR="${pkgdir:?请指定包暂存目录}" PREFIX=/usr install
```

| 相对于 PREFIX 的路径 | 安装内容 |
| --- | --- |
| `bin/` | `uu-linux-hybrid-controld` |
| `lib/systemd/user/` | `uu-linux-hybrid.service` |
| `libexec/` | `uu-linux-hybrid-hostd` |
| `lib/systemd/system/` | `uu-linux-hybrid-hostd.socket` 和 `uu-linux-hybrid-hostd@.service` |
| `lib/sysusers.d/` | `uu-linux-hybrid.conf` |

`install-host` 安装表中后三项。可用 `SYSTEM_UNIT_DIR`、`USER_UNIT_DIR`、`SYSUSERS_DIR` 指定目标系统的绝对搜索路径。单元中的运行路径只使用 `PREFIX`。设置非默认 Cargo 输出路径时可指定 `RELEASE_DIR`。卸载时沿用安装时的前缀和目录选项。
