/* Named pipes of Windows for programs of the same user. No call waits, except pe_pipe_wait and
 * pe_pipe_connect. On other systems every call answers PE_PIPE_UNAVAILABLE: there a socket with
 * a path does this. */
#ifndef PE_PIPE_H
#define PE_PIPE_H

#include <stddef.h>
#include <stdint.h>

#define PE_PIPE_OK 0
#define PE_PIPE_INVALID (-1)      /* A bad address or argument, or a handle that is closed. */
#define PE_PIPE_WOULD_BLOCK (-2)  /* Nothing yet. Try again after pe_pipe_wait. */
#define PE_PIPE_CLOSED (-3)       /* The other end is gone, and everything it sent was read. */
#define PE_PIPE_FAILED (-4)       /* Windows refused. The code says why. */
#define PE_PIPE_TAKEN (-5)        /* Another program has this name. */
#define PE_PIPE_FOREIGN (-6)      /* The pipe belongs to another user, or lets this one not in. */
#define PE_PIPE_ABSENT (-7)       /* No program listens at this address. */
#define PE_PIPE_BUSY (-8)         /* The program at this address did not answer in time. */
#define PE_PIPE_UNAVAILABLE (-10) /* No named pipes on this system. */

typedef struct PePipeResult {
    uint64_t bytes;  /* Read or sent by this call. */
    int32_t status;  /* PE_PIPE_* */
    int32_t code;    /* The error number of Windows, or 0. */
} PePipeResult;

_Static_assert(sizeof(PePipeResult) == 16, "PePipeResult");
_Static_assert(offsetof(PePipeResult, status) == 8, "PePipeResult.status");
_Static_assert(offsetof(PePipeResult, code) == 12, "PePipeResult.code");

/* An address is \\.\pipe\NAME in UTF-8, with at most 256 characters and no slash, backslash or
 * control character in NAME. Handles are never 0, and a closed one is never taken for a new one. */

/* Takes the name for this program. Only processes of the same user can open the pipe, and none
 * from another computer. Returns 0 if any program has the name already. The name is free again
 * when the program ends, however it ends. */
uint64_t pe_pipe_listen(const uint8_t *address, size_t address_len, PePipeResult *out);

/* The next caller, or 0. Call it until PE_PIPE_WOULD_BLOCK. After PE_PIPE_FAILED the caller is
 * still waiting, and the next call tries again. */
uint64_t pe_pipe_accept(uint64_t listener, PePipeResult *out);

/* Opens the pipe of another program, and waits up to wait_ms while that one has no time. Gives up
 * before anything is sent if the pipe belongs to another user. */
uint64_t pe_pipe_connect(const uint8_t *address, size_t address_len, uint32_t wait_ms, PePipeResult *out);

/* Reads what is there. */
void pe_pipe_recv(uint64_t handle, uint8_t *buf, size_t cap, PePipeResult *out);

/* Sends the first bytes of data and says how many. After PE_PIPE_WOULD_BLOCK the next call has to
 * offer the same bytes again. What was sent can still be read after pe_pipe_close. */
void pe_pipe_send(uint64_t handle, const uint8_t *data, size_t len, PePipeResult *out);

/* Sleeps until something happens at any pipe of this program, but at most ms. Returns 1 if
 * something did, else 0. Before it sleeps, each pipe has to have answered PE_PIPE_WOULD_BLOCK, as
 * only then its next event ends the sleep, and it does so once. A pipe that is left with bytes in it
 * ends no sleep. So only one thread of a program should call it. */
int32_t pe_pipe_wait(uint32_t ms);

int32_t pe_pipe_close(uint64_t handle);

#endif
