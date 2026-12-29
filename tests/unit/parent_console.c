/* The start of a windowed game: find the parent's console, say something, and note who is on the console. */
#include <stdio.h>
#include <windows.h>

void pe_sdl_win_attach_console(void);

int WINAPI wWinMain(HINSTANCE self, HINSTANCE before, PWSTR line, int show) {
    (void)self, (void)before, (void)line, (void)show;
    pe_sdl_win_attach_console();
    DWORD on[8], written;
    HANDLE out = GetStdHandle(STD_OUTPUT_HANDLE);
    WriteFile(out, "said", 4, &written, NULL);
    /* Nobody at all, for a program without a console. */
    return (int)GetConsoleProcessList(on, 8) ? 11 : 10;
}
