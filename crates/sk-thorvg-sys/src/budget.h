#include <algorithm>
#include <chrono>
#include <cstdlib>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <time.h>
#endif
#include "checks.h"
#include "ecma-gc.h"

namespace {
using Clock = std::chrono::steady_clock;
using Micros = std::chrono::microseconds;
constexpr Micros cpuLimit{8000};
// Backstop if a native call stops making progress on the thread clock.
constexpr auto wallLimit = std::chrono::seconds(2);

#ifdef _WIN32
uint64_t threadTime()
{
    ULONG64 cycles;
    return QueryThreadCycleTime(GetCurrentThread(), &cycles) ? cycles : 0;
}

thread_local uint64_t cyclesPerMs;

// A preemption during calibration can only lower the measured rate.
void calibrate()
{
    for (int i = 0; i < 16; ++i) {
        auto start = Clock::now();
        auto first = threadTime();
        while (Clock::now() - start < Micros(32)) YieldProcessor();
        auto last = threadTime();
        auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count();
        if (first && last > first) cyclesPerMs = std::max(cyclesPerMs, (last - first) * 1000000 / ns);
    }
}
#else
uint64_t threadTime()
{
#if defined(__APPLE__) || defined(CLOCK_THREAD_CPUTIME_ID)
    timespec ts;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts) == 0)
        return uint64_t(ts.tv_sec) * 1000000 + ts.tv_nsec / 1000;
#endif
    return 0;
}
#endif

thread_local Clock::time_point started, nextCheck;
thread_local uint64_t cpuStart;
thread_local uintptr_t stackBase;
thread_local bool timedOut, sampling, abandoned;
thread_local unsigned arrayChecks;

void beginEvaluation(const void* base, bool sample)
{
    stackBase = reinterpret_cast<uintptr_t>(base);
    started = Clock::now();
    nextCheck = started + cpuLimit;
    sampling = sample;
    if (sample) cpuStart = threadTime();
    arrayChecks = 0;
    JERRY_DEFINE_CURRENT_CONTEXT();
    JERRY_CONTEXT(vm_exec_stop_counter) = 2;
}

bool expired(LottieExpression* finished = nullptr)
{
    if (timedOut) return true;
    auto now = Clock::now();
    if (now - started >= wallLimit) return timedOut = true;
    if (!sampling) {
        if (finished) {
            if (now >= nextCheck) finished->sampleCpu = true;
            return false;
        }
        cpuStart = threadTime();
        sampling = true;
        nextCheck = now + cpuLimit;
        return false;
    }
    if (now < nextCheck) return false;
    auto cpu = threadTime();
    uint64_t used = cpuStart && cpu >= cpuStart ? cpu - cpuStart : 0;
    // A missing or reset counter leaves only the wall backstop until a fresh sample.
    if (!cpuStart || cpu < cpuStart) cpuStart = cpu;
#ifdef _WIN32
    // Recheck the rate on the current core before charging a whole budget.
    if (used && used >= cyclesPerMs * cpuLimit.count() / 1000) calibrate();
    used = cyclesPerMs ? used * 1000 / cyclesPerMs : 0;
#endif
    if (used >= uint64_t(cpuLimit.count())) return timedOut = true;
    nextCheck = now + (cpuLimit - Micros(used));
    return false;
}

jerry_value_t halt(void*)
{
    return expired() ? jerry_boolean(true) : jerry_undefined();
}

void installHalt()
{
#ifdef _WIN32
    if (!cyclesPerMs) calibrate();
#endif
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
    return expired(exp) ? jerry_undefined() : readProperty(global, "$bm_rt");
}

ecma_value_t stop()
{
    timedOut = true;
    jcontext_raise_exception(ECMA_VALUE_TRUE);
    jcontext_set_abort_flag(true);
    return ECMA_VALUE_ERROR;
}
}

ecma_value_t sk_check_stack(const void* here, size_t frame)
{
    auto address = reinterpret_cast<uintptr_t>(here);
    auto used = address > stackBase ? address - stackBase : stackBase - address;
    return used + frame > 256 * 1024 ? stop() : ECMA_VALUE_EMPTY;
}

ecma_value_t sk_check_array(ecma_length_t length, bool fast)
{
    if (!fast && length > 65536) return stop();
    // An iterator reads length again for every element.
    if (length >= 1024 && (!(arrayChecks++ % 64) || timedOut) && expired()) return stop();
    return ECMA_VALUE_EMPTY;
}

ecma_value_t sk_check_work()
{
    return expired() ? stop() : ECMA_VALUE_EMPTY;
}

bool sk_search_expired()
{
    return expired();
}

void sk_heap_pressure(size_t required)
{
    if (timedOut) return;
    JERRY_DEFINE_CURRENT_CONTEXT();
    // Only live data counts. Leave the last quarter for the allocation and VM unwinding.
    ecma_free_unused_memory(JMEM_PRESSURE_HIGH);
    if (JERRY_CONTEXT(jmem_heap_allocated_size) + required <= skHeapLimit) return;
    timedOut = true;
    JERRY_CONTEXT(vm_exec_stop_counter) = 1;
}

// A partially written heap cannot be walked by the collector. Discard its arena after unwinding.
[[noreturn]] void sk_heap_exhausted()
{
    abandoned = timedOut = true;
    throw SkHeapExhausted{};
}

ecma_value_t sk_reject_allocation()
{
    return stop();
}

// The VM has unwound by now. Discard any changes the script made to the shared global object.
extern "C" bool sk_thorvg_take_timeout()
{
    if (!timedOut) return false;
    timedOut = false;
    if (_exps) {
        auto& context = _exps->context();
        if (abandoned) {
#if JERRY_EXTERNAL_CONTEXT
            jerry_port_context_free();
#endif
            abandoned = false;
        } else {
            _exps->clear(context);
        }
        _exps->init(context);
    }
    return true;
}
