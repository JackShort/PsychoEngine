/* PsychoEngine Phase 1 — Windows-only SDL3 desktop helpers.
 * Replaces crates/desktop/src/{backdrop.rs, console.rs, system.rs} Win32 boilerplate:
 * - Black initial class brush before first GPU frame (backdrop.rs)
 * - Parent console attachment & headless window-station check (console.rs)
 * - WM_QUERYENDSESSION / WM_ENDSESSION clean shutdown via SDL_SetWindowsMessageHook (system.rs)
 */
#if defined(_WIN32)
#include "pe_sdl3_shim.h"
#include <SDL3/SDL_events.h>
#include <SDL3/SDL_system.h>
#include <windows.h>

static bool SDLCALL pe_win_msg_hook(void *userdata, MSG *msg) {
    (void)userdata;
    if (!msg) return true;
    if (msg->message == WM_QUERYENDSESSION) {
        return true;
    }
    if (msg->message == WM_ENDSESSION && msg->wParam != 0) {
        SDL_Event ev;
        SDL_zero(ev);
        ev.type = SDL_EVENT_TERMINATING;
        SDL_PushEvent(&ev);
    }
    return true;
}

void pe_sdl_win_install_endsession_hook(void) {
    SDL_SetWindowsMessageHook(pe_win_msg_hook, NULL);
}

void pe_sdl_win_attach_console(void) {
    DWORD std_ids[3] = { STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE };
    HANDLE saved[3] = { NULL, NULL, NULL };
    for (int i = 0; i < 3; i++) {
        HANDLE h = GetStdHandle(std_ids[i]);
        DWORD ftype = GetFileType(h);
        if (ftype != FILE_TYPE_UNKNOWN || GetLastError() == NO_ERROR) {
            saved[i] = h;
        } else {
            SetStdHandle(std_ids[i], NULL);
        }
    }
    AttachConsole(ATTACH_PARENT_PROCESS);
    for (int i = 0; i < 3; i++) {
        if (saved[i] != NULL) SetStdHandle(std_ids[i], saved[i]);
    }
}

uint32_t pe_sdl_win_station_visible(void) {
    HWINSTA ws = GetProcessWindowStation();
    if (!ws) return 0u;
    USEROBJECTFLAGS uof;
    DWORD needed = 0;
    if (!GetUserObjectInformationW(ws, UOI_FLAGS, &uof, sizeof(uof), &needed)) return 0u;
    return (uof.dwFlags & WSF_VISIBLE) != 0 ? 1u : 0u;
}

void pe_sdl_win_black_backdrop(uint64_t hwnd_raw) {
    HWND hwnd = (HWND)(uintptr_t)hwnd_raw;
    if (!hwnd) return;
    SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, (LONG_PTR)GetStockObject(BLACK_BRUSH));
    RedrawWindow(hwnd, NULL, NULL, RDW_INVALIDATE | RDW_ERASE | RDW_ERASENOW);
}
#endif
