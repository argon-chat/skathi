#include "skathi.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

_Static_assert(sizeof(skathi_slice) == 16 && _Alignof(skathi_slice) == 8, "slice layout");
_Static_assert(sizeof(skathi_result) == 24 && offsetof(skathi_result, message) == 8, "result layout");
_Static_assert(offsetof(skathi_options, flags) == 80, "options.flags");
_Static_assert(offsetof(skathi_options, setup) == 88, "options.setup");
_Static_assert(offsetof(skathi_options, modules) == 112, "options.modules");
_Static_assert(offsetof(skathi_options, hooks) == 128, "options.hooks");
_Static_assert(offsetof(skathi_options, settings) == 168, "options.settings");
_Static_assert(sizeof(skathi_options) == 184, "options layout");

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); exit(1); } } while (0)

static skathi_slice text(const char *s) {
    return (skathi_slice){(const uint8_t *)s, strlen(s)};
}

static void check(skathi_result result, int status) {
    if (result.message.len) {
        fprintf(stderr, "%.*s\n", (int)result.message.len, (const char *)result.message.data);
    }
    CHECK(result.status == status);
    CHECK(status == SKATHI_OK || result.message.len != 0);
    skathi_result_free(result);
}

typedef struct {
    int setup;
    int released;
    int fail;
    uintptr_t expired;
} registration;

static int32_t SKATHI_CALL setup(void *user, const skathi_context *context) {
    registration *reg = user;
    CHECK(!reg->released && !reg->setup);
    CHECK(context->storage_dir.len != 0);
    CHECK(context->generation == 1);
    reg->expired = (uintptr_t)context;
    reg->setup++;
    return reg->fail;
}

static void SKATHI_CALL release(void *user) {
    registration *reg = user;
    CHECK(!reg->released);
    reg->released++;
}

static void reject(skathi_options options, int status) {
    registration reg = {0};
    skathi_handle *handle = NULL;
    options.user = &reg;
    check(skathi_start(&options, &handle), status);
    CHECK(!handle && !reg.setup && reg.released == 1);
}

int main(int argc, char **argv) {
    CHECK(argc == 4 && !strcmp(argv[1], "--sk-host-info"));
    const char *mode = argv[2];
    registration reg = {.fail = !strcmp(mode, "fail")};
    skathi_options options = {.setup = setup, .release = release, .user = &reg};
    CHECK(skathi_has_feature(text("fs")) && !skathi_has_feature(text("unknown-feature")));
    reject(options, SKATHI_INVALID_ARGUMENT);
    options.payload_file = text("\xff");
    reject(options, SKATHI_INVALID_ARGUMENT);
    options.payload_file = text(argv[3]);
    skathi_setting feature = {.kind = SKATHI_REQUIRE_FEATURE, .value = text("unknown-feature")};
    options.settings = &feature;
    options.setting_count = 1;
    reject(options, SKATHI_INVALID_ARGUMENT);
    options.settings = NULL;
    options.setting_count = 0;
    options.payload_bytes = text("broken");
    reject(options, SKATHI_INVALID_ARGUMENT);
    options.payload_file = (skathi_slice){0};
    reject(options, SKATHI_PAYLOAD_ERROR);

    int quit = !strcmp(mode, "quit");
    skathi_slice args[] = {text("quit"), text("привет"), text("unrouted")};
    options.args = args;
    options.arg_count = quit ? 3 : 0;
    options.flags = SKATHI_NO_ACTIVATE | SKATHI_HIDDEN;
    uint8_t *buffer = NULL;
    if (quit) {
#ifdef _WIN32
        FILE *file = NULL;
        CHECK(!fopen_s(&file, argv[3], "rb"));
#else
        FILE *file = fopen(argv[3], "rb");
        CHECK(file);
#endif
        CHECK(!fseek(file, 0, SEEK_END));
        long length = ftell(file);
        CHECK(length > 0);
        rewind(file);
        buffer = malloc((size_t)length);
        CHECK(buffer && fread(buffer, 1, (size_t)length, file) == (size_t)length);
        fclose(file);
        options.payload_bytes = (skathi_slice){buffer, (size_t)length};
    } else {
        options.payload_bytes = (skathi_slice){0};
        options.payload_file = text(argv[3]);
    }
    skathi_handle *handle = NULL;
    check(skathi_start(&options, &handle), SKATHI_OK);
    CHECK(handle);
    free(buffer);
    if (!strcmp(mode, "early")) skathi_close(handle);
    check(skathi_wait_ready(handle), reg.fail ? SKATHI_START_ERROR : SKATHI_OK);
    CHECK(reg.setup == 1 && reg.released == 1);
    check(skathi_read_secret((const skathi_context *)reg.expired, text("expired")), SKATHI_INVALID_ARGUMENT);
    if (!strcmp(mode, "close")) {
        CHECK(skathi_show(handle));
        skathi_close(handle);
    }
    skathi_result result = skathi_wait(handle);
    CHECK(result.message.len != 0);
    if (!reg.fail) CHECK(result.exit_code == (quit ? 42 : 0));
    check(result, reg.fail ? SKATHI_UNCLEAN_EXIT : SKATHI_OK);
    CHECK(!skathi_show(handle));
    skathi_release(handle);
    options.payload_bytes = (skathi_slice){0};
    options.payload_file = text(argv[3]);
    reject(options, SKATHI_ALREADY_STARTED);
    puts("C host returned");
    return 0;
}
