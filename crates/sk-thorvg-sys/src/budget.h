#include <algorithm>
#include <chrono>
#include <cstdlib>
#ifdef _WIN32
#include <atomic>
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

std::atomic<uint64_t> cyclesPerMs{0};

// A preemption during calibration can only lower the measured rate.
uint64_t calibrate()
{
    auto best = cyclesPerMs.load(std::memory_order_relaxed);
    auto rate = best;
    for (int i = 0; i < 16; ++i) {
        auto start = Clock::now();
        auto first = threadTime();
        while (Clock::now() - start < Micros(i < 8 ? 4 : 32)) YieldProcessor();
        auto last = threadTime();
        auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count();
        if (first && last > first) rate = std::max(rate, (last - first) * 1000000 / ns);
    }
    // A worker can be preempted in every calibration slice when an animation changes threads.
    while (rate > best && !cyclesPerMs.compare_exchange_weak(best, rate, std::memory_order_relaxed)) {}
    return std::max(best, rate);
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
thread_local bool timedOut, abandoned;
thread_local unsigned arrayChecks, compared;

struct NameGuard {
    char* value;
    ~NameGuard() { tvg::free(value); }
};

struct Evaluation;
thread_local Evaluation* active;

struct Evaluation {
    Evaluation* parent = active;
    LottieExpression* expression;

    explicit Evaluation(LottieExpression* exp) : expression(exp)
    {
        for (auto call = parent; call; call = call->parent) {
            if (call->expression == exp) {
                exp->disabled = true;
                return;
            }
        }
        active = this;
    }
    ~Evaluation() { active = parent; }
};

void beginFrame(const void* base)
{
    if (active) return;
    stackBase = reinterpret_cast<uintptr_t>(base);
    started = Clock::now();
    nextCheck = started + cpuLimit;
    cpuStart = threadTime();
    compared = arrayChecks = 0;
    JERRY_DEFINE_CURRENT_CONTEXT();
    JERRY_CONTEXT(vm_exec_stop_counter) = JERRY_CONTEXT(vm_exec_stop_frequency);
}

bool expired()
{
    if (timedOut) return true;
    auto now = Clock::now();
    if (now - started >= wallLimit) return timedOut = true;
    if (now < nextCheck) return false;
    auto cpu = threadTime();
    uint64_t used = cpuStart && cpu >= cpuStart ? cpu - cpuStart : 0;
    // A missing or reset counter leaves only the wall backstop until a fresh sample.
    if (!cpuStart || cpu < cpuStart) cpuStart = cpu;
#ifdef _WIN32
    // Recheck the rate on the current core before charging a whole budget.
    auto rate = cyclesPerMs.load(std::memory_order_relaxed);
    if (used && used >= rate * cpuLimit.count() / 1000) rate = calibrate();
    used = rate ? used * 1000 / rate : 0;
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
    if (!cyclesPerMs.load(std::memory_order_relaxed)) calibrate();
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
        if (!timedOut) exp->disabled = true;
        return jerry_undefined();
    }
    jerry_value_free(result);
    return expired() ? jerry_undefined() : readProperty(global, "$bm_rt");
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

ecma_value_t sk_native_checkpoint(const void* here)
{
    if (ECMA_IS_VALUE_ERROR(sk_check_stack(here, 0))) return ECMA_VALUE_ERROR;
    JERRY_DEFINE_CURRENT_CONTEXT();
    if (--JERRY_CONTEXT(vm_exec_stop_counter)) return ECMA_VALUE_EMPTY;
    JERRY_CONTEXT(vm_exec_stop_counter) = JERRY_CONTEXT(vm_exec_stop_frequency);
    return sk_check_work();
}

bool sk_search_expired(size_t bytes)
{
    compared += bytes + 1;
    if (compared < 65536) return false;
    compared = 0;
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
[[noreturn]] void sk_abandon_context()
{
    abandoned = timedOut = true;
    throw SkAbandonedContext{};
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
