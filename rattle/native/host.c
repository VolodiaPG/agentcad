// The few things the native agentcad needs from C: loading the geometry library, replacing the process, locks, hashing.
#include <CommonCrypto/CommonDigest.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <unistd.h>

typedef int32_t (*kernel_call_t)(const uint8_t *, size_t, const uint8_t *, size_t, uint8_t **, size_t *);
typedef void (*kernel_free_t)(uint8_t *);
static kernel_call_t kernel_call;
static kernel_free_t kernel_free;

// Loads the geometry library once. Commands that never call this don't pay for OpenCascade.
int32_t ac_kernel_open(const char *path, uint8_t *error, size_t room) {
    if (kernel_call) return 0;
    void *library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (library) {
        kernel_free = (kernel_free_t)dlsym(library, "agentcad_kernel_free");
        kernel_call = (kernel_call_t)dlsym(library, "agentcad_kernel_call");
        if (kernel_call && kernel_free) return 0;
        kernel_call = NULL;
    }
    const char *why = dlerror();
    strlcpy((char *)error, why ? why : "unknown error", room);
    return 1;
}

int32_t ac_kernel_call(const uint8_t *name, size_t name_size, const uint8_t *in, size_t in_size, uint8_t **out, size_t *out_size) {
    return kernel_call ? kernel_call(name, name_size, in, in_size, out, out_size) : -1;
}
void ac_kernel_free(uint8_t *data) { if (kernel_free) kernel_free(data); }

// Replaces this process. `words` holds NUL-terminated strings, one after the other. Returns errno.
int32_t ac_exec(const char *program, const uint8_t *words, size_t count) {
    char **argv = calloc(count + 1, sizeof *argv);
    if (!argv) return ENOMEM;
    const char *at = (const char *)words;
    for (size_t i = 0; i < count; i++) { argv[i] = (char *)at; at += strlen(at) + 1; }
    execv(program, argv);
    int error = errno;
    free(argv);
    return error;
}

// Opens and locks a file (created if needed). Returns the descriptor, or -errno.
int32_t ac_lock(const char *path, int32_t wait) {
    int file = open(path, O_RDWR | O_CREAT | O_CLOEXEC, 0666);
    if (file < 0) return -errno;
    int result;
    do result = flock(file, LOCK_EX | (wait ? 0 : LOCK_NB)); while (result && errno == EINTR);
    if (result) { int error = errno; close(file); return -error; }
    return file;
}
void ac_unlock(int32_t file) { if (file >= 0) close(file); }

// SHA-256. CC_LONG has 32 bits, so long data goes in pieces.
void ac_sha256(const uint8_t *data, size_t size, uint8_t *digest) {
    CC_SHA256_CTX state;
    CC_SHA256_Init(&state);
    while (size) {
        CC_LONG piece = size > 1u << 30 ? 1u << 30 : (CC_LONG)size;
        CC_SHA256_Update(&state, data, piece);
        data += piece;
        size -= piece;
    }
    CC_SHA256_Final(digest, &state);
}

int32_t ac_isatty(int32_t file) { return isatty(file); }
