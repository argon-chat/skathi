#pragma once

#include <cstdlib>
#include "jcontext.h"

constexpr size_t skHeapLimit = JERRY_GLOBAL_HEAP_SIZE * 1024 * 3 / 4;

ecma_value_t sk_check_stack(const void*, size_t);
ecma_value_t sk_check_array(ecma_length_t, bool);
ecma_value_t sk_check_work();
bool sk_search_expired();
void sk_heap_pressure(size_t);
[[noreturn]] void sk_heap_exhausted();
ecma_value_t sk_reject_allocation();
