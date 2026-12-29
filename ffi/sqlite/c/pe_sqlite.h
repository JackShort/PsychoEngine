/* The operating system's own SQLite, loaded when it is first needed.
 * Nothing is linked: no header, library or download is needed to build this. */
#ifndef PE_SQLITE_H
#define PE_SQLITE_H

#include <stddef.h>
#include <stdint.h>

#define PE_SQLITE_OK 0
#define PE_SQLITE_FAILED 1      /* SQLite refused the script. The text says why. */
#define PE_SQLITE_BAD_HANDLE 2  /* Closed already, or never opened. */
#define PE_SQLITE_IN_USE 3      /* Another thread is using this connection. */
#define PE_SQLITE_NO_MEMORY 4
#define PE_SQLITE_MISSING 5     /* No SQLite on this system, or one that is too old. */

typedef struct PeSqliteResult {
    uint64_t text_len; /* Bytes that pe_sqlite_text gives: the rows, or the error. */
    int32_t status;    /* PE_SQLITE_* */
    int32_t code;      /* SQLite's extended result code. */
} PeSqliteResult;

_Static_assert(sizeof(PeSqliteResult) == 16, "PeSqliteResult");
_Static_assert(offsetof(PeSqliteResult, status) == 8, "PeSqliteResult.status");
_Static_assert(offsetof(PeSqliteResult, code) == 12, "PeSqliteResult.code");

/* 3053004 for 3.53.4, or 0 without a usable SQLite. */
int32_t pe_sqlite_version(void);

/* Opens or creates the database at an UTF-8 path. Returns 0 on failure and writes the reason
 * into why. wait_ms is how long a write waits for another program. */
uint64_t pe_sqlite_open(const uint8_t *path, size_t path_len, uint32_t wait_ms,
                        uint8_t *why, size_t why_cap, PeSqliteResult *out);

/* Runs all statements and stops at the first one that fails. Rows become text: columns are
 * joined by '|' and rows end with a newline, NULL is empty. So use hex() for anything that may
 * hold either. A transaction that is still open at the end is undone, whether by an error or
 * by a missing COMMIT, and the latter is an error too. */
void pe_sqlite_run(uint64_t handle, const uint8_t *sql, size_t sql_len, PeSqliteResult *out);

/* Runs all statements and frames rows in binary without hex escaping:
 * each row is [u32_le col_count], followed by col_count columns, each:
 *   tag 0 (NULL)
 *   tag 1 (TEXT/INT/FLOAT) + [u32_le len] + [utf8 bytes]
 *   tag 2 (BLOB)           + [u32_le len] + [raw blob bytes]
 * Errors are still reported as UTF-8 text in pe_sqlite_text. */
void pe_sqlite_run_bin(uint64_t handle, const uint8_t *sql, size_t sql_len, PeSqliteResult *out);

/* Copies the text or binary payload of the last run. Returns the number of bytes copied. */
uint64_t pe_sqlite_text(uint64_t handle, uint8_t *buf, size_t cap);

int32_t pe_sqlite_close(uint64_t handle);

#endif
