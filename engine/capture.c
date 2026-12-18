// Run only in a fresh network namespace with loopback as its sole interface.
#include <winsock2.h>
#include <windows.h>
#include <string.h>

struct device { struct device *next; char *name; };
struct header { unsigned sec, usec, captured, length; };

int wmain(void) {
    HMODULE module = LoadLibraryExW(L"wpcap.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!module) return 10;
    int (__cdecl *find)(char *, void *, struct device **, char *) =
        (void *)GetProcAddress(module, "pcap_findalldevs_ex");
    void (__cdecl *release)(struct device *) = (void *)GetProcAddress(module, "pcap_freealldevs");
    void *(__cdecl *open_capture)(char *, int, int, int, void *, char *) =
        (void *)GetProcAddress(module, "pcap_open");
    int (__cdecl *next)(void *, struct header **, const unsigned char **) =
        (void *)GetProcAddress(module, "pcap_next_ex");
    void (__cdecl *close_capture)(void *) = (void *)GetProcAddress(module, "pcap_close");
    if (!find || !release || !open_capture || !next || !close_capture) return 11;

    struct device *devices = NULL;
    char error[512] = {0};
    if (find("rpcap://", NULL, &devices, error) || !devices) return 12;
    void *capture = open_capture(devices->name, 65535, 0, 100, NULL, error);
    release(devices);
    if (!capture) {
        BOOL wow64 = FALSE;
        if (IsWow64Process(GetCurrentProcess(), &wow64) && wow64 &&
            strstr(error, "can't allocate oneshot buffer") && strstr(error, "Cannot allocate memory"))
            return 42;
        return 13;
    }

    WSADATA data;
    if (WSAStartup(MAKEWORD(2, 2), &data)) return 14;
    SOCKET sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    struct sockaddr_in dest = { .sin_family = AF_INET, .sin_port = htons(41929) };
    dest.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    const char sample[] = "ulh-fixture-datagram";
    struct header *header;
    const unsigned char *bytes;
    int result = 15;
    if (sendto(sock, sample, sizeof(sample), 0, (void *)&dest, sizeof(dest)) == sizeof(sample)
        && next(capture, &header, &bytes) == 1 && header->captured >= sizeof(sample)
        && !memcmp(bytes + header->captured - sizeof(sample), sample, sizeof(sample)))
        result = 0;
    closesocket(sock);
    WSACleanup();
    close_capture(capture);
    return result;
}
