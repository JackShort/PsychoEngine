/* A game without a picture, for end_session.py: a hidden window that says its handle, and a file that
 * it writes when it is told to end. With "waits" it sleeps until an event comes. */
#include "pe_sdl3_shim.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>

static void save(const char *path) {
    Sleep(700); /* A large save */
    FILE *f = fopen(path, "wb");
    if (!f || fputs("saved", f) < 0 || fclose(f) != 0) exit(4);
}

int main(int argc, char **argv) {
    if (argc < 3 || pe_sdl_init(PE_SDL_INIT_VIDEO) != 0) return 2;
    const char *file = argv[1];
    uint64_t win = pe_sdl_window_create(320, 240, (const uint8_t *)"end session", 11, PE_SDL_WIN_HIDDEN);
    PeSdlSurfaceHandles at;
    if (win == 0 || pe_sdl_window_surface_handles(win, &at) != 0) return 3;
    printf("%llu\n", (unsigned long long)at.handle_a);
    fflush(stdout);

    PeSdlEvent events[1]; /* One place, so that the end needs the last one */
    int waits = strcmp(argv[2], "waits") == 0;
    for (int turn = 0; turn < 2000; turn++) {
        uint32_t n = pe_sdl_poll_events(events, 1, waits ? 5000 : 0);
        for (uint32_t i = 0; i < n; i++) {
            if (events[i].kind != PE_SDL_EV_TERMINATING) continue;
            if (pe_sdl_is_system_ending() == 0u) return 5;
            save(file);
            /* A second look has nothing more, and closing everything works as always */
            if (pe_sdl_poll_events(events, 1, 0) > 1u) return 6;
            pe_sdl_window_destroy(win);
            pe_sdl_quit();
            return 0;
        }
        Sleep(5);
    }
    return 7;
}
