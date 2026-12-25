/* scripts/test-capi.ts pauses the app twice: this refuses the first pause and closes the app in the
   second, from another thread. */
#define _DEFAULT_SOURCE
#include "skathi.h"

#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#define wait_a_moment() Sleep(20)
#else
#include <unistd.h>
#define wait_a_moment() usleep(20000)
#endif
#ifdef __APPLE__
#include <pthread.h>
#endif

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); exit(1); } } while (0)

typedef struct {
    atomic_int asked, resumed, closed;
} pauses;

static skathi_slice text(const char *s) {
    return (skathi_slice){(const uint8_t *)s, strlen(s)};
}

static void check(skathi_result result, int status) {
    if (result.message.len) fprintf(stderr, "%.*s\n", (int)result.message.len, (const char *)result.message.data);
    CHECK(result.status == status);
    skathi_result_free(result);
}

static void check_call(pauses *seen, skathi_slice context) {
    CHECK(context.len == 4 && !memcmp(context.data, "main", 4));
    CHECK(!seen->closed);
#ifdef __APPLE__
    CHECK(pthread_main_np());
#endif
}

static int32_t SKATHI_CALL pause_asked(void *user, skathi_slice context) {
    pauses *seen = user;
    check_call(seen, context);
    CHECK(!seen->resumed);
    return ++seen->asked == 1;
}

static void SKATHI_CALL pause_over(void *user, skathi_slice context) {
    pauses *seen = user;
    check_call(seen, context);
    CHECK(seen->asked == 2);
    seen->resumed++;
}

static void SKATHI_CALL lifecycle(void *user, const skathi_handle *handle) {
    pauses *seen = user;
    check(skathi_wait_ready(handle), SKATHI_OK);
    while (seen->asked < 2) wait_a_moment();
    for (int i = 0; i < 10; i++) wait_a_moment();
    CHECK(!seen->resumed);
    CHECK(skathi_show(handle));
    skathi_close(handle);
    check(skathi_wait(handle), SKATHI_OK);
    seen->closed = 1;
    CHECK(seen->asked == 2 && seen->resumed == 1);
    puts("C debugger host returned");
    fflush(stdout);
}

int main(void) {
    static pauses seen;
    skathi_debugger debugger = {.resume = pause_over, .user = &seen};
    skathi_setting allow = {.kind = SKATHI_DEBUGGER, .extra = &debugger, .count = 1};
    skathi_options options = {.settings = &allow, .setting_count = 1, .flags = SKATHI_NO_ACTIVATE};
    CHECK(skathi_has_feature(text("debugger")));
#ifdef __APPLE__
    check(skathi_run_on_main_thread(&options, lifecycle, &seen), SKATHI_INVALID_ARGUMENT);
    debugger.pause = pause_asked;
    check(skathi_run_on_main_thread(&options, lifecycle, &seen), SKATHI_OK);
#else
    skathi_handle *handle = NULL;
    check(skathi_start(&options, &handle), SKATHI_INVALID_ARGUMENT);
    debugger.pause = pause_asked;
    check(skathi_start(&options, &handle), SKATHI_OK);
    lifecycle(&seen, handle);
    skathi_release(handle);
#endif
    return 0;
}
