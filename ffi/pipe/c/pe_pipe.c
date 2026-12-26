/* See pe_pipe.h.
 *
 * Access is limited to the user twice over. Every instance of the pipe is made with a descriptor
 * that names the user as its owner and as the only one who may open it. And whoever connects reads
 * the owner first, because any user may have taken the name before the service did. It also connects
 * so that the other end can only see who it is, and not act as this user.
 *
 * Reading, writing and waiting for a caller run in the background of Windows, which reports the end
 * of each to one queue. So a service sleeps until something happens, whatever number of pipes it
 * has, and no thread is needed. */
#include "pe_pipe.h"

static void answer(PePipeResult *out, int32_t status, uint32_t code, uint64_t bytes) {
    if (out) *out = (PePipeResult){ .bytes = bytes, .status = status, .code = (int32_t)code };
}

#if defined(_WIN32)

#include <windows.h>
#include <aclapi.h>
#include <sddl.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

#define MAX_OPEN 512
#define NAME_MAX_CHARS 256
/* What Windows keeps for the other end, in each direction, and the most that one call sends. */
#define BUFFER 65536u

typedef struct Pipe {
    HANDLE end;
    /* Waits for a caller, or with a read of no bytes for something to read. */
    OVERLAPPED look;
    OVERLAPPED send;
    uint8_t *sending; /* Windows reads from here until the bytes are gone. */
    BOOL looking, called, writing;
    wchar_t name[NAME_MAX_CHARS + 1]; /* Only of a listener. */
} Pipe;

typedef struct Place {
    Pipe *pipe;
    uint32_t turn; /* Part of the handle. */
} Place;

static SRWLOCK guard = SRWLOCK_INIT;
static Place places[MAX_OPEN];
static HANDLE queue;
static PSECURITY_DESCRIPTOR only_me;

static void lock(void) { AcquireSRWLockExclusive(&guard); }
static void unlock(void) { ReleaseSRWLockExclusive(&guard); }

/* The user of this process, to be freed. */
static TOKEN_USER *me(void) {
    HANDLE token;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) return NULL;
    DWORD size = 0;
    GetTokenInformation(token, TokenUser, NULL, 0, &size);
    TOKEN_USER *user = malloc(size ? size : 1);
    if (user && !GetTokenInformation(token, TokenUser, user, size, &size)) {
        free(user);
        user = NULL;
    }
    CloseHandle(token);
    return user;
}

/* Called with the lock held, as all functions down to `opened`. */
static BOOL prepared(void) {
    if (!queue) queue = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 1);
    if (queue && !only_me) {
        TOKEN_USER *user = me();
        wchar_t *sid = NULL, text[512];
        if (user && ConvertSidToStringSidW(user->User.Sid, &sid)) {
            /* The owner, and one entry for the same user. P keeps out what would be inherited, and
             * the entry for everyone that Windows adds to a pipe without a descriptor. */
            _snwprintf_s(text, 512, _TRUNCATE, L"O:%lsD:P(A;;GA;;;%ls)", sid, sid);
            if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(text, SDDL_REVISION_1, &only_me, NULL)) only_me = NULL;
            LocalFree(sid);
        }
        free(user);
    }
    return queue && only_me;
}

static HANDLE instance(const wchar_t *name, DWORD first) {
    SECURITY_ATTRIBUTES rights = { sizeof rights, only_me, FALSE };
    return CreateNamedPipeW(name, PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                            PIPE_UNLIMITED_INSTANCES, BUFFER, BUFFER, 0, &rights);
}

/* Ends what is still running and frees the pipe. Windows writes into it until then. */
static void drop(Pipe *p) {
    DWORD n;
    if (p->end != INVALID_HANDLE_VALUE) {
        if (p->looking || p->writing) CancelIoEx(p->end, NULL);
        if (p->looking) GetOverlappedResult(p->end, &p->look, &n, TRUE);
        if (p->writing) GetOverlappedResult(p->end, &p->send, &n, TRUE);
        CloseHandle(p->end);
    }
    if (p->look.hEvent) CloseHandle(p->look.hEvent);
    if (p->send.hEvent) CloseHandle(p->send.hEvent);
    free(p->sending);
    free(p);
}

/* Takes over `end`, also when it fails. Then it returns NULL. */
static Pipe *pipe_of(HANDLE end) {
    Pipe *p = calloc(1, sizeof *p);
    if (!p) {
        CloseHandle(end);
        SetLastError(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    p->end = end;
    p->look.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
    p->send.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
    /* What ends at once is not reported, as the caller knows it already. */
    if (p->look.hEvent && p->send.hEvent && CreateIoCompletionPort(end, queue, 0, 0)
        && SetFileCompletionNotificationModes(end, FILE_SKIP_COMPLETION_PORT_ON_SUCCESS)) return p;
    DWORD code = GetLastError();
    drop(p);
    SetLastError(code);
    return NULL;
}

static uint32_t free_place(void) {
    for (uint32_t i = 0; i < MAX_OPEN; i++) if (!places[i].pipe) return i;
    SetLastError(ERROR_TOO_MANY_OPEN_FILES);
    return MAX_OPEN;
}

static uint64_t keep(uint32_t i, Pipe *p) {
    places[i].pipe = p;
    places[i].turn++;
    return ((uint64_t)places[i].turn << 32) | (i + 1);
}

static Pipe *opened(uint64_t handle) {
    uint32_t i = (uint32_t)handle;
    if (i < 1 || i > MAX_OPEN || places[i - 1].turn != (uint32_t)(handle >> 32)) return NULL;
    return places[i - 1].pipe;
}

/* 1 if it has ended, with its error or 0 in code. */
static BOOL ended(Pipe *p, OVERLAPPED *what, DWORD *n, DWORD *code) {
    if (GetOverlappedResult(p->end, what, n, FALSE)) *code = 0;
    else if ((*code = GetLastError()) == ERROR_IO_INCOMPLETE) return FALSE;
    return TRUE;
}

static BOOL is_gone(DWORD code) {
    return code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA || code == ERROR_PIPE_NOT_CONNECTED;
}

/* Waits for the next caller in the background. */
static BOOL look_for_caller(Pipe *p) {
    for (;;) {
        DWORD code = ConnectNamedPipe(p->end, &p->look) ? ERROR_PIPE_CONNECTED : GetLastError();
        p->called = code == ERROR_PIPE_CONNECTED;
        p->looking = code == ERROR_IO_PENDING;
        if (p->called || p->looking) return TRUE;
        /* This one came and went. */
        if (code != ERROR_NO_DATA || !DisconnectNamedPipe(p->end)) {
            SetLastError(code);
            return FALSE;
        }
    }
}

static BOOL wide(const uint8_t *address, size_t len, wchar_t *name) {
    static const wchar_t prefix[] = L"\\\\.\\pipe\\";
    const int head = (int)wcslen(prefix);
    if (!address || len == 0 || len > NAME_MAX_CHARS * 4) return FALSE;
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)address, (int)len, name, NAME_MAX_CHARS);
    if (n <= head || _wcsnicmp(name, prefix, head) != 0) return FALSE;
    for (int i = head; i < n; i++)
        if (name[i] == L'\\' || name[i] == L'/' || name[i] < 0x20 || (name[i] >= 0x7f && name[i] < 0xa0)) return FALSE;
    name[n] = 0;
    return TRUE;
}

uint64_t pe_pipe_listen(const uint8_t *address, size_t address_len, PePipeResult *out) {
    wchar_t name[NAME_MAX_CHARS + 1];
    if (!wide(address, address_len, name)) return answer(out, PE_PIPE_INVALID, 0, 0), 0;
    lock();
    uint64_t handle = 0;
    int32_t status = PE_PIPE_FAILED;
    uint32_t i = free_place();
    if (i < MAX_OPEN && prepared()) {
        HANDLE end = instance(name, FILE_FLAG_FIRST_PIPE_INSTANCE);
        if (end == INVALID_HANDLE_VALUE) {
            if (GetLastError() == ERROR_ACCESS_DENIED || GetLastError() == ERROR_PIPE_BUSY) status = PE_PIPE_TAKEN;
        } else {
            Pipe *p = pipe_of(end);
            if (p && !look_for_caller(p)) {
                DWORD code = GetLastError();
                drop(p);
                p = NULL;
                SetLastError(code);
            }
            if (p) {
                wcscpy_s(p->name, NAME_MAX_CHARS + 1, name);
                handle = keep(i, p);
            }
        }
    }
    DWORD code = GetLastError();
    unlock();
    answer(out, handle ? PE_PIPE_OK : status, handle ? 0 : code, 0);
    return handle;
}

uint64_t pe_pipe_accept(uint64_t listener, PePipeResult *out) {
    lock();
    Pipe *p = opened(listener);
    if (!p || !p->name[0]) {
        unlock();
        return answer(out, PE_PIPE_INVALID, 0, 0), 0;
    }
    DWORD n, code = 0;
    if (p->looking && ended(p, &p->look, &n, &code)) {
        p->looking = FALSE;
        p->called = code == 0;
    }
    int32_t status = PE_PIPE_WOULD_BLOCK;
    uint64_t handle = 0;
    if (!p->looking && !p->called) {
        /* The last try failed, or the caller went before Windows could report it. */
        DisconnectNamedPipe(p->end);
        if (!look_for_caller(p)) status = PE_PIPE_FAILED, code = GetLastError();
    }
    if (p->called) {
        /* The next instance is there before this one goes, so nobody else can take the name. */
        uint32_t i = free_place();
        HANDLE end = i < MAX_OPEN ? instance(p->name, 0) : INVALID_HANDLE_VALUE;
        Pipe *next = end == INVALID_HANDLE_VALUE ? NULL : pipe_of(end);
        if (next) {
            wcscpy_s(next->name, NAME_MAX_CHARS + 1, p->name);
            places[(uint32_t)listener - 1].pipe = next;
            p->name[0] = 0;
            p->called = FALSE;
            handle = keep(i, p);
            status = PE_PIPE_OK;
            code = 0;
            look_for_caller(next); /* If it fails, the next call tries again and says so. */
        } else {
            status = PE_PIPE_FAILED;
            code = GetLastError();
        }
    }
    unlock();
    answer(out, status, status == PE_PIPE_FAILED ? code : 0, 0);
    return handle;
}

static int32_t whose(HANDLE end, DWORD *code) {
    TOKEN_USER *user = me();
    if (!user) return *code = GetLastError(), PE_PIPE_FAILED;
    PSID owner = NULL;
    PSECURITY_DESCRIPTOR all = NULL;
    *code = GetSecurityInfo(end, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &owner, NULL, NULL, NULL, &all);
    BOOL mine = *code == ERROR_SUCCESS && owner && EqualSid(owner, user->User.Sid);
    if (all) LocalFree(all);
    free(user);
    return mine ? PE_PIPE_OK : PE_PIPE_FOREIGN;
}

uint64_t pe_pipe_connect(const uint8_t *address, size_t address_len, uint32_t wait_ms, PePipeResult *out) {
    wchar_t name[NAME_MAX_CHARS + 1];
    if (!wide(address, address_len, name)) return answer(out, PE_PIPE_INVALID, 0, 0), 0;
    const ULONGLONG until = GetTickCount64() + wait_ms;
    HANDLE end;
    DWORD code;
    for (;;) {
        end = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                          FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, NULL);
        if (end != INVALID_HANDLE_VALUE) break;
        code = GetLastError();
        ULONGLONG now = GetTickCount64();
        if (code == ERROR_PIPE_BUSY && now < until) {
            WaitNamedPipeW(name, (DWORD)(until - now));
            continue;
        }
        return answer(out, code == ERROR_PIPE_BUSY        ? PE_PIPE_BUSY
                         : code == ERROR_FILE_NOT_FOUND ? PE_PIPE_ABSENT
                         : code == ERROR_ACCESS_DENIED  ? PE_PIPE_FOREIGN : PE_PIPE_FAILED, code, 0), 0;
    }
    int32_t status = whose(end, &code);
    if (status != PE_PIPE_OK) {
        CloseHandle(end);
        return answer(out, status, code, 0), 0;
    }
    lock();
    uint64_t handle = 0;
    uint32_t i = free_place();
    if (i < MAX_OPEN && prepared()) {
        Pipe *p = pipe_of(end);
        if (p) handle = keep(i, p);
        code = GetLastError();
    } else {
        code = GetLastError();
        CloseHandle(end);
    }
    unlock();
    answer(out, handle ? PE_PIPE_OK : PE_PIPE_FAILED, handle ? 0 : code, 0);
    return handle;
}

/* A connection, or NULL with the lock released and the answer given. */
static Pipe *connection(uint64_t handle, PePipeResult *out) {
    lock();
    Pipe *p = opened(handle);
    if (p && !p->name[0]) return p;
    unlock();
    answer(out, PE_PIPE_INVALID, 0, 0);
    return NULL;
}

void pe_pipe_recv(uint64_t handle, uint8_t *buf, size_t cap, PePipeResult *out) {
    if (!buf || !cap) {
        answer(out, PE_PIPE_INVALID, 0, 0);
        return;
    }
    Pipe *p = connection(handle, out);
    if (!p) return;
    DWORD n = 0, code = 0;
    int32_t status = PE_PIPE_WOULD_BLOCK;
    for (;;) {
        if (p->looking) {
            if (!ended(p, &p->look, &n, &code)) break;
            p->looking = FALSE;
        }
        DWORD there = 0;
        if (!PeekNamedPipe(p->end, NULL, 0, NULL, &there, NULL)) {
            code = GetLastError();
            status = is_gone(code) ? PE_PIPE_CLOSED : PE_PIPE_FAILED;
            break;
        }
        BOOL real = there > 0;
        BOOL done = ReadFile(p->end, buf, real ? (DWORD)(cap < there ? cap : there) : 0, NULL, &p->look);
        code = done ? 0 : GetLastError();
        if (!done && code == ERROR_IO_PENDING && !real) {
            p->looking = TRUE;
            break;
        }
        /* The bytes are there, so this one does not wait. A read that Windows refuses at once, as the
         * other end left just now, must not be waited for: its end is never reported. */
        if (done || code == ERROR_IO_PENDING) code = GetOverlappedResult(p->end, &p->look, &n, TRUE) ? 0 : GetLastError();
        if (code) {
            status = is_gone(code) ? PE_PIPE_CLOSED : PE_PIPE_FAILED;
            break;
        }
        if (real) {
            status = PE_PIPE_OK;
            break;
        }
    }
    unlock();
    answer(out, status, status == PE_PIPE_FAILED ? code : 0, status == PE_PIPE_OK ? n : 0);
}

void pe_pipe_send(uint64_t handle, const uint8_t *data, size_t len, PePipeResult *out) {
    Pipe *p = connection(handle, out);
    if (!p) return;
    DWORD n = 0, code = 0;
    int32_t status = PE_PIPE_OK;
    if (len && !p->writing) {
        if (!p->sending) p->sending = malloc(BUFFER);
        n = (DWORD)(len < BUFFER ? len : BUFFER);
        if (!p->sending) {
            code = ERROR_NOT_ENOUGH_MEMORY;
        } else {
            memcpy(p->sending, data, n);
            if (!WriteFile(p->end, p->sending, n, NULL, &p->send)) code = GetLastError();
            p->writing = !code || code == ERROR_IO_PENDING;
        }
    }
    if (p->writing) {
        if (!ended(p, &p->send, &n, &code)) status = PE_PIPE_WOULD_BLOCK;
        else {
            p->writing = FALSE;
            if (!code && n > len) status = PE_PIPE_INVALID; /* These are not the same bytes. */
        }
    }
    if (status == PE_PIPE_OK && code) status = is_gone(code) ? PE_PIPE_CLOSED : PE_PIPE_FAILED;
    unlock();
    answer(out, status, status == PE_PIPE_FAILED ? code : 0, status == PE_PIPE_OK && len ? n : 0);
}

int32_t pe_pipe_wait(uint32_t ms) {
    lock();
    BOOL ready = prepared();
    unlock();
    if (!ready) return Sleep(ms), 0;
    OVERLAPPED_ENTRY happened[64];
    ULONG n;
    return GetQueuedCompletionStatusEx(queue, happened, 64, &n, ms, FALSE) ? 1 : 0;
}

int32_t pe_pipe_close(uint64_t handle) {
    lock();
    Pipe *p = opened(handle);
    if (p) {
        places[(uint32_t)handle - 1].pipe = NULL;
        drop(p);
    }
    unlock();
    return p ? PE_PIPE_OK : PE_PIPE_INVALID;
}

#else

uint64_t pe_pipe_listen(const uint8_t *address, size_t address_len, PePipeResult *out) {
    (void)address, (void)address_len;
    return answer(out, PE_PIPE_UNAVAILABLE, 0, 0), 0;
}
uint64_t pe_pipe_accept(uint64_t listener, PePipeResult *out) {
    (void)listener;
    return answer(out, PE_PIPE_UNAVAILABLE, 0, 0), 0;
}
uint64_t pe_pipe_connect(const uint8_t *address, size_t address_len, uint32_t wait_ms, PePipeResult *out) {
    (void)address, (void)address_len, (void)wait_ms;
    return answer(out, PE_PIPE_UNAVAILABLE, 0, 0), 0;
}
void pe_pipe_recv(uint64_t handle, uint8_t *buf, size_t cap, PePipeResult *out) {
    (void)handle, (void)buf, (void)cap;
    answer(out, PE_PIPE_UNAVAILABLE, 0, 0);
}
void pe_pipe_send(uint64_t handle, const uint8_t *data, size_t len, PePipeResult *out) {
    (void)handle, (void)data, (void)len;
    answer(out, PE_PIPE_UNAVAILABLE, 0, 0);
}
int32_t pe_pipe_wait(uint32_t ms) {
    (void)ms;
    return 0;
}
int32_t pe_pipe_close(uint64_t handle) {
    (void)handle;
    return PE_PIPE_UNAVAILABLE;
}

#endif
