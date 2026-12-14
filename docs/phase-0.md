# Phase 0 产品化审计与设计

以 `51e5e67` 的 Rust 控制端、Wine 官方 DLL 和 Linux 路由数据面为基线。先交付容器，再重构网页。两阶段共用以下配置、状态与停止契约。 [产品路线图](your-tasks.md)

## 配置与运行权限

`src/config.rs` 已集中读取配置。优先级为环境变量、TOML、默认值。原生部署沿用 XDG，容器用现有配置项覆盖绝对路径。组件和账号状态分别持久化，缓存可丢弃，Wine 运行目录与首装临时目录可重建。第一版容器应使用同一安装更新入口，发布物只包含项目自己的程序与加载器。发行环境还需将依赖工作目录的 `../UU/5256` 回退收口到明确的开发入口。 [配置说明](../README.md#配置与数据位置)

| 用途 | 原生 | 容器 |
| --- | --- | --- |
| 配置 | `$XDG_CONFIG_HOME/uulinux/config.toml` | 通过 `UU_CONFIG` 指向只读配置 |
| 组件与账号状态 | XDG data 和 state | 分开挂载可写卷，组件可更新，账号密文可迁移 |
| 凭据密钥 | 默认沿用 `systemd-creds --user` | 文件后端使用独立只读挂载的 32 字节密钥，运行 UID 持有 |
| Wine 运行目录、缓存、首装临时目录 | 沿用现有配置项 | 分别覆盖到可写目录，按需清理 |

同一 Linux 用户可重开 systemd 密文。文件后端复用现有 AES-GCM 实现。迁移时带上密文和原密钥，并保持目标进程能读取密钥。密钥不可用时报告原因、保留原密文，允许修复后重试。容器重建和跨实例恢复仍需实测。 [凭据实现](../src/credentials.rs)

## 容器如何获得宿主网络授权

宿主管理员通过现有安装入口把 `/run/uulinux-host/control.sock` 授权给一个 Linux 用户。套接字为 `0600`，父目录由 root 持有。控制端验证套接字与服务端 UID，辅助端通过 `SO_PEERCRED` 取得调用者的宿主 UID，再核对目标 worker 的 UID 和独立网络命名空间。DNS 和策略路由也限定在该宿主 UID。加速宿主浏览器时，应授权浏览器和 Steam 所在的 Linux 用户。 [套接字单元](../packaging/uulinux-host.socket) [辅助端实现](../src/host_link.rs)

Phase 1A 先验证 **Linux host network、同一宿主 UID、宿主辅助套接字目录只读挂载**。复用现有协议还需要 **host PID namespace**，因为控制端提交 worker 的数字 PID，辅助端打开宿主的 `/proc/<pid>`。共享 PID 会扩大容器可见范围，应写入部署说明。保留 UID 校验，让容器进程以非 root 运行。Podman 可用 `keep-id` 保持 UID 映射。Docker 需确认进程在宿主实际映射到被授权用户，并检查镜像运行约束是否允许现有 worker 建立独立 user、network、mount namespace。 [Podman 运行选项](https://docs.podman.io/en/stable/markdown/podman-run.1.html)

本机已用缓存的 UBI 9 镜像验证 Podman 这一组合保留 UID，两个宿主命名空间一致，容器内可创建 worker 所需的嵌套命名空间。Phase 1A 补测发现，rootless 的 `keep-id` 仍将宿主 root 映射成溢出 UID。直接套接字模式因此使用 rootful 运行时和宿主用户命名空间。rootless 接入通过同 UID 的 systemd 用户中继连接现有辅助服务。两条路径均继续以被授权的普通用户运行容器应用。 [容器部署](container.md)

首版管理界面监听宿主回环，远程用 SSH 转发。当前 Host、Origin 与自定义请求头检查用于约束浏览器请求，生产管理认证仍待实现。当前短信接口还依赖 `UU_SMS_TEST` 和回环绑定。容器验收从宿主浏览器走实际安装和登录入口。 [网页入口](../src/web.rs) [监听配置](../src/config.rs)

## 后端状态契约

Phase 1A 和 1B 共用一份脱敏状态快照。保持现有 REST 操作入口，新增统一读状态时直接从所属模块取值。将来接入 SSE 时用同一结构，重连后重新读取快照。

| 所属模块 | 现状 | 产品契约 |
| --- | --- | --- |
| Components | `GET /api/components` 返回构建号、错误和更新标记 | 可用构建与安装任务分别报告。空目录、损坏、可用可区分，任务有阶段和最终结果。以可加载的目录及验证过的组件判定就绪 |
| Account | `GET /api/sms/status` 返回登录、恢复与保存状态。控制请求持锁时可能返回 409 | 状态查询能在后台控制操作期间读取。区分等待组件、恢复中、需登录、已登录，持久化失败单独显示。有保存账号但缺组件时，首装成功后允许恢复，验收自动恢复只触发一次 |
| Acceleration | `GET /api/acceleration` 在引擎登记前返回空，含官方启动授权阶段 | 从启动授权开始报告待启动状态，提供停止及回滚结果。已有会话和切换请求可分别显示。活动会话继续固定既有组件路径及构建号 |
| Service | HTTP 已监听与诊断结果各自可见 | 暴露运行或停止中。健康检查以服务可响应为准，空组件和未登录仍属于可用的管理服务。停机开始后拒绝新工作 |

初始、未登录、已登录由有效组件和账号状态派生。首装期间账号可以等待组件。若已登录且正在加速，检查更新可同时发生，停止始终作用于已有会话。组件验证失败保持旧版本，账号恢复遇到临时故障可重试。更新、恢复和加速进度刷新后仍能读取。 [组件接口](../src/components.rs) [账号接口](../src/account.rs) [会话接口](../src/account/games.rs)

## SIGTERM 与回滚责任

当前 Rust 服务收到 SIGTERM 会停止接收新连接并请求活动引擎取消。已有 HTTP 请求排空后最多再等引擎 12 秒。正常路径由引擎控制端向宿主辅助进程发 `stop` 并等确认，再结束隔离 worker。辅助端移除本次 nftables DNS 分流、策略路由和 veth。控制端消失时，辅助端收到套接字 EOF 后清理。辅助进程异常退出时，systemd 的 `ExecStopPost` 根据租约记录补做同一清理。 [Rust 停机入口](../src/main.rs) [引擎停止](../src/engine_run.rs) [辅助服务单元](../packaging/uulinux-host@.service)

现有 12 秒等待从 HTTP 排空后开始。正在授权的请求可以晚于首次取消进入引擎登记，组件更新也有独立的阻塞任务。Phase 1A 应先设停止状态，并把它与新任务准入及启动提交联动。停止时取消未提交的启动，等待已提交会话的宿主回滚确认。为 HTTP 排空、任务清理及进程退出设统一截止时间，让容器停止超时覆盖该窗口。辅助进程仍负责宿主资源，即使运行时强制结束容器也通过 EOF 或 `ExecStopPost` 完成清理。

另有一处回滚空窗需要覆盖。当前先创建 veth，再写租约，辅助进程在两步之间被杀时补清理缺少记录。实施时让预先可恢复的租约覆盖首次网络变更，验证创建后立刻退出也能回收。 [租约实现](../src/host_link.rs)

## 可重复回归

在仓库根目录用普通用户执行。命令使用本地样本或合成数据。

```sh
cargo test --locked --offline
cargo build --locked --offline
scripts/check-product-baseline
target/debug/uu-linux-hybrid --check-host-link
UU_ENGINE_DIR=/绝对路径/5263 UU_WINE_RUNTIME_DIR=/独立的测试运行目录 \
  target/debug/uu-linux-hybrid --check-route-bridge
```

- 单元测试 44 通过，包含更新失败保留、版本固定和文件密钥回退。默认跳过的 systemd 密文测试另用 `cargo test --locked --offline credential_survives_reopen_without_plaintext_on_disk -- --ignored` 在 systemd 262 主机通过，覆盖合成凭据加解密及重开。
- 网页冒烟检查用临时 XDG 路径和独立进程，覆盖空组件、损坏活动版本、目录不可用时状态仍可读、配置覆盖、API 保护和空载 SIGTERM。
- 隔离网络检查通过正常停止、控制退出、启动中断、辅助进程强制退出四条路径，验证 DNS、路由和 veth 回滚。5263 官方路由 DLL 通过本地 HTTP、UDP 和 TUN 测试，回注 6 个 IP 包后正常停止。
- 1A 补齐同 UID 接入及错 UID 拒绝、挂载卷与密钥迁移、组件更新期间停止、启动授权和活动会话期间 SIGTERM、辅助进程创建 veth 后立即退出。逐项核对 DNS 查询、nftables、路由和 veth 的退出前后状态。
- 1B 使用本地状态夹具验收首装后恢复、旧版本运行时更新、凭据恢复失败和停止进度。真实 Steam 浏览器连通性沿用已有专项流程。 [验证入口](verification.md)
