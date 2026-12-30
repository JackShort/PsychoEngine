/* PsychoEngine Phase 1 — Windows-only SDL3 desktop helpers.
 * Replaces crates/desktop/src/{backdrop.rs, console.rs, system.rs} Win32 boilerplate:
 * - Black initial class brush before first GPU frame (backdrop.rs)
 * - Parent console attachment & headless window-station check (console.rs)
 * - WM_QUERYENDSESSION / WM_ENDSESSION: time to write the saves before Windows ends the game (system.rs)
 */
#if defined(_WIN32)
#include "pe_sdl3_shim.h"
#include <SDL3/SDL_events.h>
#include <SDL3/SDL_keyboard.h>
#include <SDL3/SDL_system.h>
#include <SDL3/SDL_video.h>
#include <windows.h>

/* In pe_sdl3_shim.c. */
void pe_sdl_system_ends(void);
void pe_sdl_win_watch_session(SDL_Window *win);
bool pe_sdl_win_set_draggable(SDL_Window *win, bool enabled);
bool pe_sdl_win_fetch(void (*fetch)(void *), void *arg);

/* When somebody signs out or shuts down, Windows sends WM_ENDSESSION straight to the window's
 * procedure and may end the program as soon as that returns. It comes in the middle of fetching
 * events. So events are fetched on a stack of their own: the message stays open there, and
 * pe_sdl_win_fetch returns to the game, which saves and exits as for a closed window. Windows waits
 * for that about five seconds.
 */
#define PE_FETCH_STACK (1024u * 1024u) /* as much as a program has, since drivers hook into windows */

static void  *g_game_stack;
static void  *g_fetch_stack;
static bool   g_fetching;
static bool   g_held;
static void (*g_fetch)(void *);
static void  *g_fetch_arg;

static const wchar_t PE_SDL_PROC[] = L"PsychoEngine.SdlProc";
static const wchar_t PE_ALT_DRAG[] = L"PsychoEngine.AltDrag";

/* On Windows, SDL_HITTEST_NORMAL is HTCLIENT even over the standard
 * decoration. Keep native hit testing and promote only client points
 * to caption drags when an application explicitly enables Alt+drag. */
bool pe_sdl_win_set_draggable(SDL_Window *win, bool enabled) {
    HWND hwnd = (HWND)SDL_GetPointerProperty(SDL_GetWindowProperties(win), SDL_PROP_WINDOW_WIN32_HWND_POINTER, NULL);
    if (!hwnd || !GetPropW(hwnd, PE_SDL_PROC)) return false;
    if (enabled) return SetPropW(hwnd, PE_ALT_DRAG, (HANDLE)(uintptr_t)1) != 0;
    RemovePropW(hwnd, PE_ALT_DRAG);
    return true;
}

static LRESULT CALLBACK pe_win_proc(HWND hwnd, UINT msg, WPARAM wide, LPARAM lng) {
    WNDPROC sdl = (WNDPROC)GetPropW(hwnd, PE_SDL_PROC);
    switch (msg) {
        case WM_QUERYENDSESSION:
            return TRUE; /* A game has nothing to object. The player already chose to leave. */
        case WM_ENDSESSION:
            if (wide == 0) return 0; /* Another program called it off. */
            pe_sdl_system_ends();
            if (g_fetching && !g_held && GetCurrentFiber() == g_fetch_stack) {
                g_held = true;
                SwitchToFiber(g_game_stack);
            }
            return 0;
        case WM_NCDESTROY:
            RemovePropW(hwnd, PE_ALT_DRAG);
            RemovePropW(hwnd, PE_SDL_PROC);
            break;
        default:
            break;
    }
    LRESULT result = sdl ? CallWindowProcW(sdl, hwnd, msg, wide, lng) : DefWindowProcW(hwnd, msg, wide, lng);
    if (msg == WM_NCHITTEST && result == HTCLIENT && GetPropW(hwnd, PE_ALT_DRAG)) {
        SDL_Keymod mod = SDL_GetModState();
        if ((mod & SDL_KMOD_ALT) != 0 && (mod & (SDL_KMOD_CTRL | SDL_KMOD_GUI)) == 0) return HTCAPTION;
    }
    return result;
}

void pe_sdl_win_watch_session(SDL_Window *win) {
    HWND hwnd = (HWND)SDL_GetPointerProperty(SDL_GetWindowProperties(win), SDL_PROP_WINDOW_WIN32_HWND_POINTER, NULL);
    if (!hwnd || GetPropW(hwnd, PE_SDL_PROC)) return;
    LONG_PTR sdl = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
    if (sdl && SetPropW(hwnd, PE_SDL_PROC, (HANDLE)sdl)) SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)pe_win_proc);
}

static void CALLBACK pe_fetch_loop(void *arg) {
    (void)arg;
    for (;;) {
        g_fetch(g_fetch_arg);
        g_fetching = false;
        SwitchToFiber(g_game_stack);
    }
}

bool pe_sdl_win_fetch(void (*fetch)(void *), void *arg) {
    if (g_held) return false;
    if (!g_fetch_stack) {
        if (!g_game_stack) g_game_stack = IsThreadAFiber() ? GetCurrentFiber() : ConvertThreadToFiberEx(NULL, FIBER_FLAG_FLOAT_SWITCH);
        if (g_game_stack) g_fetch_stack = CreateFiberEx(0, PE_FETCH_STACK, FIBER_FLAG_FLOAT_SWITCH, pe_fetch_loop, NULL);
    }
    if (!g_fetch_stack || GetCurrentFiber() != g_game_stack) {
        /* Without a stack of their own events still come, only the end of the session does not wait. */
        fetch(arg);
        return true;
    }
    g_fetch = fetch;
    g_fetch_arg = arg;
    g_fetching = true;
    SwitchToFiber(g_fetch_stack);
    return !g_held;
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
    /* With both outputs given there is nothing to find. A worker started that way outlives the
     * terminal: attached to it, it would end with the terminal or keep its window open. */
    if (saved[1] != NULL && saved[2] != NULL) return;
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
