# Process mode research notes (5265, 2026-12-20)

Status: Implemented in `controld`/`hostd` and live-verified with official `local_proxy.dll` 5265 (sha256 `3970274c...75089830`) under Wine32.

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
u32 BE length, ProxyPacket{command=8, body="{\"channel_id\":...,\"dst_ip\":...,\"dst_port\":...,\"need_responce\":0,\"session_id\":...,\"via_acclink\":0}\n"}
followed by application bytes
```

The JSON body is plaintext. Application bytes are XORed when `PROCESS` config `+0x38` (`encrypt_type`) is 1, using the first byte of the MSVC string at `+0x3c` as the repeating key; `encrypt_type=0` sends plaintext. Node login requests `tcp_proxy_encrypt_on: 1`, and the resulting `RouteNodeSession.xor_key` must be passed to the engine (type 1 when non-empty). A payload encrypted with an incorrect XOR key returns no target response.

## Profile facts (我的世界Java版, 智能匹配)

- nodes: 3000 total; types `proxy` 1148, `tproxy` 1095, `tun2proxy` 758. `proxy` nodes are mode 5 -> `Engine::LocalProxy`.
- `game.tproxy_config`: `{"tcp_whitelist":{"ips":["0.0.0.0/0"],"port_ranges":["10000-25599"],"exclude_ips":[...]},"localproxy_use_pure_grp":1,"localproxy_enable_dual_stack":1,...}`; note target port 26005 is outside 10000-25599.
- `game.proc_name` includes `java.exe;javaw.exe;...`; `game.tproxy=1`, `manual_tproxy=1`, `nf_driver=1`.

## G1 authorization (live account, 我的世界Java版 智能匹配)

`routing_node` accepts `proxy`/`socks5` nodes (tested by `control::tests::route_selection_accepts_process_mode_proxy_nodes`). Real authorization of proxy nodes succeeded; `ProcessSession.finish_process` logs in through `connect_node_control` to fill `node_session` (including the XOR key) and keeps the control connection open. The ACL response contains Java process entries:

- `javaw.exe,blacklist,0.0.0.0/0:80,0.0.0.0/0:443,0.0.0.0/0:53`
- `Minecraft.exe,blacklist,0.0.0.0/0:80,0.0.0.0/0:443,0.0.0.0/0:53`
- `java.exe,blacklist,0.0.0.0/0:80,0.0.0.0/0:443,0.0.0.0/0:53`

Target `154.16.170.32:26005` is not in the Java blacklist, so authorization does not block it.

## Node main-link frame

The embedded `proxy.proto` descriptor is:

```
message ProxyPacket {
  required int32 Command = 1;
  optional int32 Reserve = 2;
  optional bytes Body = 3;
}
```

local_proxy uses `Command=8` with a plaintext JSON body for outbound TCP, and also opens a separate NetAsk connection to `<node>:<netask_port>` (`config+0x328`). The `proxy_info` session_id is `grant.node_session.id` from `connect_node_control`, and `ProcessSession` keeps that control connection alive for the session.

## Implementation (5265)

- `engine/compat.c` live local process mode reads `[u16 LE len][proxy_info][u16 LE netask_port][u16 LE game_len][game][u16 LE xor_len][xor_key]` from stdin, fills the verified 5265 `PROCESS` config (`0x600` bytes, four sentinel containers at `0x2b8/0x2e8/0x32c/0x374`, `0x2d8/0x328` netask, `+0x154 = "compat.exe"` ACL, `+0x38` encrypt_type, `+0x3c` XOR key, `+0x254` wide game id), calls `start_local_proxy`, prints `winpid=<GetCurrentProcessId()>` and `process_started=1`, waits for stdin EOF, then `stop_local_proxy`.
- `abi.rs` recognizes `local_proxy.dll` 5265 (`3970274c...89830`) as start-verified; `wine.rs` adds `process_grant` (`newbe:<node>.<port>:x:<user>:<password>:<session_id>` plus game id and `node_session.xor_key`), parses `winpid=` from `compat.out`, and `start_process` launches `compat.exe local_proxy process_live`.
- `hostd` adds `process` helper command and `ProcessLease`: creates `/sys/fs/cgroup/uu-linux-hybrid-proc-<id>`, moves the target PID and its same-user descendant processes into it, adds nftables `socket cgroupv2 level 1` output redirect for TCP (excluding 127/8), and runs a shim that reads `SO_ORIGINAL_DST`, sends the 22-byte local_proxy header with the compat Win32 PID, and relays bytes. Stop/EOF/signal removes the nft table, moves PIDs back and removes the cgroup; lease records carry `kind=process` so `cleanup` handles crashes.
- Steam Workshop uses both the main `steam` process (content downloads) and its `steamwebhelper` children (Community UI and network service). Selecting the `steam` PID in process mode now takes over the whole process tree, so Workshop downloads and browsing both traverse the node.
- Isolated netns fixture (`process_lease_redirects_target_cgroup_in_isolated_netns`) uses the user-delegated cgroup, moves a target process and its descendant into the lease cgroup, proves the descendant's connection to `198.51.100.9:26005` is redirected to the mock shim while non-target traffic stays direct, and verifies cgroup removal on stop.
- `controld` adds `ProcessSession`/`Session` and branches on `RouteGrant.process` (node type `proxy`/`socks5`); `RouteGrant.process` is set by `route_grant`; `games.rs` accepts `target_pid` and optional start `mode` (`route`/`process`) to choose a matching candidate, exposes `GET /api/processes` (same-user processes with name/command) and server-side node sorting (`sort=default|rtt|load|process`). `GamePage.vue` replaces the fixed PID field with an 加速模式 chooser; connecting in process mode opens a PID modal with manual PID input plus a searchable process picker, and node rows label `proxy`/`socks5` as 进程模式 with sorting controls.
- `ProcessSession::running` sends the 60-second `NodeControl::heartbeat_if_due` heartbeat. Without it the node closes the idle control connection after about five minutes, leaving it in CLOSE-WAIT and dropping every tunnel connection.
- Prior notes claiming 6-byte target header, auth frame, or node-routed latency measurements were invalid: those runs sent garbage PID bytes, matched no ACL entry, and connected directly.

## Repo state

Branch `feat/process-mode`, based on `aff377f`. Workspace Rust tests, isolated process steering fixture, Vite typecheck/build and live GUI checks pass. Live GUI verified through the browser: process-mode labels and sorting, mode chooser, PID modal and searchable process list.

Live node verification on 2026-12-20 with authorized node `112.65.219.195:2121` (session `xor_key` length 1): a local relay captured 142 bytes from local_proxy toward the node and 13680 bytes returning from the node, and local_proxy returned the Velocity `1.7.2-26.3` Minecraft status response. The deployed service was also verified in process mode: the target PID entered `/sys/fs/cgroup/uu-linux-hybrid-proc-*`, `compat.exe local_proxy process_live` and `hostd serve` ran, the target connection returned the Velocity status response, and stop removed the cgroup and session. An interactive Minecraft client enter-server check remains to be confirmed.
