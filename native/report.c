// Fatal signals can arrive in GTK or inside the runtime allocator. Prepare
// everything in advance. The handler never accesses terminal text, environment
// strings, commands, registers, stack memory from the fault or agent data.
#define _GNU_SOURCE
#include "events.h"
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

static int directory = -1;
static pid_t window_pid;
static char tmp[64], header[192];
static size_t length;
static struct sigaction previous[NSIG];

static void report(int sig, siginfo_t *info, void *context) {
    // All operations on this path must be async-signal-safe.
    if (getpid() == window_pid) {
        int fd = openat(directory, tmp, O_WRONLY | O_CLOEXEC | O_NOFOLLOW | O_EXCL | O_CREAT, 0600);
        if (fd >= 0) {
            const char *why = sig == SIGABRT ? "SIGABRT\n" : sig == SIGSEGV ? "SIGSEGV\n"
                            : sig == SIGBUS ? "SIGBUS\n" : sig == SIGFPE ? "SIGFPE\n" : "SIGILL\n";
            size_t n = strlen(why);
            int ok = write(fd, header, length) == (ssize_t)length && write(fd, why, n) == (ssize_t)n;
            close(fd);
            if (ok && !renameat(directory, tmp, directory, "last-crash.txt")) {
                int marker = openat(directory, "unread", O_WRONLY | O_CLOEXEC | O_NOFOLLOW | O_EXCL | O_CREAT, 0600);
                if (marker >= 0) close(marker);
            } else unlinkat(directory, tmp, 0);
        }
    }
    // Blood has a crash tracer of its own. Preserve its original fault
    // context, its alternate stack, and delivery of the fatal signal.
    if (previous[sig].sa_handler != SIG_DFL) {
        if (previous[sig].sa_flags & SA_SIGINFO) previous[sig].sa_sigaction(sig, info, context);
        else previous[sig].sa_handler(sig);
    }
    raise(sig);
}

// Called once, before the GUI creates additional threads. A marker is
// consumed separately after the window is ready to show the notification.
void ait_report_init(BUF(path), BUF(description)) {
    STRING(path);
    if (!path_len || path_s[0] != '/' || g_mkdir_with_parents(path_s, 0700)) return;
    int fd = open(path_s, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return;
    struct stat s;
    if (fstat(fd, &s) || s.st_uid != geteuid() || (s.st_mode & 0077) ||
        description_len == 0 || description_len > sizeof header) {
        close(fd);
        return;
    }
    directory = fd;
    window_pid = getpid();
    snprintf(tmp, sizeof tmp, ".crash-%ld.tmp", (long)window_pid);
    memcpy(header, description, description_len);
    length = description_len;
    struct sigaction action = { .sa_sigaction = report, .sa_flags = SA_RESETHAND | SA_ONSTACK | SA_SIGINFO };
    const int signals[] = { SIGABRT, SIGSEGV, SIGBUS, SIGILL, SIGFPE };
    for (size_t i = 0; i < sizeof signals / sizeof signals[0]; i++) {
        int sig = signals[i];
        if (sigaction(sig, NULL, &previous[sig]) || previous[sig].sa_handler == SIG_IGN) continue;
        action.sa_mask = previous[sig].sa_mask;
        sigaction(sig, &action, NULL);
    }
}

int32_t ait_report_unread(void) {
    return directory >= 0 && !unlinkat(directory, "unread", 0);
}
