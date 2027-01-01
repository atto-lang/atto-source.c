/* atto_rt_f64.h: included by emitted C only when a program uses `double`.
 *
 * Atto's `double` is IEEE 754 binary64, rounded to nearest after every
 * operation. Refuse to build where C's `double` would behave differently;
 * programs without doubles are unaffected.
 */
#ifndef ATTO_RT_F64_H
#define ATTO_RT_F64_H

#include <float.h>

#if FLT_RADIX != 2 || DBL_MANT_DIG != 53 || DBL_MAX_EXP != 1024
#error "Atto double needs C double to be IEEE 754 binary64"
#endif
#if defined(FLT_EVAL_METHOD) && FLT_EVAL_METHOD != 0 && FLT_EVAL_METHOD != 1
#error "Atto double needs double arithmetic without excess precision; on 32-bit x86 use -msse2 -mfpmath=sse"
#endif
#if defined(__FAST_MATH__)
#error "Atto double does not allow -ffast-math"
#endif
/* In GNU mode gcc fuses a*b+c into one rounding, even across statements. */
#if defined(__GNUC__) && !defined(__clang__) && !defined(__TINYC__) && !defined(__STRICT_ANSI__)
#error "Atto double needs an ISO C mode such as -std=c11, which turns off fused operations in gcc"
#endif

/* Renders like Java's Double.toString. */
void atto_print_f64(double value);

#endif /* ATTO_RT_F64_H */
