// The client's end of the daemon's Unix socket: ownership checks, one request, length-prefixed frames.
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

enum { LARGEST_FRAME = 64 * 1024 * 1024 };

// daemon_state.py `check_entry`: ours, not a link, and private. 0 if fine, 1 if missing, 2 if unsafe.
static int check(const char *path, mode_t type, mode_t mode) {
    struct stat info;
    if (lstat(path, &info)) return errno == ENOENT ? 1 : 2;
    if ((info.st_mode & S_IFMT) != type || info.st_uid != getuid() || (info.st_mode & 07777) != mode) return 2;
    return 0;
}

// True if the process at the other end of a socket runs as this user.
static int same_user(int file) {
#ifdef __linux__
    struct ucred peer;
    socklen_t size = sizeof peer;
    return !getsockopt(file, SOL_SOCKET, SO_PEERCRED, &peer, &size) && peer.uid == getuid();
#else
    uid_t user;
    gid_t group;
    return !getpeereid(file, &user, &group) && user == getuid();
#endif
}

// A daemon that went away must not end this program with SIGPIPE. macOS has a setting of the socket for that, and Linux
// a flag of each call.
#ifdef SO_NOSIGPIPE
enum { SEND_FLAGS = 0 };
#else
enum { SEND_FLAGS = MSG_NOSIGNAL };
#endif

int32_t ac_user(void) { return (int32_t)getuid(); }

// Connects to the socket. `folder` is its private parent, or empty for a path that the user chose.
// Returns a descriptor, -1 if no daemon listens, or -2 if the path is unsafe.
int32_t ac_worker_open(const char *folder, const char *path) {
    int state = *folder ? check(folder, S_IFDIR, 0700) : 0;
    if (!state) state = check(path, S_IFSOCK, 0600);
    if (state) return -state;
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    if (strlen(path) >= sizeof address.sun_path) return -1;
    strcpy(address.sun_path, path);
    int file = socket(AF_UNIX, SOCK_STREAM, 0);
    if (file < 0) return -1;
    if (connect(file, (struct sockaddr *)&address, sizeof address)) { close(file); return -1; }
    if (!same_user(file)) { close(file); return -2; }
#ifdef SO_NOSIGPIPE
    int on = 1;
    setsockopt(file, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
    return file;
}

void ac_worker_close(int32_t file) { close(file); }

static int64_t now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static int wait_for(int file, short event, int64_t end) {
    for (;;) {
        int64_t left = end - now();
        if (left <= 0) return -1;
        struct pollfd one = {.fd = file, .events = event};
        int ready = poll(&one, 1, (int)left);
        if (ready > 0) return 0;
        if (ready == 0 || errno != EINTR) return -1;
    }
}

// 0 if all of the message went out in time.
int32_t ac_worker_send(int32_t file, const uint8_t *data, uint64_t size, int32_t milliseconds) {
    uint8_t head[4] = {size >> 24, size >> 16, size >> 8, size};
    int64_t end = now() + milliseconds;
    for (int part = 0; part < 2; part++) {
        const uint8_t *at = part ? data : head;
        size_t left = part ? size : 4;
        while (left) {
            if (wait_for(file, POLLOUT, end)) return 1;
            ssize_t sent = send(file, at, left, SEND_FLAGS);
            if (sent < 0 && errno == EINTR) continue;
            if (sent <= 0) return 1;
            at += sent;
            left -= (size_t)sent;
        }
    }
    return 0;
}

static int receive(int file, uint8_t *at, size_t left, int64_t end) {
    while (left) {
        if (wait_for(file, POLLIN, end)) return 1;
        ssize_t got = read(file, at, left);
        if (got < 0 && errno == EINTR) continue;
        if (got <= 0) return 1;
        at += got;
        left -= (size_t)got;
    }
    return 0;
}

// One frame, which has to be complete in time. `answer` becomes its address, for ac_take.
int32_t ac_worker_receive(int32_t file, int32_t milliseconds, uint64_t *answer, uint64_t *size) {
    int64_t end = now() + milliseconds;
    uint8_t head[4];
    if (receive(file, head, 4, end)) return 1;
    *size = (uint64_t)head[0] << 24 | (uint64_t)head[1] << 16 | (uint64_t)head[2] << 8 | head[3];
    if (*size > LARGEST_FRAME) return 1;
    uint8_t *data = malloc(*size + 1);
    if (!data) return 1;
    if (receive(file, data, *size, end)) { free(data); return 1; }
    *answer = (uint64_t)(uintptr_t)data;
    return 0;
}

// Waits until a socket can be read or written. 0 when the time is over.
int32_t ac_socket_wait(int32_t file, int32_t write, int32_t milliseconds) {
    struct pollfd one = {.fd = file, .events = write ? POLLOUT : POLLIN};
    int ready;
    do ready = poll(&one, 1, milliseconds); while (ready < 0 && errno == EINTR);
    return ready > 0;
}
