/* Offline local_proxy fixture. No caller-supplied destinations or credentials.
 * Initialization and framing based on InklingYoshi584's research in PR #1. */
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <stdint.h>
#include <stdio.h>
#include "compat.h"

typedef int (__cdecl *start_process)(const void *, void *);

static struct sockaddr_in loopback(unsigned short port) {
    struct sockaddr_in address = {0};
    address.sin_family = AF_INET;
    address.sin_port = htons(port);
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    return address;
}

static BOOL readable(SOCKET socket) {
    fd_set fds;
    FD_ZERO(&fds);
    FD_SET(socket, &fds);
    struct timeval timeout = {3, 0};
    return select(0, &fds, NULL, NULL, &timeout) == 1;
}

static BOOL matches(SOCKET socket, const char *expected, int length) {
    char data[64];
    int offset = 0;
    while (offset < length && readable(socket)) {
        int count = recv(socket, data, length - offset, 0);
        if (count <= 0 || memcmp(data, expected + offset, count)) return FALSE;
        offset += count;
    }
    return offset == length;
}

static BOOL echo(unsigned short port, int type) {
    const BOOL tcp = type == SOCK_STREAM;
    SOCKET server = socket(AF_INET, type, 0);
    SOCKET client = socket(AF_INET, type, 0);
    SOCKET peer = INVALID_SOCKET;
    struct sockaddr_in target = loopback(0), engine = loopback(port), source;
    int size = sizeof(target);
    BOOL ok = FALSE;
    if (server == INVALID_SOCKET || client == INVALID_SOCKET ||
        bind(server, (SOCKADDR *)&target, size) ||
        getsockname(server, (SOCKADDR *)&target, &size) ||
        (tcp && listen(server, 1)) ||
        connect(client, (SOCKADDR *)&engine, sizeof(engine))) goto done;

    /* Local request: reserved bytes, this Wine process, network-order endpoint. */
    static const char payload[] = "local-echo";
    enum { HEADER = 22, LENGTH = sizeof(payload) - 1 };
    char request[HEADER + LENGTH] = {0};
    uint64_t pid = GetCurrentProcessId();
    memcpy(request + 8, &pid, sizeof(pid));
    memcpy(request + 16, &target.sin_addr, 4);
    memcpy(request + 20, &target.sin_port, 2);
    memcpy(request + HEADER, payload, LENGTH);
    if (send(client, request, sizeof(request), 0) != sizeof(request) || !readable(server)) goto done;
    if (tcp) {
        peer = accept(server, NULL, NULL);
        ok = peer != INVALID_SOCKET && matches(peer, payload, LENGTH) &&
             send(peer, payload, LENGTH, 0) == LENGTH && matches(client, payload, LENGTH);
    } else {
        char buffer[64];
        size = sizeof(source);
        if (recvfrom(server, buffer, sizeof(buffer), 0, (SOCKADDR *)&source, &size) != LENGTH ||
            memcmp(buffer, payload, LENGTH) ||
            sendto(server, payload, LENGTH, 0, (SOCKADDR *)&source, size) != LENGTH ||
            !readable(client)) goto done;
        int n = recv(client, buffer, sizeof(buffer), 0);
        ok = n == 10 + LENGTH && !memcmp(buffer + 4, request + 16, 6) &&
             !memcmp(buffer + 10, payload, LENGTH);
    }
done:
    if (peer != INVALID_SOCKET) closesocket(peer);
    if (client != INVALID_SOCKET) closesocket(client);
    if (server != INVALID_SOCKET) closesocket(server);
    return ok;
}

BOOL check_process(FARPROC address, stop_engine stop) {
    union { FARPROC proc; start_process typed; } start = { .proc = address };
    WSADATA data;
    if (WSAStartup(MAKEWORD(2, 2), &data)) return FALSE;

    /* Verified 5264/5265 x86 fixture. Keep the backing storage and empty tree
       heads alive through stop. No Windows driver, ACL or live session. */
    char info[] = "newbe:127.0.0.1.42000:x:fixture:fixture:1";
    uint32_t config[0x600 / 4] = {
        [0x010 / 4] = sizeof(info) - 1, [0x014 / 4] = sizeof(info) - 1,
        [0x050 / 4] = 15, [0x1e4 / 4] = 2126, [0x1f4 / 4] = 2126,
        [0x1e8 / 4] = 0x200000, [0x1ec / 4] = 0x400000,
        [0x1f0 / 4] = 1, [0x268 / 4] = 7,
        [0x2d8 / 4] = 42001, [0x328 / 4] = 42001,
    };
    config[0] = (uintptr_t)info;
    const unsigned offsets[] = {0x2b8, 0x2e8, 0x32c, 0x374};
    uint32_t heads[ARRAYSIZE(offsets)][12] = {0};
    for (unsigned i = 0; i < ARRAYSIZE(offsets); ++i) {
        uint32_t head = (uintptr_t)heads[i];
        heads[i][0] = heads[i][1] = heads[i][2] = head;
        heads[i][3] = 0x101;
        config[offsets[i] / 4] = head;
    }
    uint32_t error[6] = { [5] = 15 };
    int port = start.typed(config, error);
    BOOL valid = port > 0 && port < UINT16_MAX;
    BOOL tcp = valid && echo(port, SOCK_STREAM);
    BOOL udp = valid && echo(port, SOCK_DGRAM);
    int stopped = stop();
    WSACleanup();
    printf("start_result=%d\ntcp_echo=%d\nudp_echo=%d\nstop_result=%d\n", port, tcp, udp, stopped);
    return tcp && udp && stopped == 0;
}
