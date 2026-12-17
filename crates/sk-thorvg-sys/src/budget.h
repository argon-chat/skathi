#include <algorithm>
#include <chrono>
#ifdef _WIN32
#include <windows.h>
#else
#include <time.h>
#endif
#include "jcontext.h"

namespace {
using Clock = std::chrono::steady_clock;
using Micros = std::chrono::microseconds;
constexpr Micros cpuLimit{8000};
constexpr Micros wallLimit{250000};

Micros threadTime()
{
#ifdef _WIN32
    FILETIME created, exited, kernel, user;
    if (GetThreadTimes(GetCurrentThread(), &created, &exited, &kernel, &user)) {
        auto ticks = [](FILETIME t) { return (uint64_t(t.dwHighDateTime) << 32) | t.dwLowDateTime; };
        return Micros((ticks(kernel) + ticks(user)) / 10);
    }
#elif defined(__APPLE__) || defined(CLOCK_THREAD_CPUTIME_ID)
    timespec ts;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts) == 0)
        return std::chrono::seconds(ts.tv_sec) + Micros(ts.tv_nsec / 1000);
#endif
    return Micros(-1);
}

thread_local Clock::time_point wallDeadline, nextCheck;
thread_local Micros cpuStart;
thread_local bool timedOut = false;
#ifdef _WIN32
thread_local Clock::time_point lastCheck;
thread_local Clock::duration active;
#endif

void beginEvaluation()
{
    auto now = Clock::now();
    cpuStart = threadTime();
    wallDeadline = now + wallLimit;
    nextCheck = now + cpuLimit;
#ifdef _WIN32
    lastCheck = now;
    active = Clock::duration::zero();
#endif
}

bool expired()
{
    auto now = Clock::now();
    if (timedOut || now >= wallDeadline) return timedOut = true;
#ifdef _WIN32
    // GetThreadTimes can account a whole scheduler tick at once. Within that
    // uncertainty, count short VM steps and exclude gaps between them.
    auto step = now - lastCheck;
    lastCheck = now;
    if (step <= Micros(250)) active += step;
    if (active >= cpuLimit) return timedOut = true;
#endif
    if (now < nextCheck) return false;
    auto cpu = threadTime();
    auto used = cpu - cpuStart;
#ifdef _WIN32
    static const Micros tick = [] {
        DWORD adjustment, increment;
        BOOL disabled;
        return GetSystemTimeAdjustment(&adjustment, &increment, &disabled) ? Micros(increment / 10) : Micros(0);
    }();
    used = std::max(Micros(0), used - tick);
#endif
    if (cpuStart.count() < 0 || cpu < cpuStart || used >= cpuLimit) {
        timedOut = true;
    } else {
        nextCheck = now + (cpuLimit - used);
    }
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
