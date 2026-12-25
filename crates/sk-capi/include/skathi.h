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
    SKATHI_CLOSED = 8,
    SKATHI_QUEUE_FULL = 9,
    SKATHI_JS_EXCEPTION = 10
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
    uint64_t generation;
} skathi_context;

/* Setup runs on the UI thread before app JS. The context expires on return.
   Return zero to continue. Callbacks must not unwind, throw or wait on the UI. */
typedef int32_t (SKATHI_CALL *skathi_setup_fn)(void *user, const skathi_context *context);
typedef void (SKATHI_CALL *skathi_release_fn)(void *user);

typedef void (SKATHI_CALL *skathi_context_fn)(void *user, const skathi_context *context);

/* UI-thread hooks outlive setup. release owns their user pointer independently
   of the setup registration. Reload receives the new page generation. */
typedef struct skathi_hooks {
    skathi_context_fn frame;
    skathi_context_fn reload;
    skathi_context_fn shutdown;
    skathi_release_fn release;
    void *user;
} skathi_hooks;

/* From any thread, queue work for this generation. The callback runs once,
   with NULL if rejected or discarded. NULL may arrive on the posting thread. */
SKATHI_API skathi_result SKATHI_CALL skathi_dispatch(uint64_t generation, skathi_context_fn work, void *user);

enum {
    SKATHI_COOKIE_SECURE = 1, SKATHI_COOKIE_HTTP_ONLY = 2, SKATHI_COOKIE_EXPIRES = 4,
    SKATHI_SAME_SITE_UNSPECIFIED = 0, SKATHI_SAME_SITE_NONE = 1, SKATHI_SAME_SITE_LAX = 2, SKATHI_SAME_SITE_STRICT = 3
};
typedef struct skathi_cookie {
    skathi_slice url, name, value, domain, path;
    int64_t expires; /* Unix seconds when SKATHI_COOKIE_EXPIRES is set. */
    uint32_t flags, same_site;
} skathi_cookie;

SKATHI_API skathi_result SKATHI_CALL skathi_set_cookie(const skathi_context *context, const skathi_cookie *cookie);
/* read returns UTF-8 in message, NULL data for an absent secret. Free the result once. */
SKATHI_API skathi_result SKATHI_CALL skathi_read_secret(const skathi_context *context, skathi_slice name);
SKATHI_API skathi_result SKATHI_CALL skathi_write_secret(const skathi_context *context, skathi_slice name,
                                                       skathi_slice value);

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
    SKATHI_INTEGER = 8,
    SKATHI_NATIVE_BUFFER = 9,
    SKATHI_HOST_FILE = 10
};

typedef uint64_t skathi_buffer_id;
typedef struct skathi_buffer_view {
    uint8_t *data;
    size_t len;
} skathi_buffer_view;

/* Owned buffers are zeroed. Release once or transfer the ID as a result or
   event. An accepted ID is consumed even if a later field fails validation.
   Release is harmless after transfer. Never transfer an argument's loan. */
SKATHI_API skathi_result SKATHI_CALL skathi_buffer_alloc(size_t len, skathi_buffer_id *out);
SKATHI_API void SKATHI_CALL skathi_buffer_release(skathi_buffer_id id);
/* Lock grants exclusive access until unlock on the same thread. A sync loan
   expires on callback exit. A task loan is detached in JS until settlement.
   Return all locks before completing a call. Never reenter JS while locked. */
SKATHI_API skathi_result SKATHI_CALL skathi_buffer_lock(skathi_buffer_id id, skathi_buffer_view *out);
SKATHI_API void SKATHI_CALL skathi_buffer_unlock(skathi_buffer_id id);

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
        skathi_buffer_id buffer;
        skathi_slice file; /* UTF-8 path of a disk-backed File, input only. */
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

/* Complete at most once, on the callback thread. Owned native buffers move,
   other values are copied immediately.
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
   Copy any arguments needed after it returns, including ordinary bytes.
   Retain only the ID of a NATIVE_BUFFER loan until resolve, reject or cancel.
   Return zero to accept or nonzero to reject a failed start. */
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

/* Answer once from any thread, including during start. Native buffers transfer,
   other inputs are copied. Outstanding locks delay settlement until unlock.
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

/* Call first in main to enable process isolates. Helper mode exits here.
   Granted native module calls are routed to the original host process. */
SKATHI_API void SKATHI_CALL skathi_run_isolate_helper_if_requested(void);

/* Route a leading --devtools launch on the process main thread. */
SKATHI_API void SKATHI_CALL skathi_run_inspector(void);

enum {
    SKATHI_INSTANCE_ID = 1, SKATHI_DESKTOP_ID, SKATHI_BACKDROP, SKATHI_TEXT_RENDERING,
    SKATHI_EXACT_FEEDBACK, SKATHI_APP_MENU, SKATHI_METAL_SOURCE, SKATHI_REQUIRE_FEATURE,
    SKATHI_ALLOW_READ, SKATHI_ALLOW_WRITE, SKATHI_ALLOW_TCP, SKATHI_ALLOW_SERIAL,
    SKATHI_ALLOW_FFI, SKATHI_ALLOW_FFI_ADDRESS, SKATHI_ALLOW_PROCESS, SKATHI_ALLOW_MEDIA,
    SKATHI_ALLOW_SERIAL_USB, SKATHI_ALLOW_HID, SKATHI_ALLOW_USB, SKATHI_MANAGED_MODULES,
    SKATHI_DEBUGGER
};

/* SKATHI_DEBUGGER lets the JavaScript debugger of the devtools pause the app,
   which it never does without this. It needs the dev engine, whose features
   include "debugger". pause is asked before every pause, those that end a step
   included. Return zero to allow it, nonzero to let the app run on. resume is
   optional and follows each allowed pause when it is over, the end of the app
   included. context is "main", the thread of the app's windows, or
   "worker:<id>" or "isolate:<id>".
   Both run on the paused thread, inside its JS. On macOS that of "main" is the
   process main thread. skathi_close, skathi_show, skathi_emit_to,
   skathi_dispatch and the replies to tasks work there and from any thread
   during a pause. What they send arrives after it. Never wait there for the app
   or for a thread that does, and never call its JS. Keep callbacks and user
   alive until clean shutdown, or for the process lifetime after an unclean
   exit. */
typedef int32_t (SKATHI_CALL *skathi_debug_pause_fn)(void *user, skathi_slice context);
typedef void (SKATHI_CALL *skathi_debug_resume_fn)(void *user, skathi_slice context);
typedef struct skathi_debugger {
    skathi_debug_pause_fn pause;
    skathi_debug_resume_fn resume;
    void *user;
} skathi_debugger;

typedef struct skathi_process_arg {
    skathi_slice value;
    uint32_t pattern; /* 0 literal, 1 whole-argument regular expression. */
} skathi_process_arg;

enum {
    SKATHI_DEVICE_PRODUCT = 1, SKATHI_DEVICE_INTERFACE = 2,
    SKATHI_DEVICE_USAGE_PAGE = 4, SKATHI_DEVICE_USAGE = 8, SKATHI_DEVICE_INTERFACES = 16
};
typedef struct skathi_device {
    uint16_t vendor_id, product_id, usage_page, usage;
    uint32_t flags, interface_number, protected_classes;
    skathi_slice serial, interfaces;
} skathi_device;

enum {
    SKATHI_USB_AUDIO = 1, SKATHI_USB_CDC = 2, SKATHI_USB_DFU = 4, SKATHI_USB_HID = 8,
    SKATHI_USB_MASS_STORAGE = 16, SKATHI_USB_PRINTER = 32, SKATHI_USB_SMART_CARD = 64,
    SKATHI_USB_VIDEO = 128, SKATHI_USB_WIRELESS = 256
};

/* Text settings use value. FFI and process use both name and value (path).
   Text rendering accepts "skathi-mode" or "optimized". Boolean flags use 0/1.
   Metal source flags select auto (0), display link (1) or next drawable (2).
   Process extra holds count argument rules, or use flags=1 for unrestricted args.
   Device rules use one skathi_device in extra, the debugger one skathi_debugger.
   Zero-initialize unused fields. */
typedef struct skathi_setting {
    uint32_t kind, flags;
    skathi_slice name, value;
    const void *extra;
    size_t count;
} skathi_setting;

SKATHI_API int32_t SKATHI_CALL skathi_has_feature(skathi_slice name);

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
    skathi_hooks hooks;
    const skathi_setting *settings;
    size_t setting_count;
} skathi_options;

/* Return the engine's --sk-host-info JSON in message without starting the UI. */
SKATHI_API skathi_result SKATHI_CALL skathi_host_info(void);

/* Exact HTTPS or WSS origin and SHA-256 of the DER leaf, in hex. Pins replace
   platform verification for the origin. Adding and removing are idempotent. */
SKATHI_API skathi_result SKATHI_CALL skathi_add_certificate_pin(skathi_slice origin, skathi_slice fingerprint);
SKATHI_API skathi_result SKATHI_CALL skathi_remove_certificate_pin(skathi_slice origin, skathi_slice fingerprint);
/* A snapshot on this thread. Slices are borrowed for one call to visit. */
typedef void (SKATHI_CALL *skathi_pin_fn)(void *user, skathi_slice origin, skathi_slice fingerprint);
SKATHI_API skathi_result SKATHI_CALL skathi_visit_certificate_pins(skathi_pin_fn visit, void *user);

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
/* Queue a declared event from any thread. Owned native buffers transfer to
   the engine. All other inputs are copied during this call. */
SKATHI_API skathi_result SKATHI_CALL skathi_emit_to(const skathi_handle *handle, skathi_slice module,
                                                   skathi_slice event, const skathi_value *data);
/* Show returns 1 when accepted, 0 during shutdown. Close is asynchronous. */
SKATHI_API int32_t SKATHI_CALL skathi_show(const skathi_handle *handle);
SKATHI_API void SKATHI_CALL skathi_close(const skathi_handle *handle);
/* Release after the last operation returns. This does not close the app. */
SKATHI_API void SKATHI_CALL skathi_release(skathi_handle *handle);

#include "skathi_js.h"
#include "skathi_render.h"

#ifdef __cplusplus
}
#endif
#endif
