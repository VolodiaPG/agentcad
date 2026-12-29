// HTTPS with the system's libcurl, plus the few file operations that account state and downloads need.
// The library is loaded on first use, so commands that stay offline don't pay for it.
#include <arpa/inet.h>
#include <curl/curl.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/file.h>
#include <sys/random.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

static struct {
    CURLcode (*global_init)(long);
    CURL *(*easy_init)(void);
    CURLcode (*easy_setopt)(CURL *, CURLoption, ...);
    CURLcode (*easy_getinfo)(CURL *, CURLINFO, ...);
    void (*easy_cleanup)(CURL *);
    CURLM *(*multi_init)(void);
    CURLMcode (*multi_add)(CURLM *, CURL *);
    CURLMcode (*multi_remove)(CURLM *, CURL *);
    CURLMcode (*multi_perform)(CURLM *, int *);
    CURLMcode (*multi_poll)(CURLM *, struct curl_waitfd *, unsigned, int, int *);
    CURLMsg *(*multi_info)(CURLM *, int *);
    CURLMcode (*multi_cleanup)(CURLM *);
    struct curl_slist *(*append)(struct curl_slist *, const char *);
    void (*free_all)(struct curl_slist *);
} curl;
static int loaded;
static pthread_once_t once = PTHREAD_ONCE_INIT;

#ifdef __APPLE__
#define LIBCURL "/usr/lib/libcurl.4.dylib"
#else
#define LIBCURL "libcurl.so.4"
#endif

static void load(void) {
    void *library = dlopen(LIBCURL, RTLD_NOW | RTLD_LOCAL);
    if (!library) return;
#define SYMBOL(field, name) if (!(*(void **)&curl.field = dlsym(library, name))) return
    SYMBOL(global_init, "curl_global_init");
    SYMBOL(easy_init, "curl_easy_init");
    SYMBOL(easy_setopt, "curl_easy_setopt");
    SYMBOL(easy_getinfo, "curl_easy_getinfo");
    SYMBOL(easy_cleanup, "curl_easy_cleanup");
    SYMBOL(multi_init, "curl_multi_init");
    SYMBOL(multi_add, "curl_multi_add_handle");
    SYMBOL(multi_remove, "curl_multi_remove_handle");
    SYMBOL(multi_perform, "curl_multi_perform");
    SYMBOL(multi_poll, "curl_multi_poll");
    SYMBOL(multi_info, "curl_multi_info_read");
    SYMBOL(multi_cleanup, "curl_multi_cleanup");
    SYMBOL(append, "curl_slist_append");
    SYMBOL(free_all, "curl_slist_free_all");
#undef SYMBOL
    loaded = curl.global_init(CURL_GLOBAL_DEFAULT) == CURLE_OK;
}

typedef struct { uint8_t *data; size_t size, room, taken; } buffer;
typedef struct {
    CURL *easy;
    CURLM *multi;
    struct curl_slist *headers;
    uint8_t *body;
    buffer head, data;
    int head_done, done, failed;
    int64_t timeout_ms, last_progress;
    curl_off_t sent, received;
} request;

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static int keep(buffer *b, const char *data, size_t size) {
    if (b->taken == b->size) b->taken = b->size = 0;
    if (b->size + size > b->room) {
        size_t room = (b->size + size) * 2;
        uint8_t *grown = realloc(b->data, room);
        if (!grown) return 0;
        b->data = grown;
        b->room = room;
    }
    memcpy(b->data + b->size, data, size);
    b->size += size;
    return 1;
}

static size_t on_header(char *data, size_t one, size_t count, void *user) {
    request *r = user;
    size_t size = one * count;
    r->last_progress = now_ms();
    // A new status line starts a new set of headers (after "100 Continue").
    if (size >= 5 && !memcmp(data, "HTTP/", 5)) r->head.size = 0;
    if (size == 2 && !memcmp(data, "\r\n", 2)) {
        long status = 0;
        curl.easy_getinfo(r->easy, CURLINFO_RESPONSE_CODE, &status);
        if (status >= 200) r->head_done = 1;
        return size;
    }
    return keep(&r->head, data, size) ? size : 0;
}

static size_t on_body(char *data, size_t one, size_t count, void *user) {
    request *r = user;
    r->head_done = 1;
    r->last_progress = now_ms();
    return keep(&r->data, data, one * count) ? one * count : 0;
}

// A handle is the address of a `request`.
void ac_http_close(uint64_t handle) {
    request *r = (request *)(uintptr_t)handle;
    if (!r) return;
    if (r->multi && r->easy) curl.multi_remove(r->multi, r->easy);
    if (r->easy) curl.easy_cleanup(r->easy);
    if (r->multi) curl.multi_cleanup(r->multi);
    if (r->headers) curl.free_all(r->headers);
    free(r->body);
    free(r->head.data);
    free(r->data.data);
    free(r);
}

// `headers` holds `count` NUL-terminated "Name: value" strings, one after the other.
uint64_t ac_http_open(const char *method, const char *url, const uint8_t *headers, uint64_t count, const uint8_t *body,
                      uint64_t body_size, int32_t has_body, int64_t timeout_ms) {
    pthread_once(&once, load);
    if (!loaded) return 0;
    request *r = calloc(1, sizeof *r);
    if (!r) return 0;
    r->easy = curl.easy_init();
    r->multi = curl.multi_init();
    r->timeout_ms = timeout_ms;
    r->last_progress = now_ms();
    if (!r->easy || !r->multi) { ac_http_close((uint64_t)(uintptr_t)r); return 0; }
    const char *at = (const char *)headers;
    for (size_t i = 0; i < count; i++) {
        r->headers = curl.append(r->headers, at);
        at += strlen(at) + 1;
    }
    r->headers = curl.append(r->headers, "Expect:");
    CURL *e = r->easy;
    curl.easy_setopt(e, CURLOPT_URL, url);
    curl.easy_setopt(e, CURLOPT_PROTOCOLS_STR, "http,https");
    curl.easy_setopt(e, CURLOPT_PATH_AS_IS, 1L);
    curl.easy_setopt(e, CURLOPT_FOLLOWLOCATION, 0L);
    curl.easy_setopt(e, CURLOPT_SSL_VERIFYPEER, 1L);
    curl.easy_setopt(e, CURLOPT_SSL_VERIFYHOST, 2L);
    // HTTPS may use the proxy of the environment, as the Python client does. Plain HTTP is for loopback only,
    // and a proxy would read the credential.
    if (!strncasecmp(url, "http:", 5)) curl.easy_setopt(e, CURLOPT_PROXY, "");
    const char *bundle = getenv("SSL_CERT_FILE"), *folder = getenv("SSL_CERT_DIR");
    if (bundle && *bundle) curl.easy_setopt(e, CURLOPT_CAINFO, bundle);
    else if (folder && *folder) curl.easy_setopt(e, CURLOPT_CAPATH, folder);
    curl.easy_setopt(e, CURLOPT_NOSIGNAL, 1L);
    curl.easy_setopt(e, CURLOPT_ACCEPT_ENCODING, "gzip, deflate");
    curl.easy_setopt(e, CURLOPT_HTTP_VERSION, (long)CURL_HTTP_VERSION_1_1);
    curl.easy_setopt(e, CURLOPT_CONNECTTIMEOUT_MS, (long)(timeout_ms > 0 ? timeout_ms : 1));
    curl.easy_setopt(e, CURLOPT_HEADERFUNCTION, on_header);
    curl.easy_setopt(e, CURLOPT_HEADERDATA, r);
    curl.easy_setopt(e, CURLOPT_WRITEFUNCTION, on_body);
    curl.easy_setopt(e, CURLOPT_WRITEDATA, r);
    if (has_body) {
        r->body = malloc(body_size ? body_size : 1);
        if (!r->body) { ac_http_close((uint64_t)(uintptr_t)r); return 0; }
        memcpy(r->body, body, body_size);
        curl.easy_setopt(e, CURLOPT_POSTFIELDSIZE_LARGE, (curl_off_t)body_size);
        curl.easy_setopt(e, CURLOPT_POSTFIELDS, r->body);
    }
    curl.easy_setopt(e, CURLOPT_CUSTOMREQUEST, method);
    curl.easy_setopt(e, CURLOPT_HTTPHEADER, r->headers);
    if (curl.multi_add(r->multi, e) != CURLM_OK) { ac_http_close((uint64_t)(uintptr_t)r); return 0; }
    return (uint64_t)(uintptr_t)r;
}

// One turn of the transfer. The timeout is for silence, as the Python client's is, not for the whole request.
static void step(request *r) {
    int running = 0;
    if (curl.multi_perform(r->multi, &running) != CURLM_OK) { r->failed = r->done = 1; return; }
    CURLMsg *message;
    int left;
    while ((message = curl.multi_info(r->multi, &left))) {
        if (message->msg == CURLMSG_DONE) {
            r->done = 1;
            r->failed = message->data.result != CURLE_OK;
        }
    }
    if (r->done) return;
    curl_off_t sent = 0, received = 0;
    curl.easy_getinfo(r->easy, CURLINFO_SIZE_UPLOAD_T, &sent);
    curl.easy_getinfo(r->easy, CURLINFO_SIZE_DOWNLOAD_T, &received);
    if (sent != r->sent || received != r->received) {
        r->sent = sent;
        r->received = received;
        r->last_progress = now_ms();
    }
    int64_t rest = r->timeout_ms - (now_ms() - r->last_progress);
    if (rest <= 0) { r->failed = r->done = 1; return; }
    curl.multi_poll(r->multi, NULL, 0, (int)(rest < 200 ? rest : 200), NULL);
}

// Waits for the response's headers. Returns the status, or -1.
int32_t ac_http_status(uint64_t handle) {
    request *r = (request *)(uintptr_t)handle;
    while (!r->head_done && !r->done) step(r);
    long status = 0;
    curl.easy_getinfo(r->easy, CURLINFO_RESPONSE_CODE, &status);
    if ((r->failed && !r->head_done) || status < 100) return -1;
    return (int32_t)status;
}

// The next part of the body: the number of bytes, 0 at the end, -1 if the transfer failed.
int64_t ac_http_read(uint64_t handle, uint8_t *out, uint64_t room) {
    request *r = (request *)(uintptr_t)handle;
    for (;;) {
        size_t have = r->data.size - r->data.taken;
        if (have) {
            if (have > room) have = room;
            memcpy(out, r->data.data + r->data.taken, have);
            r->data.taken += have;
            return (int64_t)have;
        }
        if (r->done) return r->failed ? -1 : 0;
        step(r);
    }
}

// The raw header lines. Returns their size; copies at most `room` bytes.
uint64_t ac_http_headers(uint64_t handle, uint8_t *out, uint64_t room) {
    request *r = (request *)(uintptr_t)handle;
    size_t size = r->head.size;
    memcpy(out, r->head.data, size < room ? size : room);
    return size;
}

void ac_random(uint8_t *out, uint64_t size) {
    while (size) {
        size_t part = size < 256 ? size : 256;  // the most that one call gives
        if (getentropy(out, part)) abort();     // never go on with bytes that somebody can guess
        out += part;
        size -= part;
    }
}

// A new private file with a random name, as `NamedTemporaryFile` makes it. `path` ends in XXXXXXXX.
int32_t ac_temporary(uint8_t *path) {
    static const char letters[] = "abcdefghijklmnopqrstuvwxyz0123456789_";
    size_t size = strlen((char *)path);
    for (int attempt = 0; attempt < 100; attempt++) {
        for (size_t i = size - 8; i < size; i++) {
            uint8_t byte;
            do ac_random(&byte, 1); while (byte >= 222);  // 6 * 37, so that every letter is as likely
            path[i] = (uint8_t)letters[byte % 37];
        }
        int file = open((char *)path, O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
        if (file >= 0) return file;
        if (errno != EEXIST) return -errno;
    }
    return -EEXIST;
}
int32_t ac_write(int32_t file, const uint8_t *data, uint64_t size) {
    while (size) {
        ssize_t wrote = write(file, data, size);
        if (wrote < 0 && errno == EINTR) continue;
        if (wrote <= 0) return -1;
        data += wrote;
        size -= (size_t)wrote;
    }
    return 0;
}
int32_t ac_sync(int32_t file) { return fsync(file) ? -errno : 0; }
void ac_close(int32_t file) { if (file >= 0) close(file); }
// `os.link`: never replaces. Returns errno.
int32_t ac_link(const char *from, const char *to) { return link(from, to) ? errno : 0; }

// Reads account state. Returns the size; -1 missing, -2 not openable, -3 not a private file of this user, -4 read error.
int64_t ac_private_read(const char *path, uint8_t *out, uint64_t room) {
    int file = open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (file < 0) return errno == ENOENT ? -1 : -2;
    struct stat info;
    if (fstat(file, &info)) { close(file); return -4; }
    if (!S_ISREG(info.st_mode) || info.st_uid != getuid() || (info.st_mode & 077) || info.st_size > (off_t)room) {
        close(file);
        return -3;
    }
    size_t size = 0;
    while (size < room) {
        ssize_t got = read(file, out + size, room - size);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0) { close(file); return -4; }
        if (got == 0) break;
        size += (size_t)got;
    }
    close(file);
    return (int64_t)size;
}

// The account lock. Returns the descriptor; -1 not openable, -2 not private, -3 held elsewhere.
int32_t ac_account_lock(const char *path) {
    int file = open(path, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (file < 0) return -1;
    struct stat info;
    if (fstat(file, &info) || !S_ISREG(info.st_mode) || (info.st_mode & 077) || info.st_uid != getuid()) {
        close(file);
        return -2;
    }
    if (flock(file, LOCK_EX | LOCK_NB)) { close(file); return -3; }
    return file;
}

int32_t ac_mkdir_private(const char *path) { return mkdir(path, 0700) ? errno : 0; }
int32_t ac_hostname(uint8_t *out, uint64_t room) { return gethostname((char *)out, room) ? -1 : 0; }
int32_t ac_stdout_is_terminal(void) { return isatty(1); }

// 1 if `host` is an IP address that leads back to this computer, as `ipaddress.ip_address(host).is_loopback` tells.
int32_t ac_loopback(const char *host) {
    struct in_addr four;
    if (inet_pton(AF_INET, host, &four) == 1) return ntohl(four.s_addr) >> 24 == 127;
    char name[INET6_ADDRSTRLEN + 1];
    size_t size = strcspn(host, "%");  // a scope ID says nothing about the address
    if (size >= sizeof name) return 0;
    memcpy(name, host, size);
    name[size] = 0;
    struct in6_addr six;
    if (inet_pton(AF_INET6, name, &six) != 1) return 0;
    return IN6_IS_ADDR_LOOPBACK(&six) || (IN6_IS_ADDR_V4MAPPED(&six) && six.s6_addr[12] == 127);
}
