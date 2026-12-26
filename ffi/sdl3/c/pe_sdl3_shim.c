/* PsychoEngine Phase 1 — SDL3 3.4 Native C23 Shim.
 *
 * Implements:
 * - Zero-window headless bypass tracking (`pe_sdl_was_initialized() == 0` until `pe_sdl_init`).
 * - Window + native surface handle extraction (Metal/Win32/Wayland/X11) + HDR/DPI/occlusion.
 * - Pointer lock (relative mouse mode -> confined grab fallback), IME, Alt+drag hit test.
 * - Standard W3C Gamepad enumeration + cross-platform rumble (`SDL_RumbleGamepad`, incl. macOS).
 * - Lock-free C11 `_Atomic` SPSC ring buffer feeding `SDL_OpenAudioDeviceStream` on the RT audio thread.
 * - System clipboard (`SDL_SetClipboardText`/`SDL_GetClipboardText`).
 */
#include "pe_sdl3_shim.h"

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

#define PE_SDL_MAX_WINDOWS 8u
#define PE_SDL_MAX_PADS    16u
#define PE_SDL_MAX_AUDIO   4u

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

/* Lock-free single-producer (Blood mixer thread) / single-consumer (SDL RT audio thread) ring.
 * Capacity is always a power-of-two count of frames.
 */
typedef struct {
    float         *buf;
    uint32_t       cap_frames;
    uint32_t       mask;
    uint32_t       channels;
    uint32_t       sample_rate;
    _Atomic uint64_t write_frame;
    _Atomic uint64_t read_frame;
    _Atomic uint64_t underruns;
    SDL_AudioStream *stream;
    bool           null_mode;
    bool           active;
    bool           in_use;
} PeAudioSlot;

static _Atomic uint32_t g_sdl_initialized = 0u;
static _Atomic uint32_t g_system_ending   = 0u;
#if defined(_WIN32)
/* In win_helpers.c. pe_sdl_win_fetch is false once Windows ends the session: then `fetch` has not
 * come back, and never will. */
void pe_sdl_system_ends(void);
void pe_sdl_win_watch_session(SDL_Window *win);
bool pe_sdl_win_fetch(void (*fetch)(void *), void *arg);
#endif

static PeWinSlot        g_wins[PE_SDL_MAX_WINDOWS];
static PePadSlot        g_pads[PE_SDL_MAX_PADS];
static PeAudioSlot      g_audio[PE_SDL_MAX_AUDIO];

static bool SDLCALL pe_event_watch(void *userdata, SDL_Event *ev) {
    (void)userdata;
    if (ev && ev->type == SDL_EVENT_TERMINATING) {
        atomic_store_explicit(&g_system_ending, 1u, memory_order_release);
    }
    return true;
}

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

static PeAudioSlot *audio_slot(uint64_t handle) {
    if (handle == 0u || handle > PE_SDL_MAX_AUDIO) return NULL;
    PeAudioSlot *s = &g_audio[handle - 1u];
    return s->in_use ? s : NULL;
}

int32_t pe_sdl_version(void) {
    return (int32_t)SDL_GetVersion();
}

uint32_t pe_sdl_was_initialized(void) {
    return atomic_load_explicit(&g_sdl_initialized, memory_order_acquire);
}

int32_t pe_sdl_init(uint32_t flags) {
    SDL_InitFlags sdl_flags = 0u;
    if (flags & PE_SDL_INIT_VIDEO)   sdl_flags |= SDL_INIT_VIDEO;
    if (flags & PE_SDL_INIT_GAMEPAD) sdl_flags |= SDL_INIT_GAMEPAD;
    if (flags & PE_SDL_INIT_AUDIO)   sdl_flags |= SDL_INIT_AUDIO;
    if (!SDL_Init(sdl_flags)) {
        return -1;
    }
    atomic_store_explicit(&g_sdl_initialized, 1u, memory_order_release);
    atomic_store_explicit(&g_system_ending, 0u, memory_order_release);
    SDL_AddEventWatch(pe_event_watch, NULL);
    return 0;
}

void pe_sdl_quit(void) {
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
        SDL_Quit();
    }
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
}

uint64_t pe_sdl_window_create(uint32_t w, uint32_t h, const uint8_t *title, size_t title_len, uint32_t flags) {
    uint32_t idx = PE_SDL_MAX_WINDOWS;
    for (uint32_t i = 0u; i < PE_SDL_MAX_WINDOWS; i++) {
        if (!g_wins[i].in_use) { idx = i; break; }
    }
    if (idx == PE_SDL_MAX_WINDOWS) return 0u;

    char *ctitle = dup_cstr(title, title_len);
    if (!ctitle) return 0u;

    SDL_PropertiesID props = SDL_CreateProperties();
    if (props == 0u) { free(ctitle); return 0u; }

    SDL_SetStringProperty(props, SDL_PROP_WINDOW_CREATE_TITLE_STRING, ctitle);
    SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_WIDTH_NUMBER, (Sint64)(w > 0u ? w : 1280u));
    SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_HEIGHT_NUMBER, (Sint64)(h > 0u ? h : 720u));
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
    g_wins[idx].mode       = (flags & PE_SDL_WIN_FULLSCREEN) ? PE_SDL_MODE_FULLSCREEN
                           : (flags & PE_SDL_WIN_BORDERLESS) ? PE_SDL_MODE_BORDERLESS
                           : PE_SDL_MODE_WINDOWED;
    g_wins[idx].draggable  = false;
    g_wins[idx].in_use     = true;
    SDL_SetWindowHitTest(win, pe_hit_test, &g_wins[idx]);
#if defined(_WIN32)
    pe_sdl_win_watch_session(win);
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
    out->mode      = s->mode;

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
        const char *drv = SDL_GetCurrentVideoDriver();
        if (drv && strcmp(drv, "wayland") == 0) return -3; /* Wayland has no exclusive fullscreen */
        SDL_DisplayID disp = SDL_GetDisplayForWindow(s->win);
        const SDL_DisplayMode *cur = disp ? SDL_GetCurrentDisplayMode(disp) : NULL;
        if (!cur) return -3;
        SDL_DisplayMode closest;
        if (!SDL_GetClosestFullscreenDisplayMode(disp, cur->w, cur->h, cur->refresh_rate, true, &closest)) return -3;
        if (!SDL_SetWindowFullscreenMode(s->win, &closest)) return -2;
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

int32_t pe_sdl_window_set_ime(uint64_t win_id, uint32_t enabled) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
    bool ok = enabled ? SDL_StartTextInput(s->win) : SDL_StopTextInput(s->win);
    return ok ? 0 : -2;
}

int32_t pe_sdl_window_set_draggable(uint64_t win_id, uint32_t enabled) {
    PeWinSlot *s = win_slot(win_id);
    if (!s) return -1;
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

static void copy_ev_text(PeSdlEvent *dst, const char *src) {
    if (!src) { dst->text_len = 0u; return; }
    size_t n = strlen(src);
    if (n > sizeof(dst->text)) n = sizeof(dst->text);
    memcpy(dst->text, src, n);
    dst->text_len = (uint32_t)n;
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
        case SDL_EVENT_AUDIO_DEVICE_REMOVED:
            dst->kind  = PE_SDL_EV_AUDIO_DEV_REMOVED;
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
    if (f->wait_ms > 0) {
        if (SDL_WaitEventTimeout(&ev, f->wait_ms)) {
            if (translate_event(&ev, &f->out[f->count])) f->count++;
        }
    }
    while ((size_t)f->count < f->cap && SDL_PollEvent(&ev)) {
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

void pe_sdl_rumble_capability(PeSdlRumbleCap *out) {
    if (!out) return;
#if defined(__APPLE__)
    out->driver_supported        = 1u; /* SDL3 uses Apple GameController + CoreHaptics */
    out->game_controller_present = 1u;
    out->core_haptics_present    = 1u;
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

static size_t audio_ring_drain_frames(PeAudioSlot *s, float *dst, size_t want_frames) {
    uint64_t r = atomic_load_explicit(&s->read_frame, memory_order_relaxed);
    uint64_t w = atomic_load_explicit(&s->write_frame, memory_order_acquire);
    uint64_t avail = w - r;
    size_t take = (size_t)(avail < (uint64_t)want_frames ? avail : (uint64_t)want_frames);
    uint32_t ch = s->channels;
    for (size_t f = 0u; f < take; f++) {
        uint32_t slot = (uint32_t)((r + f) & s->mask);
        memcpy(dst + f * ch, s->buf + (size_t)slot * ch, sizeof(float) * ch);
    }
    if (take > 0u) {
        atomic_store_explicit(&s->read_frame, r + take, memory_order_release);
    }
    if (take < want_frames) {
        memset(dst + take * ch, 0, sizeof(float) * (want_frames - take) * ch);
        atomic_fetch_add_explicit(&s->underruns, 1u, memory_order_relaxed);
    }
    return take;
}

/* Runs on OS real-time audio thread: strictly lock-free, zero heap allocs, zero Blood reentry. */
static void SDLCALL pe_audio_rt_cb(void *userdata, SDL_AudioStream *stream, int additional_amount, int total_amount) {
    (void)total_amount;
    PeAudioSlot *s = (PeAudioSlot *)userdata;
    if (!s || additional_amount <= 0) return;
    uint32_t frame_bytes = (uint32_t)(sizeof(float) * s->channels);
    if (frame_bytes == 0u) return;
    size_t want_frames = (size_t)additional_amount / frame_bytes;
    float scratch[512 * 2]; /* stack-only 4 KiB chunk buffer */
    size_t max_chunk_frames = (sizeof(scratch) / sizeof(float)) / s->channels;
    while (want_frames > 0u) {
        size_t n = want_frames < max_chunk_frames ? want_frames : max_chunk_frames;
        (void)audio_ring_drain_frames(s, scratch, n);
        SDL_PutAudioStreamData(stream, scratch, (int)(n * frame_bytes));
        want_frames -= n;
    }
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
    s->buf         = buf;
    s->cap_frames  = cap;
    s->mask        = cap - 1u;
    s->channels    = channels;
    s->sample_rate = sample_rate;
    s->null_mode   = null_mode != 0u;
    s->in_use      = true;
    atomic_init(&s->write_frame, 0u);
    atomic_init(&s->read_frame, 0u);
    atomic_init(&s->underruns, 0u);

    if (!s->null_mode) {
        if (pe_sdl_was_initialized() == 0u) {
            free(buf);
            memset(s, 0, sizeof(*s));
            return 0u;
        }
        SDL_AudioSpec spec = {
            .format   = SDL_AUDIO_F32,
            .channels = (int)channels,
            .freq     = (int)sample_rate,
        };
        s->stream = SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, pe_audio_rt_cb, s);
        if (!s->stream) {
            free(buf);
            memset(s, 0, sizeof(*s));
            return 0u;
        }
        SDL_ResumeAudioStreamDevice(s->stream);
    }
    s->active = true;
    return (uint64_t)idx + 1u;
}

uint64_t pe_sdl_audio_push_f32(uint64_t handle, const float *samples, size_t sample_count) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !samples || sample_count == 0u) return 0u;
    uint32_t ch = s->channels;
    size_t want_frames = sample_count / ch;
    uint64_t w = atomic_load_explicit(&s->write_frame, memory_order_relaxed);
    uint64_t r = atomic_load_explicit(&s->read_frame, memory_order_acquire);
    uint64_t used = w - r;
    uint64_t space = (used < (uint64_t)s->cap_frames) ? ((uint64_t)s->cap_frames - used) : 0u;
    size_t put = (size_t)((uint64_t)want_frames < space ? (uint64_t)want_frames : space);
    for (size_t f = 0u; f < put; f++) {
        uint32_t slot = (uint32_t)((w + f) & s->mask);
        memcpy(s->buf + (size_t)slot * ch, samples + f * ch, sizeof(float) * ch);
    }
    if (put > 0u) {
        atomic_store_explicit(&s->write_frame, w + put, memory_order_release);
    }
    return (uint64_t)put;
}

uint64_t pe_sdl_audio_drain_null_f32(uint64_t handle, float *out_samples, size_t sample_count) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !s->null_mode || !out_samples || sample_count == 0u) return 0u;
    size_t want_frames = sample_count / s->channels;
    return (uint64_t)audio_ring_drain_frames(s, out_samples, want_frames);
}

int32_t pe_sdl_audio_set_paused(uint64_t handle, uint32_t paused) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return -1;
    if (s->stream) {
        bool ok = paused ? SDL_PauseAudioStreamDevice(s->stream) : SDL_ResumeAudioStreamDevice(s->stream);
        if (!ok) return -2;
    }
    s->active = (paused == 0u);
    return 0;
}

int32_t pe_sdl_audio_stats(uint64_t handle, PeSdlAudioStats *out) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s || !out) return -1;
    uint64_t w = atomic_load_explicit(&s->write_frame, memory_order_acquire);
    uint64_t r = atomic_load_explicit(&s->read_frame, memory_order_acquire);
    out->pushed_frames   = w;
    out->consumed_frames = r;
    out->underruns       = atomic_load_explicit(&s->underruns, memory_order_relaxed);
    out->queued_frames   = (uint32_t)(w >= r ? (w - r) : 0u);
    out->capacity_frames = s->cap_frames;
    out->sample_rate     = s->sample_rate;
    out->channels        = s->channels;
    out->active          = s->active ? 1u : 0u;
    out->null_mode       = s->null_mode ? 1u : 0u;
    return 0;
}

void pe_sdl_audio_close(uint64_t handle) {
    PeAudioSlot *s = audio_slot(handle);
    if (!s) return;
    if (s->stream) {
        SDL_DestroyAudioStream(s->stream);
        s->stream = NULL;
    }
    free(s->buf);
    memset(s, 0, sizeof(*s));
}

#if !defined(_WIN32)
void pe_sdl_win_attach_console(void) {}
uint32_t pe_sdl_win_station_visible(void) { return 1u; }
void pe_sdl_win_black_backdrop(uint64_t hwnd) { (void)hwnd; }
#endif
