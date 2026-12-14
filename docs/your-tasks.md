# UU Linux Hybrid — Productization Roadmap

## 项目阶段

混合架构技术验证已经通过。项目从逆向研究阶段进入产品化阶段。

保留现有控制面、官方组件兼容层、Linux 网络数据面，不主动重写已经验证通过的核心功能。

## 工程原则

- KISS、YAGNI。
- 单用户、小型 Linux 网络工具。
- 同一套后端支持原生安装和容器部署。
- 不引入数据库、独立前端服务或生产环境 Node.js。
- 不在发布包和容器镜像中携带官方 UU 二进制。
- 不改变官方服务的认证和授权机制。

## Phase 0：架构审计与冻结

审计当前仓库的模块结构、API、配置、路径、凭据存储、权限边界及运行状态。

建立统一的配置和路径解析模块，支持原生 XDG 路径与容器路径覆盖。

建立现有加速功能的回归测试基准。

输出简明的架构设计及后续实施计划。

## Phase 1A：容器化

优先交付兼容 Docker 和 Podman 的 OCI 镜像。

- Debian Stable Slim 作为候选运行时基础镜像。
- 多阶段构建，生产镜像不包含编译工具。
- Rust 控制端和 Wine 以非 root 用户运行。
- 网络操作由最小权限辅助程序承担。
- 默认不使用 privileged。
- 优先支持 Linux host network 部署。
- 配置、组件、凭据、缓存、运行时目录明确分离。
- 支持持久化凭据及容器迁移。
- 支持健康检查、SIGTERM 优雅退出及网络资源回滚。
- 提供用户友好的 Compose 文件和安装说明。

## Phase 1B：Web UI 重构

使用 Vue 3、TypeScript、Vite、Naive UI。

构建后的静态资源嵌入 Rust 主程序，保持单服务交付。

重新设计概览、游戏浏览、登录、组件管理和设置页面。

后端分别维护 Components、Account、Acceleration、Service 状态。

优先使用 REST API + SSE，不引入不必要的状态管理框架。

支持桌面端、移动端及深浅色主题。

Web 管理认证独立于 UU 账号认证。

使用 Playwright + Headless Chromium 验证交互流程，并实际检查截图。使用 Mock API 或本地 fixture 完成大部分 UI 测试。

## Phase 2：原生安装及 AUR

建立支持 PREFIX、DESTDIR 的统一安装布局。

提供 systemd 用户服务和独立网络辅助服务。

优先发布 uu-linux-hybrid-bin，后续增加源码构建包。

安装、升级、卸载均遵循 Linux 包管理规范。

普通卸载不删除用户配置、官方组件和账号状态。

## Phase 3：CI/CD

使用 GitHub Actions 实现 Rust 和前端测试、浏览器测试、Release 构建及 OCI 镜像发布。

发布至 GitHub Releases、GHCR 和 AUR。

初期仅保证经过验证的 CPU 架构，不盲目承诺 ARM64 或其他平台。

## Agent 执行要求

先完成 Phase 0 的仓库审计与设计评审。

容器和 UI 两条任务线在基础契约确定后可以并行执行。

每个阶段具有独立验收条件，不允许为了完成打包或 UI 重构而破坏现有加速功能。

避免过度工程化，不提前实现多用户、集群、插件系统、Kubernetes 或复杂权限体系。
