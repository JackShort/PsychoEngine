/* The ring between the thread that mixes and the device's own thread. One side writes, one reads, and
 * neither ever waits for the other or asks for memory. It knows nothing of SDL, so it can be tested alone.
 *
 * What the device gets is not a plain copy:
 * - Where the game left a run (`skip`), the reader jumps there and lets the old sound fade out.
 * - When the mix comes too late, the sound closes within 48 frames and opens again after the gap, so
 *   that nothing clicks. After each gap the mix keeps a little further ahead.
 */
#ifndef PE_SOUND_RING_H
#define PE_SOUND_RING_H
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define PE_RING_PART 128u /* frames that are mixed at once */
#define PE_RING_FADE 48u  /* frames of a fade: 1 ms at 48 kHz */

typedef struct {
    float   *buf;
    uint32_t cap_frames; /* a power of two */
    uint32_t mask;
    uint32_t channels;   /* 1 or 2 */
    uint32_t sample_rate;
    _Atomic uint64_t write_frame;
    _Atomic uint64_t read_frame;
    _Atomic uint64_t skip_frame; /* the reader goes on from here if it has not come so far */
    _Atomic uint64_t underruns;  /* times that the reader found too little */
    _Atomic uint64_t calls;
    _Atomic uint32_t asked;      /* frames that the device last asked for */
    _Atomic uint32_t spare;      /* frames to keep on top of that */
    _Atomic uint32_t wanted;     /* a device plays: only then is too little a gap */
    /* The reader's own. */
    float    last[2];
    float    open;
    uint32_t old_left; /* frames of a left run that still fade out, and where they lie */
    uint64_t old_at;
} PeRing;

static inline void pe_ring_init(PeRing *r, float *buf, uint32_t cap_frames, uint32_t channels, uint32_t rate) {
    r->buf         = buf;
    r->cap_frames  = cap_frames;
    r->mask        = cap_frames - 1u;
    r->channels    = channels;
    r->sample_rate = rate;
    atomic_init(&r->write_frame, 0u);
    atomic_init(&r->read_frame, 0u);
    atomic_init(&r->skip_frame, 0u);
    atomic_init(&r->underruns, 0u);
    atomic_init(&r->calls, 0u);
    /* A device first asks for its whole buffer. */
    atomic_init(&r->asked, rate / 40u);
    atomic_init(&r->spare, PE_RING_PART);
    atomic_init(&r->wanted, 0u);
    r->last[0]  = 0.0f;
    r->last[1]  = 0.0f;
    r->open     = 1.0f;
    r->old_left = 0u;
    r->old_at   = 0u;
}

/* A device begins to read. It hears what is mixed from now on. Only while nobody reads. */
static inline void pe_ring_join(PeRing *r) {
    atomic_store_explicit(&r->read_frame, atomic_load_explicit(&r->write_frame, memory_order_acquire), memory_order_release);
    atomic_store_explicit(&r->asked, r->sample_rate / 40u, memory_order_relaxed);
    r->last[0]  = 0.0f;
    r->last[1]  = 0.0f;
    r->open     = 1.0f;
    r->old_left = 0u;
}

/* Puts frames in, as many as there is room for, and says how many. For the thread that mixes. */
static inline size_t pe_ring_push(PeRing *r, const float *samples, size_t frames) {
    uint32_t ch    = r->channels;
    uint64_t w     = atomic_load_explicit(&r->write_frame, memory_order_relaxed);
    uint64_t used  = w - atomic_load_explicit(&r->read_frame, memory_order_acquire);
    uint64_t space = used < (uint64_t)r->cap_frames ? (uint64_t)r->cap_frames - used : 0u;
    size_t   put   = (size_t)((uint64_t)frames < space ? (uint64_t)frames : space);
    for (size_t f = 0u; f < put; f++) {
        memcpy(r->buf + (size_t)((w + f) & r->mask) * ch, samples + f * ch, sizeof(float) * ch);
    }
    if (put > 0u) atomic_store_explicit(&r->write_frame, w + put, memory_order_release);
    return put;
}

/* Takes frames out just as they are, with silence behind them, and says how many there were. */
static inline size_t pe_ring_drain(PeRing *r, float *dst, size_t want) {
    uint32_t ch    = r->channels;
    uint64_t from  = atomic_load_explicit(&r->read_frame, memory_order_relaxed);
    uint64_t avail = atomic_load_explicit(&r->write_frame, memory_order_acquire) - from;
    size_t   take  = (size_t)(avail < (uint64_t)want ? avail : (uint64_t)want);
    for (size_t f = 0u; f < take; f++) {
        memcpy(dst + f * ch, r->buf + (size_t)((from + f) & r->mask) * ch, sizeof(float) * ch);
    }
    if (take > 0u) atomic_store_explicit(&r->read_frame, from + take, memory_order_release);
    if (take < want) {
        memset(dst + take * ch, 0, sizeof(float) * (want - take) * ch);
        atomic_fetch_add_explicit(&r->underruns, 1u, memory_order_relaxed);
    }
    return take;
}

/* What the device plays next: jumps to a cut, and fades where the sound would break off. A request may be
 * served in pieces: `need` is what is still missing of it, this piece included. Says whether there is less. */
static inline bool pe_ring_piece(PeRing *r, float *dst, size_t want, size_t need) {
    uint32_t ch   = r->channels;
    uint64_t from = atomic_load_explicit(&r->read_frame, memory_order_relaxed);
    int64_t  cut  = (int64_t)(atomic_load_explicit(&r->skip_frame, memory_order_acquire) - from);
    if (cut > 0) {
        r->old_left = cut < (int64_t)PE_RING_FADE ? (uint32_t)cut : PE_RING_FADE;
        r->old_at   = from;
        from += (uint64_t)cut;
    }
    int64_t  ahead = (int64_t)(atomic_load_explicit(&r->write_frame, memory_order_acquire) - from);
    uint64_t there = ahead > 0 ? (uint64_t)ahead : 0u;
    for (size_t f = 0u; f < want; f++) {
        uint64_t left = there > f ? there - f : 0u;
        if (left > 0u) {
            const float *now = r->buf + (size_t)((from + f) & r->mask) * ch;
            for (uint32_t c = 0u; c < ch; c++) r->last[c] = now[c];
            if (r->old_left > 0u) {
                float        share = (float)r->old_left / (float)PE_RING_FADE;
                const float *old   = r->buf + (size_t)(r->old_at & r->mask) * ch;
                for (uint32_t c = 0u; c < ch; c++) r->last[c] += (old[c] - r->last[c]) * share;
                r->old_left--;
                r->old_at++;
            }
        }
        /* Close in time for the last frame, and open again after a gap. */
        bool closing = there < (uint64_t)need && left <= PE_RING_FADE;
        r->open += (closing ? -1.0f : 1.0f) / (float)PE_RING_FADE;
        if (r->open < 0.0f) r->open = 0.0f;
        if (r->open > 1.0f) r->open = 1.0f;
        for (uint32_t c = 0u; c < ch; c++) dst[f * ch + c] = r->last[c] * r->open;
    }
    uint64_t taken = (uint64_t)want < there ? (uint64_t)want : there;
    atomic_store_explicit(&r->read_frame, from + taken, memory_order_release);
    return (uint64_t)need > there;
}

/* After a whole request: what the device wants, and whether the mix has to keep further ahead. */
static inline void pe_ring_served(PeRing *r, size_t want, bool gap) {
    atomic_store_explicit(&r->asked, (uint32_t)want, memory_order_relaxed);
    atomic_fetch_add_explicit(&r->calls, 1u, memory_order_relaxed);
    /* A device that is about to pause may still ask. */
    if (gap && atomic_load_explicit(&r->wanted, memory_order_relaxed) != 0u) {
        atomic_fetch_add_explicit(&r->underruns, 1u, memory_order_relaxed);
        /* Two parts more each time, to 60 ms. */
        uint32_t more = atomic_load_explicit(&r->spare, memory_order_relaxed) + 2u * PE_RING_PART;
        uint32_t most = (uint32_t)((uint64_t)r->sample_rate * 60u / 1000u);
        atomic_store_explicit(&r->spare, more < most ? more : most, memory_order_relaxed);
    }
}
#endif /* PE_SOUND_RING_H */
