/* Same folder, name and unknown-path policy as world.Hidden. The watcher
 * runs even with the allocator locked. Copy its inputs during installation,
 * then use only fixed storage and integer operations when printing a report.
 * Included once, after BufWriter and its primitive output routines. */
#pragma once
#include "pe_crash_fold.h"

typedef struct PeHiddenPart {
    char text[4096];
    size_t len;
    const char *label;
    bool folder;
} PeHiddenPart;

static PeHiddenPart hidden_parts[12]; /* three app paths, six folders and three names */
static size_t hidden_count;

static uint32_t hidden_scalar(const char *at, size_t len, size_t *taken) {
    const uint8_t *p = (const uint8_t *)at;
    *taken = 1;
    if (!len) return 0;
    if (p[0] < 0x80) return p[0];
    if (p[0] < 0xc2 || p[0] > 0xf4) return 0xfffd;
    size_t width = p[0] < 0xe0 ? 2 : p[0] < 0xf0 ? 3 : 4;
    if (width > len) return 0xfffd;
    uint32_t c = p[0] & (0x7fu >> width);
    for (size_t i = 1; i < width; ++i) {
        if ((p[i] & 0xc0) != 0x80) return 0xfffd;
        c = (c << 6) | (p[i] & 0x3f);
    }
    if ((width == 3 && c < 0x800) || (width == 4 && c < 0x10000) ||
        c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff)) return 0xfffd;
    *taken = width;
    return c;
}

static uint32_t hidden_lower(uint32_t c) {
    if (c < 128) return c >= 'A' && c <= 'Z' ? c + 32 : c;
    size_t lo = 0, hi = sizeof(pe_fold) / sizeof(pe_fold[0]);
    while (lo < hi) {
        size_t mid = (hi + lo) / 2;
        if (c < pe_fold[mid].from) hi = mid;
        else if (c > pe_fold[mid].to) lo = mid + 1;
        else return (uint32_t)((int32_t)c + pe_fold[mid].delta);
    }
    return c;
}

static bool hidden_word(uint32_t c) {
    if (c < 128) return (c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z');
    size_t lo = 0, hi = sizeof(pe_words) / sizeof(pe_words[0]);
    while (lo < hi) {
        size_t mid = (hi + lo) / 2;
        if (c < pe_words[mid].from) hi = mid;
        else if (c > pe_words[mid].to) lo = mid + 1;
        else return true;
    }
    return false;
}

static bool hidden_sep(uint32_t c) { return c == '/' || c == '\\'; }

static void hidden_add(const char *value, size_t len, const char *label, bool folder) {
    if (!value || !len || hidden_count == sizeof(hidden_parts) / sizeof(hidden_parts[0])) return;
    if (folder) {
        while (len >= 4 && !memcmp(value, "\\\\?\\", 4)) { value += 4; len -= 4; }
        while (len && hidden_sep(value[len - 1])) --len;
        if (len <= 3) return;
    } else {
        size_t first;
        (void)hidden_scalar(value, len, &first);
        if (first == len) return;
    }
    PeHiddenPart *part = &hidden_parts[hidden_count];
    if (len > sizeof(part->text)) return;
    memcpy(part->text, value, len);
    part->len = len;
    part->label = label;
    part->folder = folder;
    ++hidden_count;
}

static void hidden_environment(void) {
    static const char *const key[] = {"LOCALAPPDATA","APPDATA","TEMP","TMPDIR","USERPROFILE","HOME","USERNAME","USER","COMPUTERNAME"};
    static const char *const label[] = {"<local data>","<user data>","<temporary files>","<temporary files>","<user folder>","<user folder>","<user>","<user>","<computer>"};
    for (size_t i = 0; i < sizeof(key)/sizeof(key[0]); ++i) {
#if defined(_WIN32)
        wchar_t wide_key[24], value[4097];
        char text[4096];
        size_t k = 0;
        do { wide_key[k] = key[i][k]; } while (key[i][k++]);
        DWORD n = GetEnvironmentVariableW(wide_key, value, 4097);
        if (n && n < 4097) {
            int len = WideCharToMultiByte(CP_UTF8, 0, value, (int)n, text, sizeof(text), NULL, NULL);
            if (len > 0) hidden_add(text, (size_t)len, label[i], i < 6);
        }
#else
        const char *text = getenv(key[i]);
        if (text) hidden_add(text, strlen(text), label[i], i < 6);
#endif
    }
}

static size_t hidden_match(const char *s, size_t n, const PeHiddenPart *part) {
    size_t i = 0, j = 0;
    while (i < n && j < part->len) {
        size_t a, b;
        uint32_t x = hidden_scalar(s+i,n-i,&a), y = hidden_scalar(part->text+j,part->len-j,&b);
        i += a;
        j += b;
        if (hidden_sep(y)) {
            if (!hidden_sep(x)) return 0;
            if (i < n && s[i] == '\\') ++i;
        } else if (hidden_lower(x) != hidden_lower(y)) return 0;
    }
    if (j != part->len) return 0;
    size_t width;
    return i < n && hidden_word(hidden_scalar(s+i,n-i,&width)) ? 0 : i;
}

static int hidden_root(const char *s, size_t n, bool after_label) {
    if (n < 3) return -1;
    if (((s[0] >= 'a' && s[0] <= 'z') || (s[0] >= 'A' && s[0] <= 'Z')) && s[1] == ':' && hidden_sep(s[2])) return 2;
    if (!after_label && s[0] == '\\' && s[1] == '\\' && (uint8_t)s[2] < 128 && hidden_word(s[2])) return 2;
    if (s[0] == '/') {
        static const char *const homes[] = {"/Users/", "/home/", "/root/", "/Volumes/", "/media/", "/mnt/"};
        for (size_t k = 0; k < sizeof(homes)/sizeof(homes[0]); ++k) {
            size_t len = strlen(homes[k]);
            if (len <= n && !memcmp(s,homes[k],len)) return 0;
        }
    }
    return -1;
}

static size_t hidden_final_slash(const char *s, size_t n, size_t start) {
    size_t last = 0;
    bool space = false;
    for (size_t i = start; i < n;) {
        size_t width;
        uint32_t c = hidden_scalar(s+i,n-i,&width);
        if ((space && hidden_root(s+i,n-i,false) >= 0) || c < 32 || (c >= 127 && c < 160) ||
            c == '"' || c == '<' || c == '>' || c == '|' || c == '*' || c == '?' || c == ':' || c == 0x2022) break;
        if (hidden_sep(c)) last = i+1;
        space = c == ' ';
        i += width;
    }
    return last;
}

static void hidden_write(BufWriter *w, const char *s, size_t n) {
    uint32_t prev = 0;
    size_t i = 0;
    while (i < n && w->len < w->cap) {
        if (!hidden_word(prev)) {
            const PeHiddenPart *hit = NULL;
            size_t used = 0;
            for (size_t k = 0; k < hidden_count; ++k) {
                const PeHiddenPart *part = &hidden_parts[k];
                if (hit && (!part->folder || part->len <= hit->len)) continue;
                size_t take = hidden_match(s+i,n-i,part);
                if (take) { hit = part; used = take; }
            }
            if (hit) {
                bw_put_cstr(w,hit->label);
                i += used;
                prev = '>';
                continue;
            }
            int root = hidden_root(s+i,n-i,prev == '>');
            size_t end = root < 0 ? 0 : hidden_final_slash(s+i,n-i,(size_t)root);
            if (end) {
                bw_put_cstr(w,"<folder>");
                i += end;
                prev = s[i-1];
                bw_put_char(w,s[i-1]);
                continue;
            }
        }
        size_t width;
        prev = hidden_scalar(s+i,n-i,&width);
        if (width > w->cap - w->len) break;
        bw_put_bytes(w,s+i,width);
        i += width;
    }
}
