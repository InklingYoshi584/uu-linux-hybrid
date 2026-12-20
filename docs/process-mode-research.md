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

## G2 local protocol (partial)

TCP listener expects a framed packet:

```
byte 0: 0x13
bytes 1-2: big-endian uint16 = 1 + payload_len
byte 3: packet type (0 = plaintext payload, 1/2 = parse/decrypt with channel key path)
bytes 4..: payload
```

For type 0 payload is parsed directly as JSON. The parser requires an object with `result` (int/bool check; `result == 0` passes) and optionally `encrypt_key` (string). Log strings:
- `[tcp] read from remote, tproxy tcp auth succeed, raw_body = %s`
- `[tcp] read from remote, protobuf parse fail, len = %d`
After auth success local_proxy expects protobuf request/data (destination address is not in the auth JSON). Full protobuf schema and post-auth framing are not yet reversed.

Probe observation: sending type 0 `{"result":0}` keeps the connection open (no immediate close); type 1 `{"result":1}` offloads and closes.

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

## G2 post-auth frame (partial)

The embedded `proxy.proto` descriptor is:

```
message ProxyPacket {
  required int32 Command = 1;
  optional int32 Reserve = 2;
  optional bytes Body = 3;
}
```

After auth success, non-tproxy branch reads `[uint32 big-endian length N][Protobuf ProxyPacket of N bytes]`; parse length must match; `Command` must equal `9` (TcpSyn); body is parsed as JSON (keys include `result`; further fields not yet extracted).

Live probe with an authorized proxy node (`newbe:<node>.<port>:x:<username>:<password>:1`): field 2 must be non-empty (empty field returns `-3`). After type-0 auth `{"result":0}` and `ProxyPacket(Command=9, Body={"result":0})`, local_proxy attempted an outbound TCP connect from Wine to the authorized node IP; under WARP or in the probe run it remained SYN-SENT.

Root cause of the port-0 SYN: the node **netask port** is read from `PROCESS` config offset `0x328` (`[local-proxy-init] netask_port = %u`), not from `proxy_info`; setting `config+0x328 = grant.netask_port` (1112) makes local_proxy establish a TCP connection to `<node>:1112`. The `proxy_info` session_id must be the real `grant.node_session.id` obtained via `connect_node_control` (for tun2proxy this is the same login path). With both set, the netask socket reaches `ESTAB`; the main node link has not yet been established, so the next step is the netask login/TcpSyn handling.

ws2detour.dll builds its TcpSyn-style JSON body with keys `session_id`, `need_responce` (=1), `dst_ip`, `dst_port` (xrefs near `0x1000c900` in ws2detour.dll); that JSON is for the node/tproxy request, not the local_proxy client protocol. The local_proxy client protocol is:

1. Auth frame `[0x13][uint16 BE = 1+len][type=0][JSON {"result":0}]`.
2. Then raw 6-byte target header `[IPv4 4 bytes][port uint16 BE]`.

Sending the 6-byte target header for `154.16.170.32:26005` caused local_proxy to open the tunnel over netask (`112.65.219.195:1112`, already `ESTAB`); a subsequent Minecraft handshake/status request returned the Velocity server response (`{"version":{"protocol":47,"name":"Velocity 1.7.2-26.3"},...}`) through local_proxy. A 4-byte length + protobuf frame is not accepted in this mode; those bytes are interpreted as the 6-byte target header. Earlier `0.0.0.84:2057` / `0.0.0.164:2057` SYN attempts were the length+Command bytes being misinterpreted as IP/port.

## Repo state

Worktree `/home/yoshi/workspace/uu-linux-hybrid-pm`, branch `feat/process-mode`, base `aff377f`. `routing_node` accepts `proxy`/`socks5` nodes with a unit test; engine lifecycle and Linux process steering are still pending.
