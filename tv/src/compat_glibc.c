/* webOS 4 has glibc 2.12 and Rust's std expects newer functions. Same solution as
 * punktfunk/client-webos (Apache-2.0), which already runs on webOS 4.5. */
#define _GNU_SOURCE
#include <stdio.h>
#include <sys/syscall.h>
#include <unistd.h>

unsigned long getauxval(unsigned long type) {
    struct { unsigned long type, value; } item;
    unsigned long found = 0;
    FILE *file = fopen("/proc/self/auxv", "rb");
    if (!file) return 0;
    while (fread(&item, sizeof(item), 1, file) == 1 && item.type != 0) {
        if (item.type == type) { found = item.value; break; }
    }
    fclose(file);
    return found;
}

int gettid(void) { return (int) syscall(SYS_gettid); }

int sendmmsg(int sock, void *messages, unsigned int count, int flags) {
    return (int) syscall(SYS_sendmmsg, sock, messages, count, flags);
}
