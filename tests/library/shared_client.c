#include <stdint.h>
#include "borrow_ranges.atto.h"
#include "byte_bounds.atto.h"
#include "byte_budget.atto.h"
#include "size_math.atto.h"
#include "unicode.atto.h"

int main(void) {
    if (!atto_core_borrow_ranges_range_fits(INT64_MAX, INT64_MAX, 0)) return 1;
    if (atto_core_borrow_ranges_range_fits(INT64_MAX, INT64_MAX, 1)) return 2;
    if (!atto_core_byte_bounds_byte_range_valid(8, 6, 2)) return 3;
    if (atto_core_byte_bounds_byte_range_valid(8, 7, 2)) return 4;
    if (atto_core_byte_budget_bytes_left(8, 12) != 4) return 5;
    if (atto_core_byte_budget_can_fit_bytes(INT64_MAX, 1, INT64_MAX)) return 6;
    if (!atto_core_size_math_size_mul_fits(7, 6, 42)) return 7;
    if (atto_core_size_math_size_mul_fits(INT64_MAX, 2, INT64_MAX)) return 8;
    if (atto_core_unicode_utf8_step(0, 0xe0) != 4) return 9;
    if (atto_core_unicode_utf8_step(4, 0x9f) != -1) return 10;
    return 0;
}
