// Starting other programs, which the native viewer needs and Rattle's library has not.
#include <CommonCrypto/CommonDigest.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

// `words` holds `count` NUL-terminated strings: the program, then its arguments.
static char **split(const uint8_t *words, size_t count) {
    char **argv = calloc(count + 1, sizeof *argv);
    if (!argv) return NULL;
    const char *at = (const char *)words;
    for (size_t i = 0; i < count; i++) { argv[i] = (char *)at; at += strlen(at) + 1; }
    return argv;
}

static void close_others(void) {
    int top = getdtablesize();
    for (int file = 3; file < top; file++) close(file);
}

// Starts a program in its own session, with no input and its output appended to `log`. Returns the pid, or -errno.
int32_t av_spawn_detached(const uint8_t *words, size_t count, const char *folder, const char *log) {
    char **argv = split(words, count);
    if (!argv) return -ENOMEM;
    pid_t child = fork();
    if (child == 0) {
        setsid();
        int input = open("/dev/null", O_RDONLY);
        int output = open(log, O_WRONLY | O_APPEND | O_CREAT, 0644);
        if (input < 0 || output < 0 || chdir(folder)) _exit(126);
        dup2(input, 0); dup2(output, 1); dup2(output, 2);
        close_others();
        execvp(argv[0], argv);
        _exit(127);
    }
    int error = errno;
    free(argv);
    return child < 0 ? -error : child;
}

int32_t av_running(int32_t pid) { int status; return waitpid(pid, &status, WNOHANG) == 0; }
void av_terminate(int32_t pid) { int status; if (waitpid(pid, &status, WNOHANG) == 0) { kill(pid, SIGTERM); for (int i = 0; i < 300 && waitpid(pid, &status, WNOHANG) == 0; i++) usleep(10000); } }

// Runs a program to its end: writes `input` to it, keeps its output. Returns its exit status, or -errno.
int32_t av_capture(const uint8_t *words, size_t count, const uint8_t *input, size_t input_size, uint8_t **out, size_t *out_size) {
    char **argv = split(words, count);
    if (!argv) return -ENOMEM;
    int to[2], from[2];
    if (pipe(to)) { free(argv); return -errno; }
    if (pipe(from)) { int error = errno; close(to[0]); close(to[1]); free(argv); return -error; }
    for (int i = 0; i < 2; i++) { fcntl(to[i], F_SETFD, FD_CLOEXEC); fcntl(from[i], F_SETFD, FD_CLOEXEC); }
    posix_spawn_file_actions_t actions;
    posix_spawn_file_actions_init(&actions);
    posix_spawn_file_actions_adddup2(&actions, to[0], 0);
    posix_spawn_file_actions_adddup2(&actions, from[1], 1);
    pid_t child;
    int error = posix_spawnp(&child, argv[0], &actions, NULL, argv, environ);
    posix_spawn_file_actions_destroy(&actions);
    free(argv);
    close(to[0]); close(from[1]);
    if (error) { close(to[1]); close(from[0]); return -error; }
    signal(SIGPIPE, SIG_IGN);
    size_t sent = 0, got = 0, room = 0;
    uint8_t *data = NULL;
    int writer = to[1];
    fcntl(writer, F_SETFL, O_NONBLOCK);
    if (!input_size) { close(writer); writer = -1; }
    for (;;) {
        struct pollfd files[2] = {{from[0], POLLIN, 0}, {writer, POLLOUT, 0}};
        if (poll(files, 2, -1) < 0) { if (errno == EINTR) continue; break; }
        if (writer >= 0 && files[1].revents) {
            ssize_t n = write(writer, input + sent, input_size - sent);
            if (n > 0) sent += (size_t)n;
            if (sent == input_size || (n < 0 && errno != EAGAIN)) { close(writer); writer = -1; }
        }
        if (files[0].revents) {
            if (got == room) { room = room ? room * 2 : 65536; uint8_t *more = realloc(data, room); if (!more) break; data = more; }
            ssize_t n = read(from[0], data + got, room - got);
            if (n <= 0) break;
            got += (size_t)n;
        }
    }
    if (writer >= 0) close(writer);
    close(from[0]);
    int status = 0;
    while (waitpid(child, &status, 0) < 0 && errno == EINTR) {}
    *out = data; *out_size = got;
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}
void av_free(uint8_t *data) { free(data); }

// The system's SHA-256, for pages of many megabytes.
void av_sha256(const uint8_t *data, size_t size, uint8_t *digest) { CC_SHA256(data, (CC_LONG)size, digest); }

// Base64 of the embedded models. `out` has room for 4 * ((size + 2) / 3) bytes.
void av_base64(const uint8_t *data, size_t size, uint8_t *out) {
    static const char table[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (size_t i = 0; i < size; i += 3) {
        size_t left = size - i;
        uint32_t n = (uint32_t)data[i] << 16 | (left > 1 ? (uint32_t)data[i + 1] << 8 : 0) | (left > 2 ? data[i + 2] : 0);
        *out++ = table[n >> 18];
        *out++ = table[n >> 12 & 63];
        *out++ = left > 1 ? table[n >> 6 & 63] : '=';
        *out++ = left > 2 ? table[n & 63] : '=';
    }
}

// Strict base64 with padding, of `size` characters. Returns the number of bytes, or -1.
int64_t av_unbase64(const uint8_t *text, size_t size, uint8_t *out) {
    if (size % 4) return -1;
    size_t pad = size && text[size - 1] == '=' ? (text[size - 2] == '=' ? 2 : 1) : 0;
    uint32_t bits = 0, count = 0;
    uint8_t *at = out;
    for (size_t i = 0; i < size - pad; i++) {
        uint8_t c = text[i];
        uint32_t value = c >= 'A' && c <= 'Z' ? c - 'A' : c >= 'a' && c <= 'z' ? c - 'a' + 26 : c >= '0' && c <= '9' ? c - '0' + 52 : c == '+' ? 62 : c == '/' ? 63 : 64;
        if (value == 64) return -1;
        bits = bits << 6 | value;
        count += 6;
        if (count >= 8) { count -= 8; *at++ = (uint8_t)(bits >> count); }
    }
    return at - out;
}
