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
    SKATHI_PANIC = 7,
    SKATHI_CLOSED = 8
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

typedef struct skathi_value skathi_value;
typedef struct skathi_field skathi_field;
typedef struct skathi_reply skathi_reply;

enum {
    SKATHI_MISSING = 0,
    SKATHI_NULL = 1,
    SKATHI_BOOL = 2,
    SKATHI_NUMBER = 3,
    SKATHI_STRING = 4,
    SKATHI_BYTES = 5,
    SKATHI_ARRAY = 6,
    SKATHI_RECORD = 7,
    SKATHI_INTEGER = 8
};

/* JS numbers arrive as doubles. Both numeric kinds require finite values in
   [-(2^53-1), 2^53-1]. Use strings for larger integers. INTEGER is output only.
   Strings and keys can contain NUL. Unshared buffers and views become bytes,
   returned as Uint8Array. Records contain enumerable own string properties. */
struct skathi_value {
    uint32_t kind;
    union {
        int32_t boolean;
        double number;
        int64_t integer;
        skathi_slice string;
        skathi_slice bytes;
        struct { const skathi_value *data; size_t len; } array;
        struct { const skathi_field *data; size_t len; } record;
    } as;
};

struct skathi_field {
    skathi_slice key;
    skathi_value value;
};

enum { SKATHI_APP = 0, SKATHI_ISOLATE = 1 };

/* arg_count is the actual JS argument count. An omitted trailing argument is
   outside it. Explicit undefined is MISSING, distinct from NULL. Within JS
   records undefined is omitted, within arrays it becomes NULL. */
typedef struct skathi_call {
    const skathi_value *args;
    size_t arg_count;
    uint32_t caller;
    uint64_t isolate_id;
    skathi_slice isolate_name;
} skathi_call;

/* The call, its entire value tree and reply are borrowed on the UI thread
   until the callback returns. Never unwind across the ABI or block the UI. */
typedef void (SKATHI_CALL *skathi_invoke_fn)(void *user, const skathi_call *call, skathi_reply *reply);

/* Complete at most once, on the callback thread. Values are copied immediately.
   No reply or a top-level MISSING result returns undefined. Invalid output
   throws TypeError. throw creates Error(message) with optional error.data. */
SKATHI_API void SKATHI_CALL skathi_return(skathi_reply *reply, const skathi_value *value);
SKATHI_API void SKATHI_CALL skathi_throw(skathi_reply *reply, skathi_slice message, const skathi_value *data);

typedef struct skathi_function {
    skathi_slice name;
    uint32_t arity;
    skathi_invoke_fn invoke;
    void *user;
} skathi_function;

typedef uint64_t skathi_task_id;

/* JS receives a Promise. Start runs on the UI thread and must not block.
   Copy any arguments needed after it returns, including bytes. No JS buffer
   remains on loan. Return zero to accept or nonzero to reject a failed start. */
typedef int32_t (SKATHI_CALL *skathi_task_fn)(void *user, const skathi_call *call, skathi_task_id id);
/* Optional. The UI thread revokes unanswered tasks on reload, isolate exit
   or shutdown, then calls cancel once per revoked ID. Never wait here. */
typedef void (SKATHI_CALL *skathi_cancel_fn)(void *user, skathi_task_id id);

typedef struct skathi_task {
    skathi_slice name;
    uint32_t arity;
    skathi_task_fn start;
    skathi_cancel_fn cancel;
    void *user;
} skathi_task;

/* Answer once from any thread, including during start. Inputs are copied.
   Invalid output consumes the ID, returns SKATHI_INVALID_ARGUMENT and rejects
   with TypeError. A duplicate or late reply returns SKATHI_CLOSED. Explicit
   cancellation rejects with AbortError without calling the host's cancel. */
SKATHI_API skathi_result SKATHI_CALL skathi_task_resolve(skathi_task_id id, const skathi_value *value);
SKATHI_API skathi_result SKATHI_CALL skathi_task_reject(skathi_task_id id, skathi_slice message,
                                                       const skathi_value *data);
SKATHI_API skathi_result SKATHI_CALL skathi_task_cancel(skathi_task_id id);

/* Supply the bare name for native:<name>. Keep callbacks and users alive until
   clean shutdown, or for the process lifetime after an unclean exit or early
   handle release. The setup release callback does not own module users. */
typedef struct skathi_module {
    skathi_slice name;
    const skathi_function *functions;
    size_t function_count;
    const skathi_slice *events;
    size_t event_count;
    const skathi_task *tasks;
    size_t task_count;
} skathi_module;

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
    const skathi_module *modules;
    size_t module_count;
} skathi_options;

/* Return the engine's --sk-host-info JSON in message without starting the UI. */
SKATHI_API skathi_result SKATHI_CALL skathi_host_info(void);

/* Set one payload in production. For the dev engine set SK_DIST and leave
   both payloads empty. Zero-initialize options. Inputs are copied during
   start. data_dir must be absolute. Desktop launch uses the process command line.
   If set, release(user) runs once on the calling or UI thread after setup or
   when it is discarded, even on failure. Start may succeed once per process. */
SKATHI_API skathi_result SKATHI_CALL skathi_start(const skathi_options *options, skathi_handle **out);

#ifdef __APPLE__
/* Use this instead of start on macOS, from the process main thread. The optional
   callback runs on a lifecycle thread and may wait for readiness and shutdown.
   The handle is borrowed until the callback returns. On success the process
   exits with the app's code after both shutdown and the callback complete.
   Only a startup error returns to the caller. */
typedef void (SKATHI_CALL *skathi_started_fn)(void *user, const skathi_handle *handle);
SKATHI_API skathi_result SKATHI_CALL skathi_run_on_main_thread(const skathi_options *options,
                                                              skathi_started_fn started, void *user);
#endif

/* Handle operations are thread-safe. Wait off the UI thread. A successful wait
   means clean shutdown. Both clean and unclean exits include a summary and code. */
SKATHI_API skathi_result SKATHI_CALL skathi_wait_ready(const skathi_handle *handle);
SKATHI_API skathi_result SKATHI_CALL skathi_wait(const skathi_handle *handle);
/* Queue a declared event from any thread. All inputs are copied during this call. */
SKATHI_API skathi_result SKATHI_CALL skathi_emit_to(const skathi_handle *handle, skathi_slice module,
                                                   skathi_slice event, const skathi_value *data);
/* Show returns 1 when accepted, 0 during shutdown. Close is asynchronous. */
SKATHI_API int32_t SKATHI_CALL skathi_show(const skathi_handle *handle);
SKATHI_API void SKATHI_CALL skathi_close(const skathi_handle *handle);
/* Release after the last operation returns. This does not close the app. */
SKATHI_API void SKATHI_CALL skathi_release(skathi_handle *handle);

#ifdef __cplusplus
}
#endif
#endif
