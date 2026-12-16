# 项目与架构

## 产品定位

网易目前没有提供 Linux 版 UU 加速器。uu-linux-hybrid 是第三方开源客户端项目，通过逆向分析、Rust 重写和 Wine 转译，把 Windows 版的加速能力带到 Linux。用户通过适合桌面和手机的网页浏览游戏、登录自己的账号、选择节点、启动和停止加速。

## 当前支持范围

| 功能 | 状态 |
| --- | --- |
| 账号 | 支持手机号验证码登录和会话恢复，暂不支持微信扫码 |
| 路由模式 | 按官方规则分流，Steam 社区已验证真实流量。其他游戏需要分别验证 |
| 进程模式 | 支持引擎加载自检，尚未接入真实流量，也不能按进程透明接管 Steam 或 Proton 游戏 |
| 安装 | 支持容器和手动构建，AUR 包尚未发布 |

## 设计边界

Rust 管理服务负责账号与会话恢复、游戏目录、区服与节点选择、启动授权和诊断。与网易交互的顺序、参数及配置选择以相应 Windows 版本的实际行为为依据。节点拒绝授权时结束启动并回收临时网络资源。

根目录是 Cargo 虚拟工作区。`crates/controld` 构建 `uu-linux-hybrid-controld`，其构建脚本使用仓库根目录的 `web/` 和 `engine/`。`crates/hostd` 独立构建 `uu-linux-hybrid-hostd`。控制端依赖 hostd 的 Rust 库，复用对端身份检查、DNS 解析、网络常量和隔离测试夹具。生产环境通过 Unix 套接字请求宿主操作。

独立 Wine 进程通过 [compat.exe](../engine/compat.c) 加载用户本机的官方网络 DLL，由官方实现承担核心加速协议。Linux 侧适配 DNS、TUN 和路由。网页和账号会话独立于引擎进程。需要宿主机网络权限的操作集中在辅助服务中。

下表的 `src/` 相对于 `crates/controld/`，其余路径相对于仓库根目录。

| 入口 | 职责 |
| --- | --- |
| `src/web.rs`、`web/` | 网页 API、概览、游戏详情与调试界面 |
| `src/account.rs`、`src/account/`、`src/credentials.rs`、`src/control.rs`、`src/control/` | 登录、凭据持久化、控制连接与节点协商 |
| `src/config.rs`、`src/components.rs`、`src/components/` | 配置、官方组件下载、自检与版本启用 |
| `src/catalog.rs`、`src/acceleration.rs` | 游戏目录、区服、节点配置与排序 |
| `src/engine_run.rs`、`src/wine.rs`、`engine/` | 引擎生命周期、跨进程参数和 Windows DLL 加载 |
| [`src/wine/abi.rs`](../crates/controld/src/wine/abi.rs) | 只读检查引擎 PE 接口，按 SHA-256 识别构建，区分冷态检查和启动 ABI 验证范围 |
| `src/tun.rs`、`src/host_dns.rs`、`src/host_link.rs` | 隔离工作进程的流量交接、DNS 网关和辅助服务连接 |
| `crates/hostd/src/main.rs`、`crates/hostd/src/lib.rs`、`crates/hostd/src/dns.rs`、`packaging/` | 独立宿主程序、网络租约、DNS 分流、回滚和 systemd 单元 |
| `src/diagnostics.rs`、`src/journal.rs`、`src/steam_probe.rs` | 自检、脱敏日志与 Steam 连通性验收 |

## 网页状态

Rust 后端根据已启用组件和有效账号会话决定可执行的操作，网页使用同一结果展示入口。

| 条件 | 阶段 | 用户入口 |
| --- | --- | --- |
| 尚无通过自检并启用的组件 | 初始 | 下载或更新，查看首装进度和失败原因 |
| 组件可用，账号会话缺失或失效 | 未登录 | 浏览游戏、登录、更新和诊断 |
| 组件可用，账号会话有效 | 已登录 | 上述客户端功能，以及节点选择和加速控制 |

组件管理负责安装、自检和切换启用版本。更新任务和加速会话各自记录进度，检查更新时仍可查看和停止已有加速。每次控制会话固定使用一个组件版本，确保上报构建号与实际加载的 DLL 一致。

账号状态、恢复和退出共用 `/api/account/{status,restore,logout}`。短信验证由 `account/sms.rs` 处理。登录和恢复共用会话建立逻辑，重连时只保存更新过的凭据。每次打开登录窗口都需主动勾选网易服务协议才能获取验证码和登录。微信扫码尚无法建立 UU 会话，页面仅说明限制，不发起取码或轮询。

网页独立读取 `/api/service`、`/api/components`、`/api/account/status` 和 `/api/acceleration`。SSE 通知网页刷新。单项失败时提示数据可能过期，其他项继续更新。概览与游戏详情共用停止操作，停止请求带会话 ID。

## 组件、账号与加速

- 组件管理器从官网下载 Windows 安装包，在临时 Wine prefix 中离线安装。启用前验证游戏目录、清单、构建号、DLL 哈希和调用接口。原子替换 `active` 后保留上一版本。只有清单完整、没有额外文件、未被共享锁占用的更早版本可回收。
- 首装和更新共用任务。修复会重新下载同一构建，不降级。失败时保留原组件和登录。会话密文与组件分开存放，启动时尝试恢复一次。
- 游戏列表读取官方目录，支持分页、名称、别名、拼音和平台筛选。进入详情先查智能匹配，切换区服后再查询，翻页和查看节点字段复用结果。自动选线按延迟再按拥挤度排序，免费标记不代表授权结果。
- 协议与已验证范围见[研究记录](research.md)。

## 交付布局

[Makefile](../Makefile) 将构建与文件安装分开。原生安装包含用户级控制服务、系统套接字、按连接启动的 hostd 服务和系统组声明。容器镜像从同一套暂存产物中提取程序及宿主单元，再打包容器专用的用户中继和安装脚本。路径及打包变量见[手动构建安装](manual-install.md)。

Rootless Podman 直接运行 Compose。keep-id 将宿主用户映射到镜像的 1000:1000，宿主侧仍以调用用户身份访问中继。镜像入口负责首次生成文件密钥，通过同目录临时文件和硬链接避免覆盖已有密钥。已有密文但缺少密钥时停止启动。独立挂载的密钥只读。

## 网络权限与停机

网页和 Wine 以普通用户运行。宿主 systemd 套接字按连接启动辅助服务。系统套接字由 root 和 `uu-linux-hybrid` 组持有，权限 0660。原生控制端核对 root 对端，Rootless Podman 核对当前 UID 的私有中继。自动模式仅在系统套接字缺失时进入隔离模式，权限异常会阻止接入。宿主服务核对对端 UID、工作进程归属及独立网络命名空间，固定命名空间文件描述符，用 pidfd 监测退出。宿主一次只允许一个接入会话。

辅助服务先保存租约，再创建 veth、按用户分流 DNS 并添加策略路由。正常停止、控制连接断开和工作进程退出都会触发回收。辅助服务异常退出由 `ExecStopPost` 根据租约补清理。收到 SIGTERM 后控制端取消更新和加速，HTTP 与后台任务共用 20 秒等待期限，Compose 预留 30 秒。

[容器部署](container.md) · [原生配置](configuration.md) · [回归验证](verification.md)
