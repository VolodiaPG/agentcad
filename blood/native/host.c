// The few things that the native agentcad needs from C: loading the geometry library, replacing the process, locks,
// and a forked copy of the process. Blood passes a list of bytes as a pointer and a length.
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/wait.h>
#include <unistd.h>

typedef int32_t (*kernel_call_t)(const uint8_t *, size_t, const uint8_t *, size_t, uint8_t **, size_t *);
typedef void (*kernel_free_t)(uint8_t *);
static kernel_call_t kernel_call;
static kernel_free_t kernel_free;

// Loads the geometry library once. Commands that never call this don't pay for OpenCascade.
int32_t ac_kernel_open(const char *path, uint8_t *error, uint64_t room) {
    if (kernel_call) return 0;
    void *library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (library) {
        kernel_free = (kernel_free_t)dlsym(library, "agentcad_kernel_free");
        kernel_call = (kernel_call_t)dlsym(library, "agentcad_kernel_call");
        if (kernel_call && kernel_free) return 0;
        kernel_call = NULL;
    }
    const char *why = dlerror();
    snprintf((char *)error, room, "%s", why ? why : "unknown error");
    return 1;
}

// `answer` becomes the address of the library's answer, which ac_kernel_take copies and frees. 0 if there is none.
int32_t ac_kernel_call(const uint8_t *name, uint64_t name_size, const uint8_t *in, uint64_t in_size, uint64_t *answer, uint64_t *size) {
    uint8_t *out = NULL;
    size_t out_size = 0;
    int32_t status = kernel_call ? kernel_call(name, name_size, in, in_size, &out, &out_size) : -1;
    *answer = (uint64_t)(uintptr_t)out;
    *size = out_size;
    return status;
}

void ac_kernel_take(uint64_t answer, uint8_t *out, uint64_t room) {
    uint8_t *data = (uint8_t *)(uintptr_t)answer;
    if (!data) return;
    memcpy(out, data, room);
    if (kernel_free) kernel_free(data);
}

// Copies and frees an answer that a helper in this folder allocated.
void ac_take(uint64_t answer, uint8_t *out, uint64_t room) {
    uint8_t *data = (uint8_t *)(uintptr_t)answer;
    if (!data) return;
    memcpy(out, data, room);
    free(data);
}

// Replaces this process. `words` holds NUL-terminated strings, one after the other. Returns errno.
int32_t ac_exec(const char *program, const uint8_t *words, uint64_t count) {
    char **argv = calloc(count + 1, sizeof *argv);
    if (!argv) return ENOMEM;
    const char *at = (const char *)words;
    for (uint64_t i = 0; i < count; i++) { argv[i] = (char *)at; at += strlen(at) + 1; }
    execv(program, argv);
    int error = errno;
    free(argv);
    return error;
}

// Opens and locks a file (created if needed). Returns the descriptor, -errno, or INT32_MIN if another process has the lock.
int32_t ac_lock(const char *path, int32_t wait) {
    int file = open(path, O_RDWR | O_CREAT | O_CLOEXEC, 0666);
    if (file < 0) return -errno;
    int result;
    do result = flock(file, LOCK_EX | (wait ? 0 : LOCK_NB)); while (result && errno == EINTR);
    if (result) { int error = errno; close(file); return error == EWOULDBLOCK ? INT32_MIN : -error; }
    return file;
}
void ac_unlock(int32_t file) { if (file >= 0) close(file); }

int32_t ac_readable(const char *path) { return access(path, R_OK) == 0; }
int32_t ac_setenv(const char *name, const char *value) { return setenv(name, value, 1); }

int32_t ac_fork(void) { return fork(); }
// Ends a forked copy without the exit work of the process that it was copied from.
void ac_leave(int32_t status) { _exit(status); }
void ac_kill(int32_t child) {
    int status;
    kill(child, SIGKILL);
    while (waitpid(child, &status, 0) < 0 && errno == EINTR) {}
}
// 1 while the child runs. Then 0, and `result` is its exit status, or the negative number of the signal that ended it.
int32_t ac_running(int32_t child, int32_t *result) {
    int status;
    pid_t ended = waitpid(child, &status, WNOHANG);
    if (ended == 0 || (ended < 0 && errno == EINTR)) return 1;
    *result = ended < 0 ? -1 : WIFEXITED(status) ? WEXITSTATUS(status) : -WTERMSIG(status);
    return 0;
}
