/* atto_rt_obj.h: included by emitted C only when a program uses objects.
 *
 * An object is a pointer to an array of slots, one per field, in the area
 * that joined strings also use. Objects are never freed. A slot counts as 8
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

/* A new object of `fields` zeroed slots, or ATTO_PANIC_HEAP. */
atto_slot *atto_object(uint32_t fields);

#endif /* ATTO_RT_OBJ_H */
