/* atto_rt_obj.h: included by emitted C only when a program uses objects.
 *
 * An object is a pointer to an array of slots, one per field, in the area
 * that joined strings also use. Objects are never freed one by one. A slot counts as 8
 * bytes against the area whatever its size in C, so a program runs out of
 * memory at the same allocation on every target and in the reference.
 */
#ifndef ATTO_RT_OBJ_H
#define ATTO_RT_OBJ_H

#include "atto_rt_str.h"

typedef union atto_slot {
    int64_t i;
    int32_t b;
    double d;
    atto_str s;
    union atto_slot *o;
} atto_slot;

/* 1 MiB, like the reference. A program that joins more can be built with a
 * larger value, in multiples of 8 and below 1 GiB. */
#ifndef ATTO_HEAP_BYTES
#define ATTO_HEAP_BYTES 1048576
#endif
#if ATTO_HEAP_BYTES < 8 || ATTO_HEAP_BYTES % 8 != 0 || ATTO_HEAP_BYTES >= 1073741824
#error "ATTO_HEAP_BYTES must be a multiple of 8, below 1 GiB"
#endif

/* One area: ATTO_HEAP_BYTES / 8 slots, one for every 8 bytes counted. */
typedef struct atto_area {
    atto_slot *slots;
    uint32_t used; /* bytes counted */
} atto_area;

/* Exchange the area in use with `other`. An actor's turn runs in an area of
 * its own, so that ending the turn frees everything it made at once. */
void atto_area_swap(atto_area *other);

/* A new object of `fields` zeroed slots, or ATTO_PANIC_HEAP. */
atto_slot *atto_object(uint32_t fields);

#endif /* ATTO_RT_OBJ_H */
