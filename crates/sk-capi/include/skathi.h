#ifndef SKATHI_H
#define SKATHI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifdef _WIN32
#define SKATHI_API __declspec(dllimport)
#define SKATHI_CALL __cdecl
#else
#define SKATHI_API
#define SKATHI_CALL
#endif

/* Use this header with the engine from the same Skathi release. Keep the DLL
   loaded for the life of the process, including after the application exits. */
typedef struct skathi_handle skathi_handle;

/* Text is UTF-8 without a terminator. A zero length allows a null pointer. */
typedef struct skathi_slice {
    const uint8_t *data;
    size_t len;
} skathi_slice;

enum {
    SKATHI_OK = 0,
    SKATHI_INVALID_ARGUMENT = 1,
    SKATHI_PAYLOAD_ERROR = 2,
    SKATHI_ALREADY_STARTED = 3,
    SKATHI_LAUNCH_EXIT = 4,
    SKATHI_START_ERROR = 5,
    SKATHI_UNCLEAN_EXIT = 6,
    SKATHI_PANIC = 7
};

typedef struct skathi_result {
    int32_t status;
    int32_t exit_code;
    skathi_slice message;
} skathi_result;

/* Free each returned result once, including successful shutdown summaries. */
SKATHI_API void SKATHI_CALL skathi_result_free(skathi_result result);

enum {
    SKATHI_HIDDEN = 1,
    SKATHI_NO_ACTIVATE = 2,
    SKATHI_DESKTOP_LAUNCH = 4,
    SKATHI_ENCRYPT_STORAGE = 8,
    SKATHI_PLAIN_STORAGE = 16
};

typedef struct skathi_context {
    skathi_slice storage_dir;
} skathi_context;

/* Setup runs on the UI thread before app JS. The context expires on return.
   Return zero to continue. Callbacks must not unwind, throw or wait on the UI. */
typedef int32_t (SKATHI_CALL *skathi_setup_fn)(void *user, const skathi_context *context);
typedef void (SKATHI_CALL *skathi_release_fn)(void *user);

typedef struct skathi_options {
    skathi_slice payload_file;
    skathi_slice payload_bytes;
    skathi_slice data_dir;
    skathi_slice inspector_exe;
    const skathi_slice *args;
    size_t arg_count;
    uint32_t flags;
    skathi_setup_fn setup;
    skathi_release_fn release;
    void *user;
} skathi_options;

/* Zero-initialize options and set exactly one payload. Inputs are copied during
   start. data_dir must be absolute. Desktop launch uses the process command line.
   If set, release(user) runs once on the calling or UI thread after setup or
   when it is discarded, even on failure. Start may succeed once per process. */
SKATHI_API skathi_result SKATHI_CALL skathi_start(const skathi_options *options, skathi_handle **out);

/* Handle operations are thread-safe. Wait off the UI thread. A successful wait
   means clean shutdown. Both clean and unclean exits include a summary and code. */
SKATHI_API skathi_result SKATHI_CALL skathi_wait_ready(const skathi_handle *handle);
SKATHI_API skathi_result SKATHI_CALL skathi_wait(const skathi_handle *handle);
/* Show returns 1 when accepted, 0 during shutdown. Close is asynchronous. */
SKATHI_API int32_t SKATHI_CALL skathi_show(const skathi_handle *handle);
SKATHI_API void SKATHI_CALL skathi_close(const skathi_handle *handle);
/* Release after the last operation returns. This does not close the app. */
SKATHI_API void SKATHI_CALL skathi_release(skathi_handle *handle);

#ifdef __cplusplus
}
#endif
#endif
