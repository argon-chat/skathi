#pragma once

#include <cstdlib>
#include "jcontext.h"

constexpr size_t skHeapLimit = JERRY_GLOBAL_HEAP_SIZE * 1024 * 3 / 4;

ecma_value_t sk_check_stack(const void*, size_t);
ecma_value_t sk_check_array(ecma_length_t, bool);
ecma_value_t sk_check_work();
ecma_value_t sk_native_checkpoint(const void*);
bool sk_search_expired(size_t);
void sk_heap_pressure(size_t);
[[noreturn]] void sk_abandon_context();
ecma_value_t sk_reject_allocation();
