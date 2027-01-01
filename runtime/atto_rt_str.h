/* atto_rt_str.h: included by emitted C only when a program uses string values.
 *
 * A string is a view of valid UTF-8 bytes. Literals live in the program's
 * constant data and `trim` returns a view, so only concatenation allocates.
 * Allocations come from one fixed area and are never freed one by one. When it
 * is full the program panics with ATTO_PANIC_HEAP, as the reference guest Wasm
 * does. An actor's turn has an area of its own; see atto_rt_obj.h.
 */
#ifndef ATTO_RT_STR_H
#define ATTO_RT_STR_H

#include "atto_rt.h"
#include <string.h>

typedef struct atto_str {
    const unsigned char *ptr; /* may be null when len is 0 */
    uint32_t len;             /* bytes */
} atto_str;

/* Where a thrown Error is kept while the functions it leaves return. Each
 * function that can throw takes a pointer to one, and its callers check it. */
typedef struct atto_error {
    atto_str message;
    int32_t thrown;
} atto_error;
/* Ends the program for an Error that main did not trap. */
ATTO_NORETURN void atto_uncaught(atto_str message);

/* Empties the area, then counts `used` bytes of program data against it, so
 * the limit falls at the same allocation as in the reference. */
void atto_heap_init(uint32_t used);
unsigned char *atto_alloc(uint32_t size); /* size: a multiple of 8 */

static inline int32_t atto_bytes_eq(const unsigned char *a, const unsigned char *b, uint32_t len) {
    return len == 0 || memcmp(a, b, len) == 0;
}
static inline int32_t atto_str_eq(atto_str a, atto_str b) {
    return a.len == b.len && atto_bytes_eq(a.ptr, b.ptr, a.len);
}
static inline int32_t atto_str_starts_with(atto_str s, atto_str t) {
    return t.len <= s.len && atto_bytes_eq(s.ptr, t.ptr, t.len);
}
static inline int32_t atto_str_ends_with(atto_str s, atto_str t) {
    return t.len == 0 || (t.len <= s.len && atto_bytes_eq(s.ptr + (s.len - t.len), t.ptr, t.len));
}
static inline int32_t atto_str_contains(atto_str s, atto_str t) {
    if (t.len == 0) return 1;
    if (t.len > s.len) return 0;
    for (uint32_t i = 0; i <= s.len - t.len; ++i) {
        if (s.ptr[i] == t.ptr[0] && atto_bytes_eq(s.ptr + i, t.ptr, t.len)) return 1;
    }
    return 0;
}
/* Java String.trim: drops every character up to U+0020 at both ends. */
static inline atto_str atto_str_trim(atto_str s) {
    while (s.len && s.ptr[0] <= 0x20) {
        ++s.ptr;
        --s.len;
    }
    while (s.len && s.ptr[s.len - 1] <= 0x20) --s.len;
    return s;
}
/* The sign of Java's String.compareTo, which orders UTF-16 code units. UTF-8
 * bytes give the same order, except that a character above U+FFFF (first byte
 * 0xF0 or more) sorts below U+E000..U+FFFF (first byte 0xEE or 0xEF). */
static inline int64_t atto_str_cmp(atto_str a, atto_str b) {
    const uint32_t shared = a.len < b.len ? a.len : b.len;
    uint32_t i = 0;
    while (i < shared && a.ptr[i] == b.ptr[i]) ++i;
    if (i == shared) return (a.len > b.len) - (a.len < b.len);
    const int64_t order = a.ptr[i] < b.ptr[i] ? -1 : 1;
    while (i > 0 && (a.ptr[i] & 0xC0) == 0x80) --i;
    const unsigned x = a.ptr[i], y = b.ptr[i];
    const int flip = (x >= 0xF0 && y >= 0xEE && y < 0xF0) || (y >= 0xF0 && x >= 0xEE && x < 0xF0);
    return flip ? -order : order;
}
static inline atto_str atto_str_concat(atto_str a, atto_str b) {
    /* Both lengths are bounded by the area, so the sum fits. */
    unsigned char *p = atto_alloc((a.len + b.len + 7) & ~UINT32_C(7));
    atto_str r;
    if (a.len) memcpy(p, a.ptr, a.len);
    if (b.len) memcpy(p + a.len, b.ptr, b.len);
    r.ptr = p;
    r.len = a.len + b.len;
    return r;
}

#endif /* ATTO_RT_STR_H */
