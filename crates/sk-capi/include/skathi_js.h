#ifndef SKATHI_JS_H
#define SKATHI_JS_H

#include "skathi.h"

#ifdef __cplusplus
extern "C" {
#endif

/* A local is scoped to one callback, including nested callbacks. Its fields
   are opaque. The engine owns the VM and protects locals until return. */
typedef struct skathi_js_local {
    uint64_t token, index;
} skathi_js_local;

/* Returns zero outside a live callback. The first open installs a page reset
   notification. Pass a null context only to inspect the active scope. */
typedef void (SKATHI_CALL *skathi_js_reset_fn)(uint64_t generation);
SKATHI_API uint64_t SKATHI_CALL skathi_js_open(const skathi_context *context,
                                               uint64_t generation, skathi_js_reset_fn reset);

enum {
    SKATHI_JS_UNDEFINED = 1, SKATHI_JS_NULL, SKATHI_JS_BOOLEAN, SKATHI_JS_NUMBER,
    SKATHI_JS_STRING, SKATHI_JS_GLOBAL, SKATHI_JS_OBJECT, SKATHI_JS_ARRAY,
    SKATHI_JS_KIND, SKATHI_JS_READ_NUMBER, SKATHI_JS_READ_BOOLEAN, SKATHI_JS_READ_STRING,
    SKATHI_JS_GET, SKATHI_JS_SET, SKATHI_JS_GET_INDEX, SKATHI_JS_SET_INDEX, SKATHI_JS_EXPOSE,
    SKATHI_JS_CALL, SKATHI_JS_CONSTRUCT, SKATHI_JS_RETAIN, SKATHI_JS_RESTORE, SKATHI_JS_RELEASE,
    SKATHI_JS_ERROR, SKATHI_JS_PROMISE, SKATHI_JS_READ_EXCEPTION, SKATHI_JS_EQUALS, SKATHI_JS_COLLECT,
    SKATHI_JS_STATISTICS, SKATHI_JS_INSTANCE, SKATHI_JS_CLOSE, SKATHI_JS_ACCESSOR, SKATHI_JS_COPY,
    SKATHI_JS_EXTERNAL, SKATHI_JS_VIEW, SKATHI_JS_DETACH, SKATHI_JS_PROVIDE_MODULE,
    SKATHI_JS_IMPORT_MODULE, SKATHI_JS_LOAD_MODULE, SKATHI_JS_MODULE_NAMESPACE, SKATHI_JS_FORGET_MODULE
};

/* KIND writes the value's type to kind without applying coercion. */
enum {
    SKATHI_JS_TYPE_UNDEFINED, SKATHI_JS_TYPE_NULL, SKATHI_JS_TYPE_BOOL, SKATHI_JS_TYPE_INT32,
    SKATHI_JS_TYPE_DOUBLE, SKATHI_JS_TYPE_STRING, SKATHI_JS_TYPE_SYMBOL, SKATHI_JS_TYPE_BIGINT,
    SKATHI_JS_TYPE_OBJECT, SKATHI_JS_TYPE_FUNCTION, SKATHI_JS_TYPE_ARRAY, SKATHI_JS_TYPE_VIEW,
    SKATHI_JS_TYPE_ARRAY_BUFFER, SKATHI_JS_TYPE_PROMISE
};

/* VIEW writes the element type to kind and the byte offset to reference. */
enum {
    SKATHI_JS_VIEW_BUFFER, SKATHI_JS_VIEW_I8, SKATHI_JS_VIEW_U8, SKATHI_JS_VIEW_U8_CLAMPED,
    SKATHI_JS_VIEW_I16, SKATHI_JS_VIEW_U16, SKATHI_JS_VIEW_I32, SKATHI_JS_VIEW_U32,
    SKATHI_JS_VIEW_F32, SKATHI_JS_VIEW_F64, SKATHI_JS_VIEW_BIG_I64, SKATHI_JS_VIEW_BIG_U64,
    SKATHI_JS_VIEW_DATA, SKATHI_JS_VIEW_F16
};

/* Zero-initialize. x is the target and receives any local result. y is a
   receiver or argument. PROMISE also fills y and z with resolve and reject.
   kind carries a boolean, index, length or type code. text carries UTF-8.
   For CALL/CONSTRUCT, data points to locals and length counts locals.
   For PROVIDE_MODULE/COPY it carries source or payload bytes. VIEW returns
   private bytes valid only until the next VM call or callback return: script
   that runs may detach the buffer, or end a SharedPool lease on it, which
   frees or unmaps the bytes, so copy what must outlive that.
   RETAIN returns a page-bound reference for RESTORE and RELEASE.
   STATISTICS places binding, reference and external buffer counts in kind,
   reference and number. Module operations require SKATHI_MANAGED_MODULES
   and a managed: key in text. */
typedef struct skathi_js_request {
    uint32_t op, kind;
    skathi_js_local x, y, z;
    skathi_slice text;
    void *data;
    size_t length;
    uint64_t reference;
    double number;
} skathi_js_request;

/* READ_STRING returns UTF-8 in the owned result. A JS exception is reported
   as SKATHI_JS_EXCEPTION with its text followed by its stack in message,
   split at exit_code bytes. Free every report with skathi_result_free. */
SKATHI_API skathi_result SKATHI_CALL skathi_js_apply(uint64_t token, skathi_js_request *request);

typedef int32_t (SKATHI_CALL *skathi_js_invoke_fn)(void *user, uint64_t token, skathi_js_local receiver,
                                                   const skathi_js_local *args, size_t count,
                                                   skathi_js_local *result);
typedef struct skathi_js_binding {
    void *user;
    skathi_js_invoke_fn invoke;
    skathi_release_fn release;
    uint64_t brand;
} skathi_js_binding;

/* Nonzero invoke status throws result. A null invoke creates an instance
   with the prototype in x and a nonzero brand. Otherwise text is the name,
   kind is the arity and op is 0 for a function or 1 for a constructor.
   INSTANCE and CLOSE take a receiver in x and brand in reference. INSTANCE
   returns user in reference. ACCESSOR uses x as target, y as getter, z as
   setter or undefined. release is required and consumes user even on failure. */
SKATHI_API skathi_result SKATHI_CALL skathi_js_bind(uint64_t token, skathi_js_request *request,
                                                    skathi_js_binding binding);

#ifdef __cplusplus
}
#endif

#endif
