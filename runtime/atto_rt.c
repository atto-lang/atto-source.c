/* atto_rt.c: hosted runtime profile (stdio, exit) for attoc-c output.
 *
 * Observable contract, shared with the parity harness:
 *   - prints go to stdout, unbuffered relative to the panic message;
 *   - a panic writes "PANIC:<code>" to stderr and exits with status 101;
 *   - an Error that main does not trap writes its message and then "UNCAUGHT"
 *     to stderr and exits with status 103;
 *   - a panic in an actor's turn writes "ACTOR:<n> PANIC:<code> RESTARTED" or
 *     "... ENDED" to stderr, and the program goes on;
 *   - mail that an ended actor never handled is counted at the end, in
 *     "ACTOR:<n> ABANDONED:<messages>" on stderr;
 *   - a normal return writes "RESULT:<main result>" to stderr and exits 0.
 */
#include "atto_rt.h"
#include "atto_rt_f64.h"
#include "atto_rt_str.h"
#include "atto_rt_obj.h"

#include <inttypes.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

void atto_print_i64(int64_t value) { printf("%" PRId64, value); }

/* Shortest decimal, of at least two digits, that reads back as `v`, which is
 * finite and positive. Fills `digits` and returns the power of ten of the
 * first one. */
static int shortest_digits(double v, char digits[18]) {
    char text[32];
    int n = 1;
    for (;;) {
        ++n; /* 17 digits always read back */
        snprintf(text, sizeof text, "%.*e", n - 1, v);
        if (n == 17 || strtod(text, NULL) == v) break;
        /* Below a power of two the gap between doubles halves, so the nearest
         * n-digit decimal can miss while the next one up still reads back. */
        int i = n; /* text is d.ddd e+xx: digits at 0 and 2..n */
        while (i >= 0 && (text[i] == '9' || text[i] == '.')) {
            if (text[i] == '9') text[i] = '0';
            --i;
        }
        if (i < 0) continue; /* all nines: fewer digits were already tried */
        ++text[i];
        if (strtod(text, NULL) == v) break;
    }
    digits[0] = text[0];
    memcpy(digits + 1, text + 2, (size_t)n - 1);
    digits[n] = '\0';
    return (int)strtol(strchr(text, 'e') + 1, NULL, 10);
}

void atto_print_f64(double value) {
    char digits[18];
    if (value != value) {
        fputs("NaN", stdout);
        return;
    }
    if (value < 0 || (value == 0 && 1 / value < 0)) {
        putchar('-');
        value = -value;
    }
    if (value == 0) {
        fputs("0.0", stdout);
        return;
    }
    if (value > DBL_MAX) {
        fputs("Infinity", stdout);
        return;
    }
    const int e = shortest_digits(value, digits);
    const int n = (int)strlen(digits);
    if (e < -3 || e >= 7) {
        printf("%c.%sE%d", digits[0], digits + 1, e);
    } else if (e < 0) {
        /* 1.0E-3 is written 0.001, without the padding zero. */
        const int shown = n == 2 && digits[1] == '0' ? 1 : n;
        printf("0.%.*s%.*s", -e - 1, "00", shown, digits);
    } else if (n > e + 1) {
        printf("%.*s.%s", e + 1, digits, digits + e + 1);
    } else {
        printf("%s%.*s.0", digits, e + 1 - n, "000000");
    }
}

void atto_print_bool(int32_t value) { fputs(value ? "true" : "false", stdout); }

void atto_print_str(const unsigned char *bytes, uint32_t len) {
    if (len) fwrite(bytes, 1, len, stdout);
}

static atto_slot heap[ATTO_HEAP_BYTES / 8];
static atto_area area = {heap, 0};

void atto_area_swap(atto_area *other) {
    const atto_area mine = area;
    area = *other;
    *other = mine;
}

void atto_heap_init(uint32_t used) {
    area.used = used < ATTO_HEAP_BYTES ? (used + 7) & ~UINT32_C(7) : ATTO_HEAP_BYTES;
}

/* `size` is a multiple of 8. */
static atto_slot *take(uint32_t size) {
    atto_slot *p = area.slots + area.used / 8;
    if (size > ATTO_HEAP_BYTES - area.used) atto_panic(ATTO_PANIC_HEAP);
    area.used += size;
    return p;
}

unsigned char *atto_alloc(uint32_t size) {
    return (unsigned char *)take(size);
}

atto_slot *atto_object(uint32_t fields) {
    atto_slot *p = take(fields * 8);
    memset(p, 0, fields * sizeof *p);
    return p;
}

void atto_print_newline(void) { putchar('\n'); }

/* On BSD systems, which include macOS, `setjmp` also saves the signal mask. That
 * takes a system call for every message, and nothing here changes the mask. */
#if defined(__APPLE__) || defined(__FreeBSD__) || defined(__NetBSD__) || defined(__OpenBSD__)
#define turn_setjmp _setjmp
#define turn_longjmp _longjmp
#else
#define turn_setjmp setjmp
#define turn_longjmp longjmp
#endif

/* Set while a turn runs: where its panic goes, and which one it was. */
static jmp_buf turn_start;
static int32_t in_turn;
static int32_t turn_panic;

int32_t atto_attempt(void (*turn)(void)) {
    turn_panic = 0;
    in_turn = 1;
    if (turn_setjmp(turn_start) == 0) turn();
    in_turn = 0;
    return turn_panic;
}

/* Processor time, which stands still while the process does not run. So an actor
 * may end sooner than by elapsed time, but never gets more restarts. Without a
 * clock all failures count as simultaneous. */
int64_t atto_elapsed_ms(void) {
    const clock_t t = clock();
    return t == (clock_t)-1 ? 0 : (int64_t)((double)t * 1000 / (double)CLOCKS_PER_SEC);
}

void atto_report_failure(uint32_t actor, int32_t code, int32_t ended) {
    fflush(stdout);
    fprintf(stderr, "ACTOR:%" PRIu32 " PANIC:%" PRId32 " %s\n", actor, code, ended ? "ENDED" : "RESTARTED");
}

void atto_report_abandoned(uint32_t actor, int64_t messages) {
    fflush(stdout);
    fprintf(stderr, "ACTOR:%" PRIu32 " ABANDONED:%" PRId64 "\n", actor, messages);
}

void atto_panic(int32_t code) {
    if (in_turn) {
        turn_panic = code;
        turn_longjmp(turn_start, 1);
    }
    fflush(stdout);
    fprintf(stderr, "PANIC:%" PRId32 "\n", code);
    exit(101);
}

void atto_uncaught(atto_str message) {
    fflush(stdout);
    fputs("Error: ", stderr);
    if (message.len) fwrite(message.ptr, 1, message.len, stderr);
    fputs("\nUNCAUGHT\n", stderr);
    exit(103);
}

void atto_unreachable(void) {
    fflush(stdout);
    fputs("PANIC:unreachable\n", stderr);
    exit(102);
}

/* A C program that links Atto library units has its own main. */
#ifndef ATTO_RT_NO_MAIN
int main(void) {
    int64_t result = atto_guest_main();
    fflush(stdout);
    fprintf(stderr, "RESULT:%" PRId64 "\n", result);
    return 0;
}
#endif
