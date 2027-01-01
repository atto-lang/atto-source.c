/* The restart limit at its exact boundary. This file supplies the clock, so
 * nothing here depends on how long anything takes. */
#include "atto_rt_actor.h"

#include <stdio.h>
#include <stdlib.h>

static int64_t now;
static int32_t ended = -1;

int64_t atto_elapsed_ms(void) { return now; }
void atto_report_failure(uint32_t actor, int32_t code, int32_t e) { (void)actor; (void)code; ended = e; }
void atto_report_abandoned(uint32_t actor, int64_t messages) { (void)actor; (void)messages; }
void atto_panic(int32_t code) { exit(code); }

static void fail_at(uint32_t actor, int64_t time, int32_t expected, int line) {
    now = time;
    atto_actor_failed(actor, 1);
    if (ended != expected || atto_actors[actor].ended != expected) {
        printf("line %d: ended is %d\n", line, (int)ended);
        exit(1);
    }
}
#define RESTARTS(actor, time) fail_at(actor, time, 0, __LINE__)
#define ENDS(actor, time) fail_at(actor, time, 1, __LINE__)

int main(void) {
    /* One millisecond before the first failure expires. */
    const uint32_t a = atto_actor_new(0);
    RESTARTS(a, 5); RESTARTS(a, 6); RESTARTS(a, 7);
    ENDS(a, 10004);

    /* Exactly when it expires. That frees one restart, not all three. */
    const uint32_t b = atto_actor_new(0);
    RESTARTS(b, 5); RESTARTS(b, 6); RESTARTS(b, 100);
    RESTARTS(b, 10005);
    RESTARTS(b, 10006);
    ENDS(b, 10099);

    /* A process that did not run for 11 seconds: its clock stood still, so the
     * earlier failures still count. */
    const uint32_t c = atto_actor_new(0);
    RESTARTS(c, 20000); RESTARTS(c, 20000); RESTARTS(c, 20000);
    ENDS(c, 20000);

    /* A clock that goes back, as a 32-bit clock_t can, never adds restarts. */
    const uint32_t d = atto_actor_new(0);
    RESTARTS(d, 30000); RESTARTS(d, 30000); RESTARTS(d, 30000);
    ENDS(d, -30000);

    /* Actors do not share a limit, and failures far apart never end one. */
    const uint32_t e = atto_actor_new(0);
    for (int64_t i = 0; i < 100; ++i) RESTARTS(e, i * 10000);
    atto_actors_finish();
    puts("ok");
    return 0;
}
