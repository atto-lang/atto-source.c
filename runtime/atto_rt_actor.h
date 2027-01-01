/* atto_rt_actor.h: included by emitted C only when a program starts actors.
 *
 * One thread runs everything. `main` runs first; its sends only add messages
 * to one queue. When `main` returns, messages are handled one at a time, in the
 * order they were sent, until none is left. The whole state is in this unit, so
 * a program without actors pays nothing for it.
 *
 * Both limits are fixed, so nothing is allocated. A program can be built with
 * others.
 */
#ifndef ATTO_RT_ACTOR_H
#define ATTO_RT_ACTOR_H

#include "atto_rt.h"

/* Actors one program can start. One more panics with ATTO_PANIC_HEAP. */
#ifndef ATTO_MAX_ACTORS
#define ATTO_MAX_ACTORS 1024
#endif
/* Messages that can wait. When the queue is full, `send` first handles the
 * oldest one, so no message is lost and none is refused. */
#ifndef ATTO_MAIL_CAPACITY
#define ATTO_MAIL_CAPACITY 1024
#endif
#if ATTO_MAX_ACTORS < 1 || ATTO_MAX_ACTORS > 1048576 || ATTO_MAIL_CAPACITY < 1 || ATTO_MAIL_CAPACITY > 1048576
#error "ATTO_MAX_ACTORS and ATTO_MAIL_CAPACITY must be from 1 to 1048576"
#endif

typedef struct atto_actor {
    uint32_t type;
    int64_t received; /* messages so far: the next one's sequence number */
} atto_actor;

typedef struct atto_mail {
    uint32_t to;
    int64_t value;
} atto_mail;

static atto_actor atto_actors[ATTO_MAX_ACTORS];
static uint32_t atto_actor_count;
static atto_mail atto_queue[ATTO_MAIL_CAPACITY];
static uint32_t atto_queue_first;
static uint32_t atto_queue_len;

static inline uint32_t atto_actor_new(uint32_t type) {
    if (atto_actor_count == ATTO_MAX_ACTORS) atto_panic(ATTO_PANIC_HEAP);
    atto_actors[atto_actor_count].type = type;
    return atto_actor_count++;
}

/* Only when the queue has room. */
static inline void atto_mail_put(uint32_t to, int64_t value) {
    atto_mail *m = &atto_queue[(atto_queue_first + atto_queue_len) % ATTO_MAIL_CAPACITY];
    m->to = to;
    m->value = value;
    ++atto_queue_len;
}

/* Only when the queue holds a message. */
static inline atto_mail atto_mail_take(void) {
    atto_mail m = atto_queue[atto_queue_first];
    atto_queue_first = (atto_queue_first + 1) % ATTO_MAIL_CAPACITY;
    --atto_queue_len;
    return m;
}

#endif /* ATTO_RT_ACTOR_H */
