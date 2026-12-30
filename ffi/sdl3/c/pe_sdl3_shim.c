/* PsychoEngine Phase 1 — SDL3 3.4 Native C23 Shim.
 *
 * Implements:
 * - Zero-window headless bypass tracking (`pe_sdl_was_initialized() == 0` until `pe_sdl_init`).
 * - Window + native surface handle extraction (Metal/Win32/Wayland/X11) + HDR/DPI/occlusion.
 * - Pointer lock (relative mouse mode -> confined grab fallback), IME, Alt+drag hit test.
 * - Standard W3C Gamepad enumeration + cross-platform rumble (`SDL_RumbleGamepad`, incl. macOS).
 * - A lock-free ring of sound (`pe_sound_ring.h`) that `SDL_OpenAudioDeviceStream` reads on the device's thread.
 * - System clipboard (`SDL_SetClipboardText`/`SDL_GetClipboardText`).
 */
#include "pe_sdl3_shim.h"
#include "pe_sound_ring.h"

#include <SDL3/SDL.h>
#include <SDL3/SDL_audio.h>
#include <SDL3/SDL_clipboard.h>
#include <SDL3/SDL_events.h>
#include <SDL3/SDL_gamepad.h>
#include <SDL3/SDL_hints.h>
#include <SDL3/SDL_init.h>
#include <SDL3/SDL_keyboard.h>
#include <SDL3/SDL_messagebox.h>
#include <SDL3/SDL_metal.h>
#include <SDL3/SDL_mouse.h>
#include <SDL3/SDL_properties.h>
#include <SDL3/SDL_surface.h>
#include <SDL3/SDL_system.h>
#include <SDL3/SDL_video.h>

#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#if defined(__APPLE__)
#include <dlfcn.h>
#include <unistd.h>
#endif
#if defined(_WIN32)
#include <windows.h>
#else
#include <errno.h>
#include <poll.h>
#endif

#define PE_SDL_MAX_WINDOWS 8u
#define PE_SDL_MAX_PADS    16u
#define PE_SDL_MAX_AUDIO   4u
#define PE_SDL_MAX_MICS    4u

typedef struct {
    SDL_Window   *win;
    SDL_MetalView metal_view;
    uint32_t      mode;
    bool          draggable;
    bool          in_use;
} PeWinSlot;

typedef struct {
    SDL_Gamepad *pad;
    SDL_JoystickID id;
    bool in_use;
} PePadSlot;

/* A ring (`pe_sound_ring.h`) and the device that reads it. The ring outlives devices: headphones come and
 * go, and the mix goes on.
 */
typedef struct {
    PeRing           ring;
    SDL_AudioStream *stream; /* NULL while no device plays */
    SDL_Semaphore   *news;   /* wakes the thread that mixes */
    bool             null_mode;
    bool             active;
    bool             in_use;
} PeAudioSlot;

/* Lock-free SPSC 48 kHz mono f32 microphone capture ring (`SDL_AUDIO_DEVICE_DEFAULT_RECORDING`). */
typedef struct {
    float           *buf;
    uint32_t         cap_samples; /* power of two */
    uint32_t         mask;
    uint32_t         sample_rate;
    _Atomic uint64_t write_pos;
    _Atomic uint64_t read_pos;
    _Atomic uint64_t dropped_samples;
    SDL_AudioStream *stream;
    bool             in_use;
} PeMicSlot;

uint64_t pe_sdl3_mic_open(uint32_t sample_rate, uint32_t ring_samples);
uint64_t pe_sdl3_mic_read_samples(uint64_t handle, float *out_samples, size_t out_cap);
void     pe_sdl3_mic_close(uint64_t handle);
uint64_t pe_sdl_mic_open(uint32_t sample_rate, uint32_t ring_samples);
uint64_t pe_sdl_mic_read_samples(uint64_t handle, float *out_samples, size_t out_cap);
void     pe_sdl_mic_close(uint64_t handle);

static _Atomic uint32_t g_sdl_initialized = 0u;
static _Atomic uint32_t g_system_ending   = 0u;
#if defined(_WIN32)
/* In win_helpers.c. pe_sdl_win_fetch is false once Windows ends the session: then `fetch` has not
 * come back, and never will. */
void pe_sdl_system_ends(void);
void pe_sdl_win_watch_session(SDL_Window *win);
bool pe_sdl_win_set_draggable(SDL_Window *win, bool enabled);
bool pe_sdl_win_fetch(void (*fetch)(void *), void *arg);
#endif

static PeWinSlot        g_wins[PE_SDL_MAX_WINDOWS];
static PePadSlot        g_pads[PE_SDL_MAX_PADS];
static PeAudioSlot      g_audio[PE_SDL_MAX_AUDIO];
static PeMicSlot        g_mics[PE_SDL_MAX_MICS];

/* What is left of a text that did not fit into its event. The next events carry it. */
static struct {
    char      *text;
    size_t     at;
    PeSdlEvent head;
} g_rest;

/* The system's own cursors, made when first used and kept until SDL ends. */
static SDL_Cursor *g_pointers[PE_SDL_POINTER_NONE];

static bool SDLCALL pe_event_watch(void *userdata, SDL_Event *ev) {
    (void)userdata;
    if (ev && ev->type == SDL_EVENT_TERMINATING) {
        atomic_store_explicit(&g_system_ending, 1u, memory_order_release);
    }
    return true;
}

#if !defined(_WIN32)
static SDL_HitTestResult SDLCALL pe_hit_test(SDL_Window *win, const SDL_Point *area, void *data) {
    (void)win;
    (void)area;
    PeWinSlot *slot = (PeWinSlot *)data;
    if (slot && slot->draggable) {
        SDL_Keymod mod = SDL_GetModState();
        if ((mod & SDL_KMOD_ALT) != 0 && (mod & (SDL_KMOD_CTRL | SDL_KMOD_GUI)) == 0) {
            return SDL_HITTEST_DRAGGABLE;
        }
    }
    return SDL_HITTEST_NORMAL;
}
#endif

static char *dup_cstr(const uint8_t *bytes, size_t len) {
    char *s = (char *)malloc(len + 1u);
    if (!s) return NULL;
    if (len > 0u && bytes) memcpy(s, bytes, len);
    s[len] = '\0';
    return s;
}

static PeWinSlot *win_slot(uint64_t win_id) {
    if (win_id == 0u || win_id > PE_SDL_MAX_WINDOWS) return NULL;
    PeWinSlot *s = &g_wins[win_id - 1u];
    return s->in_use && s->win ? s : NULL;
}

SDL_Window *pe_sdl_raw_window(uint64_t win_id) {
    PeWinSlot *s = win_slot(win_id);
    return s ? s->win : NULL;
}

uint32_t pe_sdl_raw_window_mode(uint64_t win_id) {
    PeWinSlot *s = win_slot(win_id);
    return s ? s->mode : PE_SDL_MODE_WINDOWED;
}

#if defined(__APPLE__)
int32_t pe_sdl_mac_outer_frame(uint64_t win_id, PeSdlOuterFrame *out);
int32_t pe_sdl_mac_set_outer_placement(
    uint64_t win_id, uint32_t has_pos, int32_t corner_x, int32_t corner_y,
    uint32_t logical_w, uint32_t logical_h, uint32_t maximized
);
#endif

static PeAudioSlot *audio_slot(uint64_t handle) {
    if (handle == 0u || handle > PE_SDL_MAX_AUDIO) return NULL;
    PeAudioSlot *s = &g_audio[handle - 1u];
    return s->in_use ? s : NULL;
}

int32_t pe_sdl_version(void) {
    return (int32_t)SDL_GetVersion();
}

/* A blocked read on a development pipe cannot be joined at shutdown.
 * Check for input in bounded intervals. The game still owns all reads,
 * buffering and JSON decoding. A regular file may be read through EOF. */
int32_t pe_sdl_editor_wait_stdin(void) {
#if defined(_WIN32)
    HANDLE in = GetStdHandle(STD_INPUT_HANDLE);
    if (!in || in == INVALID_HANDLE_VALUE) return -1;
    const DWORD kind = GetFileType(in);
    if (kind == FILE_TYPE_PIPE) {
        DWORD bytes = 0;
        if (!PeekNamedPipe(in, NULL, 0, NULL, &bytes, NULL)) return -1;
        if (bytes != 0) return 1;
        Sleep(10);
        return 0;
    }
    if (kind == FILE_TYPE_CHAR) {
        DWORD mode = 0;
        if (!GetConsoleMode(in, &mode)) return -1;
        DWORD available = 0;
        if (!GetNumberOfConsoleInputEvents(in, &available)) return -1;
        if (!available) { Sleep(10); return 0; }
        /* A pasted request can put Enter well beyond the first 256 events.
         * Peek the entire queue without consuming events owned by ReadFile. */
        INPUT_RECORD local[256];
        if (available > SIZE_MAX / sizeof(INPUT_RECORD)) return -1;
        INPUT_RECORD *records = available <= 256 ? local : malloc((size_t)available * sizeof(*records));
        if (!records) return -1;
        DWORD n = 0;
        int ready = PeekConsoleInputW(in, records, available, &n) ? 0 : -1;
        for (DWORD i = 0; i < n; ++i) {
            if (records[i].EventType != KEY_EVENT) continue;
            const KEY_EVENT_RECORD key = records[i].Event.KeyEvent;
            if (key.bKeyDown && (!(mode & ENABLE_LINE_INPUT) || key.wVirtualKeyCode == VK_RETURN)) {
                ready = 1;
                break;
            }
        }
        if (records != local) free(records);
        if (ready != 0) return ready;
        Sleep(10);
        return 0;
    }
    return kind == FILE_TYPE_DISK ? 1 : -1;
#else
    struct pollfd in = { .fd = 0, .events = POLLIN };
    const int ready = poll(&in, 1, 25);
    if (ready < 0) return errno == EINTR ? 0 : -1;
    if (ready == 0) return 0;
    return (in.revents & (POLLIN | POLLHUP)) ? 1 : -1;
#endif
}

uint32_t pe_sdl_was_initialized(void) {
    return atomic_load_explicit(&g_sdl_initialized, memory_order_acquire);
}

int32_t pe_sdl_init(uint32_t flags) {
    SDL_InitFlags sdl_flags = 0u;
    if (flags & PE_SDL_INIT_VIDEO)   sdl_flags |= SDL_INIT_VIDEO;
    if (flags & PE_SDL_INIT_GAMEPAD) sdl_flags |= SDL_INIT_GAMEPAD;
    if (flags & PE_SDL_INIT_AUDIO)   sdl_flags |= SDL_INIT_AUDIO;
    /* Fingers have events of their own. SDL would send each a second time as a mouse. */
    SDL_SetHint(SDL_HINT_TOUCH_MOUSE_EVENTS, "0");
    if (!SDL_Init(sdl_flags)) {
        return -1;
    }
    atomic_store_explicit(&g_sdl_initialized, 1u, memory_order_release);
    atomic_store_explicit(&g_system_ending, 0u, memory_order_release);
    SDL_AddEventWatch(pe_event_watch, NULL);
    return 0;
}

void pe_sdl_quit(void) {
    for (uint32_t i = 0u; i < PE_SDL_MAX_MICS; i++) {
        if (g_mics[i].in_use) pe_sdl3_mic_close((uint64_t)i + 1u);
    }
    for (uint32_t i = 0u; i < PE_SDL_MAX_AUDIO; i++) {
        if (g_audio[i].in_use) pe_sdl_audio_close((uint64_t)i + 1u);
    }
    for (uint32_t i = 0u; i < PE_SDL_MAX_PADS; i++) {
        if (g_pads[i].in_use) {
            if (g_pads[i].pad) SDL_CloseGamepad(g_pads[i].pad);
            memset(&g_pads[i], 0, sizeof(g_pads[i]));
        }
    }
    for (uint32_t i = 0u; i < PE_SDL_MAX_WINDOWS; i++) {
        if (g_wins[i].in_use) pe_sdl_window_destroy((uint64_t)i + 1u);
    }
    if (atomic_exchange_explicit(&g_sdl_initialized, 0u, memory_order_acq_rel) != 0u) {
        SDL_RemoveEventWatch(pe_event_watch, NULL);
        free(g_rest.text);
        g_rest.text = NULL;
        SDL_Quit();
        memset(g_pointers, 0, sizeof(g_pointers));
    }
}

uint64_t pe_sdl_last_error(uint8_t *out, size_t out_cap) {
    const char *why = SDL_GetError();
    size_t len = strlen(why);
    if (out && len <= out_cap) memcpy(out, why, len);
    else if (out) memcpy(out, why, out_cap);
    return (uint64_t)len;
}

void pe_sdl_layout_report(PeSdlLayoutReport *out) {
    if (!out) return;
    out->surface_size    = (uint32_t)sizeof(PeSdlSurfaceHandles);
    out->surface_align   = (uint32_t)_Alignof(PeSdlSurfaceHandles);
    out->hdr_size        = (uint32_t)sizeof(PeSdlHdrInfo);
    out->hdr_align       = (uint32_t)_Alignof(PeSdlHdrInfo);
    out->win_state_size  = (uint32_t)sizeof(PeSdlWindowState);
    out->win_state_align = (uint32_t)_Alignof(PeSdlWindowState);
    out->event_size      = (uint32_t)sizeof(PeSdlEvent);
    out->event_align     = (uint32_t)_Alignof(PeSdlEvent);
    out->pad_size        = (uint32_t)sizeof(PeSdlPad);
    out->pad_align       = (uint32_t)_Alignof(PeSdlPad);
    out->rumble_size     = (uint32_t)sizeof(PeSdlRumbleCap);
    out->rumble_align    = (uint32_t)_Alignof(PeSdlRumbleCap);
    out->audio_size      = (uint32_t)sizeof(PeSdlAudioStats);
    out->audio_align     = (uint32_t)_Alignof(PeSdlAudioStats);
    out->monitor_size    = (uint32_t)sizeof(PeSdlMonitorInfo);
    out->monitor_align   = (uint32_t)_Alignof(PeSdlMonitorInfo);
    out->outer_size      = (uint32_t)sizeof(PeSdlOuterFrame);
    out->outer_align     = (uint32_t)_Alignof(PeSdlOuterFrame);
    out->a11y_size       = (uint32_t)sizeof(PeSdlA11yNode);
    out->a11y_align      = (uint32_t)_Alignof(PeSdlA11yNode);
}

/* A size in the pixels of a page becomes one in the coordinates of windows, which are real pixels on
 * Windows and points on a Mac. */
static void opening_size(uint32_t flags, int *w, int *h) {
    SDL_DisplayID screen = SDL_GetPrimaryDisplay();
    float scale = screen ? SDL_GetDisplayContentScale(screen) : 0.0f;
    if (scale < 0.25f) scale = 1.0f;
    *w = (int)((float)*w * scale + 0.5f);
    *h = (int)((float)*h * scale + 0.5f);
    SDL_Rect free_part;
    if ((flags & PE_SDL_WIN_FITS) == 0u || !screen || !SDL_GetDisplayUsableBounds(screen, &free_part)) return;
    /* The size of a window is counted without its title bar. */
    int most_h = free_part.h - (int)(32.0f * scale);
    if (*w > free_part.w && free_part.w >= 64) *w = free_part.w;
    if (*h > most_h && most_h >= 48) *h = most_h;
}

uint64_t pe_sdl_window_create(uint32_t w, uint32_t h, const uint8_t *title, size_t title_len, uint32_t flags) {
    if (pe_sdl_was_initialized() == 0u) {
        /* SDL would start itself, also in a program that is to have no window. */
        SDL_SetError("pe_sdl_init comes before the first window");
        return 0u;
    }
    uint32_t idx = PE_SDL_MAX_WINDOWS;
    for (uint32_t i = 0u; i < PE_SDL_MAX_WINDOWS; i++) {
        if (!g_wins[i].in_use) { idx = i; break; }
    }
    if (idx == PE_SDL_MAX_WINDOWS) {
        SDL_SetError("There are %u windows already", PE_SDL_MAX_WINDOWS);
        return 0u;
    }
    int width  = w > 0u && w <= 16384u ? (int)w : 1280;
    int height = h > 0u && h <= 16384u ? (int)h : 720;
    opening_size(flags, &width, &height);

    char *ctitle = dup_cstr(title, title_len);
    if (!ctitle) return 0u;

    SDL_PropertiesID props = SDL_CreateProperties();
    if (props == 0u) { free(ctitle); return 0u; }

    SDL_SetStringProperty(props, SDL_PROP_WINDOW_CREATE_TITLE_STRING, ctitle);
    SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_WIDTH_NUMBER, width);
    SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_HEIGHT_NUMBER, height);
    SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_RESIZABLE_BOOLEAN, (flags & PE_SDL_WIN_RESIZABLE) != 0u);
    SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_HIGH_PIXEL_DENSITY_BOOLEAN, (flags & PE_SDL_WIN_HIGH_DENSITY) != 0u);
    SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_HIDDEN_BOOLEAN, (flags & PE_SDL_WIN_HIDDEN) != 0u);
    SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_BORDERLESS_BOOLEAN, (flags & PE_SDL_WIN_BORDERLESS) != 0u);
    SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_FULLSCREEN_BOOLEAN, (flags & PE_SDL_WIN_FULLSCREEN) != 0u);
    SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_FOCUSABLE_BOOLEAN, (flags & PE_SDL_WIN_NOT_FOCUSABLE) == 0u);
    if (flags & PE_SDL_WIN_METAL)  SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_METAL_BOOLEAN, true);
    if (flags & PE_SDL_WIN_VULKAN) SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_CREATE_VULKAN_BOOLEAN, true);

    SDL_Window *win = SDL_CreateWindowWithProperties(props);
    SDL_DestroyProperties(props);
    free(ctitle);
    if (!win) return 0u;

    g_wins[idx].win        = win;
    g_wins[idx].metal_view = NULL;
    g_wins[idx].mode       = (flags & PE_SDL_WIN_FULLSCREEN) ? PE_SDL_MODE_FULLSCREEN : PE_SDL_MODE_WINDOWED;
    g_wins[idx].draggable  = false;
    g_wins[idx].in_use     = true;
#if defined(_WIN32)
    pe_sdl_win_watch_session(win);
#else
    SDL_SetWindowHitTest(win, pe_hit_test, &g_wins[idx]);
#endif
    return (uint64_t)idx + 1u;
}

void pe_sdl_window_destroy(uint64_t win_id) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return;
    if (s->metal_view) {
        SDL_Metal_DestroyView(s->metal_view);
        s->metal_view = NULL;
    }
    if (s->win) {
        SDL_DestroyWindow(s->win);
        s->win = NULL;
    }
    s->in_use = false;
}

int32_t pe_sdl_window_surface_handles(uint64_t win_id, PeSdlSurfaceHandles *out) {
    PeWinSlot *s = win_slot(win_id);
    if (!s || !out) return -1;
    memset(out, 0, sizeof(*out));
    int pw = 0, ph = 0;
    SDL_GetWindowSizeInPixels(s->win, &pw, &ph);
    out->pixel_w = pw > 0 ? (uint32_t)pw : 0u;
    out->pixel_h = ph > 0 ? (uint32_t)ph : 0u;
    out->scale   = SDL_GetWindowDisplayScale(s->win);

    SDL_PropertiesID props = SDL_GetWindowProperties(s->win);
#if defined(__APPLE__)
    if (!s->metal_view) {
        s->metal_view = SDL_Metal_CreateView(s->win);
    }
    void *layer = s->metal_view ? SDL_Metal_GetLayer(s->metal_view) : NULL;
    void *cocoa_win = SDL_GetPointerProperty(props, SDL_PROP_WINDOW_COCOA_WINDOW_POINTER, NULL);
    out->kind       = PE_SDL_SURFACE_METAL;
    out->handle_a   = (uint64_t)(uintptr_t)layer;
    out->handle_b   = (uint64_t)(uintptr_t)cocoa_win;
    out->metal_view = (uint64_t)(uintptr_t)s->metal_view;
    return layer ? 0 : -2;
#elif defined(_WIN32)
    void *hwnd = SDL_GetPointerProperty(props, SDL_PROP_WINDOW_WIN32_HWND_POINTER, NULL);
    void *hinst = SDL_GetPointerProperty(props, SDL_PROP_WINDOW_WIN32_INSTANCE_POINTER, NULL);
    out->kind     = PE_SDL_SURFACE_WIN32;
    out->handle_a = (uint64_t)(uintptr_t)hwnd;
    out->handle_b = (uint64_t)(uintptr_t)hinst;
    return hwnd ? 0 : -2;
#else
    void *wl_surf = SDL_GetPointerProperty(props, SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER, NULL);
    void *wl_disp = SDL_GetPointerProperty(props, SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER, NULL);
    if (wl_surf && wl_disp) {
        out->kind     = PE_SDL_SURFACE_WAYLAND;
        out->handle_a = (uint64_t)(uintptr_t)wl_surf;
        out->handle_b = (uint64_t)(uintptr_t)wl_disp;
        return 0;
    }
    void *x11_disp = SDL_GetPointerProperty(props, SDL_PROP_WINDOW_X11_DISPLAY_POINTER, NULL);
    Sint64 x11_win = SDL_GetNumberProperty(props, SDL_PROP_WINDOW_X11_WINDOW_NUMBER, 0);
    if (x11_disp && x11_win != 0) {
        out->kind     = PE_SDL_SURFACE_X11;
        out->handle_a = (uint64_t)x11_win;
        out->handle_b = (uint64_t)(uintptr_t)x11_disp;
        return 0;
    }
    return -2;
#endif
}

#if !defined(__APPLE__)
int32_t pe_sdl_window_panel(uint64_t win_id, PeSdlPanelPixels *cache) {
    (void)win_id;
    (void)cache;
    return -1;
}
#endif

/* What the system shows, which can differ from what was asked for: changes take a while, and a player
 * can also use the buttons of the window. */
static uint32_t shown_mode(const PeWinSlot *s) {
    if ((SDL_GetWindowFlags(s->win) & SDL_WINDOW_FULLSCREEN) == 0u) return PE_SDL_MODE_WINDOWED;
#if defined(__APPLE__)
    /* Both kinds use the mode of the desktop there. One has a space of its own. */
    return s->mode == PE_SDL_MODE_BORDERLESS ? PE_SDL_MODE_BORDERLESS : PE_SDL_MODE_FULLSCREEN;
#else
    return SDL_GetWindowFullscreenMode(s->win) ? PE_SDL_MODE_FULLSCREEN : PE_SDL_MODE_BORDERLESS;
#endif
}

#if !defined(__APPLE__)
/* The mode for a game that has the screen to itself. The desktop keeps its resolution and its rate, so
 * only a mode that has both will do. */
static bool own_screen_mode(SDL_Window *win, SDL_DisplayMode *out) {
    const char *drv = SDL_GetCurrentVideoDriver();
    /* Wayland lists screens, but gives none away */
    if (drv && strcmp(drv, "wayland") == 0) return SDL_SetError("Wayland gives no program a screen of its own");
    SDL_DisplayID disp = SDL_GetDisplayForWindow(win);
    const SDL_DisplayMode *cur = disp ? SDL_GetDesktopDisplayMode(disp) : NULL;
    if (!cur) return false;
    if (!SDL_GetClosestFullscreenDisplayMode(disp, cur->w, cur->h, cur->refresh_rate, true, out)) return false;
    if (out->w != cur->w || out->h != cur->h || out->refresh_rate != cur->refresh_rate || SDL_BITSPERPIXEL(out->format) < 24) {
        return SDL_SetError("This screen has no mode like its desktop");
    }
    return true;
}
#endif

uint32_t pe_sdl_window_has_fullscreen(uint64_t win_id) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return 0u;
#if defined(__APPLE__)
    return 1u;
#else
    SDL_DisplayMode mode;
    return own_screen_mode(s->win, &mode) ? 1u : 0u;
#endif
}

int32_t pe_sdl_window_state(uint64_t win_id, PeSdlWindowState *out) {
    PeWinSlot *s = win_slot(win_id);
    if (!s || !out) return -1;
    memset(out, 0, sizeof(*out));
    int pw = 0, ph = 0, lw = 0, lh = 0, px = 0, py = 0;
    SDL_GetWindowSizeInPixels(s->win, &pw, &ph);
    SDL_GetWindowSize(s->win, &lw, &lh);
    SDL_GetWindowPosition(s->win, &px, &py);
    out->pixel_w   = pw > 0 ? (uint32_t)pw : 0u;
    out->pixel_h   = ph > 0 ? (uint32_t)ph : 0u;
    out->logical_w = lw > 0 ? (uint32_t)lw : 0u;
    out->logical_h = lh > 0 ? (uint32_t)lh : 0u;
    out->pos_x     = px;
    out->pos_y     = py;
    out->scale     = SDL_GetWindowDisplayScale(s->win);
    out->mode      = shown_mode(s);

    SDL_DisplayID disp = SDL_GetDisplayForWindow(s->win);
    const SDL_DisplayMode *dm = disp ? SDL_GetCurrentDisplayMode(disp) : NULL;
    out->refresh_hz = dm ? dm->refresh_rate : 60.0f;

    SDL_WindowFlags wf = SDL_GetWindowFlags(s->win);
    uint32_t bits = 0u;
    if (wf & SDL_WINDOW_OCCLUDED)    bits |= (1u << 0);
    if (wf & SDL_WINDOW_MINIMIZED)   bits |= (1u << 1);
    if (wf & SDL_WINDOW_MAXIMIZED)   bits |= (1u << 2);
    if (wf & SDL_WINDOW_INPUT_FOCUS) bits |= (1u << 3);
    if ((wf & SDL_WINDOW_BORDERLESS) == 0u) bits |= (1u << 4);
    if (wf & SDL_WINDOW_RESIZABLE)   bits |= (1u << 5);
    out->flags = bits;
    return 0;
}

int32_t pe_sdl_window_hdr_info(uint64_t win_id, PeSdlHdrInfo *out) {
    PeWinSlot *s = win_slot(win_id);
    if (!s || !out) return -1;
    SDL_PropertiesID props = SDL_GetWindowProperties(s->win);
    bool enabled = SDL_GetBooleanProperty(props, SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN, false);
    float white  = SDL_GetFloatProperty(props, SDL_PROP_WINDOW_SDR_WHITE_LEVEL_FLOAT, 1.0f);
    float head   = SDL_GetFloatProperty(props, SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT, 1.0f);
    out->enabled         = enabled ? 1u : 0u;
    out->has_state       = SDL_HasProperty(props, SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN) ? 1u : 0u;
    out->sdr_white_level = white;
    out->hdr_headroom    = head;
    return 0;
}

int32_t pe_sdl_window_set_mode(uint64_t win_id, uint32_t mode) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    if (mode == PE_SDL_MODE_WINDOWED) {
        if (!SDL_SetWindowFullscreen(s->win, false)) return -2;
        s->mode = PE_SDL_MODE_WINDOWED;
        return 0;
    }
    if (mode == PE_SDL_MODE_BORDERLESS) {
        SDL_SetHint(SDL_HINT_VIDEO_MAC_FULLSCREEN_SPACES, "0");
        SDL_SetWindowFullscreenMode(s->win, NULL);
        if (!SDL_SetWindowFullscreen(s->win, true)) return -2;
        s->mode = PE_SDL_MODE_BORDERLESS;
        return 0;
    }
    if (mode == PE_SDL_MODE_FULLSCREEN) {
#if defined(__APPLE__)
        SDL_SetHint(SDL_HINT_VIDEO_MAC_FULLSCREEN_SPACES, "1");
        SDL_SetWindowFullscreenMode(s->win, NULL);
        if (!SDL_SetWindowFullscreen(s->win, true)) return -2;
#else
        SDL_DisplayMode own;
        if (!own_screen_mode(s->win, &own)) return -3;
        if (!SDL_SetWindowFullscreenMode(s->win, &own)) return -2;
        if (!SDL_SetWindowFullscreen(s->win, true)) return -2;
#endif
        s->mode = PE_SDL_MODE_FULLSCREEN;
        return 0;
    }
    return -1;
}

int32_t pe_sdl_window_set_cursor_mode(uint64_t win_id, uint32_t mode) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    if (mode == PE_SDL_CURSOR_VISIBLE) {
        SDL_SetWindowRelativeMouseMode(s->win, false);
        SDL_SetWindowMouseGrab(s->win, false);
        SDL_ShowCursor();
        return 0;
    }
    if (mode == PE_SDL_CURSOR_HIDDEN) {
        SDL_SetWindowRelativeMouseMode(s->win, false);
        SDL_SetWindowMouseGrab(s->win, false);
        SDL_HideCursor();
        return 0;
    }
    if (mode == PE_SDL_CURSOR_CAPTURED) {
        if (SDL_SetWindowRelativeMouseMode(s->win, true)) {
            return 0;
        }
        /* Fallback when desktop denies pointer lock: confine inside window + hide cursor. */
        SDL_HideCursor();
        return SDL_SetWindowMouseGrab(s->win, true) ? 0 : -2;
    }
    return -1;
}

int32_t pe_sdl_window_set_pointer(uint64_t win_id, uint32_t shape) {
    static const SDL_SystemCursor own[PE_SDL_POINTER_NONE] = {
        SDL_SYSTEM_CURSOR_DEFAULT, SDL_SYSTEM_CURSOR_POINTER, SDL_SYSTEM_CURSOR_TEXT,
        SDL_SYSTEM_CURSOR_MOVE, SDL_SYSTEM_CURSOR_CROSSHAIR, SDL_SYSTEM_CURSOR_NOT_ALLOWED,
        SDL_SYSTEM_CURSOR_WAIT, SDL_SYSTEM_CURSOR_PROGRESS, SDL_SYSTEM_CURSOR_EW_RESIZE,
        SDL_SYSTEM_CURSOR_NS_RESIZE, SDL_SYSTEM_CURSOR_NWSE_RESIZE, SDL_SYSTEM_CURSOR_NESW_RESIZE,
    };
    if (!win_slot(win_id) || shape > PE_SDL_POINTER_NONE) return -1;
    if (shape == PE_SDL_POINTER_NONE) return SDL_HideCursor() ? 0 : -2;
    if (!g_pointers[shape]) g_pointers[shape] = SDL_CreateSystemCursor(own[shape]);
    if (!g_pointers[shape] || !SDL_SetCursor(g_pointers[shape])) return -2;
    return SDL_ShowCursor() ? 0 : -2;
}

int32_t pe_sdl_window_set_ime(uint64_t win_id, uint32_t enabled) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    bool ok = enabled ? SDL_StartTextInput(s->win) : SDL_StopTextInput(s->win);
    return ok ? 0 : -2;
}

int32_t pe_sdl_window_set_draggable(uint64_t win_id, uint32_t enabled) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
#if defined(_WIN32)
    if (!pe_sdl_win_set_draggable(s->win, enabled != 0u)) return -2;
#endif
    s->draggable = enabled != 0u;
    return 0;
}

int32_t pe_sdl_window_set_title(uint64_t win_id, const uint8_t *title, size_t title_len) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    char *ctitle = dup_cstr(title, title_len);
    if (!ctitle) return -2;
    bool ok = SDL_SetWindowTitle(s->win, ctitle);
    free(ctitle);
    return ok ? 0 : -2;
}

int32_t pe_sdl_window_set_visible(uint64_t win_id, uint32_t visible) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    bool ok = visible ? SDL_ShowWindow(s->win) : SDL_HideWindow(s->win);
    return ok ? 0 : -2;
}

int32_t pe_sdl_window_set_icon_rgba(uint64_t win_id, const uint8_t *rgba, size_t rgba_len, uint32_t w, uint32_t h) {
    PeWinSlot *s = win_slot(win_id);
    if (!s || !rgba || w == 0u || h == 0u) return -1;
    if ((uint64_t)w * (uint64_t)h * 4u > (uint64_t)rgba_len) return -1;
    SDL_Surface *surf = SDL_CreateSurfaceFrom((int)w, (int)h, SDL_PIXELFORMAT_RGBA32, (void *)rgba, (int)(w * 4u));
    if (!surf) return -2;
    bool ok = SDL_SetWindowIcon(s->win, surf);
    SDL_DestroySurface(surf);
    return ok ? 0 : -2;
}

void pe_sdl_window_minimize(uint64_t win_id) {
    PeWinSlot *s = win_slot(win_id);
    if (s) SDL_MinimizeWindow(s->win);
}

void pe_sdl_window_focus(uint64_t win_id) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return;
    SDL_RestoreWindow(s->win);
    SDL_RaiseWindow(s->win);
}

static SDL_DisplayID monitor_id_at(uint32_t index, uint32_t *out_count) {
    int n = 0;
    SDL_DisplayID *ids = SDL_GetDisplays(&n);
    if (!ids || n <= 0) {
        if (ids) SDL_free(ids);
        if (out_count) *out_count = 0u;
        return 0u;
    }
    SDL_DisplayID primary = SDL_GetPrimaryDisplay();
    SDL_DisplayID ordered[32];
    uint32_t count = 0u;
    if (primary != 0u) {
        for (int i = 0; i < n && count < 32u; i++) {
            if (ids[i] == primary) { ordered[count++] = ids[i]; break; }
        }
    }
    for (int i = 0; i < n && count < 32u; i++) {
        if (ids[i] != primary) ordered[count++] = ids[i];
    }
    SDL_free(ids);
    if (out_count) *out_count = count;
    return index < count ? ordered[index] : 0u;
}

uint32_t pe_sdl_monitor_count(void) {
    if (pe_sdl_was_initialized() == 0u) return 0u;
    uint32_t count = 0u;
    (void)monitor_id_at(0u, &count);
    return count;
}

int32_t pe_sdl_monitor_info(uint32_t index, PeSdlMonitorInfo *out) {
    if (!out || pe_sdl_was_initialized() == 0u) return -1;
    memset(out, 0, sizeof(*out));
    uint32_t count = 0u;
    SDL_DisplayID id = monitor_id_at(index, &count);
    if (id == 0u) return -1;
    SDL_Rect bounds = { 0, 0, 0, 0 };
    SDL_Rect usable = { 0, 0, 0, 0 };
    if (!SDL_GetDisplayBounds(id, &bounds)) return -2;
    if (!SDL_GetDisplayUsableBounds(id, &usable)) usable = bounds;

    float content_scale = SDL_GetDisplayContentScale(id);
    if (content_scale < 0.25f) content_scale = 1.0f;
    const SDL_DisplayMode *dm = SDL_GetDesktopDisplayMode(id);
    float backing = (dm && dm->pixel_density >= 0.25f) ? dm->pixel_density : content_scale;

#if defined(__APPLE__)
    /* On macOS SDL display bounds & usable bounds are in logical points, corner is logical points. */
    out->corner_x      = bounds.x;
    out->corner_y      = bounds.y;
    out->free_x        = (double)(usable.x - bounds.x);
    out->free_y        = (double)(usable.y - bounds.y);
    out->free_w        = (double)usable.w;
    out->free_h        = (double)usable.h;
    out->scale         = 1.0f;
    out->backing_scale = backing;
#else
    double sc = (double)content_scale;
    out->corner_x      = bounds.x;
    out->corner_y      = bounds.y;
    out->free_x        = (double)(usable.x - bounds.x) / sc;
    out->free_y        = (double)(usable.y - bounds.y) / sc;
    out->free_w        = (double)usable.w / sc;
    out->free_h        = (double)usable.h / sc;
    out->scale         = content_scale;
    out->backing_scale = backing;
#endif
    out->is_primary = (id == SDL_GetPrimaryDisplay()) ? 1u : 0u;
    const char *name = SDL_GetDisplayName(id);
    if (name) {
        size_t nlen = strlen(name);
        if (nlen > sizeof(out->name)) nlen = sizeof(out->name);
        memcpy(out->name, name, nlen);
        out->name_len = (uint32_t)nlen;
    }
    return 0;
}

int32_t pe_sdl_window_outer_frame(uint64_t win_id, PeSdlOuterFrame *out) {
#if defined(__APPLE__)
    return pe_sdl_mac_outer_frame(win_id, out);
#else
    PeWinSlot *s = win_slot(win_id);
    if (!s || !out) return -1;
    memset(out, 0, sizeof(*out));
    int px = 0, py = 0, pw = 0, ph = 0, b_top = 0, b_left = 0, b_bot = 0, b_right = 0;
    SDL_GetWindowPosition(s->win, &px, &py);
    SDL_GetWindowSizeInPixels(s->win, &pw, &ph);
    SDL_GetWindowBordersSize(s->win, &b_top, &b_left, &b_bot, &b_right);
    float scale = SDL_GetWindowDisplayScale(s->win);
    if (scale < 0.25f) scale = 1.0f;
    out->x         = px - b_left;
    out->y         = py - b_top;
    out->content_w = pw > 0 ? (uint32_t)pw : 0u;
    out->content_h = ph > 0 ? (uint32_t)ph : 0u;
    out->scale     = scale;
    SDL_WindowFlags wf = SDL_GetWindowFlags(s->win);
    out->maximized = (s->mode == PE_SDL_MODE_WINDOWED && (wf & SDL_WINDOW_MAXIMIZED) != 0u) ? 1u : 0u;
    SDL_DisplayID disp = SDL_GetDisplayForWindow(s->win);
    if (disp != 0u) {
        SDL_Rect bounds;
        if (SDL_GetDisplayBounds(disp, &bounds)) {
            out->monitor_x = bounds.x;
            out->monitor_y = bounds.y;
        }
        const char *name = SDL_GetDisplayName(disp);
        if (name) {
            size_t nlen = strlen(name);
            if (nlen > sizeof(out->monitor)) nlen = sizeof(out->monitor);
            memcpy(out->monitor, name, nlen);
            out->monitor_len = (uint32_t)nlen;
        }
    }
    return 0;
#endif
}

int32_t pe_sdl_window_set_outer_placement(
    uint64_t win_id,
    uint32_t has_pos,
    int32_t corner_x,
    int32_t corner_y,
    uint32_t logical_w,
    uint32_t logical_h,
    uint32_t maximized
) {
#if defined(__APPLE__)
    return pe_sdl_mac_set_outer_placement(win_id, has_pos, corner_x, corner_y, logical_w, logical_h, maximized);
#else
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    float scale = SDL_GetWindowDisplayScale(s->win);
    if (scale < 0.25f) scale = 1.0f;
    int w = (int)((float)logical_w * scale + 0.5f);
    int h = (int)((float)logical_h * scale + 0.5f);
    if (w < 64) w = 64;
    if (h < 48) h = 48;
    SDL_SetWindowSize(s->win, w, h);
    if (has_pos != 0u) {
        int b_top = 0, b_left = 0, b_bot = 0, b_right = 0;
        SDL_GetWindowBordersSize(s->win, &b_top, &b_left, &b_bot, &b_right);
        SDL_SetWindowPosition(s->win, corner_x + b_left, corner_y + b_top);
    }
    if (maximized != 0u) SDL_MaximizeWindow(s->win);
    SDL_SyncWindow(s->win);
    return 0;
#endif
}

#if !defined(__APPLE__)
void pe_sdl_mac_listen(uint64_t win_id) { (void)win_id; }
uint32_t pe_sdl_poll_mac_quit(void) { return 0u; }
uint32_t pe_sdl_poll_sleep(void) { return 0u; }
int32_t pe_sdl_awake_touch(void) {
#if defined(_WIN32)
    return 0;
#else
    return -1;
#endif
}
void pe_sdl_a11y_attach(uint64_t win_id) { (void)win_id; }
void pe_sdl_a11y_set_nodes(const PeSdlA11yNode *nodes, size_t count) { (void)nodes; (void)count; }
uint64_t pe_sdl_a11y_take_press(uint8_t *out, size_t out_cap) { (void)out; (void)out_cap; return 0u; }
#endif

static uint32_t pack_mods(SDL_Keymod m) {
    uint32_t out = 0u;
    if (m & SDL_KMOD_SHIFT) out |= PE_SDL_MOD_SHIFT;
    if (m & SDL_KMOD_CTRL)  out |= PE_SDL_MOD_CTRL;
    if (m & SDL_KMOD_ALT)   out |= PE_SDL_MOD_ALT;
    if (m & SDL_KMOD_GUI)   out |= PE_SDL_MOD_META;
    return out;
}

static int64_t map_mouse_button(uint8_t sdl_btn) {
    /* Browser PointerEvent.button convention (crates/desktop/src/main.rs:201). */
    switch (sdl_btn) {
        case SDL_BUTTON_LEFT:   return 0;
        case SDL_BUTTON_MIDDLE: return 1;
        case SDL_BUTTON_RIGHT:  return 2;
        case SDL_BUTTON_X1:     return 3;
        case SDL_BUTTON_X2:     return 4;
        default:                return (int64_t)sdl_btn;
    }
}

/* As much of a text as an event holds, without cutting a character. id_b says that there is more. */
static size_t put_ev_text(PeSdlEvent *dst, const char *src) {
    size_t len = strlen(src), n = len;
    if (n > sizeof(dst->text)) {
        n = sizeof(dst->text);
        while (n > sizeof(dst->text) - 4u && ((unsigned char)src[n] & 0xC0u) == 0x80u) n--;
    }
    memcpy(dst->text, src, n);
    dst->text_len = (uint32_t)n;
    dst->id_b = n < len ? 1 : 0;
    return n;
}

static void copy_ev_text(PeSdlEvent *dst, const char *src) {
    if (!src) { dst->text_len = 0u; return; }
    size_t n = put_ev_text(dst, src);
    if (dst->id_b == 0) return;
    g_rest.text = dup_cstr((const uint8_t *)src + n, strlen(src) - n);
    g_rest.at   = 0u;
    if (!g_rest.text) { dst->id_b = 0; return; }
    g_rest.head = *dst;
    memset(g_rest.head.text, 0, sizeof(g_rest.head.text));
}

static bool next_ev_text(PeSdlEvent *dst) {
    if (!g_rest.text) return false;
    *dst = g_rest.head;
    g_rest.at += put_ev_text(dst, g_rest.text + g_rest.at);
    if (dst->id_b == 0) {
        free(g_rest.text);
        g_rest.text = NULL;
    }
    return true;
}

static bool translate_event(const SDL_Event *ev, PeSdlEvent *dst) {
    memset(dst, 0, sizeof(*dst));
    dst->timestamp_ns = ev->common.timestamp;
    dst->mods = pack_mods(SDL_GetModState());
    switch (ev->type) {
        case SDL_EVENT_QUIT:
            dst->kind = PE_SDL_EV_QUIT;
            return true;
        case SDL_EVENT_TERMINATING:
            atomic_store_explicit(&g_system_ending, 1u, memory_order_release);
            dst->kind = PE_SDL_EV_TERMINATING;
            return true;
        case SDL_EVENT_WINDOW_CLOSE_REQUESTED:
            dst->kind = PE_SDL_EV_WIN_CLOSE;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_RESIZED:
        case SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED:
            dst->kind = PE_SDL_EV_WIN_RESIZED;
            dst->id_a = (int64_t)ev->window.windowID;
            dst->x = (double)ev->window.data1;
            dst->y = (double)ev->window.data2;
            return true;
        case SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED:
            dst->kind = PE_SDL_EV_WIN_SCALE_CHANGED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_FOCUS_GAINED:
            dst->kind = PE_SDL_EV_WIN_FOCUS_GAINED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_FOCUS_LOST:
            dst->kind = PE_SDL_EV_WIN_FOCUS_LOST;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_OCCLUDED:
            dst->kind = PE_SDL_EV_WIN_OCCLUDED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_EXPOSED:
            dst->kind = PE_SDL_EV_WIN_EXPOSED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_MINIMIZED:
            dst->kind = PE_SDL_EV_WIN_MINIMIZED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_RESTORED:
            dst->kind = PE_SDL_EV_WIN_RESTORED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_DISPLAY_CHANGED:
            dst->kind = PE_SDL_EV_WIN_DISPLAY_CHANGED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_WINDOW_HDR_STATE_CHANGED:
            dst->kind = PE_SDL_EV_WIN_HDR_CHANGED;
            dst->id_a = (int64_t)ev->window.windowID;
            return true;
        case SDL_EVENT_KEY_DOWN:
        case SDL_EVENT_KEY_UP:
            dst->kind = (ev->type == SDL_EVENT_KEY_DOWN) ? PE_SDL_EV_KEY_DOWN : PE_SDL_EV_KEY_UP;
            dst->mods = pack_mods(ev->key.mod);
            dst->id_a = (int64_t)ev->key.scancode;
            dst->id_b = ev->key.repeat ? 1 : 0;
            dst->extra = (uint32_t)ev->key.key;
            return true;
        case SDL_EVENT_TEXT_EDITING:
            dst->kind = PE_SDL_EV_TEXT_EDIT;
            dst->extra = (uint32_t)(ev->edit.start >= 0 ? ev->edit.start : 0);
            copy_ev_text(dst, ev->edit.text);
            return true;
        case SDL_EVENT_TEXT_INPUT:
            dst->kind = PE_SDL_EV_TEXT_INPUT;
            copy_ev_text(dst, ev->text.text);
            return true;
        case SDL_EVENT_MOUSE_MOTION:
            dst->kind = PE_SDL_EV_MOUSE_MOTION;
            dst->x  = (double)ev->motion.x;
            dst->y  = (double)ev->motion.y;
            dst->dx = (double)ev->motion.xrel;
            dst->dy = (double)ev->motion.yrel;
            return true;
        case SDL_EVENT_MOUSE_BUTTON_DOWN:
        case SDL_EVENT_MOUSE_BUTTON_UP:
            dst->kind  = (ev->type == SDL_EVENT_MOUSE_BUTTON_DOWN) ? PE_SDL_EV_MOUSE_DOWN : PE_SDL_EV_MOUSE_UP;
            dst->id_b  = map_mouse_button(ev->button.button);
            dst->x     = (double)ev->button.x;
            dst->y     = (double)ev->button.y;
            dst->extra = (uint32_t)ev->button.clicks;
            return true;
        case SDL_EVENT_MOUSE_WHEEL: {
            dst->kind = PE_SDL_EV_MOUSE_WHEEL;
            double sign = (ev->wheel.direction == SDL_MOUSEWHEEL_FLIPPED) ? -1.0 : 1.0;
            dst->x  = (double)ev->wheel.mouse_x;
            dst->y  = (double)ev->wheel.mouse_y;
            dst->dx = (double)ev->wheel.x * sign;
            /* Browser wheel delta is down-positive; SDL y is up-positive. */
            dst->dy = -(double)ev->wheel.y * sign * 100.0;
            return true;
        }
        case SDL_EVENT_FINGER_DOWN:
        case SDL_EVENT_FINGER_MOTION:
        case SDL_EVENT_FINGER_UP:
        case SDL_EVENT_FINGER_CANCELED:
            dst->kind = (ev->type == SDL_EVENT_FINGER_DOWN) ? PE_SDL_EV_FINGER_DOWN
                      : (ev->type == SDL_EVENT_FINGER_MOTION) ? PE_SDL_EV_FINGER_MOTION
                      : (ev->type == SDL_EVENT_FINGER_UP) ? PE_SDL_EV_FINGER_UP
                      : PE_SDL_EV_FINGER_CANCEL;
            dst->id_a = (int64_t)ev->tfinger.touchID;
            dst->id_b = (int64_t)ev->tfinger.fingerID;
            dst->x    = (double)ev->tfinger.x;
            dst->y    = (double)ev->tfinger.y;
            dst->dx   = (double)ev->tfinger.dx;
            dst->dy   = (double)ev->tfinger.dy;
            return true;
        case SDL_EVENT_DROP_FILE:
            dst->kind = PE_SDL_EV_DROP_FILE;
            copy_ev_text(dst, ev->drop.data);
            return true;
        case SDL_EVENT_AUDIO_DEVICE_ADDED:
        case SDL_EVENT_AUDIO_DEVICE_REMOVED:
            if (ev->adevice.recording) return false;
            dst->kind  = ev->type == SDL_EVENT_AUDIO_DEVICE_ADDED ? PE_SDL_EV_AUDIO_DEV_ADDED : PE_SDL_EV_AUDIO_DEV_REMOVED;
            dst->extra = (uint32_t)ev->adevice.which;
            return true;
        default:
            return false;
    }
}

typedef struct {
    PeSdlEvent *out;
    size_t      cap;
    int32_t     wait_ms;
    uint32_t    count;
} PeFetch;

static void fetch_events(void *arg) {
    PeFetch *f = (PeFetch *)arg;
    SDL_Event ev;
    if (f->wait_ms > 0 && !g_rest.text) {
        if (SDL_WaitEventTimeout(&ev, f->wait_ms)) {
            if (translate_event(&ev, &f->out[f->count])) f->count++;
        }
    }
    while ((size_t)f->count < f->cap) {
        if (next_ev_text(&f->out[f->count])) {
            f->count++;
            continue;
        }
        if (!SDL_PollEvent(&ev)) break;
        if (translate_event(&ev, &f->out[f->count])) f->count++;
    }
}

uint32_t pe_sdl_poll_events(PeSdlEvent *out, size_t out_cap, int32_t wait_ms) {
    if (!out || out_cap == 0u || pe_sdl_was_initialized() == 0u) return 0u;
    PeFetch f = { .out = out, .cap = out_cap, .wait_ms = wait_ms, .count = 0u };
#if defined(_WIN32)
    if (!pe_sdl_win_fetch(fetch_events, &f)) {
        /* It has the last place if there is no other. Nothing after it counts. */
        if ((size_t)f.count == out_cap) f.count--;
        SDL_Event ends = { .type = SDL_EVENT_TERMINATING };
        if (translate_event(&ends, &out[f.count])) f.count++;
    }
#else
    fetch_events(&f);
#endif
    return f.count;
}

void pe_sdl_system_ends(void) {
    atomic_store_explicit(&g_system_ending, 1u, memory_order_release);
}

uint32_t pe_sdl_is_system_ending(void) {
    return atomic_load_explicit(&g_system_ending, memory_order_acquire);
}

void pe_sdl_set_screensaver(uint32_t enabled) {
    if (pe_sdl_was_initialized() == 0u) return;
    if (enabled) SDL_EnableScreenSaver();
    else         SDL_DisableScreenSaver();
}

/* Sync connected SDL_Gamepads and return standard W3C button/axis layout. */
static void sync_pads(void) {
    int n = 0;
    SDL_JoystickID *ids = SDL_GetGamepads(&n);
    /* Drop disconnected pads. */
    for (uint32_t i = 0u; i < PE_SDL_MAX_PADS; i++) {
        if (!g_pads[i].in_use) continue;
        bool found = false;
        if (ids) {
            for (int k = 0; k < n; k++) {
                if (ids[k] == g_pads[i].id) { found = true; break; }
            }
        }
        if (!found) {
            if (g_pads[i].pad) SDL_CloseGamepad(g_pads[i].pad);
            memset(&g_pads[i], 0, sizeof(g_pads[i]));
        }
    }
    /* Open newly connected pads. */
    if (ids) {
        for (int k = 0; k < n; k++) {
            bool present = false;
            for (uint32_t i = 0u; i < PE_SDL_MAX_PADS; i++) {
                if (g_pads[i].in_use && g_pads[i].id == ids[k]) { present = true; break; }
            }
            if (present) continue;
            for (uint32_t i = 0u; i < PE_SDL_MAX_PADS; i++) {
                if (!g_pads[i].in_use) {
                    SDL_Gamepad *gp = SDL_OpenGamepad(ids[k]);
                    if (gp) {
                        g_pads[i].pad    = gp;
                        g_pads[i].id     = ids[k];
                        g_pads[i].in_use = true;
                    }
                    break;
                }
            }
        }
        SDL_free(ids);
    }
}

static float norm_axis(Sint16 v) {
    float f = (v < 0) ? ((float)v / 32768.0f) : ((float)v / 32767.0f);
    if (f < -1.0f) f = -1.0f;
    if (f >  1.0f) f =  1.0f;
    return f;
}

static float norm_trigger(Sint16 v) {
    if (v <= 0) return 0.0f;
    float f = (float)v / 32767.0f;
    return f > 1.0f ? 1.0f : f;
}

uint32_t pe_sdl_read_pads(PeSdlPad *out, size_t out_cap) {
    if (!out || out_cap == 0u || pe_sdl_was_initialized() == 0u) return 0u;
    SDL_UpdateGamepads();
    sync_pads();
    uint32_t count = 0u;
    for (uint32_t i = 0u; i < PE_SDL_MAX_PADS && (size_t)count < out_cap; i++) {
        if (!g_pads[i].in_use || !g_pads[i].pad) continue;
        SDL_Gamepad *gp = g_pads[i].pad;
        PeSdlPad *p = &out[count++];
        memset(p, 0, sizeof(*p));
        p->instance_id = (uint32_t)g_pads[i].id;
        p->connected   = SDL_GamepadConnected(gp) ? 1u : 0u;
        SDL_PropertiesID props = SDL_GetGamepadProperties(gp);
        p->rumble_supported = SDL_GetBooleanProperty(props, SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN, false) ? 1u : 0u;

        /* W3C Standard Gamepad 16-button order matching crates/desktop/src/main.rs:212-222 */
        p->buttons[0]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_SOUTH) ? 1.0f : 0.0f;
        p->buttons[1]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_EAST)  ? 1.0f : 0.0f;
        p->buttons[2]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_WEST)  ? 1.0f : 0.0f;
        p->buttons[3]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_NORTH) ? 1.0f : 0.0f;
        p->buttons[4]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER)  ? 1.0f : 0.0f;
        p->buttons[5]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER) ? 1.0f : 0.0f;
        p->buttons[6]  = norm_trigger(SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_LEFT_TRIGGER));
        p->buttons[7]  = norm_trigger(SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER));
        p->buttons[8]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_BACK)        ? 1.0f : 0.0f;
        p->buttons[9]  = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_START)       ? 1.0f : 0.0f;
        p->buttons[10] = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_LEFT_STICK)  ? 1.0f : 0.0f;
        p->buttons[11] = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_RIGHT_STICK) ? 1.0f : 0.0f;
        p->buttons[12] = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_DPAD_UP)     ? 1.0f : 0.0f;
        p->buttons[13] = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_DPAD_DOWN)   ? 1.0f : 0.0f;
        p->buttons[14] = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_DPAD_LEFT)   ? 1.0f : 0.0f;
        p->buttons[15] = SDL_GetGamepadButton(gp, SDL_GAMEPAD_BUTTON_DPAD_RIGHT)  ? 1.0f : 0.0f;

        /* Sticks: SDL3 Y axis is already down-positive, matching browser Standard Gamepad! */
        p->axes[0] = norm_axis(SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_LEFTX));
        p->axes[1] = norm_axis(SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_LEFTY));
        p->axes[2] = norm_axis(SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_RIGHTX));
        p->axes[3] = norm_axis(SDL_GetGamepadAxis(gp, SDL_GAMEPAD_AXIS_RIGHTY));

        const char *name = SDL_GetGamepadName(gp);
        if (name) {
            size_t nlen = strlen(name);
            if (nlen > sizeof(p->name)) nlen = sizeof(p->name);
            memcpy(p->name, name, nlen);
            p->name_len = (uint32_t)nlen;
        }
    }
    return count;
}

int32_t pe_sdl_rumble_gamepad(uint32_t instance_id, uint16_t low_freq, uint16_t high_freq, uint32_t duration_ms) {
    if (pe_sdl_was_initialized() == 0u) return -1;
    for (uint32_t i = 0u; i < PE_SDL_MAX_PADS; i++) {
        if (g_pads[i].in_use && g_pads[i].pad && (uint32_t)g_pads[i].id == instance_id) {
            return SDL_RumbleGamepad(g_pads[i].pad, low_freq, high_freq, duration_ms) ? 0 : -2;
        }
    }
    return -1;
}

#if defined(__APPLE__)
/* Newer Apple releases can expose classes solely through the shared cache.
 * Observe loaded classes without forcing either framework into the process. */
static uint32_t pe_framework_available(const char *framework, const char *class_name) {
    if (access(framework, F_OK) == 0) return 1u;
    typedef void *(*PeLookupClass)(const char *);
    PeLookupClass lookup = (PeLookupClass)dlsym(RTLD_DEFAULT, "objc_lookUpClass");
    return lookup && lookup(class_name) != NULL;
}
#endif

void pe_sdl_rumble_capability(PeSdlRumbleCap *out) {
    if (!out) return;
#if defined(__APPLE__)
    /* SDL3 can drive supported HID devices directly. Test each connected
     * controller separately via SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN. */
    out->driver_supported        = 1u;
    out->game_controller_present = pe_framework_available(
        "/System/Library/Frameworks/GameController.framework", "GCController");
    out->core_haptics_present    = pe_framework_available(
        "/System/Library/Frameworks/CoreHaptics.framework", "CHHapticEngine");
    out->platform_id             = 1u;
#elif defined(__linux__)
    out->driver_supported        = 1u;
    out->game_controller_present = 0u;
    out->core_haptics_present    = 0u;
    out->platform_id             = 2u;
#elif defined(_WIN32)
    out->driver_supported        = 1u;
    out->game_controller_present = 0u;
    out->core_haptics_present    = 0u;
    out->platform_id             = 3u;
#else
    memset(out, 0, sizeof(*out));
#endif
}

int32_t pe_sdl_clipboard_write(const uint8_t *text, size_t text_len) {
    if (pe_sdl_was_initialized() == 0u) return -1;
    char *s = dup_cstr(text, text_len);
    if (!s) return -2;
    /* SDL would end the text at a zero. */
    size_t n = 0u;
    for (size_t i = 0u; i < text_len; i++) if (s[i] != '\0') s[n++] = s[i];
    s[n] = '\0';
    bool ok = SDL_SetClipboardText(s);
    free(s);
    return ok ? 0 : -2;
}

uint64_t pe_sdl_clipboard_read(uint8_t *out, size_t out_cap) {
    if (pe_sdl_was_initialized() == 0u) return 0u;
    char *s = SDL_GetClipboardText();
    if (!s) return 0u;
    size_t len = strlen(s);
    if (out && out_cap > 0u) {
        size_t copy_n = len < out_cap ? len : out_cap;
        memcpy(out, s, copy_n);
    }
    SDL_free(s);
    return (uint64_t)len;
}

int32_t pe_sdl_error_box(const uint8_t *title, size_t title_len, const uint8_t *msg, size_t msg_len) {
    char *ct = dup_cstr(title, title_len);
    char *cm = dup_cstr(msg, msg_len);
    bool ok = false;
    if (ct && cm) {
        ok = SDL_ShowSimpleMessageBox(SDL_MESSAGEBOX_ERROR, ct, cm, NULL);
    }
    free(ct);
    free(cm);
    return ok ? 0 : -1;
}

/* ---- Lock-Free SPSC Real-Time Audio Ring Buffer ---- */

static uint32_t next_pow2_u32(uint32_t v) {
    if (v < 256u) return 256u;
    v--;
    v |= v >> 1;
    v |= v >> 2;
    v |= v >> 4;
    v |= v >> 8;
    v |= v >> 16;
    return v + 1u;
}

/* Runs on the device's own thread, which the system wants back in time: no locks of ours, no memory, and
 * nothing that comes back into the engine. */
static void SDLCALL pe_audio_rt_cb(void *userdata, SDL_AudioStream *stream, int additional_amount, int total_amount) {
    (void)total_amount;
    PeAudioSlot *s = (PeAudioSlot *)userdata;
    if (!s || additional_amount <= 0) return;
    uint32_t frame_bytes = (uint32_t)(sizeof(float) * s->ring.channels);
    if (frame_bytes == 0u) return;
    size_t want_frames = (size_t)additional_amount / frame_bytes;
    float scratch[512 * 2]; /* 4 KiB on the stack */
    size_t max_chunk_frames = (sizeof(scratch) / sizeof(float)) / s->ring.channels;
    size_t whole = want_frames;
    bool gap = false;
    while (want_frames > 0u) {
        size_t n = want_frames < max_chunk_frames ? want_frames : max_chunk_frames;
        gap |= pe_ring_piece(&s->ring, scratch, n, want_frames);
        SDL_PutAudioStreamData(stream, scratch, (int)(n * frame_bytes));
        want_frames -= n;
    }
    pe_ring_served(&s->ring, whole, gap);
    if (s->news) SDL_SignalSemaphore(s->news);
}

static bool audio_started(void) {
    if (pe_sdl_was_initialized() == 0u) return false;
    return SDL_WasInit(SDL_INIT_AUDIO) != 0u || SDL_InitSubSystem(SDL_INIT_AUDIO);
}

uint32_t pe_sdl_audio_device_rate(void) {
    SDL_AudioSpec spec;
    if (!audio_started()) return 0u;
    if (!SDL_GetAudioDeviceFormat(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, NULL)) return 0u;
    return spec.freq >= 8000 && spec.freq <= 192000 ? (uint32_t)spec.freq : 0u;
}

uint64_t pe_sdl_audio_open(uint32_t sample_rate, uint32_t channels, uint32_t ring_frames, uint32_t null_mode) {
    if (channels == 0u || channels > 2u || sample_rate < 8000u || sample_rate > 192000u) return 0u;
    uint32_t idx = PE_SDL_MAX_AUDIO;
    for (uint32_t i = 0u; i < PE_SDL_MAX_AUDIO; i++) {
        if (!g_audio[i].in_use) { idx = i; break; }
    }
    if (idx == PE_SDL_MAX_AUDIO) return 0u;

    uint32_t cap = next_pow2_u32(ring_frames);
    float *buf = (float *)calloc((size_t)cap * (size_t)channels, sizeof(float));
    if (!buf) return 0u;

    PeAudioSlot *s = &g_audio[idx];
    memset(s, 0, sizeof(*s));
    pe_ring_init(&s->ring, buf, cap, channels, sample_rate);
    s->news      = SDL_CreateSemaphore(0u);
    s->null_mode = null_mode != 0u;
    s->active    = true;
    s->in_use    = true;
    uint64_t handle = (uint64_t)idx + 1u;
    if (!s->null_mode && (pe_sdl_audio_connect(handle) != 0 || pe_sdl_audio_set_paused(handle, 0u) != 0)) {
        pe_sdl_audio_close(handle);
        return 0u;
    }
    return handle;
}

int32_t pe_sdl_audio_connect(uint64_t handle) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return -1;
    pe_sdl_audio_disconnect(handle);
    if (!audio_started()) return -2;
    SDL_AudioSpec spec = {
        .format   = SDL_AUDIO_F32,
        .channels = (int)s->ring.channels,
        .freq     = (int)s->ring.sample_rate,
    };
    pe_ring_join(&s->ring);
    s->stream = SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, pe_audio_rt_cb, s);
    if (!s->stream) return -3;
    s->active = false;
    return 0;
}

void pe_sdl_audio_disconnect(uint64_t handle) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return;
    atomic_store_explicit(&s->ring.wanted, 0u, memory_order_relaxed);
    if (s->stream) {
        /* Returns when the callback has ended. */
        SDL_DestroyAudioStream(s->stream);
        s->stream = NULL;
    }
}

uint64_t pe_sdl_audio_push_f32(uint64_t handle, const float *samples, size_t sample_count) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !samples || sample_count == 0u) return 0u;
    return (uint64_t)pe_ring_push(&s->ring, samples, sample_count / s->ring.channels);
}

uint64_t pe_sdl_audio_drain_null_f32(uint64_t handle, float *out_samples, size_t sample_count) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !s->null_mode || !out_samples || sample_count == 0u) return 0u;
    return (uint64_t)pe_ring_drain(&s->ring, out_samples, sample_count / s->ring.channels);
}

int32_t pe_sdl_audio_fill_null_f32(uint64_t handle, float *out_samples, size_t sample_count) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !s->null_mode || s->stream || !out_samples) return -1;
    size_t want = sample_count / s->ring.channels;
    pe_ring_served(&s->ring, want, pe_ring_piece(&s->ring, out_samples, want, want));
    return 0;
}

int32_t pe_sdl_audio_skip_to(uint64_t handle, uint64_t frame) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return -1;
    atomic_store_explicit(&s->ring.skip_frame, frame, memory_order_release);
    return 0;
}

int32_t pe_sdl_audio_wait(uint64_t handle, uint32_t ms) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return -1;
    if (!s->news) { SDL_Delay(ms < 5u ? ms : 5u); return 0; }
    bool woken = SDL_WaitSemaphoreTimeout(s->news, (Sint32)ms);
    /* Many calls are one piece of news. */
    while (SDL_TryWaitSemaphore(s->news)) {}
    return woken ? 1 : 0;
}

void pe_sdl_audio_wake(uint64_t handle) {
    PeAudioSlot *s = audio_slot(handle);
    if (s && s->news) SDL_SignalSemaphore(s->news);
}

void pe_sdl_audio_settle(uint64_t handle, uint32_t frames, uint32_t ms) {
    PeSdlAudioStats st;
    uint64_t end = SDL_GetTicks() + ms;
    while (pe_sdl_audio_stats(handle, &st) == 0 && st.queued_frames < frames && SDL_GetTicks() < end) SDL_Delay(1u);
}

int32_t pe_sdl_audio_raise_thread(void) {
    return SDL_SetCurrentThreadPriority(SDL_THREAD_PRIORITY_TIME_CRITICAL) ? 0 : -1;
}

int32_t pe_sdl_audio_set_paused(uint64_t handle, uint32_t paused) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return -1;
    if (s->stream) {
        atomic_store_explicit(&s->ring.wanted, paused ? 0u : 1u, memory_order_relaxed);
        bool ok = paused ? SDL_PauseAudioStreamDevice(s->stream) : SDL_ResumeAudioStreamDevice(s->stream);
        if (!ok) return -2;
    }
    s->active = (paused == 0u);
    return 0;
}

int32_t pe_sdl_audio_stats(uint64_t handle, PeSdlAudioStats *out) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !out) return -1;
    uint64_t w = atomic_load_explicit(&s->ring.write_frame, memory_order_acquire);
    uint64_t r = atomic_load_explicit(&s->ring.read_frame, memory_order_acquire);
    out->pushed_frames   = w;
    out->consumed_frames = r;
    out->underruns       = atomic_load_explicit(&s->ring.underruns, memory_order_relaxed);
    out->calls           = atomic_load_explicit(&s->ring.calls, memory_order_relaxed);
    out->queued_frames   = (uint32_t)(w >= r ? (w - r) : 0u);
    out->capacity_frames = s->ring.cap_frames;
    out->sample_rate     = s->ring.sample_rate;
    out->channels        = s->ring.channels;
    out->active          = s->active ? 1u : 0u;
    out->null_mode       = s->null_mode ? 1u : 0u;
    out->asked_frames    = atomic_load_explicit(&s->ring.asked, memory_order_relaxed);
    out->spare_frames    = atomic_load_explicit(&s->ring.spare, memory_order_relaxed);
    return 0;
}

void pe_sdl_audio_close(uint64_t handle) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return;
    pe_sdl_audio_disconnect(handle);
    if (s->news) SDL_DestroySemaphore(s->news);
    free(s->ring.buf);
    memset(s, 0, sizeof(*s));
}

/* ---- Lock-Free SPSC 48 kHz Mono f32 Microphone Capture ---- */

static PeMicSlot *mic_slot(uint64_t handle) {
    if (handle == 0u || handle > PE_SDL_MAX_MICS) return NULL;
    PeMicSlot *s = &g_mics[handle - 1u];
    return s->in_use ? s : NULL;
}

static size_t pe_mic_ring_push(PeMicSlot *s, const float *samples, size_t count) {
    if (!s || !s->buf || !samples || count == 0u) return 0u;
    uint64_t w = atomic_load_explicit(&s->write_pos, memory_order_relaxed);
    uint64_t r = atomic_load_explicit(&s->read_pos, memory_order_acquire);
    uint64_t used = w >= r ? (w - r) : 0u;
    uint64_t space = used < (uint64_t)s->cap_samples ? ((uint64_t)s->cap_samples - used) : 0u;
    size_t put = (size_t)((uint64_t)count < space ? (uint64_t)count : space);
    if (put < count) {
        atomic_fetch_add_explicit(&s->dropped_samples, (uint64_t)(count - put), memory_order_relaxed);
    }
    for (size_t i = 0u; i < put; i++) {
        s->buf[(size_t)((w + i) & s->mask)] = samples[i];
    }
    if (put > 0u) {
        atomic_store_explicit(&s->write_pos, w + (uint64_t)put, memory_order_release);
    }
    return put;
}

/* Runs on SDL3's recording audio thread: strictly lock-free and allocation-free. */
static void SDLCALL pe_mic_rt_cb(void *userdata, SDL_AudioStream *stream, int additional_amount, int total_amount) {
    (void)total_amount;
    PeMicSlot *s = (PeMicSlot *)userdata;
    if (!s || !stream || additional_amount <= 0) return;
    float scratch[512];
    int remaining = additional_amount;
    while (remaining >= (int)sizeof(float)) {
        int want = remaining < (int)sizeof(scratch) ? remaining : (int)sizeof(scratch);
        want -= want % (int)sizeof(float);
        if (want <= 0) break;
        int got = SDL_GetAudioStreamData(stream, scratch, want);
        if (got <= 0) break;
        size_t n = (size_t)got / sizeof(float);
        if (n > 0u) {
            (void)pe_mic_ring_push(s, scratch, n);
        }
        remaining -= got;
    }
}

uint64_t pe_sdl3_mic_open(uint32_t sample_rate, uint32_t ring_samples) {
    uint32_t rate = sample_rate == 0u ? 48000u : sample_rate;
    if (rate < 8000u || rate > 192000u) return 0u;
    if (!audio_started()) return 0u;

    /* Probe recording devices first so headless CI without a mic exits cleanly without errors. */
    int rec_count = 0;
    SDL_AudioDeviceID *devs = SDL_GetAudioRecordingDevices(&rec_count);
    if (devs) SDL_free(devs);
    if (rec_count <= 0) return 0u;

    uint32_t idx = PE_SDL_MAX_MICS;
    for (uint32_t i = 0u; i < PE_SDL_MAX_MICS; i++) {
        if (!g_mics[i].in_use) { idx = i; break; }
    }
    if (idx == PE_SDL_MAX_MICS) return 0u;

    uint32_t want_cap = ring_samples == 0u ? 16384u : ring_samples;
    if (want_cap > 262144u) want_cap = 262144u;
    uint32_t cap = next_pow2_u32(want_cap);
    float *buf = (float *)calloc((size_t)cap, sizeof(float));
    if (!buf) return 0u;

    PeMicSlot *s = &g_mics[idx];
    memset(s, 0, sizeof(*s));
    s->buf         = buf;
    s->cap_samples = cap;
    s->mask        = cap - 1u;
    s->sample_rate = rate;
    atomic_init(&s->write_pos, 0u);
    atomic_init(&s->read_pos, 0u);
    atomic_init(&s->dropped_samples, 0u);
    s->in_use      = true;

    SDL_AudioSpec spec = {
        .format   = SDL_AUDIO_F32,
        .channels = 1,
        .freq     = (int)rate,
    };
    s->stream = SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_RECORDING, &spec, pe_mic_rt_cb, s);
    if (!s->stream || !SDL_ResumeAudioStreamDevice(s->stream)) {
        pe_sdl3_mic_close((uint64_t)idx + 1u);
        return 0u;
    }
    return (uint64_t)idx + 1u;
}

uint64_t pe_sdl3_mic_read_samples(uint64_t handle, float *out_samples, size_t out_cap) {
    PeMicSlot *s = mic_slot(handle);
    if (!s || !s->buf || !out_samples || out_cap == 0u) return 0u;
    uint64_t r = atomic_load_explicit(&s->read_pos, memory_order_relaxed);
    uint64_t w = atomic_load_explicit(&s->write_pos, memory_order_acquire);
    uint64_t avail = w >= r ? (w - r) : 0u;
    size_t take = (size_t)((uint64_t)out_cap < avail ? (uint64_t)out_cap : avail);
    for (size_t i = 0u; i < take; i++) {
        out_samples[i] = s->buf[(size_t)((r + i) & s->mask)];
    }
    if (take > 0u) {
        atomic_store_explicit(&s->read_pos, r + (uint64_t)take, memory_order_release);
    }
    return (uint64_t)take;
}

void pe_sdl3_mic_close(uint64_t handle) {
    PeMicSlot *s = mic_slot(handle);
    if (!s) return;
    if (s->stream) {
        /* Returns only after the SDL recording callback has exited. */
        SDL_DestroyAudioStream(s->stream);
        s->stream = NULL;
    }
    free(s->buf);
    memset(s, 0, sizeof(*s));
}

uint64_t pe_sdl_mic_open(uint32_t sample_rate, uint32_t ring_samples) {
    return pe_sdl3_mic_open(sample_rate, ring_samples);
}

uint64_t pe_sdl_mic_read_samples(uint64_t handle, float *out_samples, size_t out_cap) {
    return pe_sdl3_mic_read_samples(handle, out_samples, out_cap);
}

void pe_sdl_mic_close(uint64_t handle) {
    pe_sdl3_mic_close(handle);
}

#if !defined(_WIN32)
void pe_sdl_win_attach_console(void) {}
uint32_t pe_sdl_win_station_visible(void) { return 1u; }
void pe_sdl_win_black_backdrop(uint64_t hwnd) { (void)hwnd; }
#endif
