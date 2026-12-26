/* For endless_script.py. With -DGAME it is a library that looks like the scripts of a game, whose calls find no
 * end in several ways. Otherwise it is a player that calls it through the loader of `packages/pe-script`. */
#if defined(_WIN32)
#include <windows.h>
#include <process.h>
#define SHOWN __declspec(dllexport)
#define NOINLINE __declspec(noinline)
#define LOCAL __declspec(thread)
#define _setjmp_ setjmp
#define _longjmp_ longjmp
#else
#include <pthread.h>
#define SHOWN __attribute__((visibility("default")))
#define NOINLINE __attribute__((noinline))
#define LOCAL __thread
#define _setjmp_ _setjmp
#define _longjmp_ _longjmp
#endif
#include <setjmp.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { SMALL, WIDE, HUGE_ROWS, UNEVEN, MEMORY, KINDS, BAD_INDEX = KINDS, BAD_ADDRESS };
#define ENDLESS 1000000000

#if defined(GAME)
/* A fault goes back to the entry of the library by a jump, as Venom's do. */
static LOCAL jmp_buf way_out;
static LOCAL int code;
static LOCAL const char* reason = "";

static NOINLINE void fault(const char* why) {
    volatile char room[16000]; /* Finding the words takes some room too. */
    for (size_t i = 0; i < sizeof(room); i += 512) room[i] = why[0];
    code = 101;
    reason = why;
    _longjmp_(way_out, 1);
}

#if defined(_MSC_VER)
#pragma warning(disable : 4717) /* Yes, all of them call themselves on every way. */
#endif

/* `below` is a value of the caller, so no call can be left out and no frame be used again. */
static NOINLINE int64_t small(int64_t n, volatile int64_t* below) {
    volatile int64_t own = *below + 1;
    return n == 0 ? own : small(n - 1, &own) + own * 0;
}
static NOINLINE int64_t wide(int64_t n, volatile int64_t* below) {
    volatile int64_t own[640];
    own[n % 640] = *below + 1;
    return n == 0 ? own[0] : wide(n - 1, &own[n % 640]) + own[n % 640] * 0;
}
static NOINLINE int64_t huge_rows(int64_t n, volatile int64_t* below) {
    volatile int64_t own[9000];
    own[n % 9000] = *below + 1;
    return n == 0 ? own[0] : huge_rows(n - 1, &own[n % 9000]) + own[n % 9000] * 0;
}
static NOINLINE int64_t uneven(int64_t n, volatile int64_t* below, int64_t a, int64_t b, int64_t c, int64_t d, int64_t e) {
    volatile int64_t own = *below + a;
    return n == 0 ? own : uneven(n - 1, &own, b, c, d, e, a) + own * 0;
}
/* The system asks for more of the stack than this function, so mostly it is the one that finds no room. */
static NOINLINE int64_t memory(int64_t n, volatile int64_t* below) {
    volatile int64_t own = *below + 1;
    volatile char* block = malloc((size_t)(16 + n % 300));
    if (!block) return 0;
    block[0] = 0;
    int64_t sum = n == 0 ? own : memory(n - 1, &own) + own * 0;
    free((void*)block);
    return sum;
}

typedef struct {
    int64_t (*code)(uint64_t, uint64_t);
    uint64_t env;
} TooDeep;
static int64_t calls_itself(uint64_t at, uint64_t env) {
    (void)at, (void)env;
    fault("pe_game_entry.script_calls_itself");
    return 0;
}

SHOWN uint64_t pe_game_shape(void) { return 7; }
SHOWN uint64_t pe_game_make(void) { return 1; }
SHOWN uint64_t pe_game_copy(uint64_t from) { return from; }
SHOWN void pe_game_drop(uint64_t which) { (void)which; }
SHOWN void pe_game_too_deep(uint64_t at) { *(TooDeep*)(uintptr_t)at = (TooDeep){calls_itself, 0}; }
SHOWN int32_t t_last_trap_code(void) { return code; }
SHOWN const char* t_last_trap_msg(void) { return reason; }
SHOWN int64_t pe_game_enter(uint64_t live, const void* lent) {
    const int64_t* call = lent;
    volatile int64_t none = 0;
    (void)live;
    code = 0;
    if (_setjmp_(way_out)) return 0;
    switch (call[0]) {
        case SMALL: return small(call[1], &none);
        case WIDE: return wide(call[1], &none);
        case HUGE_ROWS: return huge_rows(call[1], &none);
        case UNEVEN: return uneven(call[1], &none, 1, 2, 3, 4, 5);
        case MEMORY: return memory(call[1], &none);
        case BAD_INDEX: fault("index 7 out of bounds for len 0"); return 0;
        case BAD_ADDRESS: return *(volatile int64_t*)(uintptr_t)(8 + none);
    }
    return -1;
}

#else

int32_t pe_script_dl_open(const uint8_t* path, size_t len, uint64_t* handle, uint8_t* err, size_t cap, uint64_t* err_len);
int32_t pe_script_dl_open_game(uint64_t handle, const uint8_t* prefix, size_t len, uint64_t shape, uint64_t* game);
uint64_t pe_script_dl_game_gates(void);

static const char* library;

typedef struct {
    uint64_t game;
    const uint64_t* gates;
} Game;

static Game load(void) {
    Game g = {0};
    uint64_t handle = 0, size = 0;
    uint8_t err[300] = {0};
    if (pe_script_dl_open((const uint8_t*)library, strlen(library), &handle, err, sizeof(err) - 1, &size) != 0) {
        printf("%s\n", (const char*)err);
        exit(3);
    }
    if (pe_script_dl_open_game(handle, (const uint8_t*)"t", 1, 7, &g.game) != 0) exit(3);
    g.gates = (const uint64_t*)(uintptr_t)pe_script_dl_game_gates();
    return g;
}
static int64_t enter(Game g, int64_t kind, int64_t depth) {
    int64_t call[2] = {kind, depth};
    return ((int64_t (*)(uint64_t, uint64_t, const void*))(uintptr_t)g.gates[2])(g.game, 1, call);
}
static void stops(Game g, int64_t kind, const char* want) {
    char why[1032] = {0};
    int64_t got = enter(g, kind, ENDLESS);
    for (uint64_t i = 0; i < 128; i++) {
        uint64_t word = ((uint64_t (*)(uint64_t, uint64_t))(uintptr_t)g.gates[8])(g.game, i);
        memcpy(why + i * 8, &word, 8);
        if (!word) break;
    }
    if (got >= 0 || strcmp(why, want) != 0) {
        printf("kind %d answers %d: %s\n", (int)kind, (int)got, why);
        exit(1);
    }
}
/* Every way without an end, and after each one the script still works and still fails in other ways. */
static void play(Game g, int rounds, int first, int last) {
    for (int r = 0; r < rounds; r++) {
        for (int kind = first; kind <= last; kind++) {
            stops(g, kind, "pe_game_entry.script_calls_itself");
            if (enter(g, SMALL, 100) != 101) {
                printf("after kind %d a script no longer works\n", kind);
                exit(1);
            }
            stops(g, BAD_INDEX, "index 7 out of bounds for len 0");
        }
    }
}

typedef struct {
    Game game;
    int first, last;
} Job;
#if defined(_WIN32)
typedef HANDLE Thread;
static unsigned __stdcall work(void* job) {
    play(((Job*)job)->game, 10, ((Job*)job)->first, ((Job*)job)->last);
    return 0;
}
static Thread begin(Job* job, unsigned stack) { return (HANDLE)_beginthreadex(NULL, stack, work, job, STACK_SIZE_PARAM_IS_A_RESERVATION, NULL); }
static void join(Thread t) { WaitForSingleObject(t, INFINITE); }
#else
typedef pthread_t Thread;
static void* work(void* job) {
    play(((Job*)job)->game, 10, ((Job*)job)->first, ((Job*)job)->last);
    return NULL;
}
static Thread begin(Job* job, unsigned stack) {
    pthread_attr_t how;
    pthread_t t;
    pthread_attr_init(&how);
    pthread_attr_setstacksize(&how, stack);
    if (pthread_create(&t, &how, work, job) != 0) exit(3);
    return t;
}
static void join(Thread t) { pthread_join(t, NULL); }
#endif

#if defined(_MSC_VER)
#pragma warning(disable : 4717)
#endif
static NOINLINE int64_t engine_itself(volatile int64_t* below) {
    volatile int64_t own = *below + 1;
    return engine_itself(&own) + own;
}

int main(int count, char** args) {
    if (count < 3) return 2;
    library = args[1];
    Game game = load();
    if (!strcmp(args[2], "first")) play(game, 3, SMALL, UNEVEN);
    if (!strcmp(args[2], "threads") || !strcmp(args[2], "memory")) {
        /* The reason of a stop lies in the game, so each thread has one of its own. */
        static const unsigned stacks[] = {8u << 20, 1u << 20, 2u << 20, 8u << 20, 512u << 10, 8u << 20};
        int wants_memory = args[2][0] == 'm';
        Job jobs[6];
        Thread threads[6];
        for (int i = 0; i < 6; i++) jobs[i] = (Job){load(), wants_memory ? MEMORY : SMALL, wants_memory ? MEMORY : UNEVEN};
        for (int i = 0; i < 6; i++) threads[i] = begin(&jobs[i], stacks[i]);
        for (int i = 0; i < 6; i++) join(threads[i]);
    }
    volatile int64_t none = 0;
    if (!strcmp(args[2], "address") || !strcmp(args[2], "engine")) {
        stops(game, SMALL, "pe_game_entry.script_calls_itself");
        printf("alive\n");
        fflush(stdout);
        if (args[2][0] == 'a') enter(game, BAD_ADDRESS, 0);
        else engine_itself(&none);
    }
    printf("done\n");
    return 0;
}
#endif
