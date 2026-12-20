#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <fcntl.h>
#include <io.h>

typedef int (__cdecl *stop_engine)(void);
typedef int (__cdecl *start_process)(const void *, void *);
typedef int (__cdecl *start_route)(const void *);
typedef void *(__thiscall *construct_config)(void *);
typedef void (__thiscall *destroy_config)(void *);
typedef void *(__thiscall *assign_string)(void *, const char *);
typedef void *(__thiscall *append_wide)(void *, const wchar_t *, size_t);
typedef void *(__cdecl *open_capture)(const char *, int, int, int, void *, char *);
typedef int (__cdecl *next_capture)(void *, const uint32_t **, const uint8_t **);
typedef void (__cdecl *close_capture)(void *);

/* Verified x86 layouts: route 5256/5263, process 5256 fixture and 5265 live. */
_Static_assert(sizeof(void *) == 4 && sizeof(wchar_t) == 2, "Windows x86 ABI required");
enum {
    ROUTE_SIZE = 0x4f0, PROCESS_SIZE = 0x600, ERROR_SIZE = 0x18,
    ROUTE_TAG = 0x8630,
    RVA_CONSTRUCT = 0xcaf20,
    RVA_DESTROY = 0xcba20,
    RVA_ASSIGN = 0x4f9d0,
    RVA_APPEND = 0x1bd30,
    IAT_INIT_ADDRESS = 0x2880b4,
    IAT_DELETE_ADDRESS = 0x2880c4,
    IAT_CREATE_ADDRESS = 0x2880d0,
    IAT_LOG = 0x2880f0,
    IAT_SEND_PACKET = 0x288800,
};

/* Validate each field's alignment and extent at compile time. */
#define FIELD(name, offset, width, size) \
    _Static_assert((offset) + (width) <= (size), #name " outside object"); \
    enum { name = (offset) }
#define WORD(name, offset, width, size) \
    _Static_assert((offset) % 4 == 0, #name " unaligned"); \
    FIELD(name, offset, width, size)

/* Only the process fixture values read before empty proxy_info is rejected.
   Designated initializers keep the offsets and defaults together. */
static const uint32_t process_defaults[PROCESS_SIZE / 4] = {
    [0x014 / 4] = 15, [0x1e4 / 4] = 2126,
    [0x1e8 / 4] = 0x200000, [0x1ec / 4] = 0x400000,
    [0x1f0 / 4] = 1, [0x1f4 / 4] = 2126, [0x268 / 4] = 7,
};
static uint32_t process_sentinels[4][12];

static void init_process_containers(uint32_t *config) {
    static const unsigned offsets[] = { 0x2b8, 0x2e8, 0x32c, 0x374 };
    for (unsigned i = 0; i < ARRAYSIZE(offsets); ++i) {
        memset(process_sentinels[i], 0, sizeof(process_sentinels[i]));
        process_sentinels[i][0] = process_sentinels[i][1] = process_sentinels[i][2] =
            (uint32_t)(uintptr_t)process_sentinels[i];
        process_sentinels[i][3] = 0x00000101;
        config[offsets[i] / 4] = (uint32_t)(uintptr_t)process_sentinels[i];
        config[offsets[i] / 4 + 1] = 0;
    }
}

static void set_process_wstring(unsigned char *slot, const char *text, int length) {
    int wide_length = MultiByteToWideChar(CP_UTF8, 0, text, length, NULL, 0);
    if (wide_length <= 0) return;
    wchar_t *copy = (wchar_t *)calloc((size_t)wide_length + 1, sizeof(wchar_t));
    if (copy == NULL) return;
    MultiByteToWideChar(CP_UTF8, 0, text, length, copy, wide_length);
    memset(slot, 0, 24);
    *(wchar_t **)slot = copy;
    *(uint32_t *)(slot + 16) = (uint32_t)wide_length;
    *(uint32_t *)(slot + 20) = (uint32_t)wide_length;
}

static void set_process_string(unsigned char *slot, const char *text) {
    size_t length = strlen(text);
    memset(slot, 0, 24);
    if (length <= 15) {
        memcpy(slot, text, length);
        *(uint32_t *)(slot + 16) = (uint32_t)length;
        *(uint32_t *)(slot + 20) = 15;
    } else {
        char *copy = (char *)malloc(length + 1);
        if (copy != NULL) memcpy(copy, text, length + 1);
        *(char **)slot = copy;
        *(uint32_t *)(slot + 16) = (uint32_t)length;
        *(uint32_t *)(slot + 20) = (uint32_t)length;
    }
}

static BOOL read_process_grant(uint32_t *config) {
    uint16_t length;
    _setmode(_fileno(stdin), _O_BINARY);
    if (fread(&length, sizeof(length), 1, stdin) != 1 || length == 0 || length > 4096) return FALSE;
    char info[4097];
    if (fread(info, 1, length, stdin) != length || memchr(info, 0, length) != NULL) return FALSE;
    info[length] = 0;
    uint16_t netask;
    if (fread(&netask, sizeof(netask), 1, stdin) != 1 || netask == 0) return FALSE;
    uint16_t game_length;
    char game[4097];
    if (fread(&game_length, sizeof(game_length), 1, stdin) != 1 || game_length > 4096 ||
        fread(game, 1, game_length, stdin) != game_length) return FALSE;
    uint16_t xor_length;
    char xor_key[4097];
    if (fread(&xor_length, sizeof(xor_length), 1, stdin) != 1 || xor_length > 4096 ||
        fread(xor_key, 1, xor_length, stdin) != xor_length) return FALSE;
    if (memchr(game, 0, game_length) != NULL || memchr(xor_key, 0, xor_length) != NULL) return FALSE;
    game[game_length] = 0;
    xor_key[xor_length] = 0;
    set_process_string((unsigned char *)config, info);
    if (*(char **)config == NULL) return FALSE;
    config[0x328 / 4] = netask;
    config[0x2d8 / 4] = netask;
    config[0x38 / 4] = xor_length != 0 ? 1 : 0;
    set_process_string((unsigned char *)config + 0x3c, xor_key);
    set_process_wstring((unsigned char *)config + 0x254, game, game_length);
    /* local_proxy routes a PID through the node only when its process name is in
       the ACL; the hostd shim identifies this process so the header PID matches. */
    set_process_string((unsigned char *)config + 0x154, "compat.exe");
    return TRUE;
}
WORD(ERROR_CAPACITY, 0x14, 4, ERROR_SIZE);

WORD(ROUTE_NODE, 0x04, 24, ROUTE_SIZE);
WORD(ROUTE_PORT, 0x34, 4, ROUTE_SIZE);
WORD(ROUTE_SESSION_ID, 0x70, 4, ROUTE_SIZE);
WORD(ROUTE_DOMAIN_HOOK, 0x74, 4, ROUTE_SIZE);
WORD(ROUTE_SNI_HOSTS, 0x12c, 24, ROUTE_SIZE);
WORD(ROUTE_SNI_IP, 0x144, 24, ROUTE_SIZE);
WORD(ROUTE_SNI_PORTS, 0x15c, 12, ROUTE_SIZE);
WORD(ROUTE_NETASK_PORT, 0x168, 4, ROUTE_SIZE);
WORD(ROUTE_RESOLVE_HOSTS, 0x16c, 24, ROUTE_SIZE);
WORD(ROUTE_DISABLE_HOSTS, 0x184, 24, ROUTE_SIZE);
WORD(ROUTE_ACL, 0x1b4, 24, ROUTE_SIZE);
WORD(ROUTE_TUN_PORT, 0x1e4, 4, ROUTE_SIZE);
WORD(ROUTE_SESSION_KEY, 0x244, 24, ROUTE_SIZE);
FIELD(ROUTE_UDP_OVER_TCP, 0x2cf, 1, ROUTE_SIZE);
WORD(ROUTE_BRIDGE_PATH, 0x2d0, 24, ROUTE_SIZE);
WORD(ROUTE_BRIDGE_LENGTH, 0x2e0, 4, ROUTE_SIZE);
WORD(ROUTE_BRIDGE_ENABLED, 0x2e8, 4, ROUTE_SIZE);
WORD(ROUTE_UDP_EXTENSION, 0x2ec, 4, ROUTE_SIZE);
FIELD(ROUTE_DNS_FLAGS, 0x330, 4, ROUTE_SIZE);
WORD(ROUTE_USERNAME, 0x338, 24, ROUTE_SIZE);
WORD(ROUTE_PASSWORD, 0x350, 24, ROUTE_SIZE);
WORD(ROUTE_GAME, 0x368, 24, ROUTE_SIZE);
FIELD(ROUTE_SESSION_FLAGS, 0x418, 3, ROUTE_SIZE);
WORD(ROUTE_STATISTICS, 0x45c, 4, ROUTE_SIZE);
#undef WORD
#undef FIELD

static const struct {
    DWORD rva;
    const char *name;
} capture_imports[] = {
    { 0x2887d4, "pcap_compile" },
    { 0x2887d8, "pcap_freealldevs" },
    { 0x2887e4, "pcap_setnonblock" },
    { 0x2887e8, "pcap_getevent" },
    { 0x2887ec, "pcap_findalldevs_ex" },
    { 0x2887f0, "pcap_close" },
    { 0x2887f8, "pcap_open" },
    { 0x28880c, "pcap_next_ex" },
    { 0x288810, "pcap_setfilter" },
};

static void __cdecl discard_fixture_statistics(const void *session, const void *sent,
    const void *received) {
    (void)session;
    (void)sent;
    (void)received;
}

static BOOL replace_import(HMODULE engine, HMODULE adapter, DWORD rva, const char *replacement) {
    FARPROC *entry = (FARPROC *)((uintptr_t)engine + rva);
    FARPROC proc = GetProcAddress(adapter, replacement);
    DWORD protection;
    if (*entry == NULL || proc == NULL ||
        !VirtualProtect(entry, sizeof(*entry), PAGE_READWRITE, &protection))
        return FALSE;
    *entry = proc;
    return VirtualProtect(entry, sizeof(*entry), protection, &protection);
}

static HMODULE prepare_bridge(HMODULE engine, const wchar_t *path, BOOL live) {
    HMODULE adapter = LoadLibraryExW(path, NULL,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (adapter == NULL) return NULL;
    if (!replace_import(engine, adapter, IAT_INIT_ADDRESS, "UUInitializeUnicastIpAddressEntry") ||
        !replace_import(engine, adapter, IAT_DELETE_ADDRESS, "UUDeleteUnicastIpAddressEntry") ||
        !replace_import(engine, adapter, IAT_CREATE_ADDRESS, "UUCreateUnicastIpAddressEntry") ||
        (live && !replace_import(engine, adapter, IAT_LOG, "UURouteLog"))) return NULL;
    return adapter;
}

static BOOL prepare_dns_capture(HMODULE engine, HMODULE adapter) {
    HMODULE capture = LoadLibraryExW(L"wpcap.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (capture == NULL) return FALSE;
    for (unsigned i = 0; i < ARRAYSIZE(capture_imports); ++i) {
        if (!replace_import(engine, capture, capture_imports[i].rva, capture_imports[i].name)) return FALSE;
    }
    return replace_import(engine, adapter, IAT_SEND_PACKET, "UUSendCapturePacket");
}

static BOOL read_start_grant(uint32_t *config, assign_string assign) {
    uint16_t ports[2];
    _setmode(_fileno(stdin), _O_BINARY);
    if (fread(ports, sizeof(ports[0]), ARRAYSIZE(ports), stdin) != ARRAYSIZE(ports) ||
        ports[0] == 0 || ports[1] == 0) return FALSE;
    config[ROUTE_PORT / 4] = ports[0];
    config[ROUTE_NETASK_PORT / 4] = ports[1];
    if (fread(&config[ROUTE_SNI_PORTS / 4], sizeof(uint32_t), 3, stdin) != 3) return FALSE;
    int dns_mask = fgetc(stdin);
    if (dns_mask != UINT8_MAX) {
        if (dns_mask < 0 || dns_mask > 0x0f) return FALSE;
        for (unsigned bit = 0; bit < 4; ++bit)
            ((BYTE *)config)[ROUTE_DNS_FLAGS + bit] = (dns_mask >> bit) & 1;
    }
    uint32_t session_id;
    BYTE session_options[6];
    if (fread(&session_id, sizeof(session_id), 1, stdin) != 1 ||
        fread(session_options, 1, sizeof(session_options), stdin) != sizeof(session_options)) return FALSE;
    for (size_t i = 0; i < ARRAYSIZE(session_options); ++i) {
        if ((i != 1 && session_options[i] > 1) ||
            (session_id == 0 && session_options[i] != 0)) return FALSE;
    }
    config[ROUTE_SESSION_ID / 4] = session_id;
    config[ROUTE_DOMAIN_HOOK / 4] = session_options[0];
    config[ROUTE_UDP_EXTENSION / 4] = session_options[1];
    ((BYTE *)config)[ROUTE_UDP_OVER_TCP] = session_options[2];
    memcpy((BYTE *)config + ROUTE_SESSION_FLAGS, session_options + 3, 3); /* 5256 at 0x8916e7–0x891775. */
    const unsigned offsets[] = { ROUTE_NODE, ROUTE_USERNAME, ROUTE_PASSWORD, ROUTE_GAME };
    char text[2049];
    for (unsigned i = 0; i < ARRAYSIZE(offsets); ++i) {
        uint16_t size;
        if (fread(&size, sizeof(size), 1, stdin) != 1 || size == 0 || size >= sizeof(text) ||
            fread(text, 1, size, stdin) != size || memchr(text, 0, size) != NULL) {
            SecureZeroMemory(text, sizeof(text));
            return FALSE;
        }
        text[size] = 0;
        assign(&config[offsets[i] / 4], text);
    }
    SecureZeroMemory(text, sizeof(text));
    const unsigned rule_offsets[] = {
        ROUTE_SNI_HOSTS, ROUTE_SNI_IP, ROUTE_RESOLVE_HOSTS, ROUTE_DISABLE_HOSTS, ROUTE_ACL
    };
    for (unsigned i = 0; i < ARRAYSIZE(rule_offsets); ++i) {
        uint16_t size;
        if (fread(&size, sizeof(size), 1, stdin) != 1 || size > 32768) return FALSE;
        char *rules = calloc((size_t)size + 1, 1);
        if (rules == NULL) return FALSE;
        BOOL ok = fread(rules, 1, size, stdin) == size && memchr(rules, 0, size) == NULL;
        if (ok) assign(&config[rule_offsets[i] / 4], rules);
        free(rules);
        if (!ok) return FALSE;
    }
    uint16_t key_size;
    if (fread(&key_size, sizeof(key_size), 1, stdin) != 1 || key_size >= sizeof(text) ||
        (key_size != 0 && session_id == 0)) return FALSE;
    BOOL key_ok = fread(text, 1, key_size, stdin) == key_size && memchr(text, 0, key_size) == NULL;
    if (key_ok && key_size != 0) {
        text[key_size] = 0;
        assign(&config[ROUTE_SESSION_KEY / 4], text);
    }
    SecureZeroMemory(text, sizeof(text));
    if (!key_ok) return FALSE;
    return TRUE;
}

/* Rust checks the DLL hash and isolates the transport before calling with a grant. */
static BOOL run_engine(HMODULE engine, BOOL local, FARPROC address, stop_engine stop,
    const wchar_t *bridge_path, HMODULE adapter, BOOL live, BOOL process_live) {
    int result;
    int stopped;
    if (local) {
        union { FARPROC proc; start_process typed; } start = { .proc = address };
        uint32_t config[PROCESS_SIZE / 4];
        memcpy(config, process_defaults, sizeof(config));
        init_process_containers(config);
        if (process_live && !read_process_grant(config)) {
            printf("grant_error=1\n");
            return FALSE;
        }
        uint32_t error[ERROR_SIZE / 4] = { [ERROR_CAPACITY / 4] = 15 };
        result = start.typed(config, error);
        if (process_live && result >= 0) {
            printf("winpid=%lu\n", (unsigned long)GetCurrentProcessId());
            printf("process_started=1\n");
            fflush(stdout);
            (void)fgetc(stdin);
        }
        stopped = stop();
    } else {
        union { FARPROC proc; start_route typed; } start = { .proc = address };
        const uintptr_t base = (uintptr_t)engine;
        const construct_config construct = (construct_config)(base + RVA_CONSTRUCT);
        const destroy_config destroy = (destroy_config)(base + RVA_DESTROY);
        const assign_string assign = (assign_string)(base + RVA_ASSIGN);
        uint32_t config[ROUTE_SIZE / 4] = {0};
        construct(config);
        if ((config[0] & 0xffff) != ROUTE_TAG) {
            destroy(config);
            return FALSE;
        }
        if (live) {
            if (!read_start_grant(config, assign)) {
                destroy(config);
                return FALSE;
            }
        } else {
            assign(&config[ROUTE_NODE / 4], "127.0.0.1");
            config[ROUTE_PORT / 4] = 42000;
        }
        if (bridge_path != NULL) {
            const append_wide append = (append_wide)(base + RVA_APPEND);
            append(&config[ROUTE_BRIDGE_PATH / 4], bridge_path, wcslen(bridge_path));
            if (config[ROUTE_BRIDGE_LENGTH / 4] != wcslen(bridge_path)) {
                destroy(config);
                return FALSE;
            }
            config[ROUTE_BRIDGE_ENABLED / 4] = 1;
            const char *port = getenv("UU_TUN_PORT");
            if (port == NULL) {
                destroy(config);
                return FALSE;
            }
            config[ROUTE_TUN_PORT / 4] = strtoul(port, NULL, 10);
            config[ROUTE_STATISTICS / 4] = (uint32_t)(uintptr_t)discard_fixture_statistics;
        }
        result = start.typed(config);
        if (bridge_path != NULL && result == 0) {
            if (live) {
                typedef BOOL (WINAPI *notify)(void);
                union { FARPROC proc; notify typed; } ready = {
                    .proc = GetProcAddress(adapter, "UURouteReady"),
                };
                if (ready.proc == NULL || !ready.typed()) {
                    stop();
                    destroy(config);
                    return FALSE;
                }
                int command;
                while ((command = fgetc(stdin)) == '0' || command == '1') {
                    union { FARPROC proc; void (__cdecl *typed)(void); } update = {
                        .proc = GetProcAddress(engine, command == '1' ?
                            "tun2proxy_domain_hook_up" : "tun2proxy_domain_hook_down"),
                    };
                    if (update.proc == NULL) {
                        stop();
                        destroy(config);
                        return FALSE;
                    }
                    update.typed();
                    puts(command == '1' ? "domain_hook=enabled" : "domain_hook=disabled");
                    fflush(stdout);
                }
            } else {
                (void)fgetc(stdin);
            }
        }
        stopped = stop();
        destroy(config);
    }
    printf("start_result=%d\nstop_result=%d\n", result, stopped);
    if (process_live) return result >= 0 && stopped == 0;
    return !local || (result == -3 && stopped == -1);
}

static BOOL verify_capture(void) {
    HMODULE capture = GetModuleHandleW(L"uu_fp.dll");
    if (capture == NULL) {
        return FALSE;
    }
    union { FARPROC proc; open_capture typed; } open = {
        .proc = GetProcAddress(capture, "uufp_open"),
    };
    union { FARPROC proc; next_capture typed; } next = {
        .proc = GetProcAddress(capture, "uufp_n_e"),
    };
    union { FARPROC proc; close_capture typed; } close = {
        .proc = GetProcAddress(capture, "uufp_close"),
    };
    if (open.proc == NULL || next.proc == NULL || close.proc == NULL) {
        return FALSE;
    }

    /* PCAP v2.4, Ethernet link type, one 60-byte synthetic frame. */
    static const uint8_t header[] = {
        0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0xff, 0xff, 0, 0, 1, 0, 0, 0,
        1, 0, 0, 0, 0, 0, 0, 0, 60, 0, 0, 0, 60, 0, 0, 0,
    };
    static const uint8_t frame[60] = {
        2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 0x88, 0xb5, 0x55, 0x55,
    };
    FILE *file = fopen("fixture.pcap", "wb");
    if (file == NULL) {
        return FALSE;
    }
    BOOL wrote = fwrite(header, 1, sizeof(header), file) == sizeof(header) &&
        fwrite(frame, 1, sizeof(frame), file) == sizeof(frame);
    if (fclose(file) != 0 || !wrote) {
        return FALSE;
    }

    char error[1024] = {0};
    void *handle = open.typed("file://fixture.pcap", 65535, 0, 100, NULL, error);
    if (handle == NULL) {
        return FALSE;
    }
    const uint32_t *packet = NULL;
    const uint8_t *payload = NULL;
    BOOL read = next.typed(handle, &packet, &payload) == 1 &&
        packet != NULL && payload != NULL && packet[2] == sizeof(frame) &&
        packet[3] == sizeof(frame) && memcmp(payload, frame, sizeof(frame)) == 0;
    BOOL eof = read && next.typed(handle, &packet, &payload) == -2;
    close.typed(handle);
    return eof;
}

int wmain(int argc, wchar_t **argv) {
    BOOL local = argc >= 2 && wcscmp(argv[1], L"local_proxy") == 0;
    BOOL test_start = argc == 3 && wcscmp(argv[2], L"start_fixture") == 0;
    BOOL test_bridge = argc == 3 && !local && wcscmp(argv[2], L"bridge_fixture") == 0;
    BOOL live_bridge = argc == 3 && !local && wcscmp(argv[2], L"bridge_live") == 0;
    BOOL process_live = argc == 3 && local && wcscmp(argv[2], L"process_live") == 0;
    if ((argc >= 2 && !local && wcscmp(argv[1], L"tun2proxy") != 0) ||
        (argc >= 3 && !test_start && !test_bridge && !live_bridge && !process_live)) {
        return 2;
    }

    wchar_t path[MAX_PATH];
    DWORD length = GetModuleFileNameW(NULL, path, MAX_PATH);
    if (length == 0 || length >= MAX_PATH) {
        return 2;
    }

    wchar_t *filename = wcsrchr(path, L'\\');
    const wchar_t *library = local ? L"local_proxy.dll" : L"tun2proxy.dll";
    size_t library_length = wcslen(library) + 1;
    if (filename == NULL || (size_t)(filename + 1 - path) + library_length > MAX_PATH) {
        return 2;
    }
    memcpy(filename + 1, library, library_length * sizeof(*library));

    HMODULE engine = LoadLibraryExW(path, NULL,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (engine == NULL) {
        printf("load_error=%lu\n", GetLastError());
        return 3;
    }

    FARPROC start = GetProcAddress(engine, local ? "start_local_proxy" : "start_tun2proxy");
    BOOL has_start = start != NULL;
    union { FARPROC proc; stop_engine typed; } stop = {
        .proc = GetProcAddress(engine, local ? "stop_local_proxy" : "stop_tun2proxy"),
    };
    BOOL has_stop = stop.proc != NULL;
    printf("loaded=1\nstart_export=%d\nstop_export=%d\n", has_start, has_stop);
    BOOL cold_stop = has_stop && stop.typed() == -1;
    BOOL capture = verify_capture();
    printf("cold_stop=%d\npcap_read=%d\n", cold_stop, capture);
    HMODULE adapter = NULL;
    const wchar_t *bridge_path = NULL;
    if (test_bridge || live_bridge) {
        const wchar_t bridge_file[] = L"uu-linux-hybrid-wintun.dll";
        if ((size_t)(filename + 1 - path) + ARRAYSIZE(bridge_file) > MAX_PATH) return 2;
        memcpy(filename + 1, bridge_file, sizeof(bridge_file));
        adapter = prepare_bridge(engine, path, live_bridge);
        if (adapter == NULL || (live_bridge && !prepare_dns_capture(engine, adapter))) {
            printf("adapter_setup_failed=%lu\n", GetLastError());
            return 4;
        }
        bridge_path = path;
    }
    BOOL ready = (!test_start && !test_bridge && !live_bridge && !process_live) ||
        (has_start && has_stop && run_engine(engine, local, start, stop.typed, bridge_path, adapter, live_bridge, process_live));
    FreeLibrary(engine);
    if (adapter != NULL) FreeLibrary(adapter);
    return has_start && has_stop && cold_stop && capture && ready ? 0 : 4;
}
