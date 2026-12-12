#include "skathi.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef __APPLE__
#include <pthread.h>
#endif

_Static_assert(sizeof(skathi_value) == 24 && offsetof(skathi_value, as) == 8, "value layout");
_Static_assert(sizeof(skathi_field) == 40, "field layout");
_Static_assert(sizeof(skathi_module) == 64 && sizeof(skathi_function) == 40, "module layout");
_Static_assert(sizeof(skathi_task) == 48 && offsetof(skathi_task, start) == 24, "task layout");
_Static_assert(sizeof(skathi_call) == 48 && offsetof(skathi_call, isolate_id) == 24, "call layout");

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); exit(1); } } while (0)
#define TEXT(literal) ((skathi_slice){(const uint8_t *)(literal), sizeof(literal) - 1})

static void check(skathi_result result, int status, const char *reason) {
    if (result.message.len) {
        fprintf(stderr, "%.*s\n", (int)result.message.len, (const char *)result.message.data);
    }
    CHECK(result.status == status);
    if (reason) {
        size_t len = strlen(reason);
        size_t i = 0;
        while (i + len <= result.message.len && memcmp(result.message.data + i, reason, len)) i++;
        CHECK(i + len <= result.message.len);
    }
    skathi_result_free(result);
}

static int registration;

static void SKATHI_CALL echo(void *user, const skathi_call *call, skathi_reply *reply) {
    CHECK(user == &registration && call->caller == SKATHI_APP);
    CHECK(call->arg_count <= 1);
    if (call->arg_count) skathi_return(reply, call->args);
}

static void SKATHI_CALL identity(void *user, const skathi_call *call, skathi_reply *reply) {
    CHECK(!user && !call->arg_count);
    skathi_field fields[] = {
        {TEXT("id"), {.kind = SKATHI_INTEGER, .as.integer = (int64_t)call->isolate_id}},
        {TEXT("name"), {.kind = SKATHI_STRING, .as.string = call->isolate_name}},
        {TEXT("app"), {.kind = SKATHI_BOOL, .as.boolean = call->caller == SKATHI_APP}},
    };
    skathi_value record = {.kind = SKATHI_RECORD, .as.record = {fields, 3}};
    skathi_return(reply, &record);
    memset(fields, 0, sizeof(fields));
}

static void SKATHI_CALL fail(void *user, const skathi_call *call, skathi_reply *reply) {
    CHECK(!user && call->arg_count == 1);
    skathi_throw(reply, TEXT("ошибка\0native"), call->args);
}

static void SKATHI_CALL invalid(void *user, const skathi_call *call, skathi_reply *reply) {
    CHECK(!user && !call->arg_count);
    skathi_value number = {.kind = SKATHI_INTEGER, .as.integer = INT64_MAX};
    skathi_return(reply, &number);
}

static skathi_task_id replies[2];
static skathi_task_id abandoned[2];
static int cancellations[2];

static int32_t SKATHI_CALL later(void *user, const skathi_call *call, skathi_task_id id) {
    CHECK(user == &registration && call->caller == SKATHI_APP && id);
    CHECK(call->arg_count == 1 && call->args->kind == SKATHI_NUMBER);
    double index = call->args->as.number;
    CHECK(index == 0 || index == 1);
    replies[(size_t)index] = id;
    return 0;
}

static int32_t SKATHI_CALL pending(void *user, const skathi_call *call, skathi_task_id id) {
    CHECK(user == &registration && !call->arg_count && id);
    CHECK(call->caller <= SKATHI_ISOLATE && !abandoned[call->caller]);
    abandoned[call->caller] = id;
    return 0;
}

static void SKATHI_CALL revoked(void *user, skathi_task_id id) {
    CHECK(user == &registration);
    size_t index = id == abandoned[SKATHI_APP] ? SKATHI_APP : SKATHI_ISOLATE;
    CHECK(id == abandoned[index]);
    CHECK(++cancellations[index] == 1);
    check(skathi_task_cancel(id), SKATHI_CLOSED, "closed");
}

static int32_t SKATHI_CALL immediate(void *user, const skathi_call *call, skathi_task_id id) {
    CHECK(!user && call->arg_count == 1 && id);
    check(skathi_task_resolve(id, call->args), SKATHI_OK, NULL);
    check(skathi_task_reject(id, TEXT("duplicate"), NULL), SKATHI_CLOSED, "closed");
    return 0;
}

static int32_t SKATHI_CALL unsuccessful(void *user, const skathi_call *call, skathi_task_id id) {
    CHECK(!user && call->arg_count <= 1);
    if (!call->arg_count) return 1;
    if (call->args->kind == SKATHI_NULL) {
        check(skathi_task_cancel(id), SKATHI_OK, NULL);
    } else {
        skathi_value invalid = {.kind = SKATHI_STRING, .as.string = TEXT("\xff")};
        check(skathi_task_resolve(id, &invalid), SKATHI_INVALID_ARGUMENT, "UTF-8");
        check(skathi_task_cancel(id), SKATHI_CLOSED, "closed");
    }
    return 0;
}

static void reject(skathi_options *options, const char *reason) {
#ifdef __APPLE__
    check(skathi_run_on_main_thread(options, NULL, NULL), SKATHI_INVALID_ARGUMENT, reason);
#else
    skathi_handle *handle = NULL;
    check(skathi_start(options, &handle), SKATHI_INVALID_ARGUMENT, reason);
    CHECK(!handle);
#endif
}

#ifdef __APPLE__
static void *wrong_thread(void *options) {
    check(skathi_run_on_main_thread(options, NULL, NULL), SKATHI_START_ERROR, "main thread");
    return NULL;
}
#endif

static void SKATHI_CALL started(void *user, const skathi_handle *handle);

int main(int argc, char **argv) {
    skathi_run_isolate_helper_if_requested();
    CHECK(argc == 2);
    check(skathi_host_info(), SKATHI_OK, "\"mode\":\"prod\"");
    skathi_function functions[] = {
        {TEXT("echo"), 1, echo, &registration},
        {TEXT("identity"), 0, identity, NULL},
        {TEXT("fail"), 1, fail, NULL},
        {TEXT("invalid"), 0, invalid, NULL},
    };
    skathi_slice events[] = {TEXT("tick"), TEXT("done")};
    skathi_task tasks[] = {
        {TEXT("later"), 1, later, NULL, &registration},
        {TEXT("pending"), 0, pending, revoked, &registration},
        {TEXT("immediate"), 1, immediate, NULL, NULL},
        {TEXT("unsuccessful"), 1, unsuccessful, NULL, NULL},
    };
    skathi_module module = {TEXT("contract"), functions, 4, events, 2, tasks, 4};
    skathi_options options = {
        .payload_file = {(const uint8_t *)argv[1], strlen(argv[1])},
        .flags = SKATHI_NO_ACTIVATE | SKATHI_HIDDEN,
        .modules = &module, .module_count = 1,
    };
    functions[0].invoke = NULL;
    reject(&options, "invoke");
    functions[0].invoke = echo;
    functions[0].name = TEXT("on");
    reject(&options, "usable export");
    functions[0].name = TEXT("identity");
    reject(&options, "twice");
    functions[0].name = TEXT("echo");
    tasks[0].start = NULL;
    reject(&options, "start callback");
    tasks[0].start = later;
    tasks[0].name = TEXT("echo");
    reject(&options, "twice");
    tasks[0].name = TEXT("later");
    events[1] = TEXT("tick");
    reject(&options, "twice");
    events[1] = TEXT("done");
    module.name = TEXT("skathi:app");
    reject(&options, "bare native module");
    module.name = TEXT("contract");
#ifdef __APPLE__
    pthread_t thread;
    CHECK(!pthread_create(&thread, NULL, wrong_thread, &options));
    CHECK(!pthread_join(thread, NULL));
#endif
    if (!strcmp(argv[1], "--check")) {
        puts("C ABI loaded");
        return 0;
    }
#ifdef __APPLE__
    check(skathi_run_on_main_thread(&options, started, &module), SKATHI_OK, NULL);
    return 1;
#else
    skathi_handle *handle = NULL;
    check(skathi_start(&options, &handle), SKATHI_OK, NULL);
    memset(functions, 0, sizeof(functions));
    memset(tasks, 0, sizeof(tasks));
    memset(events, 0, sizeof(events));
    started(&module, handle);
    skathi_release(handle);
    return 0;
#endif
}

static void SKATHI_CALL started(void *user, const skathi_handle *handle) {
    skathi_module module = *(const skathi_module *)user;
    check(skathi_wait_ready(handle), SKATHI_OK, NULL);
    skathi_value broken = {.kind = SKATHI_ARRAY, .as.array = {NULL, 1}};
    check(skathi_emit_to(handle, module.name, TEXT("tick"), &broken), SKATHI_INVALID_ARGUMENT, "buffer");
    broken.as.array.data = &broken;
    check(skathi_emit_to(handle, module.name, TEXT("tick"), &broken), SKATHI_INVALID_ARGUMENT, "cycles");
    broken = (skathi_value){.kind = SKATHI_STRING, .as.string = TEXT("\xff")};
    check(skathi_emit_to(handle, module.name, TEXT("tick"), &broken), SKATHI_INVALID_ARGUMENT, "UTF-8");
    uint8_t bytes[] = {7, 42};
    skathi_value data = {.kind = SKATHI_BYTES, .as.bytes = {bytes, sizeof(bytes)}};
    CHECK(replies[0] && replies[1] && replies[0] != replies[1]);
    check(skathi_task_resolve(replies[1], &data), SKATHI_OK, NULL);
    check(skathi_task_reject(replies[0], TEXT("ошибка\0native"), &data), SKATHI_OK, NULL);
    check(skathi_task_cancel(replies[1]), SKATHI_CLOSED, "closed");
    check(skathi_emit_to(handle, module.name, TEXT("unknown"), &data), SKATHI_INVALID_ARGUMENT, "unknown");
    check(skathi_emit_to(handle, module.name, TEXT("tick"), &data), SKATHI_OK, NULL);
    bytes[1] = 0;
    check(skathi_emit_to(handle, module.name, TEXT("tick"), &data), SKATHI_OK, NULL);
    check(skathi_emit_to(handle, module.name, TEXT("done"), &data), SKATHI_OK, NULL);
    skathi_result result = skathi_wait(handle);
    CHECK(result.exit_code == 42);
    check(result, SKATHI_OK, NULL);
    CHECK(cancellations[SKATHI_APP] == 1 && cancellations[SKATHI_ISOLATE] == 1);
    check(skathi_task_resolve(abandoned[SKATHI_APP], &data), SKATHI_CLOSED, "closed");
    check(skathi_emit_to(handle, module.name, TEXT("tick"), &data), SKATHI_CLOSED, "closed");
    puts("C modules returned");
}
