#include <chrono>
#include "jcontext.h"

namespace {
using Clock = std::chrono::steady_clock;
thread_local Clock::time_point deadline;
thread_local bool timedOut = false;

void beginEvaluation()
{
    deadline = Clock::now() + std::chrono::milliseconds(8);
}

bool expired()
{
    if (Clock::now() >= deadline) timedOut = true;
    return timedOut;
}

jerry_value_t halt(void*)
{
    return expired() ? jerry_boolean(true) : jerry_undefined();
}

void installHalt()
{
    // ThorVG omits jerry_halt_handler from its subset of the API.
    JERRY_DEFINE_CURRENT_CONTEXT();
    JERRY_CONTEXT(vm_exec_stop_frequency) = 64;
    JERRY_CONTEXT(vm_exec_stop_counter) = 64;
    JERRY_CONTEXT(vm_exec_stop_cb) = halt;
}

// ThorVG uses string literals for property names. Only immediate magic strings survive
// a context reset. Heap strings still belong to the current call.
struct PropertyKey
{
    struct Entry { const char* name; jerry_value_t value; };
    jerry_value_t value;
    bool owned = false;

    explicit PropertyKey(const char* name)
    {
        static thread_local Entry keys[256] = {};
        auto& entry = keys[(reinterpret_cast<uintptr_t>(name) >> 2) % 256];
        if (entry.name == name) {
            value = entry.value;
        } else {
            value = jerry_string_sz(name);
            if (ecma_is_value_direct_string(value)) entry = {name, value};
            else owned = true;
        }
    }

    ~PropertyKey() { if (owned) jerry_value_free(value); }
};

// The vendored jerry_value_free only handles ordinary values, not API exception wrappers.
bool discardException(jerry_value_t result)
{
    if (!jerry_value_is_exception(result)) return false;
    ecma_deref_exception(ecma_get_extended_primitive_from_value(result));
    return true;
}

void writeProperty(jerry_value_t object, const char* name, jerry_value_t value)
{
    discardException(jerry_object_set(object, PropertyKey(name).value, value));
}

jerry_value_t readProperty(jerry_value_t object, const char* name)
{
    auto result = jerry_object_get(object, PropertyKey(name).value);
    return discardException(result) ? jerry_undefined() : result;
}

void writeIndex(jerry_value_t object, uint32_t index, jerry_value_t value)
{
    discardException(jerry_object_set_index(object, index, value));
}

jerry_value_t readIndex(jerry_value_t object, uint32_t index)
{
    auto result = jerry_object_get_index(object, index);
    return discardException(result) ? jerry_number(0) : result;
}

jerry_value_t evaluateCode(LottieExpression* exp, jerry_value_t global)
{
    if (timedOut) return jerry_undefined();
    auto code = reinterpret_cast<const jerry_char_t*>(exp->code);
    auto result = jerry_eval(code, strlen(exp->code), JERRY_PARSE_NO_OPTS);
    if (discardException(result)) {
        exp->disabled = true;
        return jerry_undefined();
    }
    jerry_value_free(result);
    return expired() ? jerry_undefined() : readProperty(global, "$bm_rt");
}
}

// The VM has unwound by now. Discard any changes the script made to the shared global object.
extern "C" bool sk_thorvg_take_timeout()
{
    if (!timedOut) return false;
    timedOut = false;
    if (_exps) {
        auto& context = _exps->context();
        _exps->clear(context);
        _exps->init(context);
    }
    return true;
}
