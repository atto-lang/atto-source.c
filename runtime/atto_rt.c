/* atto_rt.c: hosted runtime profile (stdio, exit) for attoc-c output.
 *
 * Observable contract, shared with the parity harness:
 *   - prints go to stdout, unbuffered relative to the panic message;
 *   - a panic writes "PANIC:<code>" to stderr and exits with status 101;
 *   - a normal return writes "RESULT:<main result>" to stderr and exits 0.
 */
#include "atto_rt.h"

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

void atto_print_i64(int64_t value) { printf("%" PRId64, value); }

void atto_print_bool(int32_t value) { fputs(value ? "true" : "false", stdout); }

void atto_print_str(const unsigned char *bytes, uint32_t len) {
    if (len) fwrite(bytes, 1, len, stdout);
}

void atto_print_newline(void) { putchar('\n'); }

#ifdef ATTO_ACTOR_RESTART_LIMIT
#include <setjmp.h>
#if ATTO_ACTOR_RESTART_LIMIT < 1 || ATTO_ACTOR_RESTART_LIMIT > 128
#error "restart limit must be in 1..128"
#endif
_Thread_local jmp_buf *atto_receiver_fault;
#endif
void atto_panic(int32_t code) {
#ifdef ATTO_ACTOR_RESTART_LIMIT
    if (code == ATTO_PANIC_OVERFLOW && atto_receiver_fault)
        longjmp(*atto_receiver_fault, 1);
#endif
    fflush(stdout);
    fprintf(stderr, "PANIC:%" PRId32 "\n", code);
    exit(101);
}

void atto_unreachable(void) {
    fflush(stdout);
    fputs("PANIC:unreachable\n", stderr);
    exit(102);
}

int main(void) {
    int64_t result = atto_guest_main();
    fflush(stdout);
    fprintf(stderr, "RESULT:%" PRId64 "\n", result);
    return 0;
}
