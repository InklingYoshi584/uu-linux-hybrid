# 官方组件与路由验证

这里保留能解释当前实现的证据。构建号属于 Windows 客户端，不能用文件版本或目录名代替。原版运行、静态分析和 Linux 联测分别标注。复测方法见[验证与交接](verification.md)。

## Windows 构建 5264

官网安装包 `UU-6.26.0.exe`，安装器文件版本 `6.26.0.98`。无桌面 Wine 安装返回 9，构建目录与分发页一致。

| 文件 | SHA-256 |
| --- | --- |
| 安装包 | `d010058192bb117a7e1fd424057b18ed8d506f9bbeeb02567675d0eeacb4dfd2` |
| `uu.exe` | `24e2ac80594705bd170711a9d322ec5e12408516d6bf16bc2f3aec08cf3d747f` |
| `tun2proxy.dll` | `a36fab6bf5aee52922f603a189d69f53d97f9f5d130b44e1309c993689a09923` |
| `local_proxy.dll` | `d3717ce00f9a5da4a6cb3eb743f69645b9b0c58ab071f81b4c0f1302da1574c7` |

与 5263 对比，路由 DLL 的 `.text`、`.data`、`.rsrc` 和 `.reloc` 一致。`.rdata` 的 28 个差异字节都属于调试记录。进程 DLL 的代码和数据均有变化，未验证启动。

Linux 隔离网络联测使用构建 5264 和已保存的账号会话。Steam 社区智能匹配取得节点授权，HTTPS 200、证书有效，TUN 回注 51 个 IP 包，引擎正常停止。此结果只覆盖隔离路由路径。

同一份 5264 安装包在三个独立环境中离线验证。Kali Wine 11.0（wine32 和 wine64 共存）与 Arch Wine 11.23（纯 WoW64）自动创建 win64 前缀，Debian 13 容器 Wine 10.0（仅 wine32）创建 win32 前缀。三者都通过安装提取、冷态加载、PCAP 样本读取及本地 HTTP/UDP 经 TUN 往返。Arch 另在断网 systemd 容器内以本地文件代替官网下载，验证网页组件更新。该测试不涉及真实登录与节点授权。

### Steam 商店与社区的 DNS 映射

在 Kali 上用 5264、Steam 商店智能匹配和宿主接入对照。提交 `056fccd` 的控制端把商店、帮助与社区域名都交给引擎。社区取得合成地址并经 TUN 返回 HTTPS 200。商店和帮助的引擎查询 4 秒无应答，hostd 在约 2.5 秒时回退到原解析器。商店经物理网卡直连，本次也返回 HTTPS 200。必须分别核对每个域名的路由和回包。

- Windows 5256 的 `uu.exe` 在 `0x8c7b33` 读取节点 `sni_ip`，在 `0x8c7cb0` 写入节点对象的 `+0xe0`。取得节点后，`0x890514` 从该字段复制到路由配置的 `+0x144`。
- 5264 的 `tun2proxy.dll` 在 `0x100eccfc–0x100ecd35` 把 `+0x144` 的默认 SNI 地址与 `+0x12c` 的域名规则一起传给 `load_dns_map`。未单列目标的规则使用默认地址。普通 SNI 规则在地址无效或为零时跳过注册（`0x100e7200`）。`!` 标记的规则进入独立的 `update_sni` 分支。
- 断网对照使用 Wine 11.0、5264 DLL 和五条合成规则。仅改变默认 SNI 地址，留空时两条无独立目标的普通规则没有映射，填入测试地址后五条都取得映射。两次引擎均正常启停。此对照只验证 DNS 映射。

补传所选节点的默认中继并将它纳入隔离出口后，Kali Wine 11.0、5264 同一次智能匹配会话内，商店和社区均取得合成地址并经宿主加速路由访问。两次网页诊断分别得到 HTTPS 200，证书校验通过，回注 1036 和 51 个 IP 包。帮助域名也取得映射，仅验证了 DNS 和路由。无关域名仍走物理网卡。停止后商店恢复原解析，DNS 配置、IPv4 路由、策略规则和网卡清单恢复。

用户在 Arch 桌面使用临时包 `uu-linux-hybrid-bin 20261219.1-2` 复测。加速期间，Steam 客户端和浏览器均能访问商店与社区，游戏下载和云存档同步正常。下载和同步仅验证功能可用，未测量实际分流路径。

### Arch 纯 WoW64 的 DNS 捕获故障

使用 `uu-linux-hybrid-bin 20261218.1-2`、组件 5264、Steam 商店智能匹配。下列结果均来自同一台 Kali VM，使用已保存会话，未并发连接。

| 环境 | 引擎事件 | 宿主机结果 |
| --- | --- | --- |
| Kali Wine 11.0，混合架构，沿用已有 hostd | `dns_capture=ready`、`dns_rule=matched` | 出现目标 /32 路由，Steam 社区 HTTPS 200 |
| 隔离 Arch 用户空间，Wine 11.23，libpcap 1.11.1，包内 systemd 单元，systemd-resolved 未运行 | `netask=connected`、`dns_capture=failed` | 未出现目标 /32 路由，curl 28，TUN 发 1 包 48 字节、回 0 包。停止后网络恢复 |

离线复现无需账号。新建仅含回环和一对 veth 的网络命名空间，在全新前缀运行同一份 i686 程序。用 Wine 系统 wpcap.dll 的 `pcap_findalldevs_ex("rpcap://", ...)` 枚举设备，逐个 `pcap_open`（快照长度 65535、标志 0、超时 100 ms），成功后立即关闭。两边均列出三个设备。Kali 三个均能打开，Arch 均报 `can't allocate oneshot buffer: Cannot allocate memory`。Arch 原生 libpcap 的 `pcap_open_live` 可打开隔离回环接口。

现有 `pcap_read=1` 来自 uu_fp.dll 读取样本文件，离线路由桥接也没有启用实时 DNS 捕获。两项通过均无法排除此故障。复测时先验证设备打开，再验证域名映射和真实回包。

#### 低地址分配对照

在同一 Kali 内核、独立网络命名空间内，仅启用回环接口。用同一份 i686 程序测试 64 和 65535 字节快照，另编译 x86_64 对照。两边都是 libpcap 1.11.1。用 `strace -f -e trace=mmap,mmap2` 核对申请参数。

| Wine 环境 | Windows 程序 | 缓冲区分配 |
| --- | --- | --- |
| Kali 11.0，win32 前缀 | 32 位 | `mmap2` 成功 |
| Kali 11.0，默认及显式 wow64 | 32 位 | `MAP_32BIT` 成功，返回 `0x68000000` |
| Arch 11.23，纯 WoW64 | 32 位 | 两种大小的 `MAP_32BIT` 均返回 `ENOMEM` |
| Arch 11.23 | 64 位 | 普通 `mmap` 成功 |

[Wine 11.0](https://github.com/wine-mirror/wine/blob/wine-11.0/loader/preloader.c) 的低地址连续预留止于 `0x68000000`。[Wine 11.23](https://github.com/wine-mirror/wine/blob/wine-11.23/loader/preloader.c#L110-L117) 将预留扩大到低 8 GiB，实测从 `0x110000` 到 `0x200000000` 为 `PROT_NONE` 初始映射。[wpcap 初始化](https://github.com/wine-mirror/wine/blob/wine-11.23/dlls/wpcap/wpcap.c#L1479-L1491) 在 WoW64 下请求 `PCAP_MMAP_32BIT`，[libpcap](https://github.com/the-tcpdump-group/libpcap/blob/libpcap-1.11.1/pcap-linux.c#L2835-L2843) 因而向内核申请低 2 GiB 内的映射。该范围已被预留。

单变量实验仅对隔离测试进程模拟 libpcap 不支持 `PCAP_MMAP_32BIT`，其余初始化照常。Arch 11.23 下两种大小均可打开回环，65535 字节申请返回高地址，32 位调用方通过 `pcap_next_ex` 成功校验自发 UDP 样本。[Wine 的高地址复制路径](https://github.com/wine-mirror/wine/blob/wine-11.23/dlls/wpcap/unixlib.c#L337-L361) 可解释这一结果。

### 实时捕获兼容策略

路由自检和首次启动授权前，`engine/capture.c` 在仅启用回环的独立网络命名空间中，使用 Wine 系统 wpcap 打开设备并读回合成 UDP 数据报。仅当 WoW64 返回上述 oneshot 分配错误时，才对探测进程加载 `engine/pcap_compat.c` 重试一次。每次探测都在原命名空间以同一 UID 关闭 wineserver，否则重试可能复用旧网络中的套接字。

成功结果只缓存在控制进程内。手动自检、清理 Wine 缓存或实际 DNS 捕获失败会使缓存失效。仅复制路径的实时路由引擎加载该兼容库，安装器、账号和其他应用不受影响。引擎报告 DNS 捕获失败时，中止会话并走既有宿主回滚流程。

组件 5264 复测。Kali Wine 11.0、Debian 13 Wine 10.0 使用默认路径，Arch Wine 11.23 使用高地址复制，三者均通过回环捕获和本地 HTTP、UDP 经 TUN 往返。

在同一 Kali VM 的隔离 Arch systemd 环境安装 `uu-linux-hybrid-bin 20261218.1-3`，保持 systemd-resolved 停用。复用登录会话，Steam 商店智能匹配单次联测记录到 `dns_capture=ready`、`dns_rule=matched` 和 `tcp_route=proxy`。Steam 社区 HTTPS 200，证书校验通过，检测期间回注 51 个 IP 包。停止后 DNS、IPv4 规则与路由、网卡及 nftables 表清单恢复。用户随后在独立 Arch 桌面复测，反馈运行正常。

## Windows 构建 5263

官方 `uu.exe` 文件版本为 `6.25.5.94`。样本 SHA-256 如下。

| 文件 | SHA-256 |
| --- | --- |
| `uu.exe` | `3ce58d758e08d65f5f06bede3f756807260fa5311f98464ff0146670676f4d04` |
| `tun2proxy.dll` | `e2135afc7017441b4481265d6f5c5fbcc935368bd488c8179349194ed31f6427` |

无桌面环境已从官网安装包提取组件。该样本的安装器返回过 9，但安装目录和引擎自检可用。这个观察不能推广到其他版本。启用条件见 [组件管理器](../crates/controld/src/components.rs) 和 [Wine 加载器](../crates/controld/src/wine.rs)。

### 官方控制流程

5263 主程序静态定位，映像基址为 `0x400000`。地址只用于同一样本对照。更换构建后重新定位。

| 操作 | 位置 |
| --- | --- |
| 控制发送、启动授权、路由 ACL | `0x8645b0`、`0x7aeba7`、`0x8c2954` |
| 路由建连、节点请求序列化完成 | `0x8bc6bc`、`0x88c797` |
| 读取节点结果与错误码 | `0x88df82`、`0x88e518` |
| 调用路由 DLL 与返回 | `0x8b2f09`、`0x8b2f0b` |

原版与 Rust 的运行对照定位到节点登录名前缀差异。原版在 `0x925fa8` 读取账号应答的 `channel`，在 `0x926ca1` 保存，路由启动在 `0x8adc94–0x8adc9b` 读取，在 `0x8adcda` 组合登录名。恢复账号时用 `uid` 核对身份，节点登录名用本次应答的 `channel@login_id`。回环测试特意让两个字段不同。修正后真实节点接受登录。

### Linux 实测链路

1. 用户主动请求短信。访客初始化、发码和提交验证码复用同一控制连接及收发状态。登录成功后只向网页提供账号状态。重启可用保存的会话恢复，无需再次发码。
2. 从本地 `cache.data` 浏览游戏。查询区服和配置，选择路由节点。使用该次配置取得启动授权与 ACL。TCP 建连可以与 ACL 请求并行，收到成功应答后才提交节点登录。节点密码来自本次授权的 `code`，不持久化。
3. 节点返回会话参数后，独立 Wine 进程加载 `tun2proxy.dll`。项目的 [WinTun 适配器](../engine/wintun.c) 与 Rust 交换三层 IP 包。Rust 在隔离网络内管理 Linux TUN，宿主辅助服务按官方规则和当前用户分流。隔离测试已验证本地 HTTP 和 UDP 往返。
4. 在 Linux 虚拟机使用 rootless Podman，从「Steam商店」启动路由加速。宿主 Chromium 通过系统 DNS 打开 Steam 社区，主文档 HTTPS 200。探针验证 TLS 并观察到 TUN 回包。停止容器后 DNS、策略路由和临时网卡恢复。使用新版辅助程序的隔离测试还验证了预先启动的 Chromium 和无关域名解析。

原生 systemd 用户凭据及容器文件密钥均验证过会话恢复。跨容器迁移时，错误密钥无法恢复，原密文保持不变，换回原密钥后恢复成功。

## Wine 兼容层基准

| 引擎 | 已核对的 PE 接口 | 5256 离线验证 | 5263 离线验证 | 5264 离线验证 |
| --- | --- | --- | --- | --- |
| `tun2proxy.dll` | x86，4 个必需导出、14 个必需导入 | 冷态、启动夹具、HTTP 和 UDP 桥接 | 同左 | 同左 |
| `local_proxy.dll` | x86，2 个必需导出、5 个必需导入 | 冷态、空配置拒绝路径 | 仅冷态，启动前拒绝 | 仅 PE 接口检查 |

5256 和 5263 路由 DLL 各有 18 个导出，兼容层使用的 14 个导入槽位置相同。抓包导入来自 `uu_fp.dll`。四个内部函数的地址未出现在导出表，样本未附配套 PDB。固定 RVA 和对象布局集中在 [compat.c](../engine/compat.c)。[Rust 预检](../crates/controld/src/wine/abi.rs)核对必需接口，并比较路由实现的归一化指纹。仅排除 COFF 时间戳、PE 校验和、尾部证书及其长度、调试时间戳和 CodeView GUID。5256、5263、5264 的指纹一致。该检查不验证数字签名，也不能推断新代码的对象布局。

启动夹具中，路由引擎返回 30017，进程引擎返回 -3，停止均返回 -1。独立路由桥接夹具启停均返回 0。中断 5263 夹具专用 Wine 服务后，控制端报告引擎提前退出，同一运行目录可再次完成桥接。

## 引擎与字段边界

Windows 5256 的静态分析用于解释仍在使用的分派和字段。以下地址不能直接用于 5263。

- `0x8c72cc` 读取节点类型，`0x9c8650` 转换模式。4 和 5 交给 `local_proxy.dll`，8 交给 `tun2proxy.dll`。配置来自具体游戏和区服。页面能列出节点不代表已接入相应模式。
- `0x8c7a0b–0x8c7a6d` 读取可选的 `online`、`total`。原版列表百分比来自丢包率。拥挤度根据在线数和容量估算，`line` 与运营商的映射未确认。原版还使用权重，本项目的自动排序是简化策略。
- `uu_fp.dll` 的合成 PCAP 自检覆盖以太网帧读取。进程模式的实时流量接管、Steam 子进程与 Proton 尚未验收。独立 HTTPS helper 的本地测试也不能证明某个游戏使用该路径。
- 原版在 Wine 下可能已获节点成功应答，随后才在本地适配器阶段报 30017。该状态下再次启动曾返回 30015。判断授权结果应看节点应答和调用顺序，不能仅看最终界面错误码。

## 微信扫码与 UU 会话

Windows 5263 的 `uu.exe` 中有 UTF-16LE 文案“微信  扫码登录”（文件偏移 `0xe0e352`）和“已扫码”（`0xe10bc6`）。这能确认原版有扫码界面，无法据此判断第三方能否完成登录，也不能从“绑定手机号”推断扫码必经手机验证。

`d960390` 的 `crates/controld/src/qr.rs` 只解析扫码阶段，确认后删除扫码记录，没有建立 UU 会话。当前已移除取码和轮询入口，保留手机验证码登录。

[微信网站应用登录](https://developers.weixin.qq.com/doc/oplatform/Website_App/WeChat_Login/Wechat_Login.html)需要网站应用及登录权限通过审核，授权对象是该应用。未在 [UU 官网](https://uu.163.com/)和[帮助中心](https://uu.163.com/help/)找到允许独立客户端据此建立 UU 会话的接入说明。第三方接入条件仍需[网易确认](https://uu.baike.163.com/gonglue/176.html)。本次未发起扫码，未验证真实会话。

[UU 官网《使用许可及服务协议》](https://uu.163.com/license/20221221/38387_1058618.html)第四条第 2 款涉及第三方工具接入和逆向工程，原则上要求事先书面同意。第七条第 2 款第 1 项明确限制通过未经提供方开发、授权或认可的第三方兼容软件登录。第六条认可合作方账号，不等于认可独立客户端。现有材料无法证明本项目已取得上述许可。需向服务提供方确认 Linux 客户端接入范围、小程序扫码授权方式、账号绑定条件及开源分发许可。上述限制也涉及短信登录。
