#include <chrono>
#include "jerryscript.h"
#include "jcontext.h"

using Clock = std::chrono::steady_clock;
static thread_local Clock::time_point deadline;
static thread_local bool expired;

bool sk_expression_expired()
{
    expired = expired || Clock::now() >= deadline;
    return expired;
}

static ecma_value_t halt(void*)
{
    return sk_expression_expired() ? ECMA_VALUE_TRUE : ECMA_VALUE_UNDEFINED;
}

bool sk_begin_expression()
{
    if (expired) return false;
    deadline = Clock::now() + std::chrono::milliseconds(10);
    // This JerryScript distribution has the VM hook but omits its public setter.
    JERRY_CONTEXT(vm_exec_stop_frequency) = 256;
    JERRY_CONTEXT(vm_exec_stop_counter) = 256;
    JERRY_CONTEXT(vm_exec_stop_user_p) = nullptr;
    JERRY_CONTEXT(vm_exec_stop_cb) = halt;
    return true;
}

extern "C" bool sk_take_expression_timeout()
{
    bool timed_out = expired;
    expired = false;
    return timed_out;
}
