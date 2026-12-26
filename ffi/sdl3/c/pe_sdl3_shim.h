/* PsychoEngine Phase 1 — SDL3 3.4 Native Shim C23 ABI Header.
 * Struct layouts MUST match `ffi/sdl3/raw.blood` (`@repr(C, nopad) @derive(abi.C)`).
 * Checked at compile time by `_Static_assert` and at test time by `pe_sdl_layout_report`.
 */
#ifndef PE_SDL3_SHIM_H
#define PE_SDL3_SHIM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Subsystem init flags (mapped to SDL_INIT_* inside shim). */
#define PE_SDL_INIT_NONE    0u
#define PE_SDL_INIT_VIDEO   (1u << 0)
#define PE_SDL_INIT_GAMEPAD (1u << 1)
#define PE_SDL_INIT_AUDIO   (1u << 2)

/* Window creation flags. */
#define PE_SDL_WIN_RESIZABLE         (1u << 0)
#define PE_SDL_WIN_HIGH_DENSITY      (1u << 1)
#define PE_SDL_WIN_METAL             (1u << 2)
#define PE_SDL_WIN_VULKAN            (1u << 3)
#define PE_SDL_WIN_HIDDEN            (1u << 4)
#define PE_SDL_WIN_BORDERLESS        (1u << 5)
#define PE_SDL_WIN_FULLSCREEN        (1u << 6)
#define PE_SDL_WIN_NOT_FOCUSABLE     (1u << 7)
#define PE_SDL_WIN_FITS              (1u << 8) /* never larger than the free part of the screen */

/* Native surface handle kinds. */
#define PE_SDL_SURFACE_NONE    0u
#define PE_SDL_SURFACE_METAL   1u
#define PE_SDL_SURFACE_WIN32   2u
#define PE_SDL_SURFACE_WAYLAND 3u
#define PE_SDL_SURFACE_X11     4u

/* Window presentation modes. */
#define PE_SDL_MODE_WINDOWED   0u
#define PE_SDL_MODE_BORDERLESS 1u
#define PE_SDL_MODE_FULLSCREEN 2u

/* Cursor modes matching crates/desktop/src/platform.rs. */
#define PE_SDL_CURSOR_VISIBLE  0u
#define PE_SDL_CURSOR_HIDDEN   1u
#define PE_SDL_CURSOR_CAPTURED 2u

/* Event kinds emitted by pe_sdl_poll_events. */
#define PE_SDL_EV_NONE               0u
#define PE_SDL_EV_QUIT               1u
#define PE_SDL_EV_TERMINATING        2u
#define PE_SDL_EV_WIN_CLOSE          3u
#define PE_SDL_EV_WIN_RESIZED        4u
#define PE_SDL_EV_WIN_SCALE_CHANGED  5u
#define PE_SDL_EV_WIN_FOCUS_GAINED   6u
#define PE_SDL_EV_WIN_FOCUS_LOST     7u
#define PE_SDL_EV_WIN_OCCLUDED       8u
#define PE_SDL_EV_WIN_EXPOSED        9u
#define PE_SDL_EV_WIN_MINIMIZED      10u
#define PE_SDL_EV_WIN_RESTORED       11u
#define PE_SDL_EV_WIN_HDR_CHANGED    12u
#define PE_SDL_EV_KEY_DOWN           13u
#define PE_SDL_EV_KEY_UP             14u
#define PE_SDL_EV_TEXT_EDIT          15u
#define PE_SDL_EV_TEXT_INPUT         16u
#define PE_SDL_EV_MOUSE_MOTION       17u
#define PE_SDL_EV_MOUSE_DOWN         18u
#define PE_SDL_EV_MOUSE_UP           19u
#define PE_SDL_EV_MOUSE_WHEEL        20u
#define PE_SDL_EV_FINGER_DOWN        21u
#define PE_SDL_EV_FINGER_MOTION      22u
#define PE_SDL_EV_FINGER_UP          23u
#define PE_SDL_EV_FINGER_CANCEL      24u
#define PE_SDL_EV_DROP_FILE          25u
#define PE_SDL_EV_AUDIO_DEV_REMOVED  26u
#define PE_SDL_EV_WIN_DISPLAY_CHANGED 27u
#define PE_SDL_EV_AUDIO_DEV_ADDED    28u

/* Modifier bitmask in PeSdlEvent.mods. */
#define PE_SDL_MOD_SHIFT   (1u << 0)
#define PE_SDL_MOD_CTRL    (1u << 1)
#define PE_SDL_MOD_ALT     (1u << 2)
#define PE_SDL_MOD_META    (1u << 3)

typedef struct PeSdlSurfaceHandles {
    uint32_t kind;
    uint32_t pixel_w;
    uint32_t pixel_h;
    float    scale;
    uint64_t handle_a;    /* CAMetalLayer* | HWND | wl_surface* | X11 Window */
    uint64_t handle_b;    /* NSView* | HINSTANCE | wl_display* | X11 Display* */
    uint64_t metal_view;  /* SDL_MetalView on macOS, 0 elsewhere */
} PeSdlSurfaceHandles;
_Static_assert(sizeof(PeSdlSurfaceHandles) == 40, "PeSdlSurfaceHandles size");
_Static_assert(_Alignof(PeSdlSurfaceHandles) == 8, "PeSdlSurfaceHandles align");

typedef struct PeSdlHdrInfo {
    uint32_t enabled;
    uint32_t has_state;
    float    sdr_white_level;
    float    hdr_headroom;
} PeSdlHdrInfo;
_Static_assert(sizeof(PeSdlHdrInfo) == 16, "PeSdlHdrInfo size");
_Static_assert(_Alignof(PeSdlHdrInfo) == 4, "PeSdlHdrInfo align");

typedef struct PeSdlWindowState {
    uint32_t pixel_w;
    uint32_t pixel_h;
    uint32_t logical_w;
    uint32_t logical_h;
    int32_t  pos_x;
    int32_t  pos_y;
    float    scale;
    float    refresh_hz;
    uint32_t mode;
    uint32_t flags;       /* bit0=occluded, bit1=minimized, bit2=maximized, bit3=focused, bit4=decorated, bit5=resizable */
} PeSdlWindowState;
_Static_assert(sizeof(PeSdlWindowState) == 40, "PeSdlWindowState size");
_Static_assert(_Alignof(PeSdlWindowState) == 4, "PeSdlWindowState align");

typedef struct PeSdlEvent {
    uint32_t kind;
    uint32_t mods;
    uint64_t timestamp_ns;
    int64_t  id_a;        /* touchID / windowID / scancode */
    int64_t  id_b;        /* fingerID / button / repeat */
    double   x;
    double   y;
    double   dx;
    double   dy;
    uint32_t text_len;
    uint32_t extra;       /* clicks / edit_start / device_id */
    uint8_t  text[64];
} PeSdlEvent;
_Static_assert(sizeof(PeSdlEvent) == 136, "PeSdlEvent size");
_Static_assert(_Alignof(PeSdlEvent) == 8, "PeSdlEvent align");

typedef struct PeSdlPad {
    uint32_t instance_id;
    uint32_t connected;
    uint32_t rumble_supported;
    uint32_t name_len;
    float    buttons[16]; /* W3C Standard Gamepad layout */
    float    axes[4];     /* LX, LY (+down), RX, RY (+down) */
    uint8_t  name[64];
} PeSdlPad;
_Static_assert(sizeof(PeSdlPad) == 160, "PeSdlPad size");
_Static_assert(_Alignof(PeSdlPad) == 4, "PeSdlPad align");

typedef struct PeSdlRumbleCap {
    uint32_t driver_supported;
    uint32_t game_controller_present;
    uint32_t core_haptics_present;
    uint32_t platform_id; /* 1=macos, 2=linux, 3=windows, 0=other */
} PeSdlRumbleCap;
_Static_assert(sizeof(PeSdlRumbleCap) == 16, "PeSdlRumbleCap size");
_Static_assert(_Alignof(PeSdlRumbleCap) == 4, "PeSdlRumbleCap align");

typedef struct PeSdlAudioStats {
    uint64_t pushed_frames;
    uint64_t consumed_frames;
    uint64_t underruns;
    uint64_t calls;
    uint32_t queued_frames;
    uint32_t capacity_frames;
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t active;
    uint32_t null_mode;
    uint32_t asked_frames; /* what the device last asked for */
    uint32_t spare_frames; /* what to keep on top of that */
} PeSdlAudioStats;
_Static_assert(sizeof(PeSdlAudioStats) == 64, "PeSdlAudioStats size");
_Static_assert(_Alignof(PeSdlAudioStats) == 8, "PeSdlAudioStats align");

typedef struct PeSdlLayoutReport {
    uint32_t surface_size;
    uint32_t surface_align;
    uint32_t hdr_size;
    uint32_t hdr_align;
    uint32_t win_state_size;
    uint32_t win_state_align;
    uint32_t event_size;
    uint32_t event_align;
    uint32_t pad_size;
    uint32_t pad_align;
    uint32_t rumble_size;
    uint32_t rumble_align;
    uint32_t audio_size;
    uint32_t audio_align;
} PeSdlLayoutReport;
_Static_assert(sizeof(PeSdlLayoutReport) == 56, "PeSdlLayoutReport size");
_Static_assert(_Alignof(PeSdlLayoutReport) == 4, "PeSdlLayoutReport align");

/* Lifecycle & Headless Guard */
int32_t  pe_sdl_version(void);
uint32_t pe_sdl_was_initialized(void);
int32_t  pe_sdl_init(uint32_t flags);
void     pe_sdl_quit(void);
/* Why the last call failed, in the words of SDL. Answers the whole length, whatever fits. */
uint64_t pe_sdl_last_error(uint8_t *out, size_t out_cap);
void     pe_sdl_layout_report(PeSdlLayoutReport *out);

/* Window & Native Surface Handles */
/* The size is one in pixels of a page: a screen with a scale of 150% makes it half as large again. */
uint64_t pe_sdl_window_create(uint32_t w, uint32_t h, const uint8_t *title, size_t title_len, uint32_t flags);
void     pe_sdl_window_destroy(uint64_t win_id);
int32_t  pe_sdl_window_surface_handles(uint64_t win_id, PeSdlSurfaceHandles *out);
int32_t  pe_sdl_window_state(uint64_t win_id, PeSdlWindowState *out);
int32_t  pe_sdl_window_hdr_info(uint64_t win_id, PeSdlHdrInfo *out);
/* Whether PE_SDL_MODE_FULLSCREEN is there on the screen where the window is */
uint32_t pe_sdl_window_has_fullscreen(uint64_t win_id);
int32_t  pe_sdl_window_set_mode(uint64_t win_id, uint32_t mode);
int32_t  pe_sdl_window_set_cursor_mode(uint64_t win_id, uint32_t mode);
int32_t  pe_sdl_window_set_ime(uint64_t win_id, uint32_t enabled);
int32_t  pe_sdl_window_set_draggable(uint64_t win_id, uint32_t enabled);
int32_t  pe_sdl_window_set_title(uint64_t win_id, const uint8_t *title, size_t title_len);
int32_t  pe_sdl_window_set_visible(uint64_t win_id, uint32_t visible);
int32_t  pe_sdl_window_set_icon_rgba(uint64_t win_id, const uint8_t *rgba, size_t rgba_len, uint32_t w, uint32_t h);
void     pe_sdl_window_minimize(uint64_t win_id);
/* Brings the window back and to the front. A system that lets no program do so points to it instead. */
void     pe_sdl_window_front(uint64_t win_id);

/* Event Pump & System Termination */
/* The clock of timestamp_ns in PeSdlEvent */
uint64_t pe_sdl_ticks_ns(void);
/* A text of more than 64 bytes comes in several events of its kind. All but the last have id_b 1.
 * After PE_SDL_EV_TERMINATING save, exit the program, and fetch no more events: on Windows the system
 * waits for that. */
uint32_t pe_sdl_poll_events(PeSdlEvent *out, size_t out_cap, int32_t wait_ms);
uint32_t pe_sdl_is_system_ending(void);
void     pe_sdl_set_screensaver(uint32_t enabled);

/* Gamepads & Rumble */
uint32_t pe_sdl_read_pads(PeSdlPad *out, size_t out_cap);
int32_t  pe_sdl_rumble_gamepad(uint32_t instance_id, uint16_t low_freq, uint16_t high_freq, uint32_t duration_ms);
void     pe_sdl_rumble_capability(PeSdlRumbleCap *out);

/* Clipboard & Error Dialog */
int32_t  pe_sdl_clipboard_write(const uint8_t *text, size_t text_len);
/* Answers how long the text is, also when it does not fit into out. */
uint64_t pe_sdl_clipboard_read(uint8_t *out, size_t out_cap);
int32_t  pe_sdl_error_box(const uint8_t *title, size_t title_len, const uint8_t *msg, size_t msg_len);

/* Sound: a ring that one thread fills and a device empties (`pe_sound_ring.h`) */
/* The rate of the default device, or 0 when there is none. This and `pe_sdl_audio_connect` start SDL's sound
 * themselves, so that a computer without any still gets its window. */
uint32_t pe_sdl_audio_device_rate(void);
/* A ring, and with `null_mode` 0 a device that plays it at once. 0 when that fails. */
uint64_t pe_sdl_audio_open(uint32_t sample_rate, uint32_t channels, uint32_t ring_frames, uint32_t null_mode);
/* Lets the default device read the ring from the newest frame on, still paused. Not 0: there is none. */
int32_t  pe_sdl_audio_connect(uint64_t handle);
void     pe_sdl_audio_disconnect(uint64_t handle);
uint64_t pe_sdl_audio_push_f32(uint64_t handle, const float *samples, size_t sample_count);
/* Without a device: the frames as they are, and what a device would play. */
uint64_t pe_sdl_audio_drain_null_f32(uint64_t handle, float *out_samples, size_t sample_count);
int32_t  pe_sdl_audio_fill_null_f32(uint64_t handle, float *out_samples, size_t sample_count);
/* The device goes on from this frame if it has not come so far. */
int32_t  pe_sdl_audio_skip_to(uint64_t handle, uint64_t frame);
/* For the thread that mixes: rests until the device has taken something, somebody wakes it or the time is up. */
int32_t  pe_sdl_audio_wait(uint64_t handle, uint32_t ms);
void     pe_sdl_audio_wake(uint64_t handle);
/* Waits until so many frames are ready, `ms` at most. For whoever starts a device. */
void     pe_sdl_audio_settle(uint64_t handle, uint32_t frames, uint32_t ms);
/* Lets the calling thread go before ordinary ones. */
int32_t  pe_sdl_audio_raise_thread(void);
int32_t  pe_sdl_audio_set_paused(uint64_t handle, uint32_t paused);
int32_t  pe_sdl_audio_stats(uint64_t handle, PeSdlAudioStats *out);
void     pe_sdl_audio_close(uint64_t handle);

/* Windows-only helpers (no-ops on Unix). */
void     pe_sdl_win_attach_console(void);
uint32_t pe_sdl_win_station_visible(void);
void     pe_sdl_win_black_backdrop(uint64_t hwnd);
/* Lets another program come to the front, which only the one that was just started may allow. Needs no SDL. */
void     pe_sdl_let_front(void);

#ifdef __cplusplus
}
#endif

#endif /* PE_SDL3_SHIM_H */
