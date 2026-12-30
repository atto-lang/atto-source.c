/* Invocation-local serial scheduler. Reference 0 denotes the root.
   No process-global guest state and no reentrant dispatch. */
#ifdef ATTO_ACTOR_RESTART_LIMIT
#include <setjmp.h>
#if ATTO_ACTOR_RESTART_LIMIT < 1 || ATTO_ACTOR_RESTART_LIMIT > 128
#error "restart limit must be in 1..128"
#endif
extern _Thread_local jmp_buf *atto_receiver_fault;
#endif
typedef struct {
#ifdef ATTO_ACTOR_RESTART_LIMIT
    int64_t snapshot[17][ATTO_INIT_SLOTS];
    unsigned restarts[17];
#endif
    int32_t count, current, tail;
    int64_t state[17], seq[17];
    int32_t dest[128];
    int64_t mail[128];
} AttoActors;

static void atto_enqueue(AttoActors *actors, int32_t ref, int64_t n) {
    if (actors->current || ref < 1 || ref > actors->count || actors->tail >= 128)
        atto_unreachable();
    actors->dest[actors->tail] = ref;
    actors->mail[actors->tail++] = n;
}
