/* Invocation-local serial scheduler. Reference 0 denotes the root.
   No process-global guest state and no reentrant dispatch. */
typedef struct {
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
