// A program that runs the Python script of the same name beside it: clang.exe runs clang.py.
//
// The Venom compiler starts nothing but real programs on Windows, never scripts, so
// scripts/wasm_stage.py builds this for the two adapters of the threaded web player. The
// arguments go on exactly as they came, the exit code comes back, and input and output are
// shared. PE_LAUNCH_PYTHON names the Python.
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <wchar.h>

// What follows the program's own name. Windows ends that name at the closing quote or a blank.
static const wchar_t *arguments(const wchar_t *line) {
    if (*line == L'"') {
        for (line++; *line && *line != L'"'; line++) {}
        if (*line) line++;
    } else {
        while (*line && *line != L' ' && *line != L'\t') line++;
    }
    return line;
}

static int refuse(const char *what) {
    fprintf(stderr, "launch: %s (Windows error %lu)\n", what, GetLastError());
    return 127;
}

int main(void) {
    static wchar_t script[32768], python[32768];
    DWORD size = GetModuleFileNameW(NULL, script, 32768);
    if (size < 4 || size >= 32768) return refuse("cannot read its own name");
    wcscpy(script + size - 4, L".py");
    size = GetEnvironmentVariableW(L"PE_LAUNCH_PYTHON", python, 32768);
    if (!size || size >= 32768) return refuse("PE_LAUNCH_PYTHON is missing");
    const wchar_t *rest = arguments(GetCommandLineW());
    size_t room = wcslen(python) + wcslen(script) + wcslen(rest) + 16;
    wchar_t *line = malloc(room * sizeof *line);
    if (!line) return refuse("no memory");
    swprintf(line, room, L"\"%ls\" -B \"%ls\"%ls", python, script, rest);
    STARTUPINFOW start = {.cb = sizeof start};
    PROCESS_INFORMATION child;
    // Closes with this program, so a compiler that is stopped leaves no Python behind.
    HANDLE job = CreateJobObjectW(NULL, NULL);
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limit = {0};
    limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if (!job || !SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limit, sizeof limit))
        return refuse("cannot bind the script to this program");
    if (!CreateProcessW(python, line, NULL, NULL, TRUE, CREATE_SUSPENDED, NULL, NULL, &start, &child))
        return refuse("cannot start Python");
    if (!AssignProcessToJobObject(job, child.hProcess)) {
        refuse("cannot bind the script to this program");
        TerminateProcess(child.hProcess, 127);
        return 127;
    }
    ResumeThread(child.hThread);
    WaitForSingleObject(child.hProcess, INFINITE);
    DWORD code = 127;
    GetExitCodeProcess(child.hProcess, &code);
    return (int)code;
}
