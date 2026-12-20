# Process mode research notes (5265, 2026-12-20)

Status: G0 startup probe passed with official `local_proxy.dll` 5265 (sha256 `3970274c...75089830`) under Wine32. Not yet integrated into controld.

## G0 startup

Throwaway probe at `/tmp/uu-spike/probe.c` (built with `i686-w64-mingw32-gcc`) loads `local_proxy.dll` and calls `start_local_proxy(config, error)` with a zeroed 0x600-byte config:

- offset `0x00`: MSVC x86 `std::string` `proxy_info` (buf[16] / size at +0x10 / cap at +0x14)
- offsets `0x14=15`, `0x1e4=0xffffffff`, `0x1e8=0x200000`, `0x1ec=0x400000`, `0x1f0=1`, `0x268=7` (same defaults as `engine/compat.c`)
- four MSVC `std::list`/tree containers must be initialized at `0x2b8`, `0x2e8`, `0x32c`, `0x374`: object is `[sentinel_ptr, size]`; sentinel node 0x30 zero bytes with dwords `[self, self, self, 0x00000101]` and size 0. Zeroed containers crash `local_proxy.dll` when copied/iterated.

`proxy_info` wire string is colon-separated with exactly 6 fields (not JSON):

```
newbe:<ip>.<port>:<field2>:<username>:<password>:<session_id>
```

`proxy` (old format) is `proxy:<ip>:<port>:<username>:<password>:<session_id>`.
For `newbe`, field 1 is split at the last `.` into IPv4 (`inet_addr`) and port (1..65536). Field 2 is stored in `g_proxy_info+4` (unknown role), 3 -> username (`+0x118`), 4 -> password (`+0x130`), 5 -> session_id (`+0x74`).

Result: `start_local_proxy` returns `1111` (the local port, not error) and listens on:
- TCP 127.0.0.1:1111
- UDP 127.0.0.1:1111 and 127.0.0.1:1112

`stop_local_proxy()` returns 0 and removes the listeners. No WFP driver/`\\.\uuwfp` needed for startup.

## G2 local protocol (verified)

TCP listener `127.0.0.1:1111` expects a **fixed 22-byte request header** followed by the raw application stream; there is no authentication frame before it:

```
offset 0..7   reserved (zero)
offset 8..15  Win32 PID, little-endian
offset 16..19 destination IPv4, network byte order
offset 20..21 destination port, network byte order
```

local_proxy calls `OpenProcess` on the Win32 PID to obtain the executable name. If the name matches the semicolon-separated game ACL string at `PROCESS` config `+0x154` (MSVC `std::string`, 24 bytes), the channel is routed through the node (`via = proxy`); otherwise it connects directly (`via = direct`). The engine's compat binary sets `+0x154 = "compat.exe"` and reports its own `GetCurrentProcessId()` so the hostd shim can supply a matching PID.

A valid **live** node session is also required. `ProcessSession.finish_process` logs in through `connect_node_control` and keeps `NodeControl` open. local_proxy then connects to the node main port and sends:

```
u32 BE length, ProxyPacket{command=8, body="{\"channel_id\":...,\"dst_ip\":...,\"dst_port\":...,\"need_response\":0,\"session_id\":...,\"via_acclink\":0}\n"}
followed by application bytes
```

The JSON body is plaintext. Application bytes are XORed when `PROCESS` config `+0x38` (`encrypt_type`) is 1, using the first byte of the MSVC string at `+0x3c` as the repeating key; `encrypt_type=0` sends plaintext. Node login requests `tcp_proxy_encrypt_on: 1`, and the resulting `RouteNodeSession.xor_key` must be passed to the engine (type 1 when non-empty). With a stale `session_id` or a plaintext payload when the node negotiated XOR, the node closes the channel without returning target data.

## Profile facts (我的世界Java版, 智能匹配)

- nodes: 3000 total; types `proxy` 1148, `tproxy` 1095, `tun2proxy` 758. `proxy` nodes are mode 5 -> `Engine::LocalProxy`.
- `game.tproxy_config`: `{"tcp_whitelist":{"ips":["0.0.0.0/0"],"port_ranges":["10000-25599"],"exclude_ips":[...]},"localproxy_use_pure_grp":1,"localproxy_enable_dual_stack":1,...}`; note target port 26005 is outside 10000-25599.
- `game.proc_name` includes `java.exe;javaw.exe;...`; `game.tproxy=1`, `manual_tproxy=1`, `nf_driver=1`.

## G1 authorization (live account, 我的世界Java版 智能匹配)

`routing_node` now accepts `proxy`/`socks5` nodes (tested by `control::tests::route_selection_accepts_process_mode_proxy_nodes`). Real authorization of the first `proxy` node (东京联通7020, `112.65.219.196:2125`) succeeded: `node_login` present, `node_session` absent, ACL 1458 bytes. ACL entries for Java processes:

- `javaw.exe,blacklist,0.0.0.0/0:80,0.0.0.0/0:443,0.0.0.0/0:53`
- `Minecraft.exe,blacklist,0.0.0.0/0:80,0.0.0.0/0:443,0.0.0.0/0:53`
- `java.exe,blacklist,0.0.0.0/0:80,0.0.0.0/0:443,0.0.0.0/0:53`

Target `154.16.170.32:26005` is not in the Java blacklist, so G1 authorization does not block it; actual tunnel verification still requires G2.

## Node main-link frame

The embedded `proxy.proto` descriptor is:

```
message ProxyPacket {
  required int32 Command = 1;
  optional int32 Reserve = 2;
  optional bytes Body = 3;
}
```

local_proxy uses `Command=8` with a plaintext JSON body for outbound TCP, and also opens a separate NetAsk connection to `<node>:<netask_port>` (`config+0x328`). The `proxy_info` session_id must be the live `grant.node_session.id` from `connect_node_control`; the session is only accepted while that node control connection remains open.

## Implementation (5265)

- `engine/compat.c` live local process mode reads `[u16 LE len][proxy_info][u16 LE netask_port][u16 LE game_len][game][u16 LE xor_len][xor_key]` from stdin, fills the verified 5265 `PROCESS` config (`0x600` bytes, four sentinel containers at `0x2b8/0x2e8/0x32c/0x374`, `0x2d8/0x328` netask, `+0x154 = "compat.exe"` ACL, `+0x38` encrypt_type, `+0x3c` XOR key, `+0x254` wide game id), calls `start_local_proxy`, prints `winpid=<GetCurrentProcessId()>` and `process_started=1`, waits for stdin EOF, then `stop_local_proxy`.
- `abi.rs` recognizes `local_proxy.dll` 5265 (`3970274c...89830`) as start-verified; `wine.rs` adds `process_grant` (`newbe:<node>.<port>:x:<user>:<password>:<session_id>` plus game id and `node_session.xor_key`), parses `winpid=` from `compat.out`, and `start_process` launches `compat.exe local_proxy process_live`.
- `hostd` adds `process` helper command and `ProcessLease`: creates `/sys/fs/cgroup/uu-linux-hybrid-proc-<id>`, moves the target PID into it, adds nftables `socket cgroupv2 level 1` output redirect for TCP (excluding 127/8), and runs a shim that reads `SO_ORIGINAL_DST`, sends the 22-byte local_proxy header with the compat Win32 PID, and relays bytes. Stop/EOF/signal removes the nft table, moves PIDs back and removes the cgroup; lease records record `kind=process` so `cleanup` handles crashes.
- Isolated netns fixture (`process_lease_redirects_target_cgroup_in_isolated_netns`) uses the user-delegated cgroup, moves a child process into the lease cgroup, proves its connection to `198.51.100.9:26005` is redirected to the mock shim while the parent process's connection is not, and verifies cgroup removal on stop.
- `controld` adds `ProcessSession`/`Session` and branches on `RouteGrant.process` (node type `proxy`/`socks5`); `RouteGrant.process` is set by `route_grant`; `games.rs` accepts `target_pid` and optional start `mode` (`route`/`process`) to choose a matching candidate, exposes `GET /api/processes` (same-user processes with name/command) and server-side node sorting (`sort=default|rtt|load|process`). `GamePage.vue` replaces the fixed PID field with an 加速模式 chooser; connecting in process mode opens a PID modal with manual PID input plus a searchable process picker, and node rows label `proxy`/`socks5` as 进程模式 with sorting controls.
- Prior notes claiming 6-byte target header, auth frame, or node-routed latency measurements were invalid: those runs sent garbage PID bytes, matched no ACL entry, and connected directly.

## Repo state

Worktree `/home/yoshi/workspace/uu-linux-hybrid-pm`, branch `feat/process-mode`, base `aff377f`. Workspace Rust tests, isolated process steering fixture, Vite build and live GUI checks pass. Live GUI verified through Tern browser: process-mode labels and sorting, mode chooser, PID modal and searchable process list (found running Minecraft Java PID 2167).

Live node verification on 2026-12-20 with authorized node `112.65.219.195:2121` (session `xor_key` length 1): a local relay captured 142 bytes from local_proxy toward the node and 13680 bytes returning from the node, and local_proxy returned the Velocity `1.7.2-26.3` Minecraft status response. The Minecraft client enter-server check and installed-service deployment of this fix remain pending.
