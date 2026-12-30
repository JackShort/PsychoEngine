/* The window of the desktop player without a graphics card, for game_window.py. It is never shown. Prints
 * one line for each thing that is wrong. */
#include "pe_sdl3_shim.h"

#include <SDL3/SDL.h>
#include <stdio.h>
#include <string.h>
#if defined(_WIN32)
#include <windows.h>
#endif

static int wrong;
#define EXPECT(ok, ...) do { if (!(ok)) { wrong++; printf(__VA_ARGS__); printf("\n"); } } while (0)

static void why(char *text, size_t cap) {
    uint64_t n = pe_sdl_last_error((uint8_t *)text, cap - 1u);
    text[n < cap ? n : cap - 1u] = '\0';
}

/* Sends one text, and joins what arrives in `room` places at a time. Answers the number of events. */
static int through(uint32_t type, const char *text, uint32_t kind, size_t room, char *out) {
    SDL_Event ev = { .type = type };
    if (type == SDL_EVENT_DROP_FILE) ev.drop.data = text;
    else ev.text.text = text;
    SDL_Event after = { .type = SDL_EVENT_WINDOW_EXPOSED };
    SDL_PushEvent(&ev);
    SDL_PushEvent(&after);
    int events = 0, more = 1;
    size_t at = 0;
    for (int turn = 0; turn < 100; turn++) {
        PeSdlEvent got[8];
        uint32_t n = pe_sdl_poll_events(got, room, 0);
        for (uint32_t i = 0; i < n; i++) {
            if (got[i].kind == PE_SDL_EV_WIN_EXPOSED && !more) { out[at] = '\0'; return events; }
            if (got[i].kind != kind) continue;
            EXPECT(more, "a text goes on after its end");
            EXPECT(got[i].text_len > 0u && got[i].text_len <= 64u, "%u bytes in one event", got[i].text_len);
            EXPECT((got[i].text[0] & 0xC0) != 0x80, "a character was cut");
            memcpy(out + at, got[i].text, got[i].text_len);
            at += got[i].text_len;
            more = got[i].id_b == 1;
            events++;
        }
    }
    EXPECT(false, "the event after the text never came");
    out[at] = '\0';
    return events;
}

static void texts(void) {
    static char longest[1001], out[1100];
    memset(longest, 'x', 1000);
    longest[1000] = '\0';
    /* Three bytes for each sign, so that 64 falls into one */
    const char *signs = "\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E"
                        "\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E"
                        "\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E\xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E";
    for (size_t room = 1; room <= 8; room += 7) {
        EXPECT(through(SDL_EVENT_DROP_FILE, longest, PE_SDL_EV_DROP_FILE, room, out) == 16, "a path of 1000 letters takes 16 events");
        EXPECT(!strcmp(out, longest), "a path arrives whole, not as %s", out);
        EXPECT(through(SDL_EVENT_TEXT_INPUT, signs, PE_SDL_EV_TEXT_INPUT, room, out) == 2, "24 signs take two events");
        EXPECT(!strcmp(out, signs), "signs arrive whole");
        EXPECT(through(SDL_EVENT_TEXT_INPUT, longest + 936, PE_SDL_EV_TEXT_INPUT, room, out) == 1, "64 letters need one event");
        EXPECT(through(SDL_EVENT_TEXT_INPUT, "a", PE_SDL_EV_TEXT_INPUT, room, out) == 1 && !strcmp(out, "a"), "one letter");
    }
}

static uint64_t hidden(uint32_t w, uint32_t h, uint32_t flags) {
    return pe_sdl_window_create(w, h, (const uint8_t *)"window", 6, PE_SDL_WIN_HIDDEN | PE_SDL_WIN_RESIZABLE | flags);
}

#if defined(_WIN32)
/* Query the hidden window without moving the system pointer or keyboard. */
static int hit(HWND hwnd, int x, int y) {
    return (int)SendMessageW(hwnd, WM_NCHITTEST, 0, MAKELPARAM(x,y));
}

static void frame_hits(uint64_t win) {
    PeSdlSurfaceHandles handles = {0};
    EXPECT(pe_sdl_window_surface_handles(win, &handles) == 0, "no native handle");
    HWND hwnd = (HWND)(uintptr_t)handles.handle_a;
    RECT r;
    if (!hwnd || !GetWindowRect(hwnd, &r)) { EXPECT(false, "no window frame"); return; }
    int x = (r.left + r.right) / 2, y = (r.top + r.bottom) / 2;
    SDL_Keymod saved = SDL_GetModState();
    SDL_SetModState(SDL_KMOD_NONE);
    for (int pass = 0; pass < 3; ++pass) {
        if (pass) EXPECT(pe_sdl_window_set_draggable(win, pass == 1 ? 1u : 0u) == 0, "cannot change Alt+drag");
        EXPECT(hit(hwnd,r.left+2,y) == HTLEFT && hit(hwnd,r.right-2,y) == HTRIGHT, "missing horizontal resize");
        EXPECT(hit(hwnd,x,r.top+2) == HTTOP && hit(hwnd,x,r.bottom-2) == HTBOTTOM, "missing vertical resize");
        EXPECT(hit(hwnd,r.right-2,r.bottom-2) == HTBOTTOMRIGHT, "missing corner");
        EXPECT(hit(hwnd,x,y) == HTCLIENT, "game area is not interactive");
        SDL_SetModState(SDL_KMOD_LALT);
        EXPECT(hit(hwnd,x,y) == (pass == 1 ? HTCAPTION : HTCLIENT), "Alt+drag state %d", pass);
        EXPECT(hit(hwnd,r.left+2,y) == HTLEFT, "Alt steals resize");
        SDL_SetModState(SDL_KMOD_NONE);
    }
    SDL_SetModState(saved);
}
#endif

/* The window has no keyboard here, so nothing is taken from anybody. SDL only notes what it is to do. */
static void mouse_and_typing(uint64_t win) {
    int count = 0;
    SDL_Window **all = SDL_GetWindows(&count);
    SDL_Window *own = count == 1 ? all[0] : NULL;
    SDL_free(all);
    EXPECT(pe_sdl_window_set_cursor_mode(win, PE_SDL_CURSOR_CAPTURED) == 0 && SDL_GetWindowRelativeMouseMode(own), "the mouse is not held");
    EXPECT(pe_sdl_window_set_cursor_mode(win, PE_SDL_CURSOR_HIDDEN) == 0, "the mouse is not hidden");
    EXPECT(!SDL_GetWindowRelativeMouseMode(own) && !SDL_GetWindowMouseGrab(own) && !SDL_CursorVisible(), "a hidden mouse is held, or can be seen");
    EXPECT(pe_sdl_window_set_cursor_mode(win, PE_SDL_CURSOR_CAPTURED) == 0 && pe_sdl_window_set_cursor_mode(win, PE_SDL_CURSOR_VISIBLE) == 0
           && !SDL_GetWindowRelativeMouseMode(own) && !SDL_GetWindowMouseGrab(own) && SDL_CursorVisible(), "the mouse is not free again");
    EXPECT(pe_sdl_window_set_cursor_mode(win, 7u) == -1 && pe_sdl_window_set_cursor_mode(99u, PE_SDL_CURSOR_VISIBLE) == -1, "a mode or a window that is not there");

    EXPECT(!SDL_TextInputActive(own), "somebody writes from the start");
    EXPECT(pe_sdl_window_set_ime(win, 1u) == 0 && SDL_TextInputActive(own), "nobody can write");
    EXPECT(pe_sdl_window_set_ime(win, 0u) == 0 && !SDL_TextInputActive(own), "writing does not end");
}

/* With SDL's driver that has no desktop, so that the clipboard of this computer stays as it is. */
static void clipboard(void) {
    uint8_t out[64];
    EXPECT(pe_sdl_clipboard_write((const uint8_t *)"a", 1) == -1 && pe_sdl_clipboard_read(out, sizeof out) == 0u, "a clipboard without SDL");
    SDL_SetHint(SDL_HINT_VIDEO_DRIVER, "dummy");
    if (pe_sdl_init(PE_SDL_INIT_VIDEO) != 0 || strcmp(SDL_GetCurrentVideoDriver(), "dummy")) {
        EXPECT(false, "SDL does not start without a desktop");
        return;
    }
    EXPECT(pe_sdl_clipboard_read(out, sizeof out) == 0u, "there is something before anybody copied");
    const char said[] = "Gr\xC3\xBC\xC3\x9F" "e\0, two\nlines";
    const char *kept = "Gr\xC3\xBC\xC3\x9F" "e, two\nlines";
    size_t n = strlen(kept);
    EXPECT(pe_sdl_clipboard_write((const uint8_t *)said, sizeof said - 1u) == 0, "nothing is copied");
    EXPECT(pe_sdl_clipboard_read(NULL, 0) == n, "the length alone");
    memset(out, '#', sizeof out);
    EXPECT(pe_sdl_clipboard_read(out, sizeof out) == n && !memcmp(out, kept, n) && out[n] == '#', "another text comes back");
    memset(out, '#', sizeof out);
    EXPECT(pe_sdl_clipboard_read(out, 4u) == n && !memcmp(out, kept, 4u) && out[4] == '#', "more than there is room for");
    EXPECT(pe_sdl_clipboard_write(NULL, 0) == 0 && pe_sdl_clipboard_read(out, sizeof out) == 0u, "an empty text");
    pe_sdl_quit();
}

int main(void) {
    char text[400];
    EXPECT(hidden(320, 240, 0) == 0u, "a window before SDL was started");
    why(text, sizeof text);
    EXPECT(text[0] != '\0', "no reason why there is no window");
    if (pe_sdl_init(PE_SDL_INIT_VIDEO) != 0) {
        why(text, sizeof text);
        printf("SDL does not start: %s\n", text);
        return 2;
    }
    const char *touch = SDL_GetHint(SDL_HINT_TOUCH_MOUSE_EVENTS);
    EXPECT(touch && !strcmp(touch, "0"), "a finger is a mouse as well");

    SDL_DisplayID screen = SDL_GetPrimaryDisplay();
    float scale = SDL_GetDisplayContentScale(screen);
    SDL_Rect part;
    SDL_GetDisplayUsableBounds(screen, &part);
    uint64_t win = hidden(400, 300, 0);
    PeSdlWindowState at;
    EXPECT(win != 0u && pe_sdl_window_state(win, &at) == 0, "a window of 400x300");
    EXPECT(at.logical_w == (uint32_t)(400.f * scale + .5f) && at.logical_h == (uint32_t)(300.f * scale + .5f),
           "400x300 at a scale of %g is %ux%u", scale, at.logical_w, at.logical_h);
    EXPECT(at.pixel_w == at.logical_w && at.pixel_h == at.logical_h, "%u pixels in a width of %u", at.pixel_w, at.logical_w);

    uint64_t large = hidden(16000, 12000, PE_SDL_WIN_FITS);
    PeSdlWindowState fits;
    EXPECT(large != 0u && pe_sdl_window_state(large, &fits) == 0, "a large window");
    EXPECT((int)fits.logical_w <= part.w && (int)fits.logical_h < part.h, "%ux%u on a screen with %dx%d free", fits.logical_w, fits.logical_h, part.w, part.h);
    pe_sdl_window_destroy(large);

    EXPECT(at.mode == PE_SDL_MODE_WINDOWED, "it opens as mode %u", at.mode);
#if defined(_WIN32)
    frame_hits(win);
#endif
    EXPECT(pe_sdl_window_set_mode(win, PE_SDL_MODE_BORDERLESS) == 0, "full screen without a frame is refused");
    pe_sdl_window_state(win, &at);
    EXPECT(at.mode == PE_SDL_MODE_BORDERLESS, "it fills the screen as mode %u", at.mode);
    /* Somebody else brings it back, as the buttons of a window do. */
    int count = 0;
    SDL_Window **all = SDL_GetWindows(&count);
    EXPECT(count == 1 && SDL_SetWindowFullscreen(all[0], false) && SDL_SyncWindow(all[0]), "%d windows", count);
    SDL_free(all);
    pe_sdl_window_state(win, &at);
    EXPECT(at.mode == PE_SDL_MODE_WINDOWED, "mode %u is only what was asked for", at.mode);
#if defined(_WIN32)
    frame_hits(win);
#endif
    EXPECT(pe_sdl_window_set_mode(win, 9u) == -1, "there is no mode 9");
    EXPECT(pe_sdl_window_has_fullscreen(99u) == 0u, "there is no window 99");
    if (pe_sdl_window_has_fullscreen(win) == 0u) {
        why(text, sizeof text);
        EXPECT(text[0] != '\0', "no reason why the screen cannot be had");
    }

    mouse_and_typing(win);
    texts();

    uint64_t more[8];
    for (int i = 0; i < 7; i++) more[i] = hidden(64, 48, 0);
    EXPECT(more[6] != 0u && hidden(64, 48, 0) == 0u, "a ninth window");
    why(text, sizeof text);
    EXPECT(strstr(text, "8 windows"), "a ninth window is refused because of: %s", text);
    pe_sdl_quit();
    EXPECT(pe_sdl_was_initialized() == 0u, "SDL still runs");
    clipboard();
    return wrong != 0;
}
