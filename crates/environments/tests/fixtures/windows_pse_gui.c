#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>

static BOOL painted;
static BOOL closed;

static LRESULT CALLBACK fixture_window(HWND window, UINT message, WPARAM wparam, LPARAM lparam) {
    switch (message) {
    case WM_MOUSEACTIVATE:
        return MA_NOACTIVATEANDEAT;
    case WM_PAINT: {
        PAINTSTRUCT paint;
        HDC context = BeginPaint(window, &paint);
        if (context == NULL) {
            return 0;
        }
        RECT area;
        BOOL drawn = GetClientRect(window, &area) &&
            DrawTextW(context, L"Revers Windows PSE fixture", -1, &area, DT_CENTER | DT_VCENTER | DT_SINGLELINE) != 0;
        EndPaint(window, &paint);
        if (drawn && !painted) {
            painted = TRUE;
            fputs("own window painted\n", stdout);
            fflush(stdout);
        }
        return 0;
    }
    case WM_TIMER:
        KillTimer(window, wparam);
        DestroyWindow(window);
        return 0;
    case WM_DESTROY:
        closed = TRUE;
        fputs("own window closed\n", stdout);
        fflush(stdout);
        PostQuitMessage(painted ? 0 : 6);
        return 0;
    }
    return DefWindowProcW(window, message, wparam, lparam);
}

int main(int argc, char **argv) {
    char *end = NULL;
    unsigned long timeout = argc == 2 ? strtoul(argv[1], &end, 10) : 0;
    if (timeout == 0 || timeout > USER_TIMER_MAXIMUM || end == NULL || *end != '\0') {
        return 2;
    }
    if (GetEnvironmentVariableW(L"REVERS_PSE_TEST_HOST_SENTINEL", NULL, 0) != 0) {
        return 3;
    }
    HINSTANCE instance = GetModuleHandleW(NULL);
    WNDCLASSW definition = {0};
    definition.lpfnWndProc = fixture_window;
    definition.hInstance = instance;
    definition.hbrBackground = (HBRUSH) (COLOR_WINDOW + 1);
    definition.lpszClassName = L"ReversPseFixtureWindow";
    if (RegisterClassW(&definition) == 0) {
        fprintf(stderr, "RegisterClassW: Win32 %lu\n", GetLastError());
        return 4;
    }
    HWND window = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, definition.lpszClassName,
        L"Revers PSE fixture", WS_CAPTION | WS_DISABLED, CW_USEDEFAULT, CW_USEDEFAULT, 280, 100,
        NULL, NULL, instance, NULL);
    if (window == NULL) {
        fprintf(stderr, "CreateWindowExW: Win32 %lu\n", GetLastError());
        return 5;
    }
    if (SetTimer(window, 1, (UINT) timeout, NULL) == 0 ||
        !SetWindowPos(window, NULL, 0, 0, 0, 0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW)) {
        fprintf(stderr, "Show or time the fixture window: Win32 %lu\n", GetLastError());
        DestroyWindow(window);
        return 7;
    }
    UpdateWindow(window);
    MSG message;
    BOOL status = 0;
    while (!closed && (status = GetMessageW(&message, window, 0, 0)) > 0) {
        DispatchMessageW(&message);
    }
    return closed ? (painted ? 0 : 6) : (status < 0 ? 8 : (int) message.wParam);
}
