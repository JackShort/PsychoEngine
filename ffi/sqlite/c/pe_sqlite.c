#include "pe_sqlite.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
#else
#include <dlfcn.h>
#include <pthread.h>
#endif

/* The few parts of SQLite's stable interface that are used. */
typedef struct sqlite3 sqlite3;
typedef struct sqlite3_stmt sqlite3_stmt;

enum {
    SQL_OK = 0,
    SQL_NOMEM = 7,
    SQL_ROW = 100,
    SQL_DONE = 101,
    SQL_BLOB = 4,
    SQL_NULL = 5,
    OPEN_READWRITE = 0x2,
    OPEN_CREATE = 0x4,
    OPEN_FULLMUTEX = 0x10000,
    /* UPSERT, which the store uses, came with 3.24.0. */
    OLDEST_VERSION = 3024000,
    MAX_OPEN = 64
};

static struct {
    int (*libversion_number)(void);
    int (*open_v2)(const char *, sqlite3 **, int, const char *);
    int (*close)(sqlite3 *);
    int (*busy_timeout)(sqlite3 *, int);
    int (*extended_result_codes)(sqlite3 *, int);
    int (*extended_errcode)(sqlite3 *);
    const char *(*errmsg)(sqlite3 *);
    int (*prepare_v2)(sqlite3 *, const char *, int, sqlite3_stmt **, const char **);
    int (*step)(sqlite3_stmt *);
    int (*finalize)(sqlite3_stmt *);
    int (*column_count)(sqlite3_stmt *);
    int (*column_type)(sqlite3_stmt *, int);
    const unsigned char *(*column_text)(sqlite3_stmt *, int);
    const void *(*column_blob)(sqlite3_stmt *, int);
    int (*column_bytes)(sqlite3_stmt *, int);
    int (*get_autocommit)(sqlite3 *);
} api;

typedef struct Slot {
    sqlite3 *db;
    char *text;
    size_t len, cap;
    uint32_t turn; /* Part of the handle, so that a closed one is never taken for a new one. */
    int busy;
} Slot;

static Slot slots[MAX_OPEN];
static int loaded; /* 0: not tried, 1: usable, -1: not usable */

#ifdef _WIN32
static SRWLOCK guard = SRWLOCK_INIT;
static void lock(void) { AcquireSRWLockExclusive(&guard); }
static void unlock(void) { ReleaseSRWLockExclusive(&guard); }
typedef HMODULE Library;
/* Only from the system's folder, so that no other file of that name is taken. */
static Library library(void) { return LoadLibraryExW(L"winsqlite3.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32); }
static void *symbol(Library lib, const char *name) { return (void *)GetProcAddress(lib, name); }
#else
static pthread_mutex_t guard = PTHREAD_MUTEX_INITIALIZER;
static void lock(void) { pthread_mutex_lock(&guard); }
static void unlock(void) { pthread_mutex_unlock(&guard); }
typedef void *Library;
static Library library(void) {
#ifdef __APPLE__
    return dlopen("/usr/lib/libsqlite3.dylib", RTLD_NOW | RTLD_LOCAL);
#else
    return dlopen("libsqlite3.so.0", RTLD_NOW | RTLD_LOCAL);
#endif
}
static void *symbol(Library lib, const char *name) { return dlsym(lib, name); }
#endif

/* Called with the lock held. */
static int ready(void) {
    if (loaded != 0) return loaded > 0;
    loaded = -1;
    Library lib = library();
    if (!lib) return 0;
    const struct { void *place; const char *name; } wanted[] = {
        {&api.libversion_number, "sqlite3_libversion_number"},
        {&api.open_v2, "sqlite3_open_v2"},
        {&api.close, "sqlite3_close"},
        {&api.busy_timeout, "sqlite3_busy_timeout"},
        {&api.extended_result_codes, "sqlite3_extended_result_codes"},
        {&api.extended_errcode, "sqlite3_extended_errcode"},
        {&api.errmsg, "sqlite3_errmsg"},
        {&api.prepare_v2, "sqlite3_prepare_v2"},
        {&api.step, "sqlite3_step"},
        {&api.finalize, "sqlite3_finalize"},
        {&api.column_count, "sqlite3_column_count"},
        {&api.column_type, "sqlite3_column_type"},
        {&api.column_text, "sqlite3_column_text"},
        {&api.column_blob, "sqlite3_column_blob"},
        {&api.column_bytes, "sqlite3_column_bytes"},
        {&api.get_autocommit, "sqlite3_get_autocommit"},
    };
    for (size_t i = 0; i < sizeof wanted / sizeof *wanted; i++) {
        void *found = symbol(lib, wanted[i].name);
        if (!found) return 0;
        memcpy(wanted[i].place, &found, sizeof found);
    }
    if (api.libversion_number() < OLDEST_VERSION) return 0;
    loaded = 1;
    return 1;
}

static int put(Slot *s, const void *data, size_t n) {
    if (n > SIZE_MAX / 2 - s->len) return 0;
    if (s->len + n > s->cap) {
        size_t cap = s->cap ? s->cap : 256;
        while (cap < s->len + n) cap *= 2;
        char *grown = realloc(s->text, cap);
        if (!grown) return 0;
        s->text = grown;
        s->cap = cap;
    }
    if (n) memcpy(s->text + s->len, data, n);
    s->len += n;
    return 1;
}

static int put_u32_le(Slot *s, uint32_t v) {
    uint8_t b[4] = {
        (uint8_t)(v & 0xffu),
        (uint8_t)((v >> 8) & 0xffu),
        (uint8_t)((v >> 16) & 0xffu),
        (uint8_t)((v >> 24) & 0xffu),
    };
    return put(s, b, 4);
}

static void finish(Slot *s, PeSqliteResult *out, int status, int code, const char *why) {
    if (why) {
        s->len = 0;
        if (!put(s, why, strlen(why))) s->len = 0;
    }
    out->status = status;
    out->code = code;
    out->text_len = s->len;
}

/* The slot of a handle, marked as busy. */
static Slot *take(uint64_t handle, int32_t *status) {
    uint32_t place = (uint32_t)handle, turn = (uint32_t)(handle >> 32);
    Slot *s = NULL;
    *status = PE_SQLITE_BAD_HANDLE;
    lock();
    if (place >= 1 && place <= MAX_OPEN && slots[place - 1].db && slots[place - 1].turn == turn) {
        if (slots[place - 1].busy) {
            *status = PE_SQLITE_IN_USE;
        } else {
            s = &slots[place - 1];
            s->busy = 1;
            *status = PE_SQLITE_OK;
        }
    }
    unlock();
    return s;
}

static void give_back(Slot *s) {
    lock();
    s->busy = 0;
    unlock();
}

/* A copy with a zero at the end, or NULL if there is a zero inside or no memory. */
static char *c_text(const uint8_t *data, size_t n) {
    if (n && memchr(data, 0, n)) return NULL;
    char *t = n == SIZE_MAX ? NULL : malloc(n + 1);
    if (!t) return NULL;
    if (n) memcpy(t, data, n);
    t[n] = 0;
    return t;
}

int32_t pe_sqlite_version(void) {
    lock();
    int32_t v = ready() ? api.libversion_number() : 0;
    unlock();
    return v;
}

static uint64_t refuse(uint8_t *why, size_t cap, PeSqliteResult *out, int status, int code, const char *text) {
    size_t n = strlen(text);
    if (n > cap) n = cap;
    if (n) memcpy(why, text, n);
    *out = (PeSqliteResult){.text_len = n, .status = status, .code = code};
    return 0;
}

uint64_t pe_sqlite_open(const uint8_t *path, size_t path_len, uint32_t wait_ms,
                        uint8_t *why, size_t why_cap, PeSqliteResult *out) {
    lock();
    int usable = ready();
    unlock();
    if (!usable)
        return refuse(why, why_cap, out, PE_SQLITE_MISSING, 0, "this system has no SQLite 3.24 or newer");
    if (path_len == 0) return refuse(why, why_cap, out, PE_SQLITE_FAILED, 0, "the path is empty");
    char *name = c_text(path, path_len);
    if (!name) return refuse(why, why_cap, out, PE_SQLITE_FAILED, 0, "the path cannot be used");
    sqlite3 *db = NULL;
    int rc = api.open_v2(name, &db, OPEN_READWRITE | OPEN_CREATE | OPEN_FULLMUTEX, NULL);
    free(name);
    if (rc != SQL_OK) {
        refuse(why, why_cap, out, PE_SQLITE_FAILED, db ? api.extended_errcode(db) : rc,
               db ? api.errmsg(db) : "out of memory");
        api.close(db);
        return 0;
    }
    api.extended_result_codes(db, 1);
    api.busy_timeout(db, wait_ms > INT_MAX ? INT_MAX : (int)wait_ms);

    lock();
    for (uint32_t i = 0; i < MAX_OPEN; i++) {
        Slot *s = &slots[i];
        if (s->db) continue;
        s->db = db;
        s->busy = 0;
        s->len = 0;
        s->turn++;
        uint64_t handle = ((uint64_t)s->turn << 32) | (i + 1);
        unlock();
        *out = (PeSqliteResult){.text_len = 0, .status = PE_SQLITE_OK, .code = 0};
        return handle;
    }
    unlock();
    api.close(db);
    return refuse(why, why_cap, out, PE_SQLITE_FAILED, 0, "too many open databases");
}

static void undo_open_transaction(sqlite3 *db) {
    sqlite3_stmt *st = NULL;
    if (api.get_autocommit(db)) return;
    if (api.prepare_v2(db, "ROLLBACK", -1, &st, NULL) == SQL_OK && st) api.step(st);
    api.finalize(st);
}

void pe_sqlite_run(uint64_t handle, const uint8_t *sql, size_t sql_len, PeSqliteResult *out) {
    int32_t status;
    *out = (PeSqliteResult){0};
    Slot *s = take(handle, &status);
    if (!s) {
        out->status = status;
        return;
    }
    s->len = 0;
    /* The zero at the end also keeps SQLite from copying the rest of the script for each statement. */
    char *script = c_text(sql, sql_len);
    if (!script) {
        finish(s, out, PE_SQLITE_FAILED, 0, "the script holds a zero byte, or there is no memory for it");
        give_back(s);
        return;
    }
    const char *rest = script;
    int failed = 0;
    while (*rest && !failed) {
        sqlite3_stmt *st = NULL;
        int rc = api.prepare_v2(s->db, rest, -1, &st, &rest);
        if (rc != SQL_OK) {
            finish(s, out, PE_SQLITE_FAILED, api.extended_errcode(s->db), api.errmsg(s->db));
            failed = 1;
            break;
        }
        if (!st) continue; /* Only blanks or a comment. */
        while ((rc = api.step(st)) == SQL_ROW) {
            int n = api.column_count(st), room = 1;
            for (int c = 0; c < n && room; c++) {
                const unsigned char *t = api.column_text(st, c);
                int len = api.column_bytes(st, c);
                if (!t && len == 0 && api.extended_errcode(s->db) == SQL_NOMEM) room = 0;
                if (room && c) room = put(s, "|", 1);
                if (room && t) room = put(s, t, (size_t)len);
            }
            if (!room || !put(s, "\n", 1)) {
                finish(s, out, PE_SQLITE_NO_MEMORY, SQL_NOMEM, "not enough memory for the answer");
                failed = 1;
                break;
            }
        }
        if (!failed && rc != SQL_DONE) {
            finish(s, out, PE_SQLITE_FAILED, api.extended_errcode(s->db), api.errmsg(s->db));
            failed = 1;
        }
        api.finalize(st);
    }
    free(script);
    if (!failed) {
        if (api.get_autocommit(s->db)) finish(s, out, PE_SQLITE_OK, 0, NULL);
        else finish(s, out, PE_SQLITE_FAILED, 0, "the script leaves its transaction open");
    }
    undo_open_transaction(s->db);
    give_back(s);
}

void pe_sqlite_run_bin(uint64_t handle, const uint8_t *sql, size_t sql_len, PeSqliteResult *out) {
    int32_t status;
    *out = (PeSqliteResult){0};
    Slot *s = take(handle, &status);
    if (!s) {
        out->status = status;
        return;
    }
    s->len = 0;
    char *script = c_text(sql, sql_len);
    if (!script) {
        finish(s, out, PE_SQLITE_FAILED, 0, "the script holds a zero byte, or there is no memory for it");
        give_back(s);
        return;
    }
    const char *rest = script;
    int failed = 0;
    while (*rest && !failed) {
        sqlite3_stmt *st = NULL;
        int rc = api.prepare_v2(s->db, rest, -1, &st, &rest);
        if (rc != SQL_OK) {
            finish(s, out, PE_SQLITE_FAILED, api.extended_errcode(s->db), api.errmsg(s->db));
            failed = 1;
            break;
        }
        if (!st) continue;
        while ((rc = api.step(st)) == SQL_ROW) {
            int n = api.column_count(st);
            int room = put_u32_le(s, (uint32_t)n);
            for (int c = 0; c < n && room; c++) {
                int ty = api.column_type(st, c);
                if (ty == SQL_NULL) {
                    uint8_t tag = 0;
                    room = put(s, &tag, 1);
                } else if (ty == SQL_BLOB) {
                    const void *b = api.column_blob(st, c);
                    int len = api.column_bytes(st, c);
                    if (!b && len == 0 && api.extended_errcode(s->db) == SQL_NOMEM) room = 0;
                    uint8_t tag = 2;
                    if (room) room = put(s, &tag, 1);
                    if (room) room = put_u32_le(s, (uint32_t)len);
                    if (room && b && len > 0) room = put(s, b, (size_t)len);
                } else {
                    const unsigned char *t = api.column_text(st, c);
                    int len = api.column_bytes(st, c);
                    if (!t && len == 0 && api.extended_errcode(s->db) == SQL_NOMEM) room = 0;
                    uint8_t tag = 1;
                    if (room) room = put(s, &tag, 1);
                    if (room) room = put_u32_le(s, (uint32_t)len);
                    if (room && t && len > 0) room = put(s, t, (size_t)len);
                }
            }
            if (!room) {
                finish(s, out, PE_SQLITE_NO_MEMORY, SQL_NOMEM, "not enough memory for the answer");
                failed = 1;
                break;
            }
        }
        if (!failed && rc != SQL_DONE) {
            finish(s, out, PE_SQLITE_FAILED, api.extended_errcode(s->db), api.errmsg(s->db));
            failed = 1;
        }
        api.finalize(st);
    }
    free(script);
    if (!failed) {
        if (api.get_autocommit(s->db)) finish(s, out, PE_SQLITE_OK, 0, NULL);
        else finish(s, out, PE_SQLITE_FAILED, 0, "the script leaves its transaction open");
    }
    undo_open_transaction(s->db);
    give_back(s);
}

uint64_t pe_sqlite_text(uint64_t handle, uint8_t *buf, size_t cap) {
    int32_t status;
    Slot *s = take(handle, &status);
    if (!s) return 0;
    size_t n = s->len < cap ? s->len : cap;
    if (n) memcpy(buf, s->text, n);
    give_back(s);
    return n;
}

int32_t pe_sqlite_close(uint64_t handle) {
    int32_t status;
    Slot *s = take(handle, &status);
    if (!s) return status;
    int rc = api.close(s->db);
    lock();
    s->busy = 0;
    if (rc == SQL_OK) {
        free(s->text);
        s->db = NULL;
        s->text = NULL;
        s->len = s->cap = 0;
    }
    unlock();
    return rc == SQL_OK ? PE_SQLITE_OK : PE_SQLITE_FAILED;
}
