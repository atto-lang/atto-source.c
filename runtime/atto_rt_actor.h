/* atto_rt_actor.h: included by emitted C only when a program starts actors.
 *
 * One thread runs everything. `main` runs first; a send only adds a message to
 * one queue. When `main` returns, messages are handled one at a time, in the
 * order they were sent, until none is left. The whole state is in this unit, so
 * a program without actors pays nothing for it.
 *
 * A failed turn does not end the program. Its changes to the state, the
 * messages it sent and the actors it started are dropped, and the actor goes on
 * with its next message, or ends when it has failed too often.
 *
 * An actor's on_start runs before its first message, as a turn of its own. When
 * that fails, the actor ends.
 *
 * All limits are fixed, so nothing is allocated. A program can be built with
 * others.
 */
#ifndef ATTO_RT_ACTOR_H
#define ATTO_RT_ACTOR_H

#include "atto_rt.h"

/* Actors one program can start. One more panics with ATTO_PANIC_HEAP. */
#ifndef ATTO_MAX_ACTORS
#define ATTO_MAX_ACTORS 1024
#endif
/* Messages that can wait when `main` sends. With so many, `send` first handles
 * the oldest ones, so no message is lost and none is refused as FULL. */
#ifndef ATTO_MAIL_CAPACITY
#define ATTO_MAIL_CAPACITY 1024
#endif
/* More places, which only actors can use. An actor cannot wait for a message to
 * be handled. When these are full too, its send is refused as FULL, or panics
 * with ATTO_PANIC_MAIL if the program ignores what `send` returns. */
#ifndef ATTO_TURN_MAIL_CAPACITY
#define ATTO_TURN_MAIL_CAPACITY 1024
#endif
/* An actor restarts at most this often in this many milliseconds. The next
 * failure ends it. */
#ifndef ATTO_MAX_RESTARTS
#define ATTO_MAX_RESTARTS 3
#endif
#ifndef ATTO_RESTART_WINDOW_MS
#define ATTO_RESTART_WINDOW_MS 10000
#endif
#if ATTO_MAX_RESTARTS < 0 || ATTO_MAX_RESTARTS > 1000 || ATTO_RESTART_WINDOW_MS < 0
#error "ATTO_MAX_RESTARTS must be from 0 to 1000, and ATTO_RESTART_WINDOW_MS at least 0"
#endif
#if ATTO_MAX_ACTORS < 1 || ATTO_MAX_ACTORS > 1048576 || ATTO_MAIL_CAPACITY < 1 || ATTO_MAIL_CAPACITY > 1048576
#error "ATTO_MAX_ACTORS and ATTO_MAIL_CAPACITY must be from 1 to 1048576"
#endif
#if ATTO_TURN_MAIL_CAPACITY < 0 || ATTO_TURN_MAIL_CAPACITY > 1048576
#error "ATTO_TURN_MAIL_CAPACITY must be from 0 to 1048576"
#endif
#define ATTO_QUEUE_PLACES (ATTO_MAIL_CAPACITY + ATTO_TURN_MAIL_CAPACITY)

typedef struct atto_actor {
    uint32_t type;
    int32_t ended;     /* failed too often, or to start: handles no more messages */
    int64_t received;  /* messages so far: the next one's sequence number */
    int64_t sent;      /* the same, with those that still wait */
    int64_t abandoned; /* messages that reached it after it ended */
    uint32_t restarts; /* kept in `restarted`, at most ATTO_MAX_RESTARTS */
    uint32_t oldest;   /* place of the oldest one */
    int64_t restarted[ATTO_MAX_RESTARTS + 1]; /* when; one spare, so never empty */
} atto_actor;

typedef struct atto_mail {
    uint32_t to;
    int64_t value;
} atto_mail;

static atto_actor atto_actors[ATTO_MAX_ACTORS];
static uint32_t atto_actor_count;
static atto_mail atto_queue[ATTO_QUEUE_PLACES];
static uint32_t atto_queue_first;
static uint32_t atto_queue_len;

static inline uint32_t atto_actor_new(uint32_t type) {
    if (atto_actor_count == ATTO_MAX_ACTORS) atto_panic(ATTO_PANIC_HEAP);
    atto_actors[atto_actor_count].type = type;
    return atto_actor_count++;
}

/* Minus the codes of a SendError. CLOSED, 2, does not happen here: nothing stops
 * an actor but its own failures. */
#define ATTO_SEND_FULL (-1)
#define ATTO_SEND_TERMINATED (-3)

/* Only when the queue has room. Returns the message's sequence number, unless
 * the actor has ended. */
static inline int64_t atto_mail_put(uint32_t to, int64_t value) {
    atto_mail *m = &atto_queue[(atto_queue_first + atto_queue_len) % ATTO_QUEUE_PLACES];
    m->to = to;
    m->value = value;
    ++atto_queue_len;
    return atto_actors[to].sent++;
}

/* Take back the newest messages, until `waiting` are left. */
static inline void atto_mail_cut(uint32_t waiting) {
    while (atto_queue_len > waiting) {
        --atto_queue_len;
        --atto_actors[atto_queue[(atto_queue_first + atto_queue_len) % ATTO_QUEUE_PLACES].to].sent;
    }
}

/* Only when the queue holds a message. */
static inline atto_mail atto_mail_take(void) {
    atto_mail m = atto_queue[atto_queue_first];
    atto_queue_first = (atto_queue_first + 1) % ATTO_QUEUE_PLACES;
    --atto_queue_len;
    return m;
}

/* After a failed turn: restart the actor if it may, or end it. */
static inline void atto_actor_failed(uint32_t ref, int32_t code) {
    atto_actor *a = &atto_actors[ref];
    const int64_t now = atto_elapsed_ms();
    while (a->restarts && now - a->restarted[a->oldest] >= ATTO_RESTART_WINDOW_MS) {
        a->oldest = (a->oldest + 1) % (ATTO_MAX_RESTARTS + 1);
        --a->restarts;
    }
    a->ended = a->restarts == ATTO_MAX_RESTARTS;
    if (!a->ended) a->restarted[(a->oldest + a->restarts++) % (ATTO_MAX_RESTARTS + 1)] = now;
    atto_report_failure(ref, code, a->ended);
}

/* After a failed on_start: end the actor. It would fail in the same way again. */
static inline void atto_actor_start_failed(uint32_t ref, int32_t code) {
    atto_actors[ref].ended = 1;
    atto_report_failure(ref, code, 1);
}

/* When no message is left: say which ones were never handled. */
static inline void atto_actors_finish(void) {
    for (uint32_t i = 0; i < atto_actor_count; ++i) {
        if (atto_actors[i].abandoned) atto_report_abandoned(i, atto_actors[i].abandoned);
    }
}

#endif /* ATTO_RT_ACTOR_H */
