// Unix primitives with pointer/descriptor lifetimes that cannot cross the Blood FFI.
#define _GNU_SOURCE
#include "events.h"
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <sys/un.h>
#include <termios.h>
#include <unistd.h>

static int private_dir(const char *dir) {
    struct stat s;
    return lstat(dir, &s) == 0 && S_ISDIR(s.st_mode) && s.st_uid == geteuid()
           && !(s.st_mode & 0077);
}

int32_t ait_runtime(BUF(path)) {
    STRING(path);
    if (!path_len || path_s[0] != '/') return 0;
    g_autofree char *parent = g_path_get_dirname(path_s);
    if (!private_dir(parent)) return 0;
    if (mkdir(path_s, 0700) && errno != EEXIST) return 0;
    return private_dir(path_s);
}

int32_t ait_save(BUF(path), BUF(data)) {
    STRING(path);
    g_autofree char *parent = g_path_get_dirname(path_s);
    if (!path_len || path_s[0] != '/' || g_mkdir_with_parents(parent, 0700)) return 0;
    return g_file_set_contents_full(path_s, data ? data : "", data_len,
                                    G_FILE_SET_CONTENTS_CONSISTENT, 0600, NULL);
}

uint64_t ait_path(int32_t pid, char *out, size_t size) {
    char name[64];
    if (pid < 0) return 0;
    if (pid == 0) strcpy(name, "/proc/self/exe");
    else snprintf(name, sizeof name, "/proc/%d/cwd", pid);
    ssize_t n = readlink(name, out, size);
    return n > 0 && (size_t)n < size ? (size_t)n : 0;
}

int32_t ait_run(BUF(args), int32_t replace) {
    if (!args_len || args[args_len - 1] || !args[0]) return 0;
    g_autoptr(GPtrArray) words = g_ptr_array_new();
    for (size_t i = 0; i < args_len; i += strlen(args+i)+1)
        g_ptr_array_add(words, (char *)args+i);
    g_ptr_array_add(words, NULL);
    char **argv = (char **)words->pdata;
    if (replace) {
        unsetenv("AIT_SSH_DIRECTORY");
        execvp(argv[0], argv);
        return 0;
    }
    return g_spawn_async(NULL, argv, NULL, G_SPAWN_SEARCH_PATH,
                         NULL, NULL, NULL, NULL);
}

int32_t ait_is_terminal(void) { return isatty(0) && isatty(1); }

uint64_t ait_pid(void) { return (uint64_t)getpid(); }

void ait_close(int32_t fd) { if (fd >= 0) close(fd); }

int32_t ait_nonblock(int32_t fd) {
    int flags = fcntl(fd, F_GETFL);
    return flags >= 0 && !fcntl(fd, F_SETFL, flags | O_NONBLOCK);
}

int32_t ait_fg(int32_t fd) { return tcgetpgrp(fd); }

int32_t ait_start(void) {
    int sv[2];
    if (socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, sv)) return -1;
    const char *args[] = { "/proc/self/exe", "--keeper", NULL };
    int target = 3;
    gboolean ok = g_spawn_async_with_pipes_and_fds(NULL, args, NULL,
        G_SPAWN_STDOUT_TO_DEV_NULL | G_SPAWN_STDERR_TO_DEV_NULL,
        NULL, NULL, -1, -1, -1, &sv[1], &target, 1, NULL, NULL, NULL, NULL, NULL);
    close(sv[1]);
    if (ok) return sv[0];
    close(sv[0]);
    return -1;
}

static int ours(int fd) {
    struct ucred u;
    socklen_t len = sizeof u;
    return !getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &u, &len) && u.uid == geteuid();
}

int32_t ait_inherited(void) {
    int type = 0;
    socklen_t len = sizeof type;
    if (getsockopt(3, SOL_SOCKET, SO_TYPE, &type, &len) || type != SOCK_SEQPACKET || !ours(3))
        return 0;
    if (fcntl(3, F_SETFD, FD_CLOEXEC) < 0 || setsid() < 0) return 0;
    return 1;
}

// The enclosing directory is checked here as well as when created.
int32_t ait_socket(BUF(path), int32_t server) {
    STRING(path);
    struct sockaddr_un addr = { .sun_family = AF_UNIX };
    if (!path_len || path_len >= sizeof addr.sun_path || path_s[0] != '/') return -1;
    g_autofree char *dir = g_path_get_dirname(path_s);
    if (!private_dir(dir)) return -1;
    memcpy(addr.sun_path, path_s, path_len);
    int fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) return -1;
    if (server) {
        if (!bind(fd, (struct sockaddr *)&addr, sizeof addr) && !listen(fd, 4)) return fd;
    } else {
        if (!connect(fd, (struct sockaddr *)&addr, sizeof addr) && ours(fd)) return fd;
    }
    close(fd);
    return -1;
}

void ait_unbind(int32_t fd, BUF(path)) {
    if (fd < 0) return;
    STRING(path);
    unlink(path_s);
    close(fd);
}

int32_t ait_accept(int32_t listener) {
    int fd = accept4(listener, NULL, NULL, SOCK_CLOEXEC | SOCK_NONBLOCK);
    if (fd >= 0 && !ours(fd)) { close(fd); return -1; }
    return fd;
}

// One type byte and one payload. SOCK_SEQPACKET keeps messages atomic.
// 1 = sent, 0 = would block, -1 = peer disappeared.
int32_t ait_send(int32_t fd, uint8_t tag, BUF(data)) {
    struct iovec vec[] = { { &tag, 1 }, { (void *)data, data_len } };
    struct msghdr msg = { .msg_iov = vec, .msg_iovlen = 2 };
    ssize_t n;
    do n = sendmsg(fd, &msg, MSG_DONTWAIT | MSG_NOSIGNAL); while (n < 0 && errno == EINTR);
    if (n < 0 && errno == EAGAIN) return 0;
    return n == (ssize_t)data_len + 1 ? 1 : -1;
}

int32_t ait_recv(int32_t fd, char *data, size_t size) {
    ssize_t n;
    do n = recv(fd, data, size, MSG_DONTWAIT | MSG_TRUNC); while (n < 0 && errno == EINTR);
    if (n < 0 && errno == EAGAIN) return 0;
    return n > 0 && (size_t)n <= size ? (int)n : -1;
}

int32_t ait_poll(int32_t master, int32_t peer, int32_t server, int32_t flags, int32_t ms) {
    // poll() reports HUP even with an empty event mask. Ignore the PTY
    // while a final output packet waits for space on the window socket.
    struct pollfd fds[] = {
        { flags & 3 ? master : -1, (short)((flags & 1 ? POLLIN : 0) | (flags & 2 ? POLLOUT : 0)), 0 },
        { peer, (short)((flags & 4 ? POLLIN : 0) | (flags & 8 ? POLLOUT : 0)), 0 },
        { server, POLLIN, 0 }
    };
    int n;
    do n = poll(fds, 3, ms); while (n < 0 && errno == EINTR);
    if (n <= 0) return n;
    const short in = POLLIN | POLLERR | POLLHUP | POLLNVAL;
    return (fds[0].revents & in ? 1 : 0) | (fds[0].revents & POLLOUT ? 2 : 0)
         | (fds[1].revents & in ? 4 : 0) | (fds[1].revents & POLLOUT ? 8 : 0)
         | (fds[2].revents & in ? 16 : 0);
}

// Keep the pager's input anonymous. In particular no terminal history is
// written to $HOME or a temporary filename that might survive a crash.
int32_t ait_history(BUF(data)) {
    int fd = memfd_create("terminal-history", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (fd < 0) return -1;
    size_t off = 0;
    while (off < data_len) {
        ssize_t n = write(fd, data + off, data_len - off);
        if (n < 0 && errno == EINTR) continue;
        if (n < 1) { close(fd); return -1; }
        off += n;
    }
    if (fcntl(fd, F_ADD_SEALS, F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL) ||
        lseek(fd, 0, SEEK_SET) < 0) { close(fd); return -1; }
    return fd;
}
