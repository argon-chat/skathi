#include <algorithm>
#include <chrono>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <time.h>
#endif
#include "jcontext.h"

namespace {
using Clock = std::chrono::steady_clock;
using Micros = std::chrono::microseconds;
constexpr Micros cpuLimit{8000};
// Backstop if a native call stops making progress on the thread clock.
constexpr auto wallLimit = std::chrono::seconds(2);

#ifdef _WIN32
uint64_t threadCycles()
{
    ULONG64 cycles;
    return QueryThreadCycleTime(GetCurrentThread(), &cycles) ? cycles : 0;
}

// Use the fastest sample so a descheduled calibration thread doesn't shrink the budget.
uint64_t calibrate()
{
    uint64_t rate = 0;
    for (int i = 0; i < 16; ++i) {
        auto start = Clock::now();
        auto first = threadCycles();
        while (Clock::now() - start < Micros(32)) YieldProcessor();
        auto last = threadCycles();
        auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count();
        if (first && last > first) rate = std::max(rate, (last - first) * 1000 / ns);
    }
    return rate;
}
#endif

Micros threadTime()
{
#ifdef _WIN32
    static const auto cyclesPerUs = calibrate();
    auto cycles = threadCycles();
    if (cyclesPerUs && cycles) return Micros(cycles / cyclesPerUs);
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
thread_local bool sampling;

void beginEvaluation()
{
    wallDeadline = Clock::now() + wallLimit;
    sampling = false;
    // The top-level eval uses the first entry. Start timing at the first call or loop.
    JERRY_DEFINE_CURRENT_CONTEXT();
    JERRY_CONTEXT(vm_exec_stop_counter) = 2;
}

// Windows can overshoot by one check interval (at most 8 ms) plus the next VM checkpoint.
bool expired(bool finished = false)
{
    auto now = Clock::now();
    if (timedOut || now >= wallDeadline) return timedOut = true;
    if (!sampling) {
        if (finished) return false;
        cpuStart = threadTime();
        sampling = true;
        nextCheck = now + cpuLimit;
        return false;
    }
    if (now < nextCheck) return false;
    auto cpu = threadTime();
    auto used = cpu - cpuStart;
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
    auto size = strlen(exp->code);
    if (size >= 1024 && expired()) return jerry_undefined();
    auto result = jerry_eval(code, size, JERRY_PARSE_NO_OPTS);
    if (discardException(result)) {
        exp->disabled = true;
        return jerry_undefined();
    }
    jerry_value_free(result);
    return expired(true) ? jerry_undefined() : readProperty(global, "$bm_rt");
}
}

extern "C" ecma_value_t sk_thorvg_check_length(ecma_length_t length)
{
    if (length <= 65536 && (length < 1024 || !expired())) return ECMA_VALUE_EMPTY;
    timedOut = true;
    jcontext_raise_exception(ECMA_VALUE_TRUE);
    jcontext_set_abort_flag(true);
    return ECMA_VALUE_ERROR;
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
