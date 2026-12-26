/* For named_pipe.py: a service that gives every byte back, and a caller that comes and goes many
 * times. Both are as fast as C is, so the caller often leaves just when the service looks. */
#include "pe_pipe.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int call(const uint8_t *name, size_t len, int turns) {
    PePipeResult r;
    uint8_t got[8];
    for (int i = 0; i < turns; i++) {
        uint64_t pipe = pe_pipe_connect(name, len, 5000, &r);
        if (pipe) pe_pipe_send(pipe, (const uint8_t *)"x", 1, &r);
        while (r.status == PE_PIPE_OK) {
            pe_pipe_recv(pipe, got, sizeof got, &r);
            if (r.status != PE_PIPE_WOULD_BLOCK) break;
            r.status = pe_pipe_wait(5000) ? PE_PIPE_OK : PE_PIPE_BUSY;
        }
        if (r.status != PE_PIPE_OK) return printf("turn %d: status %d, code %d\n", i, r.status, r.code), 1;
        pe_pipe_close(pipe);
    }
    return 0;
}

int main(int count, char **words) {
    if (count < 3) return 2;
    const uint8_t *name = (const uint8_t *)words[2];
    const size_t len = strlen(words[2]);
    if (strcmp(words[1], "call") == 0) return call(name, len, atoi(words[3]));

    PePipeResult r;
    uint64_t callers[64], listener = pe_pipe_listen(name, len, &r);
    int here = 0;
    printf("%d\n", r.status);
    fflush(stdout);
    while (listener) {
        uint64_t one;
        while (here < 64 && (one = pe_pipe_accept(listener, &r))) callers[here++] = one;
        for (int i = 0; i < here; i++) {
            uint8_t bytes[256];
            for (;;) {
                pe_pipe_recv(callers[i], bytes, sizeof bytes, &r);
                if (r.status != PE_PIPE_OK) break;
                pe_pipe_send(callers[i], bytes, r.bytes, &r);
            }
            if (r.status == PE_PIPE_CLOSED) {
                pe_pipe_close(callers[i]);
                callers[i--] = callers[--here];
            }
        }
        pe_pipe_wait(60000);
    }
    return 1;
}
