// Wine WoW64 can copy packets from high addresses when libpcap declines
// PCAP_MMAP_32BIT. Keep normal initialization for all other callers.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <string.h>

int pcap_init(unsigned options, char *error) {
    if (options == 2) {
        if (error) strcpy(error, "32-bit capture mappings unavailable");
        return -1;
    }
    // Wine may have loaded libpcap with RTLD_LOCAL.
    int (*init)(unsigned, char *) = dlsym(RTLD_NEXT, "pcap_init");
    if (init) return init(options, error);
    void *lib = dlopen("libpcap.so.1", RTLD_NOW | RTLD_NOLOAD);
    if (!lib) return -1;
    init = dlsym(lib, "pcap_init");
    int result = init ? init(options, error) : -1;
    dlclose(lib);
    return result;
}
