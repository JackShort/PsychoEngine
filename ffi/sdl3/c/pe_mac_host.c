/* PsychoEngine — macOS AppKit / CoreGraphics / NSAccessibility / IOKit Host Bridge (Pure C23).
 *
 * Uses the Objective-C C runtime (`objc_msgSend`, `objc_allocateClassPair`, `class_replaceMethod`)
 * directly so zero Objective-C compiler flags are needed in `package.blood`.
 *
 * Implements:
 * - Outer window frame read & exact placement (`NSWindow.frame` / `frameRectForContentRect:`)
 * - Application quit interception (`applicationShouldTerminate:` -> Command+Q, Dock Quit, and
 *   Session Logout detection via `NSAppleEventManager` `'why?'` / `kAEQuitReason`)
 * - System sleep / wake notifications (`NSWorkspaceWillSleepNotification` / `DidWake`)
 * - Display keep-awake user-activity pulse (`IOPMAssertionDeclareUserActivity` via IOKit)
 * - Live `NSAccessibility` element tree on the window's contentView (`accessibilityChildren`,
 *   `accessibilityFocusedUIElement`, `accessibilityHitTest:`, `accessibilityPerformPress`)
 */
#if defined(__APPLE__)
#include "pe_sdl3_shim.h"

#include <SDL3/SDL.h>
#include <SDL3/SDL_properties.h>
#include <SDL3/SDL_video.h>

#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <dlfcn.h>
#include <math.h>
#include <objc/message.h>
#include <objc/objc.h>
#include <objc/runtime.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Provided by pe_sdl3_shim.c. */
SDL_Window *pe_sdl_raw_window(uint64_t win_id);
uint32_t    pe_sdl_raw_window_mode(uint64_t win_id);
void        pe_sdl_system_ends(void);

/* Typed objc_msgSend helpers (mandatory on Apple arm64). */
#define MSG0(R, obj, sel) \
    (((R (*)(id, SEL))objc_msgSend)((obj), (sel)))
#define MSG1(R, obj, sel, T1, a1) \
    (((R (*)(id, SEL, T1))objc_msgSend)((obj), (sel), (a1)))
#define MSG2(R, obj, sel, T1, a1, T2, a2) \
    (((R (*)(id, SEL, T1, T2))objc_msgSend)((obj), (sel), (a1), (a2)))
#define MSG4(R, obj, sel, T1, a1, T2, a2, T3, a3, T4, a4) \
    (((R (*)(id, SEL, T1, T2, T3, T4))objc_msgSend)((obj), (sel), (a1), (a2), (a3), (a4)))

#if defined(__x86_64__)
#define MSG_RECT0(obj, sel) \
    (((CGRect (*)(id, SEL))objc_msgSend_stret)((obj), (sel)))
#define MSG_RECT1(obj, sel, T1, a1) \
    (((CGRect (*)(id, SEL, T1))objc_msgSend_stret)((obj), (sel), (a1)))
#define MSG_RECT2(obj, sel, T1, a1, T2, a2) \
    (((CGRect (*)(id, SEL, T1, T2))objc_msgSend_stret)((obj), (sel), (a1), (a2)))
#else
#define MSG_RECT0(obj, sel) \
    (((CGRect (*)(id, SEL))objc_msgSend)((obj), (sel)))
#define MSG_RECT1(obj, sel, T1, a1) \
    (((CGRect (*)(id, SEL, T1))objc_msgSend)((obj), (sel), (a1)))
#define MSG_RECT2(obj, sel, T1, a1, T2, a2) \
    (((CGRect (*)(id, SEL, T1, T2))objc_msgSend)((obj), (sel), (a1), (a2)))
#endif

static id cocoa_window_of(uint64_t win_id) {
    SDL_Window *win = pe_sdl_raw_window(win_id);
    if (!win) return nil;
    SDL_PropertiesID props = SDL_GetWindowProperties(win);
    return (id)SDL_GetPointerProperty(props, SDL_PROP_WINDOW_COCOA_WINDOW_POINTER, NULL);
}

/* SDL display numbers are private to SDL. The Cocoa screen identifies the
 * actual CoreGraphics display, including after a move between monitors. */
int32_t pe_sdl_window_panel(uint64_t win_id, PeSdlPanelPixels *cache) {
    id window = cocoa_window_of(win_id);
    if (!window || !cache) return -1;
    id screen = MSG0(id, window, sel_registerName("screen"));
    id description = MSG0(id, screen, sel_registerName("deviceDescription"));
    id number = MSG1(id, description, sel_registerName("objectForKey:"), id, (id)CFSTR("NSScreenNumber"));
    if (!number) return -1;
    CGDirectDisplayID display = MSG0(unsigned int, number, sel_registerName("unsignedIntValue"));
    CGDisplayModeRef active = CGDisplayCopyDisplayMode(display);
    if (!active) return -1;
    uint32_t w = (uint32_t)CGDisplayModeGetPixelWidth(active);
    uint32_t h = (uint32_t)CGDisplayModeGetPixelHeight(active);
    CFRelease(active);
    if (!w || !h) return -1;
    /* An unchanged desktop need not enumerate all available modes per frame. */
    if (display == cache->display && w == cache->active_w && h == cache->active_h) return 0;
    const void *key = kCGDisplayShowDuplicateLowResolutionModes;
    const void *value = kCFBooleanTrue;
    CFDictionaryRef options = CFDictionaryCreate(NULL, &key, &value, 1,
        &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFArrayRef modes = CGDisplayCopyAllDisplayModes(display, options);
    if (options) CFRelease(options);
    if (!modes) return -1;
    const uint32_t native = 0x02000000u; /* kDisplayModeNativeFlag */
    uint32_t best_w = 0, best_h = 0;
    for (CFIndex i = 0; i < CFArrayGetCount(modes); ++i) {
        CGDisplayModeRef m = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
        if (!(CGDisplayModeGetIOFlags(m) & native)) continue;
        uint32_t x = (uint32_t)CGDisplayModeGetPixelWidth(m);
        uint32_t y = (uint32_t)CGDisplayModeGetPixelHeight(m);
        if (x > best_w || (x == best_w && y > best_h)) { best_w = x; best_h = y; }
    }
    CFRelease(modes);
    *cache = (PeSdlPanelPixels){display, w, h, best_w, best_h};
    return 0;
}

static double primary_screen_height(void) {
    Class cls = objc_getClass("NSScreen");
    if (!cls) return 0.0;
    id screens = MSG0(id, (id)cls, sel_registerName("screens"));
    if (!screens) return 0.0;
    unsigned long count = MSG0(unsigned long, screens, sel_registerName("count"));
    if (count == 0ul) return 0.0;
    id first = MSG1(id, screens, sel_registerName("objectAtIndex:"), unsigned long, 0ul);
    if (!first) return 0.0;
    CGRect fr = MSG_RECT0(first, sel_registerName("frame"));
    return fr.size.height;
}

static id nsstring_utf8(const char *s) {
    if (!s) s = "";
    Class cls = objc_getClass("NSString");
    if (!cls) return nil;
    return MSG1(id, (id)cls, sel_registerName("stringWithUTF8String:"), const char *, s);
}

static id nsstring_bytes(const uint8_t *bytes, uint32_t len) {
    char stack[256];
    char *buf = stack;
    if ((size_t)len >= sizeof(stack)) {
        buf = (char *)malloc((size_t)len + 1u);
        if (!buf) return nil;
    }
    if (len > 0u && bytes) memcpy(buf, bytes, len);
    buf[len] = '\0';
    id str = nsstring_utf8(buf);
    if (buf != stack) free(buf);
    return str;
}

/* -------------------------------------------------------------------------
 * Outer Frame Read & Exact Placement
 * ------------------------------------------------------------------------- */

int32_t pe_sdl_mac_outer_frame(uint64_t win_id, PeSdlOuterFrame *out) {
    SDL_Window *win = pe_sdl_raw_window(win_id);
    id nswin = cocoa_window_of(win_id);
    if (!win || !nswin || !out) return -1;
    memset(out, 0, sizeof(*out));

    CGRect frame = MSG_RECT0(nswin, sel_registerName("frame"));
    double h0 = primary_screen_height();
    double outer_x_pts = frame.origin.x;
    double outer_y_pts = h0 - (frame.origin.y + frame.size.height);

    double scale = MSG0(double, nswin, sel_registerName("backingScaleFactor"));
    if (scale < 0.25) {
        scale = (double)SDL_GetWindowPixelDensity(win);
    }
    if (scale < 0.25) scale = 1.0;

    int pw = 0, ph = 0;
    SDL_GetWindowSizeInPixels(win, &pw, &ph);
    out->x         = (int32_t)llround(outer_x_pts * scale);
    out->y         = (int32_t)llround(outer_y_pts * scale);
    out->content_w = pw > 0 ? (uint32_t)pw : 0u;
    out->content_h = ph > 0 ? (uint32_t)ph : 0u;
    out->scale     = (float)scale;

    SDL_WindowFlags wf = SDL_GetWindowFlags(win);
    uint32_t mode = pe_sdl_raw_window_mode(win_id);
    /* Never call AppKit's isZoomed when borderless or fullscreen. */
    if (mode == PE_SDL_MODE_WINDOWED && (wf & (SDL_WINDOW_FULLSCREEN | SDL_WINDOW_BORDERLESS)) == 0u) {
        out->maximized = (wf & SDL_WINDOW_MAXIMIZED) != 0u ? 1u : 0u;
    } else {
        out->maximized = 0u;
    }

    SDL_DisplayID disp = SDL_GetDisplayForWindow(win);
    if (disp != 0u) {
        SDL_Rect bounds;
        if (SDL_GetDisplayBounds(disp, &bounds)) {
            out->monitor_x = (int32_t)llround((double)bounds.x * scale);
            out->monitor_y = (int32_t)llround((double)bounds.y * scale);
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
}

int32_t pe_sdl_mac_set_outer_placement(
    uint64_t win_id,
    uint32_t has_pos,
    int32_t corner_x,
    int32_t corner_y,
    uint32_t logical_w,
    uint32_t logical_h,
    uint32_t maximized
) {
    SDL_Window *win = pe_sdl_raw_window(win_id);
    id nswin = cocoa_window_of(win_id);
    if (!win || !nswin) return -1;

    double w = logical_w >= 64u ? (double)logical_w : 64.0;
    double h = logical_h >= 48u ? (double)logical_h : 48.0;
    CGRect content = { { 0.0, 0.0 }, { w, h } };
    CGRect target = MSG_RECT1(nswin, sel_registerName("frameRectForContentRect:"), CGRect, content);
    if (has_pos != 0u) {
        double h0 = primary_screen_height();
        target.origin.x = (double)corner_x;
        target.origin.y = h0 - (double)corner_y - target.size.height;
    } else {
        CGRect cur = MSG_RECT0(nswin, sel_registerName("frame"));
        target.origin.x = cur.origin.x;
        target.origin.y = cur.origin.y + cur.size.height - target.size.height;
    }
    MSG2(void, nswin, sel_registerName("setFrame:display:"), CGRect, target, bool, true);
    SDL_SyncWindow(win);
    if (maximized != 0u) {
        SDL_MaximizeWindow(win);
        SDL_SyncWindow(win);
    }
    return 0;
}

/* -------------------------------------------------------------------------
 * Quit Interception (Cmd+Q, Dock Quit, Session Logout) & Sleep Notifications
 * ------------------------------------------------------------------------- */

static _Atomic uint32_t g_mac_quit   = 0u;
static _Atomic uint32_t g_mac_slept  = 0u;
static bool             g_mac_hooked = false;
static id               g_sleep_obs  = nil;

static bool apple_session_ends(void) {
    Class mgr_cls = objc_getClass("NSAppleEventManager");
    if (!mgr_cls) return false;
    id mgr = MSG0(id, (id)mgr_cls, sel_registerName("sharedAppleEventManager"));
    if (!mgr) return false;
    id ev = MSG0(id, mgr, sel_registerName("currentAppleEvent"));
    if (!ev) return false;
    /* 'why?' == kAEQuitReason (0x7768793f). Present only on logout/restart/shutdown. */
    uint32_t why = 0x7768793fu;
    id attr = MSG1(id, ev, sel_registerName("attributeDescriptorForKeyword:"), uint32_t, why);
    return attr != nil;
}

/* NSApplicationTerminateReply: NSTerminateCancel=0, NSTerminateNow=1, NSTerminateLater=2. */
static unsigned long pe_should_terminate(id self, SEL _cmd, id sender) {
    (void)self;
    (void)_cmd;
    (void)sender;
    if (apple_session_ends()) {
        pe_sdl_system_ends();
    }
    atomic_store_explicit(&g_mac_quit, 1u, memory_order_release);
    /* Return NSTerminateCancel so the main loop flushes saves and exits cleanly right away. */
    return 0ul;
}

static void pe_on_sleep_or_wake(id self, SEL _cmd, id note) {
    (void)self;
    (void)_cmd;
    (void)note;
    atomic_store_explicit(&g_mac_slept, 1u, memory_order_release);
}

static void register_sleep_observer(void) {
    if (g_sleep_obs != nil) return;
    Class cls = objc_getClass("PeSleepObserver");
    if (!cls) {
        Class base = objc_getClass("NSObject");
        if (!base) return;
        cls = objc_allocateClassPair(base, "PeSleepObserver", 0u);
        if (!cls) return;
        class_addMethod(cls, sel_registerName("peSleepNote:"), (IMP)pe_on_sleep_or_wake, "v@:@");
        objc_registerClassPair(cls);
    }
    id obs = MSG0(id, MSG0(id, (id)cls, sel_registerName("alloc")), sel_registerName("init"));
    if (!obs) return;
    g_sleep_obs = obs;

    Class ws_cls = objc_getClass("NSWorkspace");
    if (!ws_cls) return;
    id ws = MSG0(id, (id)ws_cls, sel_registerName("sharedWorkspace"));
    if (!ws) return;
    id nc = MSG0(id, ws, sel_registerName("notificationCenter"));
    if (!nc) return;
    SEL add_sel = sel_registerName("addObserver:selector:name:object:");
    SEL note_sel = sel_registerName("peSleepNote:");
    MSG4(void, nc, add_sel, id, obs, SEL, note_sel, id, nsstring_utf8("NSWorkspaceWillSleepNotification"), id, nil);
    MSG4(void, nc, add_sel, id, obs, SEL, note_sel, id, nsstring_utf8("NSWorkspaceDidWakeNotification"), id, nil);
}

void pe_sdl_mac_listen(uint64_t win_id) {
    (void)win_id;
    atomic_store_explicit(&g_mac_quit, 0u, memory_order_release);
    atomic_store_explicit(&g_mac_slept, 0u, memory_order_release);

    Class app_cls = objc_getClass("NSApplication");
    if (app_cls) {
        id app = MSG0(id, (id)app_cls, sel_registerName("sharedApplication"));
        if (app) {
            id del = MSG0(id, app, sel_registerName("delegate"));
            if (!del) {
                Class dcls = objc_getClass("PeAppDelegateFallback");
                if (!dcls) {
                    Class base = objc_getClass("NSObject");
                    dcls = objc_allocateClassPair(base, "PeAppDelegateFallback", 0u);
                    if (dcls) {
                        class_addMethod(dcls, sel_registerName("applicationShouldTerminate:"), (IMP)pe_should_terminate, "Q@:@");
                        objc_registerClassPair(dcls);
                    }
                }
                if (dcls) {
                    del = MSG0(id, MSG0(id, (id)dcls, sel_registerName("alloc")), sel_registerName("init"));
                    MSG1(void, app, sel_registerName("setDelegate:"), id, del);
                }
            } else if (!g_mac_hooked) {
                Class dcls = object_getClass(del);
                if (dcls) {
                    class_replaceMethod(
                        dcls,
                        sel_registerName("applicationShouldTerminate:"),
                        (IMP)pe_should_terminate,
                        "Q@:@"
                    );
                }
            }
            g_mac_hooked = true;
        }
    }
    register_sleep_observer();
}

uint32_t pe_sdl_poll_mac_quit(void) {
    return atomic_exchange_explicit(&g_mac_quit, 0u, memory_order_acq_rel);
}

uint32_t pe_sdl_poll_sleep(void) {
    return atomic_exchange_explicit(&g_mac_slept, 0u, memory_order_acq_rel);
}

/* -------------------------------------------------------------------------
 * Display Keep-Awake Touch (`IOPMAssertionDeclareUserActivity`)
 * ------------------------------------------------------------------------- */

typedef int32_t (*PeIOPMDeclareFn)(CFStringRef name, uint32_t kind, uint32_t *id_out);
static PeIOPMDeclareFn  g_iopm_fn = NULL;
static bool             g_iopm_tried = false;
static _Atomic uint32_t g_iopm_id = 0u;

int32_t pe_sdl_awake_touch(void) {
    if (!g_iopm_tried) {
        g_iopm_tried = true;
        void *h = dlopen("/System/Library/Frameworks/IOKit.framework/IOKit", RTLD_LAZY);
        if (h) {
            g_iopm_fn = (PeIOPMDeclareFn)dlsym(h, "IOPMAssertionDeclareUserActivity");
        }
    }
    if (!g_iopm_fn) return -1;
    CFStringRef reason = CFStringCreateWithCString(NULL, "Playing with a controller", kCFStringEncodingUTF8);
    if (!reason) return -1;
    uint32_t aid = atomic_load_explicit(&g_iopm_id, memory_order_relaxed);
    int32_t rc = g_iopm_fn(reason, 0u, &aid);
    CFRelease(reason);
    atomic_store_explicit(&g_iopm_id, aid, memory_order_relaxed);
    return rc == 0 ? 0 : -1;
}

/* -------------------------------------------------------------------------
 * NSAccessibility Bridge on the SDL Window's contentView
 * ------------------------------------------------------------------------- */

#define PE_A11Y_MAX_NODES   256u
#define PE_A11Y_PRESS_CAP   32u

static id             g_a11y_view = nil;
static id             g_a11y_win  = nil;
static PeSdlA11yNode  g_a11y_nodes[PE_A11Y_MAX_NODES];
static uint32_t       g_a11y_count = 0u;
static id             g_a11y_elems[PE_A11Y_MAX_NODES];
static Class          g_a11y_elem_cls = Nil;
static Ivar           g_a11y_idx_ivar = NULL;
static bool           g_a11y_view_hooked = false;
static IMP            g_orig_children = NULL;
static IMP            g_orig_focused  = NULL;
static IMP            g_orig_hit      = NULL;

static char           g_press_q[PE_A11Y_PRESS_CAP][65];
static uint32_t       g_press_head = 0u;
static uint32_t       g_press_tail = 0u;

static void a11y_push_press(const uint8_t *id_bytes, uint32_t len) {
    uint32_t next = (g_press_tail + 1u) % PE_A11Y_PRESS_CAP;
    if (next == g_press_head) return;
    if (len > 64u) len = 64u;
    if (len > 0u) memcpy(g_press_q[g_press_tail], id_bytes, len);
    g_press_q[g_press_tail][len] = '\0';
    g_press_tail = next;
}

static bool a11y_elem_index(id self, uint32_t *out_idx) {
    if (!self || !g_a11y_idx_ivar) return false;
    ptrdiff_t off = ivar_getOffset(g_a11y_idx_ivar);
    uint32_t idx = *(const uint32_t *)((const char *)self + off);
    if (idx >= g_a11y_count) return false;
    *out_idx = idx;
    return true;
}

static const char *map_ax_role(const PeSdlA11yNode *n) {
    char r[33];
    uint32_t len = n->role_len < 32u ? n->role_len : 32u;
    memcpy(r, n->role, len);
    r[len] = '\0';
    if (strcmp(r, "button") == 0) return "AXButton";
    if (strcmp(r, "checkbox") == 0 || strcmp(r, "switch") == 0) return "AXCheckBox";
    if (strcmp(r, "radio") == 0 || strcmp(r, "tab") == 0) return "AXRadioButton";
    if (strcmp(r, "radiogroup") == 0) return "AXRadioGroup";
    if (strcmp(r, "link") == 0) return "AXLink";
    if (strcmp(r, "textbox") == 0 || strcmp(r, "searchbox") == 0) return "AXTextField";
    if (strcmp(r, "slider") == 0) return "AXSlider";
    if (strcmp(r, "heading") == 0) return "AXHeading";
    if (strcmp(r, "img") == 0) return "AXImage";
    if (strcmp(r, "dialog") == 0 || strcmp(r, "alertdialog") == 0) return "AXGroup";
    if (strcmp(r, "text") == 0 || strcmp(r, "label") == 0 || strcmp(r, "status") == 0 || strcmp(r, "alert") == 0) {
        return "AXStaticText";
    }
    if ((n->flags & (1u << 3)) != 0u) return "AXStaticText";
    if ((n->flags & (1u << 2)) != 0u) return "AXButton";
    return "AXGroup";
}

static bool node_is_static_text(const PeSdlA11yNode *n) {
    return strcmp(map_ax_role(n), "AXStaticText") == 0;
}

static bool elem_is_accessibility_element(id self, SEL _cmd) {
    (void)self;
    (void)_cmd;
    return true;
}

static bool elem_is_enabled(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return false;
    return (g_a11y_nodes[idx].flags & 1u) == 0u;
}

static bool elem_is_focused(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return false;
    return (g_a11y_nodes[idx].flags & 2u) != 0u;
}

static id elem_identifier(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return nsstring_utf8("");
    return nsstring_bytes(g_a11y_nodes[idx].id, g_a11y_nodes[idx].id_len);
}

static id elem_role(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return nsstring_utf8("AXGroup");
    return nsstring_utf8(map_ax_role(&g_a11y_nodes[idx]));
}

static id elem_subrole(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return nil;
    const PeSdlA11yNode *n = &g_a11y_nodes[idx];
    if ((n->role_len == 6u && memcmp(n->role, "dialog", 6u) == 0) ||
        (n->role_len == 11u && memcmp(n->role, "alertdialog", 11u) == 0)) {
        return nsstring_utf8("AXDialog");
    }
    return nil;
}

static id elem_label(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return nil;
    const PeSdlA11yNode *n = &g_a11y_nodes[idx];
    if (node_is_static_text(n)) return nil;
    return nsstring_bytes(n->name, n->name_len);
}

static id elem_value(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return nil;
    const PeSdlA11yNode *n = &g_a11y_nodes[idx];
    if (node_is_static_text(n)) {
        return nsstring_bytes(n->name, n->name_len);
    }
    return nil;
}

static CGRect elem_frame(id self, SEL _cmd) {
    (void)_cmd;
    CGRect zero = { { 0.0, 0.0 }, { 0.0, 0.0 } };
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx) || !g_a11y_view || !g_a11y_win) return zero;
    const PeSdlA11yNode *n = &g_a11y_nodes[idx];
    CGRect vbounds = MSG_RECT0(g_a11y_view, sel_registerName("bounds"));
    bool flipped = MSG0(bool, g_a11y_view, sel_registerName("isFlipped"));
    double ly = flipped ? n->y : (vbounds.size.height - n->y - n->h);
    CGRect inside = { { n->x, ly }, { n->w, n->h } };
    CGRect in_win = MSG_RECT2(g_a11y_view, sel_registerName("convertRect:toView:"), CGRect, inside, id, nil);
    return MSG_RECT1(g_a11y_win, sel_registerName("convertRectToScreen:"), CGRect, in_win);
}

static id elem_parent(id self, SEL _cmd) {
    (void)self;
    (void)_cmd;
    return g_a11y_view;
}

static id elem_window(id self, SEL _cmd) {
    (void)self;
    (void)_cmd;
    return g_a11y_win;
}

static id elem_children(id self, SEL _cmd) {
    (void)self;
    (void)_cmd;
    Class arr_cls = objc_getClass("NSArray");
    return arr_cls ? MSG0(id, (id)arr_cls, sel_registerName("array")) : nil;
}

static bool elem_perform_press(id self, SEL _cmd) {
    (void)_cmd;
    uint32_t idx = 0u;
    if (!a11y_elem_index(self, &idx)) return false;
    a11y_push_press(g_a11y_nodes[idx].id, g_a11y_nodes[idx].id_len);
    return true;
}

static void ensure_a11y_element_class(void) {
    if (g_a11y_elem_cls != Nil) return;
    Class existing = objc_getClass("PeA11yElement");
    if (existing) {
        g_a11y_elem_cls = existing;
        g_a11y_idx_ivar = class_getInstanceVariable(existing, "_peIdx");
        return;
    }
    Class base = objc_getClass("NSAccessibilityElement");
    if (!base) base = objc_getClass("NSObject");
    if (!base) return;
    Class cls = objc_allocateClassPair(base, "PeA11yElement", 0u);
    if (!cls) return;
    class_addIvar(cls, "_peIdx", sizeof(uint32_t), 2u, "I");
    class_addMethod(cls, sel_registerName("isAccessibilityElement"), (IMP)elem_is_accessibility_element, "B@:");
    class_addMethod(cls, sel_registerName("isAccessibilityEnabled"), (IMP)elem_is_enabled, "B@:");
    class_addMethod(cls, sel_registerName("isAccessibilityFocused"), (IMP)elem_is_focused, "B@:");
    class_addMethod(cls, sel_registerName("accessibilityIdentifier"), (IMP)elem_identifier, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityRole"), (IMP)elem_role, "@@:");
    class_addMethod(cls, sel_registerName("accessibilitySubrole"), (IMP)elem_subrole, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityLabel"), (IMP)elem_label, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityValue"), (IMP)elem_value, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityFrame"), (IMP)elem_frame, "{CGRect={CGPoint=dd}{CGSize=dd}}@:");
    class_addMethod(cls, sel_registerName("accessibilityParent"), (IMP)elem_parent, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityWindow"), (IMP)elem_window, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityTopLevelUIElement"), (IMP)elem_window, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityChildren"), (IMP)elem_children, "@@:");
    class_addMethod(cls, sel_registerName("accessibilityPerformPress"), (IMP)elem_perform_press, "B@:");
    objc_registerClassPair(cls);
    g_a11y_elem_cls = cls;
    g_a11y_idx_ivar = class_getInstanceVariable(cls, "_peIdx");
}

static id a11y_element_at(uint32_t idx) {
    if (idx >= PE_A11Y_MAX_NODES) return nil;
    ensure_a11y_element_class();
    if (!g_a11y_elem_cls || !g_a11y_idx_ivar) return nil;
    if (!g_a11y_elems[idx]) {
        id el = MSG0(id, MSG0(id, (id)g_a11y_elem_cls, sel_registerName("alloc")), sel_registerName("init"));
        if (!el) return nil;
        ptrdiff_t off = ivar_getOffset(g_a11y_idx_ivar);
        *(uint32_t *)((char *)el + off) = idx;
        g_a11y_elems[idx] = el;
    }
    return g_a11y_elems[idx];
}

static id view_a11y_children(id self, SEL _cmd) {
    if (self == g_a11y_view) {
        Class arr_cls = objc_getClass("NSArray");
        if (!arr_cls) return nil;
        if (g_a11y_count == 0u) {
            return MSG0(id, (id)arr_cls, sel_registerName("array"));
        }
        id items[PE_A11Y_MAX_NODES];
        uint32_t n = 0u;
        for (uint32_t i = 0u; i < g_a11y_count; i++) {
            id el = a11y_element_at(i);
            if (el) items[n++] = el;
        }
        return MSG2(id, (id)arr_cls, sel_registerName("arrayWithObjects:count:"), const id *, items, unsigned long, (unsigned long)n);
    }
    if (g_orig_children) {
        return ((id (*)(id, SEL))g_orig_children)(self, _cmd);
    }
    return nil;
}

static id view_a11y_focused(id self, SEL _cmd) {
    if (self == g_a11y_view) {
        for (uint32_t i = 0u; i < g_a11y_count; i++) {
            if ((g_a11y_nodes[i].flags & 2u) != 0u) {
                return a11y_element_at(i);
            }
        }
    }
    if (g_orig_focused) {
        return ((id (*)(id, SEL))g_orig_focused)(self, _cmd);
    }
    return nil;
}

static id view_a11y_hit(id self, SEL _cmd, CGPoint pt) {
    if (self == g_a11y_view && g_a11y_win) {
        CGPoint in_win = (((CGPoint (*)(id, SEL, CGPoint))objc_msgSend)(g_a11y_win, sel_registerName("convertPointFromScreen:"), pt));
        CGPoint in_view = (((CGPoint (*)(id, SEL, CGPoint, id))objc_msgSend)(g_a11y_view, sel_registerName("convertPoint:fromView:"), in_win, nil));
        CGRect vbounds = MSG_RECT0(g_a11y_view, sel_registerName("bounds"));
        bool flipped = MSG0(bool, g_a11y_view, sel_registerName("isFlipped"));
        double lx = in_view.x;
        double ly = flipped ? in_view.y : (vbounds.size.height - in_view.y);
        for (uint32_t i = g_a11y_count; i > 0u; i--) {
            const PeSdlA11yNode *n = &g_a11y_nodes[i - 1u];
            if (lx >= n->x && lx <= n->x + n->w && ly >= n->y && ly <= n->y + n->h) {
                return a11y_element_at(i - 1u);
            }
        }
    }
    if (g_orig_hit) {
        return ((id (*)(id, SEL, CGPoint))g_orig_hit)(self, _cmd, pt);
    }
    return nil;
}

void pe_sdl_a11y_attach(uint64_t win_id) {
    id nswin = cocoa_window_of(win_id);
    if (!nswin) return;
    id view = MSG0(id, nswin, sel_registerName("contentView"));
    if (!view) return;
    g_a11y_win  = nswin;
    g_a11y_view = view;
    ensure_a11y_element_class();
    if (!g_a11y_view_hooked) {
        Class vcls = object_getClass(view);
        if (vcls) {
            SEL s_ch  = sel_registerName("accessibilityChildren");
            SEL s_foc = sel_registerName("accessibilityFocusedUIElement");
            SEL s_hit = sel_registerName("accessibilityHitTest:");
            g_orig_children = class_replaceMethod(vcls, s_ch,  (IMP)view_a11y_children, "@@:");
            g_orig_focused  = class_replaceMethod(vcls, s_foc, (IMP)view_a11y_focused,  "@@:");
            g_orig_hit      = class_replaceMethod(vcls, s_hit, (IMP)view_a11y_hit,      "@@:{CGPoint=dd}");
            g_a11y_view_hooked = true;
        }
    }
}

void pe_sdl_a11y_set_nodes(const PeSdlA11yNode *nodes, size_t count) {
    if (!nodes || count == 0u) {
        g_a11y_count = 0u;
        return;
    }
    if (count > PE_A11Y_MAX_NODES) count = PE_A11Y_MAX_NODES;
    memcpy(g_a11y_nodes, nodes, count * sizeof(PeSdlA11yNode));
    g_a11y_count = (uint32_t)count;
}

uint64_t pe_sdl_a11y_take_press(uint8_t *out, size_t out_cap) {
    if (g_press_head == g_press_tail) return 0u;
    const char *id_str = g_press_q[g_press_head];
    size_t len = strlen(id_str);
    g_press_head = (g_press_head + 1u) % PE_A11Y_PRESS_CAP;
    if (out && out_cap > 0u) {
        size_t n = len < out_cap ? len : out_cap;
        memcpy(out, id_str, n);
    }
    return (uint64_t)len;
}

#endif /* __APPLE__ */
