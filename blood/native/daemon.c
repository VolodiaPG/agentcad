// The private files of the script daemon (daemon_state.py), and starting it.
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

// What a path has to be, and what is wrong with it. SYSTEM + errno stands for a failed system call.
enum { FOLDER, PID_FILE, SOCKET, STATE };
enum { MISSING = -1, FINE, WRONG_TYPE, WRONG_USER, WRONG_MODE, LINKED, CHANGED, SYSTEM = 1000 };

static int32_t judge(const struct stat *info, int32_t kind) {
    int file = S_ISREG(info->st_mode), socket = S_ISSOCK(info->st_mode);
    int right = kind == FOLDER ? S_ISDIR(info->st_mode) : kind == PID_FILE ? file : kind == SOCKET ? socket : file || socket;
    if (!right) return WRONG_TYPE;
    if (info->st_uid != getuid()) return WRONG_USER;
    if ((info->st_mode & 07777) != (kind == FOLDER ? 0700 : 0600)) return WRONG_MODE;
    return file && info->st_nlink != 1 ? LINKED : FINE;
}

int32_t ac_state_check(const char *path, int32_t kind) {
    struct stat info;
    if (lstat(path, &info)) return errno == ENOENT ? MISSING : SYSTEM + errno;
    return judge(&info, kind);
}

int32_t ac_state_folder(const char *path) { return mkdir(path, 0700) && errno != EEXIST ? SYSTEM + errno : FINE; }

int32_t ac_state_remove(const char *path) { return unlink(path) && errno != ENOENT ? SYSTEM + errno : FINE; }

static int same(const struct stat *a, const struct stat *b) { return a->st_dev == b->st_dev && a->st_ino == b->st_ino; }

// Reads the start of a file that nobody replaced meanwhile. MISSING if there is none.
int32_t ac_state_read(const char *path, uint8_t *out, uint64_t room, uint64_t *size) {
    int file = open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (file < 0) return errno == ENOENT ? MISSING : SYSTEM + errno;
    struct stat info, current;
    int32_t state = fstat(file, &info) ? SYSTEM + errno : FINE;
    if (!state && lstat(path, &current)) state = errno == ENOENT ? MISSING : SYSTEM + errno;
    if (!state && (!info.st_nlink || !same(&info, &current))) state = MISSING;
    if (!state) state = judge(&info, PID_FILE);
    if (!state) state = judge(&current, PID_FILE);
    if (!state) {
        ssize_t got = read(file, out, room);
        if (got < 0) state = SYSTEM + errno;
        else *size = (uint64_t)got;
    }
    close(file);
    return state;
}

// Takes the lock that a daemon holds for its whole life. MISSING if another process has it. Closing the file lets go of
// it, unless a daemon that inherited the file still runs.
int32_t ac_state_lease(const char *path, int32_t *result) {
    int file = open(path, O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (file >= 0) fchmod(file, 0600);
    else if (errno == EEXIST) file = open(path, O_RDWR | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (file < 0) return SYSTEM + errno;
    if (file < 3) {
        int higher = fcntl(file, F_DUPFD_CLOEXEC, 3);
        close(file);
        if (higher < 0) return SYSTEM + errno;
        file = higher;
    }
    struct stat info, leaf;
    int32_t state = fstat(file, &info) ? SYSTEM + errno : judge(&info, PID_FILE);
    if (!state) state = lstat(path, &leaf) ? SYSTEM + errno : same(&info, &leaf) ? FINE : CHANGED;
    if (!state && flock(file, LOCK_EX | LOCK_NB)) state = errno == EWOULDBLOCK ? MISSING : SYSTEM + errno;
    if (state) close(file);
    else *result = file;
    return state;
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

// Connects to a daemon, which gets a second to accept. Returns a descriptor, or -1 if none of this user listens.
int32_t ac_daemon_connect(const char *path) {
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    if (strlen(path) >= sizeof address.sun_path) return -1;
    strcpy(address.sun_path, path);
    int file = socket(AF_UNIX, SOCK_STREAM, 0);
    if (file < 0) return -1;
    struct timeval second = {.tv_sec = 1};
    setsockopt(file, SOL_SOCKET, SO_SNDTIMEO, &second, sizeof second);
    if (connect(file, (struct sockaddr *)&address, sizeof address) || !same_user(file)) { close(file); return -1; }
#ifdef SO_NOSIGPIPE
    int on = 1;
    setsockopt(file, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
    return file;
}

// The process at the other end of a socket, or -1.
int32_t ac_daemon_peer(int32_t file) {
#ifdef __linux__
    struct ucred peer;
    socklen_t size = sizeof peer;
    return getsockopt(file, SOL_SOCKET, SO_PEERCRED, &peer, &size) ? -1 : peer.pid;
#else
    pid_t peer;
    socklen_t size = sizeof peer;
    return getsockopt(file, SOL_LOCAL, LOCAL_PEERPID, &peer, &size) ? -1 : peer;
#endif
}

// True if the process runs. A child of this process that ended is cleaned up here.
int32_t ac_daemon_alive(int32_t pid) {
    int status;
    if (waitpid(pid, &status, WNOHANG) == pid) return 0;
    return kill(pid, 0) == 0;
}

// Asks a process to end (force = 0) or ends it. True if the signal was sent.
int32_t ac_daemon_signal(int32_t pid, int32_t force) { return kill(pid, force ? SIGKILL : SIGTERM) == 0; }

// Starts the daemon in a session of its own. It inherits the lease. Its errors go into the pipe `errors`, which never
// blocks a reader. Returns the pid, or -errno.
int32_t ac_daemon_start(const uint8_t *words, uint64_t count, int32_t lease, int32_t *errors) {
    char **argv = calloc(count + 1, sizeof *argv);
    if (!argv) return -ENOMEM;
    const char *at = (const char *)words;
    for (uint64_t i = 0; i < count; i++) { argv[i] = (char *)at; at += strlen(at) + 1; }
    int ends[2];
    if (pipe(ends)) { int error = errno; free(argv); return -error; }
    int top = getdtablesize();
    pid_t child = fork();
    if (child == 0) {
        setsid();
        int nothing = open("/dev/null", O_RDWR);
        if (nothing < 0) _exit(126);
        dup2(nothing, 0); dup2(nothing, 1); dup2(ends[1], 2);
        if (top > 65536) top = 65536;
        for (int file = 3; file < top; file++) if (file != lease) close(file);
        fcntl(lease, F_SETFD, 0);
        execvp(argv[0], argv);
        _exit(127);
    }
    int error = errno;
    close(ends[1]);
    free(argv);
    if (child < 0) { close(ends[0]); return -error; }
    fcntl(ends[0], F_SETFL, O_NONBLOCK);
    fcntl(ends[0], F_SETFD, FD_CLOEXEC);
    *errors = ends[0];
    return child;
}

// What the pipe holds now.
int64_t ac_daemon_errors(int32_t errors, uint8_t *out, uint64_t room) {
    uint64_t size = 0;
    while (size < room) {
        ssize_t got = read(errors, out + size, room - size);
        if (got < 0 && errno == EINTR) continue;
        if (got <= 0) break;
        size += (uint64_t)got;
    }
    return (int64_t)size;
}
