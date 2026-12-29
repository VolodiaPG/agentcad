// Starting other programs.
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

// `words` holds `count` NUL-terminated strings: the program, then its arguments.
static char **split(const uint8_t *words, uint64_t count) {
    char **argv = calloc(count + 1, sizeof *argv);
    if (!argv) return NULL;
    const char *at = (const char *)words;
    for (uint64_t i = 0; i < count; i++) { argv[i] = (char *)at; at += strlen(at) + 1; }
    return argv;
}

// Starts a program in its own session, with no input and its output appended to `log`. Returns the pid, or -errno.
int32_t ac_spawn_detached(const uint8_t *words, uint64_t count, const char *folder, const char *log) {
    char **argv = split(words, count);
    if (!argv) return -ENOMEM;
    int top = getdtablesize();
    pid_t child = fork();
    if (child == 0) {
        setsid();
        int input = open("/dev/null", O_RDONLY);
        int output = open(log, O_WRONLY | O_APPEND | O_CREAT, 0644);
        if (input < 0 || output < 0 || chdir(folder)) _exit(126);
        dup2(input, 0); dup2(output, 1); dup2(output, 2);
#ifdef __linux__
        // The limit can be a billion in a container.
        if (close_range(3, ~0u, 0))
#endif
            for (int file = 3; file < top; file++) close(file);
        execvp(argv[0], argv);
        _exit(127);
    }
    int error = errno;
    free(argv);
    return child < 0 ? -error : child;
}

int32_t ac_alive(int32_t child) { int status; return waitpid(child, &status, WNOHANG) == 0; }
void ac_terminate(int32_t child) {
    if (!ac_alive(child)) return;
    kill(child, SIGTERM);
    for (int i = 0; i < 300 && ac_alive(child); i++) usleep(10000);
}

typedef struct { uint8_t *data; size_t size, room; } text_t;

// Reads what a pipe has. False at its end.
static int more(int file, text_t *text) {
    if (text->size == text->room) {
        size_t room = text->room ? text->room * 2 : 65536;
        uint8_t *data = realloc(text->data, room);
        if (!data) return 0;
        text->data = data;
        text->room = room;
    }
    ssize_t n = read(file, text->data + text->size, text->room - text->size);
    if (n < 0) return errno == EINTR;
    text->size += (size_t)n;
    return n > 0;
}

// Runs a program in `folder` (or here, if that is empty) with `input` as its standard input. Returns 0 and its exit
// status (or the negative number of the signal that ended it), or errno if it can't start. `answer` and `errors`
// become the addresses of what it wrote, for ac_take. Without `errors`, its standard error is this program's.
int32_t ac_run(const uint8_t *words, uint64_t count, const char *folder, const uint8_t *input, uint64_t input_size, int32_t *status,
               uint64_t *answer, uint64_t *size, uint64_t *errors, uint64_t *errors_size) {
    *answer = *size = 0;
    if (errors) *errors = *errors_size = 0;
    char **argv = split(words, count);
    if (!argv) return ENOMEM;
    int pipes[3][2] = {{-1, -1}, {-1, -1}, {-1, -1}}, error = 0;
    for (int i = 0; i < (errors ? 3 : 2) && !error; i++) {
        if (pipe(pipes[i])) { error = errno; break; }
        fcntl(pipes[i][0], F_SETFD, FD_CLOEXEC);
        fcntl(pipes[i][1], F_SETFD, FD_CLOEXEC);
    }
    pid_t child = 0;
    if (!error) {
        posix_spawn_file_actions_t actions;
        posix_spawn_file_actions_init(&actions);
        posix_spawn_file_actions_adddup2(&actions, pipes[0][0], 0);
        posix_spawn_file_actions_adddup2(&actions, pipes[1][1], 1);
        if (errors) posix_spawn_file_actions_adddup2(&actions, pipes[2][1], 2);
        if (*folder) posix_spawn_file_actions_addchdir_np(&actions, folder);
        error = posix_spawnp(&child, argv[0], &actions, NULL, argv, environ);
        posix_spawn_file_actions_destroy(&actions);
    }
    free(argv);
    close(pipes[0][0]); close(pipes[1][1]); close(pipes[2][1]);
    int writer = pipes[0][1], readers[2] = {pipes[1][0], pipes[2][0]};
    if (error) { close(writer); close(readers[0]); close(readers[1]); return error; }
    signal(SIGPIPE, SIG_IGN);
    fcntl(writer, F_SETFL, O_NONBLOCK);
    size_t sent = 0;
    if (!input_size) { close(writer); writer = -1; }
    text_t texts[2] = {{0}, {0}};
    while (writer >= 0 || readers[0] >= 0 || readers[1] >= 0) {
        struct pollfd files[3] = {{readers[0], POLLIN, 0}, {readers[1], POLLIN, 0}, {writer, POLLOUT, 0}};
        if (poll(files, 3, -1) < 0) { if (errno == EINTR) continue; break; }
        if (files[2].revents) {
            ssize_t n = write(writer, input + sent, input_size - sent);
            if (n > 0) sent += (size_t)n;
            // A program that has stopped reading is not an error here.
            if (sent == input_size || (n < 0 && errno != EAGAIN && errno != EINTR)) { close(writer); writer = -1; }
        }
        for (int i = 0; i < 2; i++) if (files[i].revents && !more(readers[i], &texts[i])) { close(readers[i]); readers[i] = -1; }
    }
    int ended = 0;
    while (waitpid(child, &ended, 0) < 0 && errno == EINTR) {}
    *status = WIFEXITED(ended) ? WEXITSTATUS(ended) : -WTERMSIG(ended);
    *answer = (uint64_t)(uintptr_t)texts[0].data;
    *size = texts[0].size;
    if (errors) { *errors = (uint64_t)(uintptr_t)texts[1].data; *errors_size = texts[1].size; }
    return 0;
}

// ac_run here, for its standard output. Returns the exit status (128 + signal), or -errno if it can't start.
int32_t ac_capture(const uint8_t *words, uint64_t count, const uint8_t *input, uint64_t input_size, uint64_t *answer, uint64_t *size) {
    int32_t status = 0, error = ac_run(words, count, "", input, input_size, &status, answer, size, NULL, NULL);
    return error ? -error : status < 0 ? 128 - status : status;
}
